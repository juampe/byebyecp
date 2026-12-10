//! Unit and integration tests that do not need ffmpeg or a real photo library.

use std::path::{Path, PathBuf};

use bbcp_core::config::{example_config, Config};
use bbcp_core::dates;
use bbcp_core::imagehash;
use bbcp_core::model::{FileRow, MediaKind};
use bbcp_core::quality;
use bbcp_core::store::{MetaUpdate, ScanEntry, Store};
use bbcp_core::verify;

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bbcp-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path) -> Config {
    let album = dir.join("album");
    let path = dir.join("bbcp.toml");
    std::fs::write(&path, example_config(&album)).unwrap();
    Config::load(&path).unwrap()
}

fn row(id: i64, width: u32, height: u32, size: u64, mtime: i64) -> FileRow {
    FileRow {
        id,
        root: "source".into(),
        path: PathBuf::from(format!("/tmp/{id}.jpg")),
        rel_path: format!("{id}.jpg"),
        media: MediaKind::Image,
        size,
        mtime,
        width: Some(width),
        height: Some(height),
        duration: None,
        bitrate: None,
        codec: None,
        sha256: None,
        phash: None,
        dhash: None,
        ahash: None,
        capture_ts: None,
        capture_source: None,
        fingerprint_status: None,
        meta_status: None,
        error: None,
    }
}

#[test]
fn extensions_are_lowercase_and_short() {
    for (input, expected) in [
        ("JPEG", ".jpg"),
        ("jpeg", ".jpg"),
        ("JPG", ".jpg"),
        ("jfif", ".jpg"),
        ("TIFF", ".tif"),
        ("MP4", ".mp4"),
        ("PNG", ".png"),
    ] {
        assert_eq!(bbcp_core::model::canonical_ext(input), expected, "{input}");
    }
}

#[test]
fn filename_dates_are_parsed() {
    let cases = [
        ("2021-08-07 08.18.41.jpg", "2021-08-07 08:18:41"),
        ("2021-08-07_08-18-41.png", "2021-08-07 08:18:41"),
        ("IMG_20210807_081841.jpg", "2021-08-07 08:18:41"),
        ("lv_0_20250119151750~3.mp4", "2025-01-19 15:17:50"),
        ("PXL_20210807_081841123.mp4", "2021-08-07 08:18:41"),
        ("2021.08.07.jpg", "2021-08-07 00:00:00"),
        ("IMG-20210509-WA0094.jpg", "2021-05-09 00:00:00"),
        ("VID-20181223-WA0056.mp4", "2018-12-23 00:00:00"),
        ("VID_513940430_211215_004.mp4", "2021-12-15 00:00:00"),
        ("2019-3-6-19-14-9.mp4", "2019-03-06 19:14:09"),
    ];
    for (name, expected) in cases {
        assert_eq!(
            dates::date_from_filename(Path::new(name)).as_deref(),
            Some(expected),
            "{name}"
        );
    }
    // Live Photos carry epoch milliseconds; the local hour depends on the
    // timezone, but any offset lands in August 2026.
    let live = dates::date_from_filename(Path::new("LivePhoto_1786113327050_MP.MP4")).unwrap();
    assert!(live.starts_with("2026-08-"), "live photo epoch: {live}");
    assert!(dates::date_from_filename(Path::new("random.jpg")).is_none());
    assert!(
        dates::date_from_filename(Path::new("123456789012345678.jpg")).is_none(),
        "digits inside a longer number are not a date"
    );
}

#[test]
fn sentinel_dates_are_rejected() {
    let dir = tmpdir("dates");
    let cfg = config(&dir);
    assert!(!dates::valid_date("1970-01-01 00:00:00", &cfg));
    assert!(!dates::valid_date("1980-01-01 00:00:00", &cfg));
    assert!(dates::valid_date("2021-08-07 08:18:41", &cfg));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn folder_dates_skip_import_dumps() {
    let dir = tmpdir("folder");
    let mut cfg = config(&dir);
    cfg.rules.import_dump_days.push("2026-01-05".into());
    assert_eq!(
        dates::date_from_relpath("2026/2026-01-05/x.jpg", &cfg).as_deref(),
        None
    );
    assert_eq!(
        dates::date_from_relpath("2024/2024-05-01/x.jpg", &cfg).as_deref(),
        Some("2024-05-01 12:00:00")
    );
    assert_eq!(
        dates::date_from_relpath("1980/1980-01-01/x.jpg", &cfg).as_deref(),
        None,
        "sentinel folders are not dates"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn perceptual_hashes_are_stable_and_distinct() {
    use image::{GrayImage, Luma};
    let a = GrayImage::from_fn(64, 64, |x, y| {
        Luma([if (x / 8 + y / 8) % 2 == 0 { 220 } else { 20 }])
    });
    let b = GrayImage::from_fn(64, 64, |x, y| {
        Luma([if (x / 4 + y / 16) % 3 == 0 { 200 } else { 40 }])
    });
    assert_eq!(imagehash::phash(&a), imagehash::phash(&a));
    assert_ne!(imagehash::phash(&a), imagehash::phash(&b));
    assert!(imagehash::popcount(&format!("{:016x}", imagehash::phash(&a))) > 8);
    assert_eq!(
        imagehash::distance_hex("ffffffffffffffff", "ffffffffffffffff"),
        0
    );
    assert_eq!(
        imagehash::distance_hex("0000000000000000", "ffffffffffffffff"),
        64
    );
}

#[test]
fn mad_detects_different_frames() {
    use image::{GrayImage, Luma};
    let a = GrayImage::from_fn(64, 64, |x, y| Luma([((x + y) % 256) as u8]));
    let b = GrayImage::from_fn(64, 64, |x, y| Luma([((x * 3 + y * 2) % 256) as u8]));
    assert_eq!(verify::compare_images(&a, &a), 0.0);
    assert!(verify::compare_images(&a, &b) > 1.5);
    let c = GrayImage::from_pixel(64, 64, Luma([255]));
    assert!(verify::compare_images(&a, &c) > 1.5);
}

#[test]
fn material_upgrade_needs_resolution_or_25_percent() {
    let small = row(1, 800, 600, 100_000, 10);
    let larger = row(2, 1600, 1200, 100_000, 10);
    let same_res_bigger = row(3, 800, 600, 90_000, 10);
    let same_res_margin = row(4, 800, 600, 130_000, 10);
    assert!(quality::materially_better(&larger, &small, 1.25));
    assert!(!quality::materially_better(&same_res_bigger, &small, 1.25));
    assert!(quality::materially_better(&same_res_margin, &small, 1.25));
    assert_eq!(quality::best(&[small, larger]).unwrap().id, 2);
}

#[test]
fn store_roundtrip_and_groups() {
    let dir = tmpdir("store");
    let cfg = config(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root_id = store.root_id("album").unwrap();
    let entries = vec![
        ScanEntry {
            path: cfg.album.join("a.jpg"),
            rel_path: "a.jpg".into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 1,
        },
        ScanEntry {
            path: cfg.album.join("b.jpg"),
            rel_path: "b.jpg".into(),
            media: MediaKind::Image,
            size: 200,
            mtime: 2,
        },
    ];
    // The files do not exist; the inventory does not require them yet.
    store.upsert_scan(root_id, &entries).unwrap();
    let all = store.all().unwrap();
    assert_eq!(all.len(), 2);
    let a = store
        .file_by_path(&cfg.album.join("a.jpg"))
        .unwrap()
        .unwrap();
    store
        .set_fingerprint(
            a.id,
            &bcp_hash("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"),
        )
        .unwrap();
    let updated = store.file(a.id).unwrap().unwrap();
    assert_eq!(updated.phash.as_deref(), Some("aaaaaaaaaaaaaaaa"));
    std::fs::remove_dir_all(dir).ok();
}

fn config_with_source(dir: &Path) -> (Config, PathBuf) {
    let album = dir.join("album");
    let source = dir.join("source");
    let path = dir.join("bbcp.toml");
    let mut text = example_config(&album);
    text.push_str(&format!(
        "\n[[roots]]\nlabel = \"source\"\npath = \"{}\"\nkind = \"source\"\n",
        source.display()
    ));
    std::fs::write(&path, text).unwrap();
    (Config::load(&path).unwrap(), source)
}

#[test]
fn xmp_sidecar_carries_takeout_date() {
    let dir = tmpdir("xmp");
    let cfg = config(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root = store.root_id("album").unwrap();
    let media = cfg.album.join("2024/2024-01-01/a.jpg");
    std::fs::create_dir_all(media.parent().unwrap()).unwrap();
    std::fs::write(&media, b"jpg").unwrap();
    store
        .upsert_scan(
            root,
            &[ScanEntry {
                path: media.clone(),
                rel_path: "2024/2024-01-01/a.jpg".into(),
                media: MediaKind::Image,
                size: 3,
                mtime: 1,
            }],
        )
        .unwrap();
    let file = store.file_by_path(&media).unwrap().unwrap();
    store
        .set_sidecar(
            &bbcp_core::model::Sidecar {
                id: 0,
                root: "album".into(),
                path: dir.join("a.jpg.supplemental-metadata.json"),
                google_id: None,
                title: Some("A & B".into()),
                taken_ts: Some("2021-04-05 00:04:09".into()),
                creation_ts: None,
                description: None,
                matched_file_id: Some(file.id),
            },
            root,
        )
        .unwrap();

    // Dry run changes nothing.
    let dry = bbcp_core::xmp::write_sidecars(&store, &cfg.album, false).unwrap();
    assert_eq!(dry.written, 1);
    assert!(!media.with_file_name("a.jpg.xmp").exists());

    let stats = bbcp_core::xmp::write_sidecars(&store, &cfg.album, true).unwrap();
    assert_eq!(stats.written, 1);
    let body = std::fs::read_to_string(media.with_file_name("a.jpg.xmp")).unwrap();
    assert!(body.contains(">2021-04-05T00:04:09<"));
    assert!(body.contains("A &amp; B"));

    let again = bbcp_core::xmp::write_sidecars(&store, &cfg.album, true).unwrap();
    assert_eq!(again.unchanged, 1);
    assert_eq!(again.written, 0);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_only_discards_byte_identical_members() {
    let dir = tmpdir("plan-exact");
    let (cfg, source) = config_with_source(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root = store.root_id("source").unwrap();
    let entries = vec![
        ScanEntry {
            path: source.join("a.jpg"),
            rel_path: "a.jpg".into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 1,
        },
        ScanEntry {
            path: source.join("b.jpg"),
            rel_path: "b.jpg".into(),
            media: MediaKind::Image,
            size: 200,
            mtime: 2,
        },
    ];
    store.upsert_scan(root, &entries).unwrap();
    let a = store.file_by_path(&source.join("a.jpg")).unwrap().unwrap();
    let b = store.file_by_path(&source.join("b.jpg")).unwrap().unwrap();
    // Same perceptual triple, different bytes and sizes: looks like a pair but
    // is not the same file, so both must survive.
    for id in [a.id, b.id] {
        store
            .set_fingerprint(
                id,
                &bcp_hash("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"),
            )
            .unwrap();
    }
    store.set_sha256(a.id, "sha-a").unwrap();
    store.set_sha256(b.id, "sha-b").unwrap();
    store
        .insert_group(
            bbcp_core::model::GroupKind::ImageExact,
            "key",
            &[(a.id, "best"), (b.id, "duplicate")],
        )
        .unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.import, 2, "both files must be imported");
    assert_eq!(stats.external_dup, 0, "nothing is a duplicate here");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_never_merges_members_without_content_hash() {
    let dir = tmpdir("plan-unhashed");
    let (cfg, source) = config_with_source(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root = store.root_id("source").unwrap();
    let entries = vec![
        ScanEntry {
            path: source.join("a.jpg"),
            rel_path: "a.jpg".into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 1,
        },
        ScanEntry {
            path: source.join("b.jpg"),
            rel_path: "b.jpg".into(),
            media: MediaKind::Image,
            size: 200,
            mtime: 2,
        },
    ];
    store.upsert_scan(root, &entries).unwrap();
    let a = store.file_by_path(&source.join("a.jpg")).unwrap().unwrap();
    let b = store.file_by_path(&source.join("b.jpg")).unwrap().unwrap();
    for id in [a.id, b.id] {
        store
            .set_fingerprint(
                id,
                &bcp_hash("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"),
            )
            .unwrap();
    }
    // Only one member was hashed: there is no proof of equality, so the
    // unhashed member must never be discarded.
    store.set_sha256(a.id, "sha-a").unwrap();
    store
        .insert_group(
            bbcp_core::model::GroupKind::ImageExact,
            "key",
            &[(a.id, "best"), (b.id, "duplicate")],
        )
        .unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.import, 2, "both files must be imported");
    assert_eq!(stats.external_dup, 0, "an unhashed file is not a duplicate");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_covers_source_when_album_copy_is_ungrouped() {
    let dir = tmpdir("plan-sha-album");
    let (cfg, source) = config_with_source(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let src_root = store.root_id("source").unwrap();
    let album_root = store.root_id("album").unwrap();
    // Source row first: its id is lower, so a naive pass would import it before
    // ever seeing the album copy that keeps the same bytes.
    store
        .upsert_scan(
            src_root,
            &[ScanEntry {
                path: source.join("a.jpg"),
                rel_path: "a.jpg".into(),
                media: MediaKind::Image,
                size: 100,
                mtime: 2,
            }],
        )
        .unwrap();
    store
        .upsert_scan(
            album_root,
            &[ScanEntry {
                path: cfg.album.join("2024/2024-01-01/x.jpg"),
                rel_path: "2024/2024-01-01/x.jpg".into(),
                media: MediaKind::Image,
                size: 100,
                mtime: 1,
            }],
        )
        .unwrap();
    let s = store.file_by_path(&source.join("a.jpg")).unwrap().unwrap();
    let a = store
        .file_by_path(&cfg.album.join("2024/2024-01-01/x.jpg"))
        .unwrap()
        .unwrap();
    store.set_sha256(s.id, "sha-same").unwrap();
    store.set_sha256(a.id, "sha-same").unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.import, 0, "the album copy already covers the source");
    assert_eq!(stats.external_covered, 1);
    let action = store.plan_of(s.id).unwrap().unwrap();
    assert_eq!(action.reference_id, Some(a.id));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_quarantines_duplicate_album_copies_without_groups() {
    let dir = tmpdir("plan-album-dup");
    let cfg = config(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let album = store.root_id("album").unwrap();
    let entries: Vec<ScanEntry> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|n| ScanEntry {
            path: cfg.album.join(n),
            rel_path: (*n).into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 1,
        })
        .collect();
    store.upsert_scan(album, &entries).unwrap();
    let a = store
        .file_by_path(&cfg.album.join("a.jpg"))
        .unwrap()
        .unwrap();
    let b = store
        .file_by_path(&cfg.album.join("b.jpg"))
        .unwrap()
        .unwrap();
    let c = store
        .file_by_path(&cfg.album.join("c.jpg"))
        .unwrap()
        .unwrap();
    // a and b are the same content; c is different. Flat images like these
    // never reach a perceptual group.
    store.set_sha256(a.id, "sha-same").unwrap();
    store.set_sha256(b.id, "sha-same").unwrap();
    store.set_sha256(c.id, "sha-other").unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.delete, 1, "one of the two album copies is redundant");
    assert_eq!(stats.import, 0);
    let kept = [a.id, b.id]
        .iter()
        .filter(|id| {
            store
                .plan_of(**id)
                .unwrap()
                .map(|p| p.action == bbcp_core::model::Action::Keep)
                .unwrap_or(false)
        })
        .count();
    assert_eq!(kept, 1);
    assert_eq!(
        store.plan_of(c.id).unwrap().unwrap().action,
        bbcp_core::model::Action::Keep
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_does_not_upgrade_identical_bytes() {
    let dir = tmpdir("plan-no-upgrade");
    let (cfg, source) = config_with_source(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let album = store.root_id("album").unwrap();
    let src_root = store.root_id("source").unwrap();
    store
        .upsert_scan(
            album,
            &[ScanEntry {
                path: cfg.album.join("2024/2024-01-01/x.mp4"),
                rel_path: "2024/2024-01-01/x.mp4".into(),
                media: MediaKind::Video,
                size: 1000,
                mtime: 1,
            }],
        )
        .unwrap();
    store
        .upsert_scan(
            src_root,
            &[ScanEntry {
                path: source.join("x.mp4"),
                rel_path: "x.mp4".into(),
                media: MediaKind::Video,
                size: 1000,
                mtime: 2,
            }],
        )
        .unwrap();
    let a = store
        .file_by_path(&cfg.album.join("2024/2024-01-01/x.mp4"))
        .unwrap()
        .unwrap();
    let s = store.file_by_path(&source.join("x.mp4")).unwrap().unwrap();
    // Same bytes. The source has probe metadata, the album copy does not, so a
    // naive quality comparison would call the source an upgrade even though it
    // is the very same file.
    store.set_sha256(a.id, "sha-same").unwrap();
    store.set_sha256(s.id, "sha-same").unwrap();
    store
        .set_meta(
            s.id,
            &MetaUpdate {
                width: Some(1920),
                height: Some(1080),
                duration: Some(10.0),
                bitrate: Some(10_000_000),
                codec: Some("h264".into()),
                status: Some("ok".into()),
                error: None,
            },
        )
        .unwrap();
    store
        .insert_group(
            bbcp_core::model::GroupKind::VideoExact,
            "key",
            &[(a.id, "best"), (s.id, "duplicate")],
        )
        .unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.upgrade, 0, "identical bytes are not an upgrade");
    assert_eq!(stats.external_covered, 1);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn plan_deduplicates_ungrouped_identical_content() {
    let dir = tmpdir("plan-sha");
    let (cfg, source) = config_with_source(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root = store.root_id("source").unwrap();
    let entries = vec![
        ScanEntry {
            path: source.join("a.jpg"),
            rel_path: "a.jpg".into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 1,
        },
        ScanEntry {
            path: source.join("b.jpg"),
            rel_path: "b.jpg".into(),
            media: MediaKind::Image,
            size: 100,
            mtime: 2,
        },
    ];
    store.upsert_scan(root, &entries).unwrap();
    let a = store.file_by_path(&source.join("a.jpg")).unwrap().unwrap();
    let b = store.file_by_path(&source.join("b.jpg")).unwrap().unwrap();
    // Flat images never reach a perceptual group but can still be identical.
    store.set_sha256(a.id, "sha-same").unwrap();
    store.set_sha256(b.id, "sha-same").unwrap();

    let stats = bbcp_core::plan::build_plan(&mut store, &cfg).unwrap();
    assert_eq!(stats.import, 1);
    assert_eq!(stats.external_dup, 1);
    let dup = store.plan_of(b.id).unwrap().unwrap();
    assert_eq!(dup.reference_id, Some(a.id));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn fill_dates_drops_stored_sentinels() {
    let dir = tmpdir("dates-clear");
    let cfg = config(&dir);
    let mut store = Store::open(&cfg.paths.db).unwrap();
    store.sync_roots(&cfg.roots).unwrap();
    let root = store.root_id("album").unwrap();
    store
        .upsert_scan(
            root,
            &[ScanEntry {
                path: cfg.album.join("1980/1980-01-01/a.jpg"),
                rel_path: "1980/1980-01-01/a.jpg".into(),
                media: MediaKind::Image,
                size: 10,
                mtime: 1,
            }],
        )
        .unwrap();
    let f = store
        .file_by_path(&cfg.album.join("1980/1980-01-01/a.jpg"))
        .unwrap()
        .unwrap();
    store
        .set_date(f.id, "1980-01-01 12:00:00", "folder")
        .unwrap();

    dates::fill_dates(&mut store, &cfg).unwrap();
    let updated = store.file(f.id).unwrap().unwrap();
    assert_eq!(
        updated.capture_ts, None,
        "an invalid stored date must not survive"
    );
    std::fs::remove_dir_all(dir).ok();
}

fn bcp_hash(p: &str, d: &str, a: &str) -> bbcp_core::store::HashUpdate {
    bbcp_core::store::HashUpdate {
        phash: Some(p.into()),
        dhash: Some(d.into()),
        ahash: Some(a.into()),
        width: Some(10),
        height: Some(10),
        status: Some("ok".into()),
        error: None,
    }
}

//! XMP sidecars written from Takeout metadata.
//!
//! Google Takeout keeps the real capture time in
//! `photo.jpg.supplemental-metadata.json`, and the JSON is the only source of
//! dates for screenshots and downloads that carry no EXIF. `sidecars` loads
//! those values into SQLite; this module writes them next to the imported file
//! in the album so the date, title and description survive the Takeout purge
//! and can be read by any editor that understands XMP.
//!
//! The sidecar follows the convention already used in the album:
//! `photo.jpg.xmp`, with `exif:DateTimeOriginal` and `photoshop:DateCreated`.
//! Only files inside the album are touched, writes are atomic, and an existing
//! sidecar with the same content is left alone.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::store::Store;

#[derive(Debug, Default)]
pub struct XmpStats {
    pub written: usize,
    pub unchanged: usize,
    pub skipped: usize,
}

struct Row {
    path: PathBuf,
    title: Option<String>,
    taken_ts: Option<String>,
    creation_ts: Option<String>,
    description: Option<String>,
}

/// Write one sidecar per matched Takeout entry. Without `execute` it only
/// counts what it would write.
pub fn write_sidecars(store: &Store, album: &Path, execute: bool) -> Result<XmpStats> {
    let mut stmt = store.con.prepare(
        "SELECT f.path, s.title, s.taken_ts, s.creation_ts, s.description
           FROM sidecars s JOIN files f ON f.id = s.matched_file_id
          ORDER BY f.path",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Row {
            path: PathBuf::from(r.get::<_, String>(0)?),
            title: r.get(1)?,
            taken_ts: r.get(2)?,
            creation_ts: r.get(3)?,
            description: r.get(4)?,
        })
    })?;

    let mut stats = XmpStats::default();
    for row in rows {
        let row = row?;
        // Never write outside the album: the source tree is disposable.
        if !row.path.starts_with(album) || !row.path.exists() {
            stats.skipped += 1;
            continue;
        }
        let ts = row.taken_ts.as_deref().or(row.creation_ts.as_deref());
        if ts.is_none() && row.title.is_none() && row.description.is_none() {
            stats.skipped += 1;
            continue;
        }
        let body = render(ts, row.title.as_deref(), row.description.as_deref());
        let target = sidecar_path(&row.path);
        if fs::read_to_string(&target).is_ok_and(|old| old == body) {
            stats.unchanged += 1;
            continue;
        }
        if execute {
            write_atomic(&target, &body)
                .with_context(|| format!("escribiendo {}", target.display()))?;
        }
        stats.written += 1;
    }
    Ok(stats)
}

fn sidecar_path(media: &Path) -> PathBuf {
    let mut name = media.file_name().unwrap_or_default().to_os_string();
    name.push(".xmp");
    media.with_file_name(name)
}

fn write_atomic(target: &Path, body: &str) -> Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.tmp"));
    let mut fh = fs::File::create(&tmp)?;
    fh.write_all(body.as_bytes())?;
    fh.sync_all()?;
    drop(fh);
    fs::rename(&tmp, target)?;
    Ok(())
}

fn render(ts: Option<&str>, title: Option<&str>, description: Option<&str>) -> String {
    let mut out = String::from(
        "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\n\
         <x:xmpmeta xmlns:x='adobe:ns:meta/'>\n\
         <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n",
    );
    if let Some(iso) = ts.and_then(iso_stamp) {
        out.push_str(&format!(
            " <rdf:Description rdf:about=''\n  xmlns:exif='http://ns.adobe.com/exif/1.0/'>\n  <exif:DateTimeOriginal>{iso}</exif:DateTimeOriginal>\n </rdf:Description>\n\n \
             <rdf:Description rdf:about=''\n  xmlns:photoshop='http://ns.adobe.com/photoshop/1.0/'>\n  <photoshop:DateCreated>{iso}</photoshop:DateCreated>\n </rdf:Description>\n\n"
        ));
    }
    let mut dc = String::new();
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        dc.push_str(&format!(
            "  <dc:title><rdf:Alt><rdf:li xml:lang='x-default'>{}</rdf:li></rdf:Alt></dc:title>\n",
            escape(t)
        ));
    }
    if let Some(d) = description.map(str::trim).filter(|d| !d.is_empty()) {
        dc.push_str(&format!(
            "  <dc:description><rdf:Alt><rdf:li xml:lang='x-default'>{}</rdf:li></rdf:Alt></dc:description>\n",
            escape(d)
        ));
    }
    if !dc.is_empty() {
        out.push_str(&format!(
            " <rdf:Description rdf:about=''\n  xmlns:dc='http://purl.org/dc/elements/1.1/'>\n{dc} </rdf:Description>\n\n"
        ));
    }
    out.push_str("</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end='w'?>\n");
    out
}

/// `2021-04-05 00:04:09` -> `2021-04-05T00:04:09`. The stored value is local
/// time, so no `Z` is appended: claiming UTC would shift every screenshot.
fn iso_stamp(ts: &str) -> Option<String> {
    if ts.len() < 19 {
        return None;
    }
    Some(format!("{}T{}", &ts[..10], &ts[11..19]))
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_date_title_and_escaping() {
        let body = render(Some("2021-04-05 00:04:09"), Some("A & B"), None);
        assert!(body.contains("<exif:DateTimeOriginal>2021-04-05T00:04:09</exif:DateTimeOriginal>"));
        assert!(body.contains("A &amp; B"));
        assert!(!body.contains("<dc:description>"));
    }

    #[test]
    fn sidecar_name_appends_xmp() {
        assert_eq!(
            sidecar_path(Path::new("/album/2021/2021-04-05/a.png")),
            PathBuf::from("/album/2021/2021-04-05/a.png.xmp")
        );
    }
}

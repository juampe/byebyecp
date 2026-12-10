//! Build the consolidation plan.
//!
//! Rules, in order of precedence:
//!
//! * An exact group that already has an album member keeps the best album
//!   copy; the other album members become `delete` (quarantine) and every
//!   source member becomes `external_covered`, unless one source member is
//!   materially better, in which case it becomes `upgrade`.
//! * A group with no album member imports its best copy and marks the rest
//!   `external_dup`.
//! * Non-duplicated source media becomes `import`.
//! * Everything else (documents, ROMs, already-correct files) is `keep`.
//!
//! Nothing is deleted here: this only writes `plan_actions`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;

use crate::config::Config;
use crate::dates::album_target;
use crate::model::{Action, FileRow, PlannedAction};
use crate::quality;
use crate::store::Store;

#[derive(Debug, Default)]
pub struct PlanStats {
    pub keep: usize,
    pub keep_distinct: usize,
    pub delete: usize,
    pub upgrade: usize,
    pub import: usize,
    pub external_covered: usize,
    pub external_dup: usize,
    pub bytes_delete: u64,
    pub bytes_upgrade: u64,
    pub bytes_import: u64,
    pub bytes_external: u64,
}

impl PlanStats {
    fn count(&mut self, action: Action, bytes: u64) {
        match action {
            Action::Keep => self.keep += 1,
            Action::KeepDistinct => self.keep_distinct += 1,
            Action::Delete => {
                self.delete += 1;
                self.bytes_delete += bytes;
            }
            Action::Upgrade => {
                self.upgrade += 1;
                self.bytes_upgrade += bytes;
            }
            Action::Import => {
                self.import += 1;
                self.bytes_import += bytes;
            }
            Action::ExternalCovered => {
                self.external_covered += 1;
                self.bytes_external += bytes;
            }
            Action::ExternalDup => {
                self.external_dup += 1;
                self.bytes_external += bytes;
            }
        }
    }
}

pub fn build_plan(store: &mut Store, cfg: &Config) -> Result<PlanStats> {
    let album = cfg
        .album_root()
        .ok_or_else(|| anyhow::anyhow!("no album root in config"))?
        .label
        .clone();
    let album_dir = cfg.album.clone();
    let ratio = cfg.rules.material_upgrade_ratio;

    let files = store.all()?;
    let by_id: HashMap<i64, FileRow> = files.iter().map(|f| (f.id, f.clone())).collect();
    let mut actions: HashMap<i64, PlannedAction> = HashMap::new();

    let groups = store.groups_with_members()?;
    let mut grouped: std::collections::HashSet<i64> = std::collections::HashSet::new();

    for group in &groups {
        let members: Vec<&FileRow> = group
            .members
            .iter()
            .filter_map(|(id, _)| by_id.get(id))
            .collect();
        if members.len() < 2 {
            continue;
        }
        // Perceptual equality is not content equality: two similar or
        // recompressed files can share the hash triple and still differ. Only
        // byte-identical members may be discarded, so the group is split by
        // SHA-256 before anything is decided.
        for class in exact_classes(&members) {
            if class.len() < 2 {
                // Alone in its content class: the fallback pass imports it and
                // still deduplicates it by SHA-256.
                continue;
            }
            for m in &class {
                grouped.insert(m.id);
            }
            plan_class(&mut actions, &class, &album, &album_dir, ratio, &group.key);
        }
    }

    // Not part of any exact group (or alone in its content class): import
    // media from source roots, keep the rest in place. Files whose SHA-256
    // matches content that already survives are duplicates even when the
    // perceptual grouping never saw them (flat images, screenshots, renames).
    let mut content_owner: HashMap<&str, i64> = HashMap::new();
    for action in actions.values() {
        if matches!(
            action.action,
            Action::Import | Action::Keep | Action::Upgrade
        ) {
            if let Some(file) = by_id.get(&action.file_id) {
                if let Some(sha) = file.sha256.as_deref() {
                    content_owner.entry(sha).or_insert(file.id);
                }
            }
        }
    }

    // Album copies that stay outside any group are useful twice: they are
    // references for source files, and they can duplicate each other (flat
    // images and screenshots never reach a perceptual group). Pick the best of
    // each byte-identical set and let the pass below drop the rest.
    let mut album_owner: HashMap<&str, &FileRow> = HashMap::new();
    for f in &files {
        if f.root != album || grouped.contains(&f.id) {
            continue;
        }
        if let Some(sha) = f.sha256.as_deref() {
            album_owner
                .entry(sha)
                .and_modify(|cur| {
                    if quality::score(f) > quality::score(cur) {
                        *cur = f;
                    }
                })
                .or_insert(f);
        }
    }
    for (sha, f) in &album_owner {
        content_owner.entry(sha).or_insert(f.id);
    }

    for f in &files {
        if grouped.contains(&f.id) {
            continue;
        }
        let action = if f.media.is_media() && f.root != album {
            if let Some(owner) = f
                .sha256
                .as_deref()
                .and_then(|sha| content_owner.get(sha))
                .copied()
            {
                // An album owner means the copy that survives is in the album:
                // the source is covered, not merely duplicated inside itself.
                let covered = by_id.get(&owner).is_some_and(|o| o.root == album);
                actions.insert(
                    f.id,
                    PlannedAction {
                        file_id: f.id,
                        action: if covered {
                            Action::ExternalCovered
                        } else {
                            Action::ExternalDup
                        },
                        group_key: None,
                        reference_id: Some(owner),
                        target_path: None,
                        bytes: f.size,
                        reason: format!("byte-identical content of {}", owner),
                    },
                );
                continue;
            }
            let target = album_target(&album_dir, f.capture_ts.as_deref(), f.id, &extension(f));
            actions.insert(
                f.id,
                PlannedAction {
                    file_id: f.id,
                    action: Action::Import,
                    group_key: None,
                    reference_id: None,
                    target_path: Some(target),
                    bytes: f.size,
                    reason: "unique media not present in the album".into(),
                },
            );
            if let Some(sha) = f.sha256.as_deref() {
                content_owner.entry(sha).or_insert(f.id);
            }
            continue;
        } else if f.root == album {
            // Two byte-identical album copies outside any group: quarantine
            // the worse one instead of leaving a duplicate in the album.
            if let Some(owner) = f
                .sha256
                .as_deref()
                .and_then(|sha| album_owner.get(sha))
                .copied()
            {
                if owner.id != f.id {
                    actions.insert(
                        f.id,
                        PlannedAction {
                            file_id: f.id,
                            action: Action::Delete,
                            group_key: None,
                            reference_id: Some(owner.id),
                            target_path: None,
                            bytes: f.size,
                            reason: format!("byte-identical album copy of {}", owner.id),
                        },
                    );
                    continue;
                }
            }
            Action::Keep
        } else {
            Action::Keep
        };
        actions.insert(
            f.id,
            PlannedAction {
                file_id: f.id,
                action,
                group_key: None,
                reference_id: None,
                target_path: None,
                bytes: f.size,
                reason: if f.media.is_media() {
                    "protected album copy".into()
                } else {
                    "not photo or video".into()
                },
            },
        );
    }

    let mut ordered: Vec<PlannedAction> = actions.into_values().collect();
    ordered.sort_by_key(|a| (a.action.as_str(), a.file_id));
    let mut stats = PlanStats::default();
    for a in &ordered {
        stats.count(a.action, a.bytes);
    }
    store.clear_plan()?;
    store.insert_plan(&ordered)?;
    Ok(stats)
}

/// Split the members of a perceptual group into exact-content classes.
///
/// Files with the same SHA-256 end up together; files that merely look alike
/// end up alone. A member without a SHA-256 is never merged with anyone: its
/// content is unknown, and "when in doubt, keep" wins. Those members fall
/// through to the ungrouped pass, which imports them.
fn exact_classes<'a>(members: &[&'a FileRow]) -> Vec<Vec<&'a FileRow>> {
    let mut classes: Vec<Vec<&'a FileRow>> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for m in members {
        match m.sha256.as_deref() {
            Some(sha) => match index.get(sha) {
                Some(&i) => classes[i].push(m),
                None => {
                    index.insert(sha, classes.len());
                    classes.push(vec![m]);
                }
            },
            None => classes.push(vec![m]),
        }
    }
    classes
}

/// Decide the actions for one class of byte-identical members.
fn plan_class(
    actions: &mut HashMap<i64, PlannedAction>,
    members: &[&FileRow],
    album: &str,
    album_dir: &Path,
    ratio: f64,
    group_key: &str,
) {
    let mut album_members: Vec<&FileRow> = members
        .iter()
        .copied()
        .filter(|f| f.root == album)
        .collect();
    let mut sources: Vec<&FileRow> = members
        .iter()
        .copied()
        .filter(|f| f.root != album)
        .collect();

    if album_members.is_empty() {
        // No copy in the album yet: import the best, purge the rest.
        let Some(best) = quality::best_of(members) else {
            return;
        };
        let target = album_target(
            album_dir,
            best.capture_ts.as_deref(),
            best.id,
            &extension(best),
        );
        actions.insert(
            best.id,
            PlannedAction {
                file_id: best.id,
                action: Action::Import,
                group_key: Some(group_key.to_string()),
                reference_id: None,
                target_path: Some(target.clone()),
                bytes: best.size,
                reason: format!("unique best copy of a {}-member group", members.len()),
            },
        );
        for m in members.iter().filter(|m| m.id != best.id) {
            actions.insert(
                m.id,
                PlannedAction {
                    file_id: m.id,
                    action: Action::ExternalDup,
                    group_key: Some(group_key.to_string()),
                    reference_id: Some(best.id),
                    target_path: None,
                    bytes: m.size,
                    reason: format!("duplicate of {} (best copy imported)", best.id),
                },
            );
        }
        return;
    }

    // Album copy exists: keep the best album member.
    let Some(best_album) = quality::best_of(&album_members) else {
        return;
    };
    actions.insert(
        best_album.id,
        PlannedAction {
            file_id: best_album.id,
            action: Action::Keep,
            group_key: Some(group_key.to_string()),
            reference_id: None,
            target_path: None,
            bytes: best_album.size,
            reason: "best album copy of its exact group".into(),
        },
    );
    for m in &album_members {
        if m.id != best_album.id {
            actions.insert(
                m.id,
                PlannedAction {
                    file_id: m.id,
                    action: Action::Delete,
                    group_key: Some(group_key.to_string()),
                    reference_id: Some(best_album.id),
                    target_path: None,
                    bytes: m.size,
                    reason: format!("exact duplicate of {}", best_album.id),
                },
            );
        }
    }
    album_members.clear();

    // Among source members, the best one may improve the album copy. Inside an
    // exact class the bytes are identical, so an "upgrade" would only rewrite
    // the same content (and an album copy without probe metadata would look
    // worse than its own source). Skip it when both hashes match.
    let upgrade = sources
        .iter()
        .copied()
        .filter(
            |s| match (s.sha256.as_deref(), best_album.sha256.as_deref()) {
                (Some(a), Some(b)) => a != b,
                _ => true,
            },
        )
        .filter(|s| quality::materially_better(s, best_album, ratio))
        .max_by_key(|s| quality::score(s));

    if let Some(better) = upgrade {
        actions.insert(
            better.id,
            PlannedAction {
                file_id: better.id,
                action: Action::Upgrade,
                group_key: Some(group_key.to_string()),
                reference_id: Some(best_album.id),
                target_path: Some(best_album.path.clone()),
                bytes: better.size,
                reason: quality::explain(better, best_album, ratio),
            },
        );
        sources.retain(|s| s.id != better.id);
    }

    for m in &sources {
        actions.insert(
            m.id,
            PlannedAction {
                file_id: m.id,
                action: Action::ExternalCovered,
                group_key: Some(group_key.to_string()),
                reference_id: Some(best_album.id),
                target_path: None,
                bytes: m.size,
                reason: format!("exact duplicate of album copy {}", best_album.id),
            },
        );
    }
}

fn extension(f: &FileRow) -> String {
    Path::new(&f.path)
        .extension()
        .map(|e| crate::model::canonical_ext(&e.to_string_lossy()))
        .unwrap_or_default()
}

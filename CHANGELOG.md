# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `DISCLAIMER.md`: as-is software, zero liability, the two-backup rule, the
  scope of Google and third-party services. Linked from the README, the agent
  instructions, the skill and the playbook.
- Repository icon (`assets/icon.png`, transparent rounded corners) and a
  1024×1024 social preview (`assets/social-preview.png`).

### Changed

- The README, playbook, safety model, `AGENTS.md` and the OpenCode skill state
  that two independent backups are expected before a destructive run. This is
  guidance only: `bbcp` does not check backups and does not block `apply`.
- Undated imports go to `_no-date` instead of `_sin-fecha`, and every
  user-facing message is English now: CLI output, errors and the generated
  `bbcp.toml`. Existing albums keep their folder until renamed by hand.
- Album names use lowercase, short extensions: `jpeg`/`jpe`/`jfif` become
  `jpg`, `tiff` becomes `tif`.
- `doctor` detects ownCloud, Syncthing and Dropbox above the album and warns
  that deletions only propagate while the client runs.

### Fixed

- `plan` re-proposed byte-identical sources for import when the album copy had
  never reached a perceptual group (flat images, screenshots, renamed files),
  and the result depended on row order. Surviving album copies are references
  now, and a source covered by one becomes `external_covered`.
- `plan` left byte-identical album copies in place when they were outside any
  group; the worse copy now becomes `delete`.
- `plan` no longer proposes `upgrade` for a source with the same SHA-256 as the
  album copy.
- Dates: 8-digit messenger names (`IMG-20210509-WA0094`), Telegram videos
  (`VID_<chat>_<YYMMDD>_<seq>`), non-padded Android stamps (`2019-3-6-19-14-9`)
  and Live Photos (`LivePhoto_<epoch_ms>_MP.MP4`).
- `sidecars` archives every parsed JSON under `metadata_archive/<root>/`; the
  path was documented but never written.

### Added

- `bbcp xmp [--execute]`: writes `<photo>.jpg.xmp` with `exif:DateTimeOriginal`,
  `photoshop:DateCreated`, `dc:title` and `dc:description` from Takeout JSON.

## [0.1.0] - 2026-11-08

Initial public release.

### Added

- `bbcp-core` engine: filesystem inventory in SQLite, Google Takeout sidecar
  parsing, ffprobe metadata, 64-bit pHash/dHash/aHash fingerprints, SHA-256 for
  video candidates, exact grouping without transitive closure, capture-date
  recovery, evidence-based quality ranking, consolidation plan, pixel MAD
  verification, atomic apply with quarantine and resumable journals, staging,
  Google deletion batches and Markdown reports.
- `bbcp` CLI with `init`, `doctor`, `scan`, `sidecars`, `probe`,
  `fingerprint`, `hash`, `group`, `dates`, `plan`, `verify`, `apply`, `stage`,
  `google`, `report`, `compare` and `status`.
- Safety guarantees: dry-run by default, album root protected, source purges
  require an explicit `--only`, album duplicates moved to quarantine, every
  copy verified by SHA-256 and every operation journaled.
- Agent layer: `AGENTS.md`, an OpenCode skill and a self-sufficient playbook,
  safety model, design decisions and Takeout notes.
- Scripts: `scripts/install.sh` and `scripts/preflight.sh`.
- CI: formatting, clippy with `-D warnings`, tests and release build on Linux
  and macOS.

[0.1.0]: https://github.com/juampe/byebyecp/releases/tag/v0.1.0

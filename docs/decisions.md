# Design decisions

Short records of the choices that shape the tool and the alternatives that
were rejected. They explain *why*, so a future change does not silently undo a
safety property.

## D1 — Rust CLI, SQLite inventory, no Python

**Decision.** Ship a single `bbcp` binary with an SQLite database as the only
state.

**Why.** The original workflow was a set of Python scripts driven by hand.
Every run had to remember paths, ordering and thresholds. A single binary can
be installed anywhere, keeps the state in one file, and lets an agent run a
stage idempotently.

**Rejected.** Keeping the Python scripts as the engine: dependency drift,
`imagehash`/Pillow/numpy versions, and no safe packaging. SQLite on a network
mount: locking and latency problems. JSON files as state: no transactions.

## D2 — Workspace split: `bbcp-core` + `bbcp-cli`

**Decision.** All logic lives in `bbcp-core`; `bbcp-cli` is a thin `clap`
wrapper. `bbcp-core` is usable as a library and testable without a terminal.

**Why.** Integration tests and future front-ends (TUI, web, batch runner) share
the engine. The CLI stays small and mirrors the pipeline.

## D3 — Three perceptual hashes, exact triple, no transitive closure

**Decision.** Group images by `(pHash, dHash, aHash)` equality, all 64-bit.

**Why.**

* pHash (DCT 32×32) survives recompression and resizing.
* dHash captures horizontal gradients; aHash captures global brightness.
* Requiring all three makes accidental collisions unlikely without decoding
  every pair.

**Transitive closure was explicitly rejected.** Chaining "A resembles B, B
resembles C" merges burst frames, screenshots and edited versions into one huge
group. That is how a deduplicator deletes a photo nobody has a copy of. Groups
are equivalence classes of the exact key, no chaining.

**Also rejected.** A single hash with a distance threshold: more false
positives, and the threshold becomes a guessing game.

The triple is a *grouping* signal, never proof of identity: since D19 the plan
splits every group by SHA-256 before dropping a copy.

## D4 — Popcount and aspect-ratio gates

**Decision.** Reject hashes with fewer than 12 set bits; reject groups whose
max/min aspect ratio exceeds 1.05.

**Why.** Flat, black, or nearly uniform images produce hashes like
`8000000000000000/0` that match thousands of unrelated files. Aspect ratio
catches pairs that hash alike but are not the same photograph (crops,
screenshots, panoramas).

## D5 — Pixel MAD before deleting an image

**Decision.** Decode both files, resize to 64×64 grayscale and compute the mean
absolute difference. Above 1.5 the action becomes `keep_distinct`.

**Why.** Hash equality is probabilistic. Burst frames of a moving subject can
share a triple. MAD is cheap (two decodes), has measured separation in real
libraries (identical ≈ 0–0.5, recompressed ≈ 0.5–1.2, different frames ≥ 2.7)
and is explainable in the journal.

**Rejected.** SSIM or a model embedding: slower, harder to explain, and not
needed for "same content or not".

## D6 — Videos: SHA-256 for exact duplicates, frame check for re-encodes

**Decision.** Group videos only by SHA-256. Hash only videos whose size
collides with another video. For suspected re-encodes, compare one extracted
frame with `pHash + dHash` (distance ≤ 16).

**Why.** Hashing every video reads hundreds of GB for little gain: byte-identical
copies necessarily share size, and the SHA-256 confirms them. Duration +
resolution was measured to be unreliable: in one real library ~85 % of "approx"
pairs were different videos.

**Rejected.** Treating duration+resolution as proof. Treating a frame match as
proof without a second signal.

## D7 — Quality ranking is evidence-based, not album-biased

**Decision.** Rank by `(pixels, bitrate or size, older mtime, size)`. A source
copy replaces an album copy only when it is *materially* better: more pixels, or
the same resolution with > 1.25× the data.

**Why.** The album can contain a downscaled copy from an old phone while the
Takeout folder has the original. A 2 % size difference is noise, not an upgrade;
rewriting the album for noise risks breaking external references and wastes IO.

## D8 — Date precedence and exclusions

**Decision.** sidecar → sidecar of an exact copy → EXIF → filename → folder.
Reject `1970-01-01`, `1980-01-01`, and folders listed in `import_dump_days`.

**Why.** Takeout JSON is the most reliable source, but it is often lost when the
export is reorganised. An exact twin in another root may still have it, so the
date is bridged through the group (this requires `group` before `dates`). EXIF
survives copies made by cameras. File and folder names are a last resort.

Sentinel dates and export-day folders are worse than "unknown": they create
thousands of photos in 1970 or on the import day, which is harder to fix later
than an empty field.

## D9 — Action taxonomy

**Decision.** Seven actions: `keep`, `keep_distinct`, `delete`, `upgrade`,
`import`, `external_covered`, `external_dup`.

**Why.** The plan must express *where* the surviving copy is, not only *what* to
delete.

* `delete` is an album duplicate; the survivor is another album member.
* `external_covered` is a source duplicate of a protected album member.
* `external_dup` is a duplicate inside a source root; the best member is
  imported first.
* `upgrade` replaces an album member with a better source member.
* `import` adds unique source media.

Separating album from source actions means the destructive source operations can
require a different flag and a different confirmation.

## D10 — Album root is protected; plan never trusts the `best` role

**Decision.** Only roots with `kind = "album"` are eligible as the surviving
copy. `plan` and `google` recompute the best album member from the current
rows instead of trusting the `best` role written by `group`.

**Why.** `group` may pick a source copy as `best` (it can genuinely be better).
That is fine for ranking, but it cannot be the survivor until it has been
imported. Recomputing keeps the plan correct after a partial apply or a rescan.

## D11 — Additive before destructive; quarantine by default

**Decision.** `apply` runs three phases: imports/upgrades, album duplicates,
source duplicates. Album duplicates move to quarantine; source removal defaults
to unlink but only runs when the action is explicitly included in `--only`.

**Why.** If the process dies mid-run, the replacement copies exist before
anything is removed. Quarantine makes the common case reversible; unlinking is
reserved for source roots where the whole point is freeing space.

## D12 — Atomic copy with checksum

**Decision.** Write to `.bbcp-tmp-<pid>-<name>` in the destination directory,
`fsync`, compare SHA-256 with the source, then `rename`. Refuse to write outside
the album.

**Why.** `rename` within a directory is atomic; a partially written file is
never visible under the final name. The checksum catches a truncated read,
bad media and the classic "same size, different bytes" assumption.

## D13 — Staging for human review

**Decision.** `stage` moves `import` rows to `.bbcp/staging/<date>/<root>/<rel>`
with `rename`, updates the database, and keeps a journal.

**Why.** Importing thousands of unique files straight into the album is a
one-way door: naming collisions, duplicates between source roots and unwanted
screenshots become permanent. A staging tree lets the user inspect first, then
`apply --only import` moves them in. Because the database is updated, the import
reads from the new path.

## D14 — Google batches only for verified local copies

**Decision.** A Google deletion candidate must have: a parsed sidecar matched to
a local file, that file in an exact group, an album member that survives the
current plan, and that path existing on disk.

**Why.** `google_id` alone is not proof of a local copy. The sidecar-to-file
match is the weakest link, so the chain is validated end to end and the album
reference is written into every TSV row for auditing.

**Not done.** Talking to the Google Photos API. It is unnecessary for deletion
batches and would add OAuth, quotas and a new failure surface. The TSV is
consumed by a human or a browser agent.

## D15 — Deliverable documentation is self-sufficient

**Decision.** `AGENTS.md`, the skill and `docs/` contain the entire procedure,
including thresholds, commands, traps and rollback. The repository does not
reference `MigrationPlan.md` or any external note.

**Why.** The original knowledge lived in a chat transcript and several local
documents. A public repository that says "see the private plan" is not
reproducible. Every rule needed to run the tool is in the repo.

## D16 — License: GPL-3.0-only

**Decision.** GPL-3.0-only.

**Why.** Ideas and code patterns were reused from UMDF (GPL-3.0). Keeping the
same license preserves compatibility and keeps the project honest about its
provenance. See `THIRD_PARTY.md`.

## D17 — Two independent backups: documented, never enforced

**Decision.** Say plainly that two independent backups are expected before a
destructive run, and keep it out of the code. `bbcp` does not read, check or
gate on backup paths.

**Why.** Quarantine is on the same disk as the album, so it protects against a
bad pattern in the plan, not against a dead disk or a mistaken `rm`. That part
is real and worth documenting. But the tool cannot verify that a directory
holds a complete, current, restorable copy; a green "backups: ok" would be a
false guarantee, and refusing to run would push people to tick a box instead of
thinking. The operator knows their own copies; the software states the risk.

**Rejected.** A config entry plus a hard abort in `apply`: it looks like
validation while validating nothing, and it blocks legitimate runs (a fresh
import into an empty album, a scratch library, a machine that is itself the
backup).

**Rejected.** A warning banner on every command: noise after the first run,
ignored exactly when it matters.

## D18 — As-is, no warranty, no liability

**Decision.** Keep the GPL-3.0 warranty disclaimer, and state it in plain
language in `DISCLAIMER.md` and in a warning box at the top of the README.

**Why.** The tool deletes files. A user who skips the dry run and the backups
must not be able to claim they were not warned, and the maintainers must not
carry the consequences of a run they did not perform. The disclaimer also names
the non-limitable cases (wilful misconduct, gross negligence, mandatory
consumer rights) so it is honest rather than theatrical.

## D19 — Only byte-identical members are dropped; the plan splits groups by SHA-256

**Decision.** `bbcp hash` hashes images as well as videos (size-collision
candidates by default, `--all` for the whole library). `plan` partitions every
perceptual group by `sha256` and assigns `delete`/`upgrade`/
`external_covered`/`external_dup` only inside a class of byte-identical files.
Files that never reach a group because their hashes are too flat are
deduplicated by SHA-256 too. A member without a hash is never merged with
anyone: its content is unknown, so it falls through to the ungrouped pass and
is imported. An exact class never produces `upgrade`: byte-identical content
cannot be better, even when the album copy has no probe metadata. Album copies
that stay `keep` outside any group also act as references: a source file with
the same bytes becomes `external_covered`, and the decision does not depend on
which row the query returned first.

**Why.** In a real 37 000-file library, 37 perceptual groups contained members
with different byte sizes (one pair was 254 KB against 2.4 MB) and 364
byte-identical pairs lived outside any group because their hashes were flat.
Trusting the triple as "the same photo" would have dropped 16 files with unique
content, and duplicated hundreds more. Bytes are the only evidence cheap enough
to prove identity without decoding, and they are already computed by `apply`.

**Rejected.** Treating "MAD below threshold" inside a group as duplicate: it
saves a few re-encoded files but cannot tell a burst frame or an edit from a
copy, and turns deletion into a tolerance. Replacing a copy with a better
encode is `upgrade`, a separate action with its own verification.

**Cost.** Reading every image once. On a 26 GB library with 12 workers it took
about a minute; the size-collision filter keeps it proportional to real
duplicates, and `--all` remains available for a first pass.

## D20 — Album file names are canonical

**Decision.** Imported files are named `YYYY/YYYY-MM-DD/YYYY-MM-DD_HH.MM.SS_<id>.<ext>`
and the extension is lowercase with the shortest common form: `jpeg`, `jpe` and
`jfif` become `jpg`; `tiff` becomes `tif`.

**Why.** One photo must not look like two files because one copy is `.JPEG` and
the other `.jpg`. The id suffix keeps files that share a second apart, and the
date in the name is the same evidence the folder carries, so a file moved out of
its folder is still sortable.

**Rejected.** Preserving the camera's original name: it collides across devices
(`IMG_0001.jpg` is universal) and carries no date. Hashing the content into the
name: unreadable, and the album is rebuilt from files, not from names.

## D21 — Takeout metadata becomes XMP, and the JSON is archived

**Decision.** `bbcp xmp --execute` writes `<photo>.jpg.xmp` next to each
imported file with `exif:DateTimeOriginal`, `photoshop:DateCreated` and, when
present, `dc:title`/`dc:description`. `bbcp sidecars` copies every parsed JSON
into `metadata_archive/<root>/<relative path>`.

**Why.** The Takeout JSON holds the capture time of screenshots and downloads
that have no EXIF, and it is deleted with the export. Writing XMP keeps that
date readable by any editor and keeps the album self-describing; archiving the
JSON keeps the Google id needed for deletion batches. The stored time is local,
so the XMP is written without a `Z`: claiming UTC would shift every screenshot
by the timezone offset, which is exactly the bug the dates pipeline exists to
avoid.

**Rejected.** Storing the JSON next to each photo in the album: doubles the file
count with files most tools ignore. Rewriting EXIF in place: mutates originals
and breaks their SHA-256.

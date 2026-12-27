# ADR 0007: Published movies are deflated RON in a versioned container

**Status:** Accepted (2026-10-31). Changes the "Published movie" line of
[ADR 0003](0003-document-model.md), which planned postcard. To be revisited
before we ship output to anyone (see "Revisit" below).

## Context
M5 publishes a project as a movie that the player runs without the editor.
ADR 0003 planned "a single binary file (postcard) with a version header".
That can't work with our types:
- Core types leave default fields out when serializing
  (`skip_serializing_if`), so project files stay short and diff well.
- Postcard isn't self-describing. It writes values back to back, with no
  field names, so a reader can't tell a field was skipped and misreads what
  follows. `core_types_do_not_survive_postcard` in `backstage_protocol`
  shows this with a `Key` whose easing is the default.

Self-describing formats (RON, JSON, CBOR) write field names, so skipped
fields come back as their defaults.

## Decision
Current behaviour, including publishing from the editor and the web: the
[publishing spec](../specs/publishing.md).


### The container (`name.bs2m`)
| Bytes | Field |
|---|---|
| 0–3 | magic `BS2M` |
| 4–5 | movie version, u16 little-endian (2) |
| 6–7 | reserved, zero; readers refuse anything else |
| 8–11 | payload length uncompressed, u32 little-endian |
| 12–15 | payload length compressed, u32 little-endian (version 2 on) |
| 16– | the payload, zlib (deflate with an Adler-32 check) |
| then | the asset files (version 2 on): u32 count, then for each, in id order, its raw id (u64), length (u32), and bytes |

Version 1 (until M6's text) had no compressed length and no asset files:
the payload ran to the end of the file. Those movies still play, with no
files.

- **The movie version** covers the container and the payload encoding. A
  build reads its own version and older ones, and refuses newer ones with a
  clear error (`MOVIE_VERSION`).
- **Limits:** payloads over 256 MiB are refused from the header, before
  inflating anything. The inflated length must match the header exactly, and
  the zlib stream must end exactly at its compressed length. Every asset
  count and length is checked against the bytes that remain before anything
  is copied, and nothing may follow the last file. Memory for the payload is
  reserved by what the compressed bytes could hold, not by the header's word
  for it (2026-12-27): a 24-byte movie could take 256 MiB.

### The payload
One RON document in the project files' dialect (implicit `Some`, unwrapped
newtype variants, enabled as default extensions, so there's no header),
written compactly rather than pretty-printed:
```ron
(format_version:1,settings:(..),title:"..",root:"comp_..",compositions:[(id:"comp_..",..),..],assets:{..})
```
- `title` is the project's publish title, the player's window title. It is
  left out when empty (the player then uses the file name). Readers default
  it, and older readers ignore it, so adding it didn't bump
  `MOVIE_VERSION`.
- It reuses the serde of `Composition`, `ProjectSettings`, and `Asset`
  exactly as project files do, so a movie can't drift from the project
  format.
- `format_version` is the project `FORMAT_VERSION`, checked first, as
  `load` does.
- Reading validates the project, as `load` does, and refuses a composition
  listed twice.

### What publishing drops
- `EditorPrefs` (grids and snapping) aren't in the payload.
- The publish output path (where the editor writes the movie) is cleared.
  The publish title stays, in `title`.
- Every node's editor flags (hidden, locked, outlined) are cleared.
  **Editor-hidden nodes still play**: the flags only ever affected the
  editor's stage (ADR 0003 addendum).
- Names stay. Scripts will look nodes and animations up by name.
- Source assets (`AssetKind::Svg`, the files compositions were imported
  from) and each composition's `source` link are left out, with their
  bytes (added 2026-12-11, with SVG import).

`strip_for_publishing` is that copy. A published movie reads back as exactly
the stripped project, and `evaluate` gives the same scenes from both, so
the editor's preview and published playback can't diverge (architecture
rule 3).

### Publishing
- `publish(&Project) -> Vec<u8>` and `read_movie(&[u8]) -> Project` are pure
  functions in `backstage_core::movie`. They need no GPU, editor, or stage,
  so the tools process can publish directly and the player can read.
- Publishing validates first and refuses an invalid project.
- **Deterministic:** the same project and the same flate2 version give the
  same bytes (canonical RON, `Compression::best()`).
- flate2 uses its pure-Rust backend (miniz_oxide), which also builds for the
  web later.

### Publish settings and File → Publish
Added with the editor's File → Publish (M5).
- `Project.publish: PublishSettings { title, output }` is saved in
  `project.ron` as `publish: (..)`, and only when it isn't the default, so
  older project files load unchanged and `FORMAT_VERSION` stays 1. It's
  edited with `SetPublishSettings`, which can be undone like any edit, in
  the Properties panel's document view.
- `movie_path` decides where the movie goes:
  - an absolute `output` is used as is;
  - a relative one is resolved against the folder that holds the project
    folder;
  - by default the movie is `<name>.bs2m` beside `name.bs2d`.

  An untitled project has no default, so the editor asks where to write.
- File → Publish (Shift+F12, as in Flash) writes straight away, without a
  dialog, and replaces any existing movie. It publishes the editor's
  current document, unsaved edits included. `publish_to` writes a
  temporary sibling file and renames it into place.

### Compatibility
`samples/bounce.bs2m` is checked in and every build must read it. It's
compared by decoded payload, not bytes, so a compression library upgrade
doesn't break the test. `samples/compat/bounce-movie-v1.bs2m` is the
sample in the version 1 container and must keep loading. An insta snapshot
of the header, payload text, and asset section (of the sample with two
small files) shows any format change in review. A change that old readers can't handle
bumps `MOVIE_VERSION`, and older versions keep loading.

### Revisit before shipping output
This is the simple choice for now: it reuses the tested serialization
path, and the sizes don't matter yet. The sample is 4.2 KB of compact RON,
which deflates to a 1.1 KB movie (the pretty project files are 12.3 KB).
Field names repeat constantly and compress almost to nothing.

Before we ship output to anyone, check this against real content: large
drawings, many keys, embedded assets, and load time on slow machines. If
it's not good enough, a new movie version can switch the payload to CBOR or
a postcard-safe form. The version header keeps old movies readable.

### Assets
Version 2 (M6, for fonts; audio uses it next) stores each declared asset's
file after the payload, keyed by asset ID, stored rather than deflated
(Opus is already compressed; fonts could be deflated later if it matters).
Publishing needs a file for every declared asset (`MissingAsset`), and
leaves out files of assets the project doesn't declare. Reading requires the
same: a declared asset without a file, a file for an undeclared one, or ids
out of order make the movie corrupt. The files travel beside the project
as `AssetFiles` (`read_movie` returns a `Movie { project, files }`), never
inside it, so `Project` stays plain text data. No content hash yet:
nothing shares files between movies.

## Alternatives considered
- **Postcard of the core types:** fails on skipped defaults (above).
- **Postcard of mirror "movie" types without skipped fields:** smallest and
  fastest, but every model change would be made twice, and the copies could
  drift.
- **Stop skipping defaults in core:** postcard would work, but every
  project file would get much longer and diffs noisier, giving up an ADR
  0003 goal.
- **CBOR:** binary and self-describing, so it works with skipped fields.
  It's a second serialization path to test for little gain at our sizes.
  It's the first candidate when we revisit.
- **A zip of the project folder:** needs a zip reader, carries editor data,
  and is several files rather than one document.

## Consequences
- The player can read movies with the same core code the editor uses. It
  doesn't need RON files on disk.
- Movies are slightly larger and slower to parse than a binary encoding.
  That doesn't matter until content gets big, which is when we revisit.
- Format changes now have two signals: the sample project's diff
  (`FORMAT_VERSION`) and the movie snapshot (`MOVIE_VERSION`).

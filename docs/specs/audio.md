# Spec: audio

**Status:** Built through M6, except where a requirement says otherwise
(2026-12-14). The decisions are [ADR 0012](../adr/0012-audio.md)'s; its
implementation notes keep the reasoning and the history (why our own
mixer, and the choice of Opus decoder).

## Intent
Games sound as good as they look, from a few kilobytes: effects made as
synths (sound as math), music as notes on synth instruments, and sound
files when an author has them, in the formats they're sold in. Sound
follows the game's clocks: a slow-motion clock lowers an effect's pitch, a
song on it slows its tempo at the same pitch, and a hit-stop holds both.
Game code never touches samples; it plays sounds by name. Sound changes
what's heard, never what happens, so it stays out of `step`'s determinism.

## Requirements

### Sounds in the project
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| AU-1 | A project has named **sounds**. Each has one or more sources (picked at random per play), a volume, random pitch and volume variation, a bus (effects or music), an optional clock (none plays in real time), and whether it loops. | Built | Core tests (files, movies, validation) |
| AU-2 | A source is a **sound file**, a **synth**, or a **song** (a song must be its sound's only source). | Built | Core tests |
| AU-3 | Sound files travel with the project and in movies as asset files. | Built | Movie tests |

### Playing from game code
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| AU-10 | `cx.play_sound(name)` is a **one-shot**: an event of that tick, collected by `step`; look-ahead copies of the world are silent. | Built | Core tests (one-shots as exactly their tick's events) |
| AU-11 | `cx.play_music(name)` returns a handle; music is **world state** until stopped and its fade ends, so it survives scene changes and serializes. | Built | Core tests |
| AU-12 | The same inputs play the same sounds on the same ticks (replays compare them without a device). | Built | The brick breaker's sound tests; `tests/feed.rs` |
| AU-13 | Game code drives live synth parameters while a sound plays. | Planned (Later) | — |

### Formats
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| AU-20 | **WAV** (8 to 32-bit integer or 32-bit float, mono or stereo, any rate). | Built | Decoding tests |
| AU-21 | **Ogg Opus**, decoded by safe Rust (`symphonia-opus`) to exactly the frames encoded (encoder delay and padding trimmed), so loops are gapless; conformant to RFC 8251. | Built | Exact frame-count tests; `rfc8251_vectors_decode_conformantly` (CI) |
| AU-22 | **Ogg Vorbis** at its own rate, decoded by Symphonia (safe Rust). | Built | Decoding tests; a 44.1 kHz file playing at its pitch and length |
| AU-23 | Damaged or unplayable files never stop the player; they're reported and play nothing. (On the web a damaged Vorbis file still can: "Loose ends" in the roadmap.) | Built | Proptest across all fixtures; `files_that_panic_in_the_decoder_are_errors`; weekly fuzzing |
| AU-26 | A project's sound files decode to at most 256 MiB and 500 times their size together (on the web, never over 512 MiB), so a small file can't fill the memory. A Vorbis file's codebooks may take 64 MiB. A file past either is reported and plays nothing. | Built | `a_small_file_cant_decode_to_gigabytes`; `a_projects_files_share_one_allowance`; `the_allowance_fits_in_memory` and `vorbis_codebooks_cant_fill_the_memory` (also on `wasm32`) |
| AU-24 | **Format features:** each decoder sits behind a Cargo feature, so a game compiles out what it doesn't use; publishing refuses a project whose sounds its build can't play; the generic web player keeps every format. | Planned (0.4.0) | — |
| AU-25 | FLAC and MP3 (as optional features), and loop points from `LOOPSTART`/`LOOPLENGTH` tags. | Proposed | — |

### Synths and songs
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| AU-30 | A **synth** sums voices, each a wave (sine, triangle, saw, square with a duty, or seeded noise), a pitch in Hz or as a note, a sweep and vibrato, an envelope (attack, hold, exponential decay to −60 dB), low- and high-pass filters, a volume, and a delay. | Built | `src/synth.rs` tests (each against its formula) |
| AU-31 | Synths are **baked at load**, so playing one costs what a file does, and bake the same wherever they're copied. | Built | `tests/mixer.rs` (a synth plays its bake exactly) |
| AU-32 | A **song** is instruments (synths with a root note), patterns of notes in exact beats, and parts that play patterns back to back; it loops at its longest part. Each distinct note is baked once. | Built | `src/song.rs` tests; core song tests |
| AU-33 | A song's **tempo follows its clock** at the same pitch; a stopped clock holds the song while ringing notes ring out. | Built | `tests/mixer.rs`; `tests/golden/song.wav` |
| AU-34 | Sampled instruments, MIDI import, and bus effects (reverb, delay, filters). | Planned (Later) | — |

### The mixer and output
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| AU-40 | The mixer is 48 kHz stereo float with 64 voices (a new one-shot replaces the oldest one-shot, never music), 8 song sequencers, two buses, and linear fades. | Built | `tests/mixer.rs` |
| AU-41 | **Files and synths follow their clock by resampling** (slower is lower), easing to each new rate over a tick so changes don't click; a hit-stop sounds like a fast tape stop, then resumes where it was. | Built | `tests/mixer.rs`; `tests/golden/scene.wav` |
| AU-42 | A frame's ticks keep their spacing in the output, a fixed latency (50 ms) ahead; drift between the player's clock and the device's is caught and re-placed. | Built | `tests/mixer.rs` (late and far-ahead frames) |
| AU-43 | The audio thread **never allocates or locks**. | Built | `tests/no_alloc.rs` |
| AU-44 | The mixer renders offline with no device, so it's tested against golden audio (each sample within 2/1000). | Built | `tests/golden.rs` |
| AU-45 | Output goes to the default device through cpal, converted to its rate, channels, and sample format; on the web, Web Audio opens on the first user gesture (autoplay rules). | Built | `tests/adapter.rs`; by ear |
| AU-46 | With no device, `BACKSTAGE_AUDIO=off`, or no sounds, the player plays on silently (saying why, except for `off`). | Built | Smoke tests run silent |
| AU-47 | Only the player and the editor's stage link audio, never its tools process. The stage plays one sound at a time, or a beat of one note on a song's instrument, when the editor asks (EP-42 and EP-43 in [editor panels](editor-panels.md)), as `play_sound` would, at the speed its clock starts with, and closes the device once it has rung out. It stops when the sound is removed or another project is opened. It says when a sound starts and ends, for the song editor's playhead. If it can't be heard, the status line says why. Hearing the game's sound in the editor while its timeline plays isn't planned: that's what Play is for. | Built (2026-12-30) | `dependency_boundaries.rs`; `a_sound_that_cant_be_heard_says_why` (stage protocol); `a_sound_knows_how_long_it_rings` (`tests/mixer.rs`) |

## Authoring
- **Rust:** the brick breaker's effects (`project::synth`) and theme
  (`project::theme`, an original eight-bar loop written a bar of eighths a
  line).
- **RON:** sounds, synths, and songs in `project.ron`; sound files as
  assets beside it.
- **Editor:** synth sound effects and songs are made and heard there (EP-42,
  EP-43 in [editor panels](editor-panels.md)). Importing sound files (EP-5) is
  planned for 0.2.0.
- **Listen:** `cargo run -p backstage_audio --example bake -- <project or movie> <folder>`
  writes each sound's sources as WAVs (songs played once).

## Review
- **Effects and hit-stops:** effects on a clock that hit-stops drop in
  pitch and fade, then resume. Should effects play in real time through a
  hit-stop instead? The brick breaker's sounds play in real time today.
- **Latency of 50 ms:** short enough, and does it vary by platform?
- **Square and saw waves aren't band-limited.** PolyBLEP if aliasing is
  heard.
- **A note's length is baked at the base tempo,** so on a slow clock notes
  start further apart but don't sustain longer (that needs live synthesis).

## Open questions
- **Long recorded music:** decode lazily when a scene needs it, then
  stream (a worker thread natively, decoding ahead each frame on the web),
  when a game has some and web load times are measured.
- **Publishing:** transcode WAV to Opus at publish (an encoder in the
  authoring tier), or ship files as they are?
- **Sounds in compositions:** do clips raise sound events from keys, or
  does that wait for sequences?
- **Synth design:** how far summed voices go before a modular graph is
  worth building.
- **The Opus decoder's youth:** `symphonia-opus` is one person's crate;
  RFC 8251 in CI is what makes that acceptable. Switch if Symphonia ships
  its own.

## Links
- [ADR 0012](../adr/0012-audio.md): the decisions and implementation
  notes.
- [Game runtime](game-runtime.md): clocks, `step`, and replays.
- Roadmap: M6's audio (done); 0.4.0's sound assets; Later's long
  recorded music.

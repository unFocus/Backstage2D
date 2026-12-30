# ADR 0012: Audio: sound files, synthesis, and sequences

**Status:** Accepted (2026-12-14; proposed 2026-11-30): every stage below
is built (files, synths, sequences, the mixer, device and Web Audio
output). The open questions at the end stay open. Settles the audio question left open by
[ADR 0008](0008-game-runtime.md) ("audio can follow a clock or ignore it,
per sound"), and extends [ADR 0007](0007-movie-format.md)'s movies to carry
asset bytes. Each stage below gets its own plan, and the open questions are
settled then.

## Context
**M6's brick breaker needs sound effects and music**, and every later
template does too. Nothing plays sound yet: `AssetKind::Audio` exists, but
nothing reads it, and movies carry asset metadata, not the asset files.

**Vector art is mostly math, and sound can be too.** ADR 0010 splits art
into live vectors, bitmaps, and bakes between them. Audio splits the same
way:
- **Recorded sound** is the bitmap: voices, foley, anything real.
- **Synthesis** is the vector: a sound described by oscillators, noise,
  envelopes, filters, and pitch sweeps, and music described as notes.
- **Baking** renders a synthesized sound into samples, at load or at publish.

Flash had only recorded sound. A math-based form gives small, diffable
files that an LLM can write as easily as game code, original sound for the
templates without an asset pipeline, and sound that game code can drive
(pitch rising with a combo, music thickening as the bricks run out).

**Clocks make the difference.** A recorded loop on a slowed clock can only
be resampled, getting lower as it gets slower, like tape. A sequence of
notes can slow its tempo and keep its pitch, and a hit-stop just pauses it.

**What others do:**
- **FMOD and Wwise** give sound designers their own tool: events with
  variations, randomized pitch and volume, and parameters that drive
  adaptive music. They are closed, per-platform binaries, licensed per title,
  and their main strength (certified console backends) isn't on our roadmap.
  Their *event* model is worth borrowing; the middleware isn't, for now.
- **No open-source project replaces FMOD Studio's authoring tool.** Open
  runtimes cover playback and mixing: **SoLoud** (zlib, C++), **miniaudio**
  (public domain or MIT-0, C; under raylib and many others), **OpenAL Soft**
  (LGPL, 3D), and **Steam Audio** (Apache, spatial). Authoring is the part
  we would build anyway, in our own editor.
- **In Rust:** **cpal** is the common device layer (under rodio, kira,
  Firewheel, and Bevy). **kira** is a game audio library with tweens and its
  own clocks. **Firewheel** (MIT or Apache) is an audio graph engine
  planned to become Bevy's default. **fundsp** is a DSP and synthesis
  library. Our clocks have to stay the authority, and following them is the
  unusual part (see "Output").
- **sfxr and bfxr** make sound effects from about 20 parameters.
  **PICO-8** pairs a small synth with a pattern tracker for effects and
  music. **Tracker modules** (MOD, XM) play note patterns on short sampled
  instruments, a cheap path to real-sounding music. **Demoscene 4k synths**
  fit whole soundtracks into kilobytes.
- **MIDI** is only notes, and sounds like whichever General MIDI synth plays
  it. Worth importing, not worth adopting as the format.

## Decision (proposed)

### Targets decide the dependencies
Libraries are chosen for being battle-tested on our targets and for
performance, not for being pure Rust. Consoles can wait, but nothing we pick
may be a dead end: no library with a known incompatibility with a target
below.
- **Now:** Linux (Wayland, PipeWire), macOS, and Windows 11, native.
- **Later:** the web player, built for `wasm32-unknown-unknown` like wgpu
  and winit on the web; possibly Android and iOS.
- **Consoles** would each need a backend written against a private SDK, as
  every engine does. Not planned, but the device layer stays a thin seam so
  one could be added.

So every audio dependency either builds for `wasm32-unknown-unknown` or
sits behind a seam that the web build replaces. The engine decodes sound
itself on every platform, the web included: Safari's Web Audio has not
reliably decoded Ogg Opus, and one decoder everywhere means one behaviour to
test.

### Sound files: WAV, Opus, and Vorbis
- **Opus in Ogg** (`.opus`, RFC 6716 and RFC 7845) is the compressed format:
  open, royalty-free, current, and better than Vorbis at every bitrate. It
  decodes at 48 kHz, the mixer's rate, and its Ogg mapping trims encoder
  delay and padding exactly, so loops can be gapless.
- **WAV** (16- or 24-bit integer, or 32-bit float PCM) is the uncompressed
  format, for short effects and for authoring.
- **Ogg Vorbis** is added as a third format (decided 2026-12-09; built
  2026-12-10). Many game audio assets are sold as Vorbis, so they load as they are,
  without a lossy re-encode to Opus, and authors keep the tools they use
  ([vision](../vision.md): meet authors where they are). Symphonia's Vorbis
  decoder (safe Rust, MPL-2.0) runs on the same `symphonia-core` as the Opus
  decoder. It goes behind a Cargo feature, so a game that ships only Opus
  can compile it out. It doesn't change looping: Opus
  already loops without a gap. FLAC and MP3 are still converted on import
  when the editor imports sounds; until then, files are converted by hand
  (`opusenc`).
- **Encoders stay in the authoring tier** (decided 2026-12-09): converting
  imported sounds to Opus needs an encoder, which belongs to the editor's
  import and publish, never the runtime bundle.
- **The decoder is `symphonia-opus`** (MPL-2.0, 100% safe Rust:
  `forbid(unsafe_code)`, built on `symphonia-core`), on native and web alike. We started on libopus
  (BSD), the reference implementation, through Rust bindings, but it needed
  cmake to build and didn't build for `wasm32-unknown-unknown`; then
  `opus-rs`, a port of libopus with a lot of `unsafe`. Bytes from movies we
  don't control go through no `unsafe` decoder code now, and RFC 8251's
  conformance vectors check it in CI (see the implementation notes). WAV
  reading uses a small permissive crate (`hound`); Ogg is Symphonia's.
- **Containers move to Symphonia, together with Vorbis** (decided
  2026-12-10; step 1 built the same day). Symphonia is layered: container readers find
  packets, codecs decode them, and a probe detects the format. Its 0.6 crates
  forbid `unsafe` and are MPL-2.0. In order:
  1. **Its Ogg reader** (`symphonia-format-ogg`) replaces the `ogg` crate and
     our own pre-skip and end trimming, in the same change that adds Vorbis:
     one reader serves Opus and Vorbis, so Vorbis is mostly one codec crate.
     The reader hands the decoder the `OpusHead`, and `symphonia-opus` then
     applies the output gain itself, so our gain went too (corrected when it
     was built: we had read that the reader leaves gain to us). It reads the
     tags (`LOOPSTART`/`LOOPLENGTH`, see the open questions) and can seek,
     which streaming needs. Gapless trimming must stay exact: the exact
     frame-count tests and the golden audio must pass unchanged.
  2. **Its probe** then replaces our check of the first 4 bytes. Each format
     and codec is its own crate, so the per-format Cargo features fall out of
     it: a crate left out is a format the probe doesn't know. FLAC
     (`symphonia-bundle-flac`) and MP3 could become cheap optional features
     the same way. `hound` stays for WAV unless unifying the code is worth it
     on its own.
- **Performance:** effects are decoded once, at load, into PCM, so playing
  one costs a copy. Music streams: a worker thread decodes ahead into a ring
  buffer, never the audio callback. (A minute of 48 kHz stereo float PCM is
  about 23 MB, too much to hold for every song.) Streaming waits for a game
  with long recorded music and for measured load times on the web; the
  first step is decoding music lazily, when a scene first needs it, instead
  of all at load (decided 2026-12-10). Then:
  - **Native:** the worker thread fills the ring buffer ahead of the mixer,
    and the start of a loop stays decoded so looping never waits on a seek.
    Clocks still work: the mixer pulls samples at its clock's rate, and a
    hit-stop pulls none.
  - **Web** has no threads (workers would need `SharedArrayBuffer` and
    cross-origin isolation headers on every host), so it decodes a little
    ahead on the main thread each frame. Browsers throttle that loop in
    background tabs, so the buffer must be large enough not to run dry.
  - Compressed files stay in memory either way (movies and asset files load
    whole); streaming saves the decoded copy, which is the large one.

### Sounds are events
Game code never touches samples. It plays a **sound** by name, as it finds
nodes and scenes by name:
```rust
cx.play_sound("brick hit");                        // fire and forget
let theme = cx.play_music("theme");                // a handle, kept in the game
cx.stop_music(theme, Time::from_ratio(1, 2));       // with a fade
```
A sound is project data (`project.sounds`, by name), like FMOD's events in
miniature:
- one or more **sources** (a sound file asset or a synth), picked at random
  per play
- volume, and random pitch and volume ranges
- a **bus** (`effects` or `music`) with its own volume
- a **clock** (see "Clocks"), and whether it loops

The random choices belong to the mixer, not the world: they change what is
heard, never what happens, so they don't need to replay.

### Step emits sound; the player plays it
- **One-shot sounds are events.** `step` collects them in an outbox on the
  world, stamped with their tick, and the player drains it after each tick
  and passes them to the mixer. `step` stays deterministic, and replay tests
  compare the stream of sound events tick by tick, with no audio device.
- **Long-running sounds are state.** Music and loops that game code starts
  are world state (which sound, since when, on which clock, fading or not),
  so they survive scene changes and serialize with saves. The mixer
  reconciles what it plays with that state, the way the renderer draws the
  evaluated scene.
- **Timing:** the player runs up to 8 ticks a frame, so events from one
  frame arrive together. The mixer schedules each at its tick's offset plus
  a fixed latency, keeping their spacing even.
- Look-ahead copies of the world (`looking_ahead`) never emit sound.

### Clocks
A sound either follows a clock or plays in real time:
- **Sound files and baked synths follow by resampling.** Slower is lower;
  a paused clock or a hit-stop pauses them.
- **Sequences follow by tempo** (stage 3). Slower is slower, at the same
  pitch.
- **Defaults:** the `effects` bus follows the game's clock and the `music`
  bus plays in real time. Each sound can override that.

The player sends the mixer each clock's rate and paused state with every
tick's events. Rates are exact rationals in the world; the mixer turns them
into a playback rate.

### Synthesis (stage 2)
A **synth** is a sound source made of parameters, about sfxr's size: an
oscillator (sine, triangle, saw, square with a duty cycle, or noise), an
envelope (attack, sustain, decay, release), a pitch sweep and vibrato,
low- and high-pass filters, and a duration. Times are `Time` and pitches
are Hz or notes, so a synth doesn't depend on the sample rate. Noise uses a
seeded generator.

Synths are **baked when a movie loads**, into the same buffers as decoded
files, so playing one costs the same as playing a file. Live synthesis
(parameters driven by game code while a sound plays) comes later, with
parameters.

### Sequences (stage 3)
**Music is notes on instruments.** An instrument is a synth or a sampled
sound with a root pitch (tracker style). A pattern is notes (start, length,
pitch, velocity) in beats; a song plays patterns on tracks at a tempo. Beats
are measured on the sound's clock, so tempo follows it. This is the first
audio track of ADR 0008's sequences, and the editor later edits notes as keys
on the timeline.

### Output
- **cpal** (Apache) talks to the device: WASAPI on Windows, Core Audio on
  macOS, PipeWire natively on Linux (its `pipewire` feature, or ALSA through
  PipeWire's bridge), Web Audio and AudioWorklet on the web, and AAudio and
  Core Audio on mobile. It sits under most Rust audio, so it is the
  best-exercised choice. It stays behind a small `Output` seam (a callback
  that fills a buffer), so a console or other backend could replace it.
  miniaudio was the alternative, but its web backend needs Emscripten, not
  our web target, and its Rust bindings are thin.
- **The mixer** runs at 48 kHz, 32-bit float, stereo, with voices, two
  buses, fades, and resampling for clock rates and for the device's rate.
  Stage 1's plan starts with a spike on **Firewheel**: if its sampler can
  follow our clocks tick by tick (a playback rate, pausing, and
  sample-accurate start times), we build on it and write synths as its
  nodes, perhaps with fundsp's oscillators and filters. If not, the mixer is
  our own: for a few dozen voices it is a small amount of code.
- The audio thread never allocates or locks: the player feeds it through a
  lock-free queue.
- **Without a device** (CI, headless runs), the mixer renders into a buffer.
  Tests render offline and compare against golden audio, within a tolerance,
  because floating-point synthesis isn't bit-exact across platforms.
- The **tools never link audio.** Previewing sound in the editor is the
  stage's job, like everything else that runs the engine. **Done** 2026-12-30:
  the stage plays one sound when the editor asks (`ToStage::Listen`), on a
  thread that opens the device, waits for the sound to ring out, and closes it.
  It can also play one note of a song's instrument, as a song of a single
  beat, so a note sounds the same there as in its song. It tells the editor
  when a sound starts and ends (`ToTools::Listening`), and the editor moves the
  song's playhead by its own clock from then on.

### Movies carry their assets
Sound files (and M6's fonts) travel in the movie: a section of asset bytes
after the RON payload, stored rather than deflated because Opus is already
compressed. **Done** for M6's text: movie version 2
([ADR 0007](0007-movie-format.md)), and asset files reach the player, the
editor's stage (`ToStage::Load` carries them), and game binaries
(`run_project(game, project, files)`) as `AssetFiles`.

## Stages
1. **Sound files play.** Assets in movies; WAV and Opus decoding; the mixer
   and cpal output; `project.sounds`; `play_sound` and music as world state;
   clocks followed by resampling; offline rendering for tests. A sample
   project plays a short original sound.
2. **Synths.** Synth sources baked at load. The brick breaker's sound
   effects are synths.
3. **Sequences**, if they stay small enough for M6: a short song for the
   brick breaker, its tempo following a clock. Otherwise the template ships
   without music, and sequences move to "Later".
4. **Later:** sampled instruments, note editing on the timeline, MIDI
   import, effects (reverb, delay, filters on buses), parameters from game
   code driving live synths, sound in the editor, and spatial sound.

## Consequences
- The player gains an audio thread and dependencies on cpal and
  `symphonia-opus` (with `symphonia-core`)
  (and on the ALSA headers to build on Linux; `docs/dev-setup.md` says how
  to get them).
- Sound in the brick breaker is checked by replay tests (the event stream)
  and by offline golden renders, not by listening in CI.
- Sounds and songs are text in the project, so they diff, and game code
  plays them by name: code parity holds, as the editor gains sound panels.
- An FMOD or Wwise backend stays possible: the engine's side is events with
  names and parameters, and a backend could map them onto middleware events
  if console ports or a sound designer ever need it.
- New dependencies get a licence check. LGPL and MPL are acceptable
  (statically linked LGPL code has to be relinkable by users); GPL isn't.

## Implementation notes
Current behaviour: the [audio spec](../specs/audio.md). These notes are
the dated record of how it was built, and why.

### Stage 1, part 1: sounds, decoding, and the mixer offline (2026-11-30)
- **No Firewheel.** The spike (firewheel 0.15) found a sampler that can
  follow our clocks (a playback speed, pausing, events scheduled to the
  sample), but each voice is a graph node, so we would write the voice pool
  anyway; per-tick rate changes become events to every node on a clock; and
  it brings about 79 crates, symphonia among them, which we don't need. Our
  needs (a few dozen voices, two buses, fades, one rate per clock per tick,
  deterministic offline renders) took a few hundred lines that we test
  fully. Firewheel stays a candidate for stage 4's effects.
- **A sound's clock is explicit:** `Sound.clock: Option<ClockId>`, and
  `None` plays in real time. "Effects follow the game's clock" had no
  referent: no clock is the game's (the brick breaker has none), so the
  per-bus defaults are dropped.
- **Data.** `project.sounds: BTreeMap<SoundId, Sound>` in `project.ron` and
  movies, left out when empty (so `FORMAT_VERSION` stays 2). A `Sound` has
  sources (`SoundSource::File(AssetId)`, an `Audio` asset; synths join the
  enum), a volume, `pitch_variation` (± semitones) and `volume_variation`
  (± fraction), a bus, a clock, and `looping` (for music; one-shots play
  once). Names are unique.
- **World.** `World::sounds_played()` is the last tick's one-shots: `step`
  clears it as a tick starts, and look-ahead copies are silent.
  `World::music()` holds music game code started (`MusicId` handles, never
  reused), with the tick it started and, once stopped, the tick and a fade
  in real time; the world forgets it when the fade has run. Engine API:
  `cx.play_sound(name)`, `cx.play_music(name) -> Option<MusicId>`,
  `cx.stop_music(id, fade)`, `cx.music_playing(id)`.
- **`backstage_audio`** (player only, enforced by `dependency_boundaries`):
  - **Decoding** sniffs the first bytes. WAV through `hound` (8 to 32-bit
    integer, 32-bit float; mono or stereo; any rate, resampled as it
    plays). Ogg through Symphonia's Ogg reader (the `ogg` crate until
    2026-12-10): the first stream, Opus through `symphonia-opus` (safe Rust;
    libopus, then `opus-rs`, until 2026-12) decoded at 48 kHz, or Vorbis
    through `symphonia-codec-vorbis` at its own rate; trimmed of the
    encoder's delay and the end padding, Opus's output gain applied by its
    decoder. Mono or stereo only; FLAC in Ogg is refused.
  - **Everything decodes at load**, music included (`Bank::load`). Streaming
    music on a worker thread waits for a game with long recorded music;
    stage 3's music is sequences.
  - **A limit on decoded sound** (2026-12-27): a project's sound files together
    decode to at most 256 MiB and 500 times their size (`decode::allowance`),
    and one that would pass that is refused like any damaged file. One byte of
    Opus can stand for 120 ms of sound, so a small hostile movie could fill the
    memory. 256 MiB is 11 minutes of stereo, and 500 times is Opus at about
    6 kbps, its lowest rate, so real files of any length pass. On `wasm32` it's
    never over 512 MiB (22 minutes of stereo): a longer clip's buffers don't fit
    in 32-bit memory, and running out stops the player.
  - **A limit on Vorbis codebooks** (2026-12-27): 64 MiB, estimated from the
    file's headers before Symphonia unpacks them. Real files take about 3 MiB. A
    codebook 20 bytes long can take 150 MB, most of it the table that decodes
    its codes rather than the numbers it holds.
  - **Symphonia's Vorbis code panics on some damaged files** (found by
    fuzzing, 2026-12-27). The decoder catches it and reports the file; on
    `wasm32`, which can't catch a panic, the player stops. Opus had none.
  - **The mixer** is 48 kHz stereo `f32`: 64 voices (a new one-shot replaces
    the oldest one-shot, never music), Catmull-Rom interpolation, two buses,
    linear fades, a xorshift generator for the random choices. `send` and
    `render` never allocate or free (a test with a counting allocator
    checks); clips are shared with the bank.
  - **Clock rates:** the feed measures how far each clock moved over a tick,
    divided by the tick. That captures parents, ramps, pauses, and
    hit-stops exactly, with no clock API of its own. The mixer eases each
    clock's speed to the new rate over one tick, so changes don't click.
  - **Hit-stop (open question 1):** a stopped clock first held its voices at
    their current sample, a DC level that clicked at both ends (seen in the
    golden render's waveform). Now a voice's gain falls in proportion below
    a tenth of normal speed, so a hit-stop sounds like a fast tape stop,
    then silence, then the sound resumes where it was. Whether that is the
    right feel is still to be judged by ear in the brick breaker.
  - **Timing.** Messages carry their tick. The player sends `Frame(last)`
    before each frame's messages, naming the last tick it ran; the mixer
    places that tick `latency` frames ahead of what it has rendered, and
    other ticks at their distance from it, so a frame's ticks keep their
    spacing. A frame whose last tick would land in the past, or more than
    twice the latency ahead (drift between the player's clock and the
    device's), is placed afresh. Placing each tick as it arrived failed:
    in a frame of several ticks, the later ones looked far ahead.
  - **Tests** render offline: the mixer's behaviours one by one, the feed
    from `step`, and a golden render of a scripted game
    (`tests/golden/scene.wav`, compared within 2/1000).

### Stage 1, part 2: the device and the brick breaker (2026-11-30)
- **`Output`** is the seam: the player sends it `Message`s and never sees
  the device. Behind it, cpal's default output device (ALSA on Linux, which
  reaches PipeWire through its ALSA plugin; the native `pipewire` feature
  would need libpipewire's headers and bindgen, not worth it yet). The
  callback drains an `rtrb` queue (4,096 messages) into the mixer and
  renders through an `Adapter`, which converts 48 kHz stereo to the
  device's rate (linear interpolation, only when it isn't 48 kHz; we ask for
  48 kHz first), channels (mono mixes down, extra channels are silent), and
  sample format (`f32`, `i16`, `i32`, `u16`). The `Bank` is held beside the
  stream, so the audio thread never frees a clip.
- **Latency** is 50 ms to start. On the dev host the device runs at 48 kHz,
  stereo, `f32`. Whether 50 ms feels late is still to be judged by ear.
- **No device, no sound:** `BACKSTAGE_AUDIO=off` (set by `scripts/check.sh`
  and the smoke tests), a project without sounds, or a device that won't
  open: the player says why (except for `off`) and plays on silently.
  Sound files that fail to decode are reported and play nothing.
- **The player** feeds each tick through `Feed` after `step`, then sends a
  frame's messages after its `Frame(last tick)`. Space sends `Pause` and
  `Resume`.
- **The brick breaker** plays `launch`, `paddle`, `wall`, `brick` (±0.5
  semitone), and `lost` (±1 for the wall). Stage 1 shipped them as
  original sounds made with ffmpeg's `aevalsrc` (four Opus, one WAV, about
  18 KB); stage 2 replaced them with synths.

### Stage 2: synths, baked at load (2026-12-02)
- **Data in core, math in `backstage_audio`.** `backstage_core::synth` is
  the types and their checks; `backstage_audio::synth::bake` turns a
  `Synth` into a mono 48 kHz `Clip`. Core stays free of DSP, and the tools
  never link it.
- **A synth sums voices.** `Synth { voices }`: one sfxr-sized voice can't
  make a hit with a tone and a click, and a sum is not yet a graph, so the
  open question about a modular graph stays open. Each `Voice` has:
  - a `wave` (`Sine`, `Triangle`, `Saw`, `Square { duty }`, or `Noise`)
  - a `pitch`, as Hz (`440`) or a note (`"A4"`; sharps are written back,
    flats read)
  - a `sweep` to another pitch, even in semitones over the envelope
  - `vibrato` (`depth` in semitones, `rate` in Hz)
  - an `envelope`: a linear `attack`, a `hold`, and an exponential `decay`
    to −60 dB, where the voice ends. This replaces the context's attack,
    sustain, decay, and release, and its separate duration.
  - two-pole Butterworth `low_pass` and `high_pass` filters
  - `volume`, a `delay` before it starts, and a noise `seed`
- **The seed is explicit** (`Voice.seed`, default 0, mixed with the
  voice's index). A synth bakes the same wherever it's copied, independent
  of its sound's ID.
- **A source is `SoundSource::Synth(Box<Synth>)`**, beside `File`. The
  change is additive, so the format stays version 2.
- **Limits** (validation, and `Synth::problem`): at least one voice. Each
  voice:
  - lasts some time and at most 10 s, delay included
  - has pitches and cutoffs from 1 Hz to 20 kHz
  - has a duty strictly between 0 and 1
  - has vibrato from 0 to 24 semitones deep
  - has a volume of 0 or more

  The bank reports an invalid synth in an unvalidated project
  (`LoadProblem::Synth`) and plays nothing for it.
- **Baking:**
  - The phase accumulates the instantaneous frequency (sweep and vibrato),
    so the wave stays continuous.
  - Noise holds a new value each half period, so a pitch on noise means
    something (higher is hissier).
  - The filters run before the envelope.
  - The math is `f64`, stored as `f32`.
  - Square and saw aren't band-limited. PolyBLEP is a small addition if
    aliasing is heard.
- **Listening:** `cargo run -p backstage_audio --example bake -- <project or
  movie> <folder>` writes each sound's sources as WAVs.
- **The brick breaker's effects are synths:**
  - `launch`: a square chirp from F4 to E5
  - `paddle`: a triangle blip on G4
  - `wall`: a low-passed square on G3 with a click of high-passed noise
  - `brick`: G5 and a faint D7 in sines, with a click
  - `lost`: a saw falling from A4 to A2, with vibrato

  They have the old files' pitches, lengths, and levels. Its sound files
  are gone.

### Stage 3: sequences (2026-12-02)
- **Data in core, as for synths.** `backstage_core::song` holds the types
  and `Song::problem`; `backstage_audio::song::bake_song` turns a song into
  clips and onsets. A song is a sound source, `SoundSource::Song`, so
  `play_music("theme")` plays one unchanged. It must be its sound's only
  source. The change is additive: the format stays version 2.
- **Tracker-shaped, by name:**
  - a `Song` has a `tempo` (beats a minute at clock rate 1), `instruments`,
    `patterns`, and `parts`
  - an `Instrument` is a synth with a `root` note (default C4); a note
    transposes every voice's pitch and sweep by its distance from the root
    (notes stay notes, Hz scale)
  - a `Pattern` is `notes` (`at`, `length`, `note`, `velocity`) and a
    `length`, in `Beats`: exact rationals in `Rate`'s grammar (`"1.5"`,
    `"1/3"`)
  - a `Part` plays patterns back to back on one instrument, at a `volume`;
    the song is as long as its longest part, and loops there

  Names, not indices, so the RON reads well. Sampled instruments wait.
- **A note's length is its gate:** each voice holds for the length (at the
  song's tempo) less its attack, then decays. `percussive` instruments
  play as written whatever the length. The gate is baked at the base
  tempo, so on a slow clock notes start further apart but don't sustain
  longer. Holding longer would need live synthesis.
- **Baked at load:** each distinct (instrument, note, gate) is baked once,
  at most 256 of them a song. The brick breaker's theme bakes 32 for its
  184 notes.
- **The mixer runs sequencers** (8, sized up front, next to the 64
  voices). Each frame a sequencer starts every onset it has reached as a
  voice, then moves on by `tempo / 60 / 48,000` beats times its clock's
  speed. Notes are voices in real time: a slow clock slows the tempo and
  keeps the pitch, and a stopped one (a hit-stop) holds the song while its
  ringing notes ring out. `StopMusic` frees the sequencer and fades its
  notes. A song played as a one-shot plays once. A note with no free voice
  replaces its own song's oldest note; music is still never cut for a
  one-shot. Still no allocation (`tests/no_alloc.rs`).
- **Listening:** the `bake` example plays each song once through an offline
  mixer into a WAV. Tests check onsets and pitch by zero crossings, and
  `tests/golden/song.wav` takes a song through half speed and a hit-stop.
- **The brick breaker's theme** is an original eight-bar loop in A minor at
  132 beats a minute (about 15 s): a triangle bass, a square lead, a sine
  kick falling from 160 to 40 Hz, a snare of filtered noise over a
  triangle, and a hi-hat of hiss. It's written in code with a small helper
  that reads a bar of eighths from a line (`"A2 . A2 A3 . A2 E3 A2"`; `-`
  holds, `x` is the root). It plays at 0.5 (about 0.14 RMS, under the
  effects) on the music bus, in real time: the template's hit-stop step
  decides whether it follows a clock. The game starts it in `start`, so it
  plays across scenes.

### Pure-Rust Opus decoding (2026-12-08)
- **Replaced C `libopus` (`opus` / `opusic-sys`) with `opus-rs` (BSD-3-Clause,
  pure Rust, zero transitive dependencies).** Both native and
  `wasm32-unknown-unknown` now share the exact same Ogg Opus (`ogg` +
  `opus-rs`) decoding path in `backstage_audio::decode::ogg_opus` with no
  `wasm32` stub and no `cmake` build dependency on Linux, macOS, or CI.
- **Verification:** `opus-rs` matches `libopus` bit-for-bit on the mono and
  stereo CELT fixtures (so `tests/golden/scene.wav` passes unchanged),
  decodes SILK and Hybrid fixtures cleanly, and survived 2,000-case proptest
  fuzzing across all fixtures without panicking. Empty Ogg packets are
  skipped: they carry no audio, and `opus-rs` would conceal a whole
  `frame_size` (120 ms) of loss for one. The editor's
  `Publish for Web…` flow no longer warns about Ogg Opus sounds.

### A safe Opus decoder (2026-12-09)
- **Replaced `opus-rs` with `symphonia-opus` 0.1.3** (MPL-2.0, 100% safe
  Rust), a decoder built on `symphonia-core` 0.6 by one author, not by
  Symphonia's maintainer. Its README says it packages code submitted to
  Symphonia ([pdeljanov/Symphonia#398](https://github.com/pdeljanov/Symphonia/pull/398)),
  which was an unfinished, SILK-only draft when we last looked; Symphonia
  itself still has no Opus decoder (`symphonia-adapter-libopus` fills the
  gap). If Symphonia ships its own, we switch to it. Only
  the decoder calls in `decode::ogg_opus` changed: our Ogg demuxing, the
  pre-skip and granule trim, output gain, and skipping empty packets stay.
  It is given no `OpusHead`, so trimming and gain stay ours.
- **How it was picked.** One measurement on 2026-12-09, not a reproducible
  benchmark: 60 s of synthetic stereo at 96 kbps, release build, Rust 1.97,
  in a 4-vCPU x86-64 cloud container, each time the mean of five decodes:
  | Decoder | `unsafe` | 60 s decodes in | vs libopus |
  |---|---|---|---|
  | `opus-rs` 0.1.42 | 252 | 145 ms | 88 dB |
  | `symphonia-opus` 0.1.3 | 0 | 101 ms | 88 dB |
  | `opus-decoder` 0.1.1 | 0 | 20 s | 89 dB |

  `opus-decoder` is safe and conformant but far too slow to decode music at
  load. `opus1` (654 `unsafe`), `ruopus` (45), and `oporus` (33, LGPL) are no
  safer than `opus-rs`. None panicked on 2,000 damaged streams.
- **Verification:** `symphonia-opus` matches `opus-rs` to within 3e-7 on
  every fixture, so `golden/scene.wav` is unchanged. A new ignored test,
  `rfc8251_vectors_decode_conformantly`, decodes RFC 8251's twelve
  conformance vectors through the decoder `ogg_opus` builds, in stereo and
  mono: every packet's final range must match the encoder's, and away from
  losses the stereo output must be within 40 dB of one of the two reference
  decodes RFC 8251 allows (`.dec` and `m.dec`). CI fetches
  and caches the vectors and runs it. Concealment of lost packets differs
  from libopus 1.4 and takes about 250 ms to converge again; we never
  conceal (Ogg files from disk don't lose packets).

### Symphonia's Ogg reader, and Vorbis (2026-12-10)
- **`symphonia-format-ogg` and `symphonia-codec-vorbis` 0.6.1** replaced the
  `ogg` crate, and `decode::ogg` replaced `decode::ogg_opus`. The reader
  picks the codec from the first stream's header; the decoder is chosen by
  its codec id (anything but Opus and Vorbis is `UnknownFormat`).
- **Who trims what.** The reader marks frames to drop, and the consumer
  drops them. Per packet, `trim_start` (Vorbis's first lapped half) and
  `trim_end` (the end padding from the last granule position). Symphonia's
  Vorbis decoder applies those itself; `symphonia-opus` doesn't, so we drop
  them only when a decoder hands back the untrimmed `block_dur` (that
  survives `symphonia-opus` starting to trim). Opus's pre-skip is the
  track's `delay`, not a packet trim (its granule positions count it), so
  we drop it from the start of an Opus clip; Vorbis's delay is already its
  first packet's trim and isn't dropped twice.
- **The gain moved into the decoder.** `symphonia-opus` applies the
  `OpusHead`'s output gain when it's given the header, which the reader
  does; ours would have doubled it. A test patches a fixture's gain to
  −6 dB (recomputing the page CRC) and checks the output is the unity
  output × 10^(−6/20).
- **Verification:** the four Opus fixtures decode to the same samples, bit
  for bit, as before the swap (fingerprints locked in
  `opus_output_is_locked`), so the golden audio passes unchanged. Vorbis
  fixtures (`tone.ogg`, one page at 48 kHz; `stereo44.ogg`, 11 pages at
  44.1 kHz) decode to exactly the frames encoded and match their formulas;
  a mixer test plays the 44.1 kHz one at its pitch and length. Damaged Ogg
  files, Vorbis included, never panic (proptest).
- **Size on the web** (the generic `backstage_web` player, release,
  without `wasm-opt`): 4,668,103 → 5,070,704 bytes (+403 kB, +8.6%);
  gzipped, 1,373,505 → 1,507,244 (+134 kB, +9.7%). This is the Ogg reader
  (with `symphonia-metadata` and `regex-lite`, which it pulls in) and the
  Vorbis decoder together, less the `ogg` crate. The format-features step
  should split it per crate.

## Open questions
- **The Opus decoder's youth:** `symphonia-opus` (chosen 2026-12-09, see
  the implementation notes) is one person's crate, not Symphonia's
  maintainer's. It was first published 2026-11-12, had four releases in
  three days (0.1.0 to 0.1.3), and none since; `opus-rs` had 42. The RFC 8251
  test in CI is what makes that acceptable. If it's abandoned, MPL-2.0 lets
  us fork it file by file. Watch for Symphonia shipping its own Opus
  decoder, and switch to it when it does.
- **Loop points:** an intro played once, then a looping section, read from
  `LOOPSTART`/`LOOPLENGTH` tags, would work the same for Opus and Vorbis.
  Symphonia's Ogg reader parses the tags, so they come almost free with it.
  Whether and when to add them is open.
- **Video** is its own track and its own decision. Where it crosses audio:
  - Symphonia's container readers (MP4, MKV, WebM) already identify video
    tracks (VP9, AV1, H.264, HEVC), so one reader could feed a cutscene's
    sound and picture, both timed on the same clocks.
  - Symphonia decodes no video. On the web, WebCodecs decodes VP9 and AV1
    from the packets we hand it. Natively, the realistic AV1 decoders are
    `dav1d` (C, the kind of build dependency we just removed) and `rav1d`
    (a Rust port with much `unsafe`); there's no mature safe-Rust VP9 or
    AV1 decoder yet.
  - Decoded frames are far too large to decode at load, so video needs the
    decode-ahead design of streamed music; that work would be shared.
- **Songs on a hit-stop:** a song on a clock that hit-stops holds its place
  while its notes ring out. Whether music should follow the game's clock at
  all is decided with the template's hit-stop, by ear.
- **Hit-stop and effects:** a sound on a clock that hit-stops now drops in
  pitch and fades to silence, then resumes (stage 1's notes). Whether
  effects should follow the game's clock at all, or play in real time
  through a hit-stop, is decided by listening when the template adds its
  hit-stop.
- **Publishing:** should publish transcode WAV to Opus (that needs the
  encoder too), or ship files as they are?
- **Latency:** 50 ms to start (stage 1). Is it short enough, and does it
  vary by platform?
- **The web build:** `wasm32-unknown-unknown` uses `cpal`'s plain
  `wasm-bindgen` Web Audio backend (stable Rust, no `SharedArrayBuffer`/COOP
  headers), with the sound bank decoded/baked at load and `Output::open`
  deferred to the first user gesture so browser autoplay rules don't suspend
  or warn on it (`Output::resume` also resumes after tab switches). WAV, Ogg
  Opus and Vorbis (pure Rust, Symphonia's crates), synths, and song sequences all work
  identically on native and web.
- **Sounds in compositions:** Flash put sounds on frames. Do clips raise
  sound events from keys, or does that wait for sequences?
- **Synth design:** how far the sfxr-sized voice goes before it needs a
  modular graph, and whether that graph is worth building.

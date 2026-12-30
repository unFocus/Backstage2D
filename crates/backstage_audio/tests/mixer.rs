//! The mixer, offline: scheduling, clocks, buses, fades, voices.

mod common;

use backstage_audio::{Message, Mixer, mixer::VOICES};
use backstage_core::{Bus, ClockId, MusicId, SoundId, Time};
use common::*;

const L: usize = LATENCY as usize;

/// Where tick `t` starts when tick 0 was placed first.
fn tick(t: usize) -> usize {
    L + t * TICK
}

#[test]
fn a_one_shot_starts_on_its_ticks_frame() {
    let mut m = mixer();
    for t in 0..4 {
        m.send(Message::Frame(t));
        if t != 2 {
            m.send(play(t, DC));
        }
    }
    let out = render(&mut m, tick(3) + 2000);
    assert_eq!([out[tick(0) - 1], out[tick(0)]], [0.0, 0.25]);
    assert_eq!([out[tick(1) - 1], out[tick(1)]], [0.25, 0.5], "both");
    assert_eq!([out[tick(0) + 999], out[tick(0) + 1000]], [0.5, 0.25], "the first has ended");
    assert_eq!([out[tick(3) - 1], out[tick(3)]], [0.0, 0.25]);
    assert_eq!(span(&out), (tick(0), tick(3) + 1000));
    assert_eq!(m.voices(), 0);
}

#[test]
fn a_synth_plays_its_bake() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, CHIRP));
    let out = render(&mut m, tick(0) + 6000);
    let baked = backstage_audio::bake(&chirp());
    assert_eq!(baked.frames(), 4800);
    for (i, &s) in baked.samples.iter().enumerate() {
        assert!((out[tick(0) + i] - s).abs() < 1e-6, "frame {i}");
    }
    assert!(out[tick(0) + 4800..].iter().all(|&s| s == 0.0));
}

#[test]
fn a_vorbis_file_at_its_own_rate_plays_at_its_pitch_and_length() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, VORBIS));
    let out = render(&mut m, tick(0) + 50_000);
    let (start, end) = span(&out);
    assert_eq!(start, tick(0));
    assert!((end - start).abs_diff(48_000) <= 1, "1 s at 48 kHz, not {}", end - start);
    let hz = hz(&out[start..end]);
    assert!((hz - 440.0).abs() < 2.0, "{hz} Hz on the left");
}

#[test]
fn an_unbakeable_synth_is_reported_and_silent() {
    let (mut p, files) = project();
    let mut bad = chirp();
    bad.voices.clear();
    p.sounds.get_mut(&CHIRP).unwrap().sources.push(backstage_core::SoundSource::Synth(Box::new(bad)));
    let (bank, problems) = backstage_audio::Bank::load(&p, &files);
    assert_eq!(
        problems,
        [backstage_audio::LoadProblem::Synth { sound: CHIRP, problem: "a synth needs at least one voice" }]
    );
    assert_eq!(bank.sound(CHIRP).unwrap().clips.len(), 1, "the good one still plays");
}

#[test]
fn ticks_run_in_one_frame_keep_their_spacing() {
    // A frame that ran ticks 0..4 at once: the last lands at the latency.
    let mut m = mixer();
    m.send(Message::Frame(3));
    for t in 0..4 {
        m.send(play(t, DC));
    }
    let starts: Vec<u64> = (0..4).map(|t| m.tick_start(t).unwrap()).collect();
    assert_eq!(starts, [0, 800, 1600, 2400]);
    let out = render(&mut m, 4000);
    assert_eq!([out[0], out[799], out[800], out[1600], out[2400]], [0.25, 0.25, 0.5, 0.5, 0.5]);
}

#[test]
fn a_clock_at_half_speed_plays_lower_and_twice_as_long() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(rate(0, 0.5));
    m.send(Message::Frame(1));
    m.send(play(1, RAMP));
    let out = render(&mut m, tick(1) + 3000);
    let (start, end) = span(&out);
    assert_eq!(start, tick(1), "the rate eased in over tick 0");
    assert!((end - start).abs_diff(2000) <= 2, "{} frames", end - start);
    assert!((out[start + 1000] - 0.5).abs() < 0.002, "halfway through at half speed: {}", out[start + 1000]);
}

#[test]
fn a_stopped_clock_holds_its_sounds_and_they_resume() {
    let mut m = mixer();
    let out = realtime(&mut m, 5, 4000, |t| match t {
        0 => vec![play(0, RAMP), rate(0, 0.0)],
        4 => vec![rate(4, 1.0)],
        _ => vec![],
    });
    // Eased to a stop over tick 0 (400 frames in), silent through tick 3
    // rather than holding a level.
    assert!(out[tick(1)..tick(4)].iter().all(|&s| s == 0.0), "silent while stopped");
    let fading = out[tick(1) - 40];
    // 40 frames before the stop the clock is at 5% speed: half volume.
    assert!((fading - 0.4 * 0.5).abs() < 0.01, "fading as it slows: {fading}");
    // Eased back up over tick 4 (400 more), then the last 200.
    let (_, end) = span(&out);
    assert!(end.abs_diff(tick(5) + 200) <= 2, "ended at {end}");
}

#[test]
fn bus_volume() {
    let mut m = mixer();
    m.send(Message::BusVolume(Bus::Effects, 0.5));
    m.send(Message::Frame(0));
    m.send(play(0, DC));
    m.send(Message::StartMusic { tick: 0, id: MusicId(0), sound: LOOP });
    let out = render(&mut m, tick(0) + 10);
    assert_eq!(out[tick(0)], 0.125 + 0.25, "effects halved, music not");
}

#[test]
fn music_loops_then_fades_out_linearly_and_is_freed() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(Message::StartMusic { tick: 0, id: MusicId(7), sound: LOOP });
    m.send(Message::Frame(3));
    m.send(Message::StopMusic { tick: 3, id: MusicId(7), fade: secs(1, 10) });
    let stop = tick(3);
    let out = render(&mut m, stop + 6000);
    assert!(out[tick(0)..stop].iter().all(|&s| s == 0.25), "loops past its 1000 frames");
    for k in [0, 1200, 2400, 3600] {
        let expected = 0.25 * (1.0 - k as f32 / 4800.0);
        assert!((out[stop + k] - expected).abs() < 1e-4, "{k}: {} vs {expected}", out[stop + k]);
    }
    assert!(span(&out).1.abs_diff(stop + 4800) <= 1, "silent after the fade");
    assert_eq!(m.voices(), 0);
}

#[test]
fn music_stopped_at_once() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(Message::StartMusic { tick: 0, id: MusicId(0), sound: LOOP });
    m.send(Message::Frame(1));
    m.send(Message::StopMusic { tick: 1, id: MusicId(0), fade: Time::ZERO });
    let out = render(&mut m, tick(1) + 2000);
    assert_eq!(span(&out), (tick(0), tick(1)));
}

#[test]
fn too_many_one_shots_replace_the_oldest_never_the_music() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(Message::StartMusic { tick: 0, id: MusicId(0), sound: LOOP });
    for _ in 0..VOICES + 10 {
        m.send(play(0, DC));
    }
    render(&mut m, tick(0) + 1);
    assert_eq!(m.voices(), VOICES);
    render(&mut m, 1000);
    assert_eq!(m.voices(), 1, "the one-shots ended; the music plays on");
}

#[test]
fn a_late_frame_is_placed_afresh_and_so_is_one_far_ahead() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    render(&mut m, 10_000);
    m.send(Message::Frame(1));
    assert_eq!(m.tick_start(1), Some(10_000 + LATENCY as u64), "tick 1 would have been in the past");
    m.send(Message::Frame(2));
    assert_eq!(m.tick_start(2), Some(10_000 + LATENCY as u64 + TICK as u64), "and the next follows it");
    m.send(Message::Frame(500));
    assert_eq!(m.tick_start(500), Some(10_000 + LATENCY as u64), "far ahead");
}

#[test]
fn pausing_holds_everything() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, RAMP));
    let before = render(&mut m, tick(0) + 300);
    m.send(Message::Pause);
    assert!(render(&mut m, 5000).iter().all(|&s| s == 0.0));
    m.send(Message::Resume);
    let after = render(&mut m, 2000);
    assert_eq!(span(&after), (0, 700), "the rest of it");
    assert!(after[0] > *before.last().unwrap());
}

#[test]
fn random_variation_is_seeded() {
    let run = |seed| {
        let mut m = mixer();
        m.seed(seed);
        m.send(Message::Frame(0));
        for _ in 0..3 {
            m.send(play(0, VARIED));
        }
        render(&mut m, tick(0) + 2000)
    };
    assert!(run(1) == run(1), "the same seed, the same render");
    assert!(run(1) != run(2), "another seed, another render");
    let (start, end) = span(&run(3));
    assert_ne!(end - start, 1000, "a different pitch, so a different length");
}

#[test]
fn unknown_sounds_and_clocks_are_ignored() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, SoundId::from_raw(99)));
    m.send(Message::Rate { tick: 0, clock: ClockId::from_raw(99), rate: 2.0 });
    m.send(Message::StopMusic { tick: 0, id: MusicId(5), fade: secs(1, 1) });
    assert!(render(&mut m, 5000).iter().all(|&s| s == 0.0));
}

fn start_song(m: &mut Mixer, tick: u64) {
    m.send(Message::StartMusic { tick, id: MusicId(1), sound: SONG });
}

#[test]
fn a_song_starts_its_notes_on_the_beat_and_loops() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    start_song(&mut m, 0);
    assert_eq!(m.songs(), 0, "not before its tick");
    let out = render(&mut m, L + 5 * BEAT + NOTE);
    let beats: Vec<usize> = (0..6).map(|b| L + b * BEAT).collect();
    assert_eq!(onsets(&out), beats, "four beats, then again from the top");
    assert_eq!(span(&out[L..L + BEAT]), (0, NOTE), "a 0.1 s note");
    assert_eq!(out[L], 0.5);
    let a4 = hz(&out[L..L + NOTE]);
    let a5 = hz(&out[L + 2 * BEAT..L + 2 * BEAT + NOTE]);
    assert!((a4 - 440.0).abs() < 15.0 && (a5 - 880.0).abs() < 15.0, "{a4} {a5}");
    assert_eq!(m.songs(), 1);
}

#[test]
fn a_slow_clock_slows_the_tempo_and_keeps_the_pitch() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    start_song(&mut m, 0);
    m.send(rate(0, 0.5));
    let out = render(&mut m, L + 7 * BEAT);
    let found = onsets(&out);
    assert_eq!(found.len(), 4, "{found:?}");
    // Easing from 1 to 1/2 over the first tick gains a quarter tick at full
    // speed: half a tick at half speed.
    let ease = TICK / 2;
    for (b, &at) in found.iter().enumerate() {
        let expected = if b == 0 { L } else { L + 2 * b * BEAT - ease };
        assert!(at.abs_diff(expected) <= 2, "beat {b} at {at}, not {expected}");
    }
    let a5 = hz(&out[found[2]..found[2] + NOTE]);
    assert!((a5 - 880.0).abs() < 15.0, "the same pitch: {a5}");
    assert_eq!(span(&out[found[2]..found[3]]), (0, NOTE), "and the same length");
}

#[test]
fn a_paused_clock_holds_the_song_and_its_notes_ring_out() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    start_song(&mut m, 0);
    m.send(rate(0, 0.0));
    let out = render(&mut m, L + 3 * BEAT);
    assert_eq!(onsets(&out), [L], "only the downbeat");
    assert_eq!(span(&out), (L, L + NOTE), "which rings out in real time");
    assert_eq!(m.songs(), 1, "held, not ended");
}

#[test]
fn stopping_a_song_stops_its_notes_and_fades_what_rings() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    start_song(&mut m, 0);
    // Tick 3 lands 2,400 frames into the first note.
    m.send(Message::StopMusic { tick: 3, id: MusicId(1), fade: secs(1, 100) });
    let out = render(&mut m, L + 2 * BEAT);
    assert_eq!(span(&out), (L, tick(3) + 480), "faded over 480 frames");
    assert_eq!((m.songs(), m.voices()), (0, 0));
}

#[test]
fn a_song_played_once_ends() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, SONG));
    let out = render(&mut m, L + 6 * BEAT);
    assert_eq!(onsets(&out).len(), 4);
    assert_eq!((m.songs(), m.voices()), (0, 0));
}

#[test]
fn an_unplayable_song_is_reported_and_silent() {
    let (mut p, files) = project();
    let backstage_core::SoundSource::Song(song) = &mut p.sounds.get_mut(&SONG).unwrap().sources[0] else {
        unreachable!()
    };
    song.tempo = 0.0;
    let (bank, problems) = backstage_audio::Bank::load(&p, &files);
    assert_eq!(
        problems,
        [backstage_audio::LoadProblem::Song {
            sound: SONG,
            problem: "a song's tempo is 20 to 300 beats a minute"
        }]
    );
    assert!(bank.sound(SONG).unwrap().song.is_none());
}

#[test]
fn a_sound_knows_how_long_it_rings() {
    use backstage_audio::Bank;
    use backstage_core::{AssetFiles, Envelope, Pitch, Sound, Synth, Voice, Wave};
    let mut project = backstage_core::sample::bounce();
    let envelope = Envelope { hold: Time::from_ratio(1, 2), ..Envelope::default() };
    let synth = Synth::voice(Voice::new(Wave::Sine, Pitch::Hz(440.0), envelope));
    let sound = Sound { pitch_variation: 12.0, ..Sound::synth("hum", synth) };
    let id = SoundId::from_raw(1);
    project.sounds.insert(id, sound);
    let (bank, problems) = Bank::load(&project, &AssetFiles::new());
    assert!(problems.is_empty());
    let seconds = |speed| bank.sound(id).unwrap().seconds(speed);
    assert!((seconds(1.0) - 1.0).abs() < 1e-3, "an octave lower lasts twice as long");
    assert!((seconds(4.0) - 0.25).abs() < 1e-3, "a clock four times as fast takes a quarter");
}

/// A faster clock brings a song's notes closer, but each rings as long.
#[test]
fn a_songs_last_note_rings_as_long_on_a_fast_clock() {
    let (p, files) = project();
    let (bank, _) = backstage_audio::Bank::load(&p, &files);
    let sound = bank.sound(SONG).unwrap();
    let song = sound.song.as_ref().unwrap();
    let last = song.onsets.last().unwrap();
    let clip = &song.clips[last.clip];
    let ring = clip.frames() as f64 / clip.rate as f64;
    assert!(ring > 0.0);
    for speed in [0.5, 1.0, 1000.0] {
        let starts = last.beat / song.beats_per_frame / backstage_audio::RATE as f64 / speed;
        assert!(sound.seconds(speed) >= starts + ring - 1e-9, "at {speed}");
    }
}

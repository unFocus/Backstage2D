//! A synth's fields in Properties: its voices, one of them picked, and that
//! one's wave, pitch, envelope, and filters. For a sound that is a synth, or a
//! song's instrument.

use crate::properties::{ShownEntry, commit_on_leave, key_label, moved, show_choices, show_number, spin};
use backstage_core::{Envelope, Note, Pitch, Synth, Time, Vibrato, Voice, Wave};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::fmt::Display;
use std::rc::Rc;

/// What a filter starts at when it's turned up from off, and the least it is.
const MIN_CUTOFF: f64 = 20.0;
/// Wobbles a second of a new vibrato.
const NEW_VIBRATO_RATE: f32 = 6.0;

/// A voice to start from: a short blip.
pub fn blip() -> Voice {
    let envelope =
        Envelope { attack: Time::from_ratio(1, 500), hold: Time::ZERO, decay: Time::from_ratio(3, 20) };
    let pitch = Pitch::Note(Note(69));
    Voice { volume: 0.3, ..Voice::new(Wave::Square { duty: 0.5 }, pitch, envelope) }
}

/// A change to a synth.
#[derive(Debug, Clone, PartialEq)]
pub enum SynthEdit {
    /// Adds a voice, the last one.
    AddVoice,
    RemoveVoice(usize),
    Voice(usize, VoiceEdit),
}

/// A change to one voice.
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEdit {
    /// By its place in [`WAVES`].
    Wave(u32),
    /// A note ("A4") or Hz, as typed.
    Pitch(String),
    /// The same, or nothing for no glide.
    Sweep(String),
    Knob(Knob, f64),
}

/// The waves, as a dropdown lists them.
const WAVES: [(&str, Wave); 5] = [
    ("Sine", Wave::Sine),
    ("Triangle", Wave::Triangle),
    ("Saw", Wave::Saw),
    ("Square", Wave::Square { duty: 0.5 }),
    ("Noise", Wave::Noise),
];

fn wave_index(wave: Wave) -> u32 {
    let same = |w: &Wave| std::mem::discriminant(w) == std::mem::discriminant(&wave);
    WAVES.iter().position(|(_, w)| same(w)).expect("all are listed") as u32
}

/// A voice's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Knob {
    Duty,
    Attack,
    Hold,
    Decay,
    Volume,
    VibratoDepth,
    VibratoRate,
    LowPass,
    HighPass,
    Delay,
    Seed,
}

impl Knob {
    const ALL: [Knob; 11] = [
        Knob::Duty,
        Knob::Attack,
        Knob::Hold,
        Knob::Decay,
        Knob::Volume,
        Knob::VibratoDepth,
        Knob::VibratoRate,
        Knob::LowPass,
        Knob::HighPass,
        Knob::Delay,
        Knob::Seed,
    ];

    fn label(self) -> &'static str {
        match self {
            Knob::Duty => "Duty",
            Knob::Attack => "Attack",
            Knob::Hold => "Hold",
            Knob::Decay => "Decay",
            Knob::Volume => "Volume",
            Knob::VibratoDepth => "Vibrato",
            Knob::VibratoRate => "Vibrato rate",
            Knob::LowPass => "Low-pass",
            Knob::HighPass => "High-pass",
            Knob::Delay => "Delay",
            Knob::Seed => "Seed",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Knob::Duty => "How much of each period is high: 0.5 is a plain square, less is thinner",
            Knob::Attack => "Seconds to reach full volume",
            Knob::Hold => "Seconds at full volume",
            Knob::Decay => "Seconds to fade away after that",
            Knob::Volume => "1 is as loud as the wave goes",
            Knob::VibratoDepth => "How far the pitch wobbles, in semitones. 0 is off",
            Knob::VibratoRate => "Wobbles a second",
            Knob::LowPass => "Takes out what's above this, in Hz. 0 is off",
            Knob::HighPass => "Takes out what's below this, in Hz. 0 is off",
            Knob::Delay => "Seconds before this voice starts",
            Knob::Seed => "Another number is other noise",
        }
    }

    /// Least, most, a step, and the decimals shown.
    fn range(self) -> (f64, f64, f64, u32) {
        match self {
            Knob::Duty => (0.01, 0.99, 0.05, 2),
            Knob::Attack | Knob::Hold | Knob::Decay | Knob::Delay => (0.0, 10.0, 0.01, 3),
            Knob::Volume => (0.0, 4.0, 0.05, 2),
            Knob::VibratoDepth => (0.0, 24.0, 0.25, 2),
            Knob::VibratoRate => (1.0, 100.0, 1.0, 1),
            Knob::LowPass | Knob::HighPass => (0.0, 20_000.0, 100.0, 0),
            Knob::Seed => (0.0, u32::MAX as f64, 1.0, 0),
        }
    }

    /// Its value in `voice`; `None` if that has no use for it.
    fn of(self, voice: &Voice) -> Option<f64> {
        let e = &voice.envelope;
        Some(match self {
            Knob::Duty => match voice.wave {
                Wave::Square { duty } => duty as f64,
                _ => return None,
            },
            Knob::Attack => e.attack.as_secs_f64(),
            Knob::Hold => e.hold.as_secs_f64(),
            Knob::Decay => e.decay.as_secs_f64(),
            Knob::Volume => voice.volume as f64,
            Knob::VibratoDepth => voice.vibrato.map_or(0.0, |v| v.depth as f64),
            Knob::VibratoRate => voice.vibrato?.rate as f64,
            Knob::LowPass => voice.low_pass.unwrap_or(0.0) as f64,
            Knob::HighPass => voice.high_pass.unwrap_or(0.0) as f64,
            Knob::Delay => voice.delay.as_secs_f64(),
            Knob::Seed => (voice.wave == Wave::Noise).then_some(voice.seed as f64)?,
        })
    }

    fn set(self, voice: &mut Voice, value: f64) {
        let time = Time::from_ratio((value * 1000.0).round() as i64, 1000);
        let cutoff = (value > 0.0).then_some(value.max(MIN_CUTOFF) as f32);
        match self {
            Knob::Duty => voice.wave = Wave::Square { duty: value as f32 },
            Knob::Attack => voice.envelope.attack = time,
            Knob::Hold => voice.envelope.hold = time,
            Knob::Decay => voice.envelope.decay = time,
            Knob::Volume => voice.volume = value as f32,
            Knob::VibratoDepth => {
                let rate = voice.vibrato.map_or(NEW_VIBRATO_RATE, |v| v.rate);
                voice.vibrato = (value > 0.0).then_some(Vibrato { depth: value as f32, rate });
            }
            Knob::VibratoRate => {
                if let Some(vibrato) = &mut voice.vibrato {
                    vibrato.rate = value as f32;
                }
            }
            Knob::LowPass => voice.low_pass = cutoff,
            Knob::HighPass => voice.high_pass = cutoff,
            Knob::Delay => voice.delay = time,
            Knob::Seed => voice.seed = value as u32,
        }
    }
}

/// A pitch as the fields show it: "A4", "440 Hz".
fn pitch_text(pitch: Pitch) -> String {
    match pitch {
        Pitch::Hz(hz) => format!("{hz} Hz"),
        Pitch::Note(note) => note.to_string(),
    }
}

/// Reads "A4", "c#5", "440", or "440 Hz".
pub(crate) fn read_pitch(text: &str) -> Result<Pitch, String> {
    let text = text.trim();
    let number = text.trim_end_matches(['h', 'H', 'z', 'Z']).trim_end();
    if let Ok(hz) = number.parse::<f32>() {
        return Ok(Pitch::Hz(hz));
    }
    let mut note = text.to_owned();
    if let Some(letter) = note.get_mut(..1) {
        letter.make_ascii_uppercase();
    }
    let note = note.parse().map(Pitch::Note);
    note.map_err(|_| format!("“{text}” isn't a pitch: type a note, like A4 or C#5, or Hz, like 440"))
}

/// Changes `synth`, or explains why it can't. Nothing changes if what's
/// shown is what's there.
pub fn edit(synth: &mut Synth, edit: SynthEdit) -> Result<(), String> {
    match edit {
        SynthEdit::AddVoice => synth.voices.push(blip()),
        SynthEdit::RemoveVoice(i) => {
            if synth.voices.len() > 1 && i < synth.voices.len() {
                synth.voices.remove(i);
            }
        }
        SynthEdit::Voice(i, edit) => {
            let Some(voice) = synth.voices.get_mut(i) else { return Ok(()) };
            match edit {
                VoiceEdit::Wave(w) if w == wave_index(voice.wave) => {}
                VoiceEdit::Wave(w) => voice.wave = WAVES.get(w as usize).map_or(voice.wave, |(_, w)| *w),
                VoiceEdit::Pitch(text) if text == pitch_text(voice.pitch) => {}
                VoiceEdit::Pitch(text) => voice.pitch = read_pitch(&text)?,
                VoiceEdit::Sweep(text) if text.trim().is_empty() => voice.sweep = None,
                VoiceEdit::Sweep(text) if voice.sweep.is_some_and(|p| pitch_text(p) == text) => {}
                VoiceEdit::Sweep(text) => voice.sweep = Some(read_pitch(&text)?),
                VoiceEdit::Knob(knob, value) => {
                    let (.., digits) = knob.range();
                    if knob.of(voice).is_some_and(|old| moved(old, value, digits)) {
                        knob.set(voice, value);
                    }
                }
            }
        }
    }
    synth.problem().map_or(Ok(()), |why| Err(format!("Not changed: {why}")))
}

/// The fields. Cloning gives the same ones.
#[derive(Clone)]
pub(crate) struct SynthFields(Rc<Fields>);

struct Fields {
    grid: gtk::Grid,
    /// One of the labels in the first column.
    key: gtk::Label,
    voices: gtk::StringList,
    voice: gtk::DropDown,
    remove: gtk::Button,
    wave: gtk::DropDown,
    pitch: ShownEntry,
    sweep: ShownEntry,
    knobs: Vec<(Knob, gtk::Label, gtk::SpinButton)>,
    /// The voice asked for: past the last one is that.
    chosen: Cell<usize>,
    /// What's shown, and whose it is.
    shown: RefCell<Option<(String, Synth)>>,
    quiet: Rc<Cell<bool>>,
    report: Box<dyn Fn(SynthEdit)>,
}

impl SynthFields {
    /// `report` is called for each change asked for, none of them while
    /// `quiet`.
    pub(crate) fn new(grid: gtk::Grid, quiet: &Rc<Cell<bool>>, report: impl Fn(SynthEdit) + 'static) -> Self {
        let voices = gtk::StringList::new(&[]);
        let voice = gtk::DropDown::new(Some(voices.clone()), None::<gtk::Expression>);
        voice.set_hexpand(true);
        voice.set_tooltip_text(Some("The voice the fields below edit. They all sound together"));
        let button = |icon: &str, tip: &str| {
            let button = gtk::Button::from_icon_name(icon);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(tip));
            button
        };
        let remove = button("list-remove-symbolic", "Remove this voice");
        let add = button("list-add-symbolic", "Add a voice that sounds together with the others");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        bar.append(&voice);
        bar.append(&remove);
        bar.append(&add);
        let wave = gtk::DropDown::from_strings(&WAVES.map(|(name, _)| name));
        let pitch = gtk::Entry::new();
        pitch.set_tooltip_text(Some("A note, like A4 or C#5, or Hz, like 440. Higher noise is hissier"));
        let sweep = gtk::Entry::new();
        sweep.set_placeholder_text(Some("Stays"));
        sweep.set_tooltip_text(Some("The pitch it glides to while it sounds, or nothing to stay"));

        let mut row = 0;
        let mut attach = |key: &str, widget: &gtk::Widget| {
            let key = key_label(key);
            grid.attach(&key, 0, row, 1, 1);
            grid.attach(widget, 1, row, 1, 1);
            row += 1;
            key
        };
        let key = attach("Voice", bar.upcast_ref());
        attach("Wave", wave.upcast_ref());
        attach("Pitch", pitch.upcast_ref());
        attach("Glides to", sweep.upcast_ref());
        let knobs = Knob::ALL.map(|knob| {
            let (min, max, step, digits) = knob.range();
            let spin = spin(min, max, step, digits);
            spin.set_tooltip_text(Some(knob.tooltip()));
            (knob, attach(knob.label(), spin.upcast_ref()), spin)
        });
        let fields = Self(Rc::new(Fields {
            grid,
            key,
            voices,
            voice: voice.clone(),
            remove: remove.clone(),
            wave: wave.clone(),
            pitch: pitch.clone().into(),
            sweep: sweep.clone().into(),
            knobs: knobs.to_vec(),
            chosen: Cell::new(0),
            shown: RefCell::default(),
            quiet: quiet.clone(),
            report: Box::new(report),
        }));

        let weak = Rc::downgrade(&fields.0);
        let with = move |f: &dyn Fn(&Fields)| {
            if let Some(fields) = weak.upgrade().filter(|fields| !fields.quiet.get()) {
                f(&fields);
            }
        };
        let w = with.clone();
        voice.connect_selected_notify(move |d| {
            w(&|fields| {
                fields.chosen.set(d.selected() as usize);
                fields.quiet.set(true);
                fields.refresh();
                fields.quiet.set(false);
            })
        });
        let w = with.clone();
        remove.connect_clicked(move |_| w(&|f| (f.report)(SynthEdit::RemoveVoice(f.at()))));
        let w = with.clone();
        add.connect_clicked(move |_| {
            w(&|f| {
                f.chosen.set(usize::MAX);
                (f.report)(SynthEdit::AddVoice);
            })
        });
        let w = with.clone();
        wave.connect_selected_notify(move |d| w(&|f| f.send(VoiceEdit::Wave(d.selected()))));
        let (w, e) = (with.clone(), pitch.clone());
        commit_on_leave(&pitch, move || w(&|f| f.send(VoiceEdit::Pitch(e.text().into()))));
        let (w, e) = (with.clone(), sweep.clone());
        commit_on_leave(&sweep, move || w(&|f| f.send(VoiceEdit::Sweep(e.text().into()))));
        for (knob, _, spin) in knobs {
            let w = with.clone();
            spin.connect_value_changed(move |s| w(&|f| f.send(VoiceEdit::Knob(knob, s.value()))));
        }
        fields
    }

    /// Lines the fields up with those `keys` labels too.
    pub(crate) fn align(&self, keys: &gtk::SizeGroup) {
        keys.add_widget(&self.0.key);
    }

    /// Shows `synth`, which belongs to `of`, or nothing. While `quiet`.
    pub(crate) fn show(&self, of: impl Display, synth: Option<&Synth>) {
        let fields = &self.0;
        fields.grid.set_visible(synth.is_some());
        let of = of.to_string();
        if fields.shown.borrow().as_ref().is_none_or(|(was, _)| *was != of) {
            fields.chosen.set(0);
        }
        fields.shown.replace(synth.map(|s| (of, s.clone())));
        fields.refresh();
    }
}

impl Fields {
    /// The voice shown.
    fn at(&self) -> usize {
        let count = self.shown.borrow().as_ref().map_or(0, |(_, synth)| synth.voices.len());
        self.chosen.get().min(count.saturating_sub(1))
    }

    fn send(&self, edit: VoiceEdit) {
        (self.report)(SynthEdit::Voice(self.at(), edit));
    }

    fn refresh(&self) {
        let at = self.at();
        let shown = self.shown.borrow();
        let Some((of, synth)) = &*shown else { return };
        let Some(voice) = synth.voices.get(at) else { return };
        let names: Vec<_> = (1..=synth.voices.len()).map(|n| format!("Voice {n}")).collect();
        show_choices(&self.voices, &names);
        self.voice.set_selected(at as u32);
        self.remove.set_sensitive(synth.voices.len() > 1);
        self.wave.set_selected(wave_index(voice.wave));
        let whose = format!("{of} {at}");
        self.pitch.show(&whose, &pitch_text(voice.pitch));
        self.sweep.show(&whose, &voice.sweep.map(pitch_text).unwrap_or_default());
        for (knob, key, spin) in &self.knobs {
            let value = knob.of(voice);
            key.set_visible(value.is_some());
            spin.set_visible(value.is_some());
            if let Some(value) = value {
                show_number(spin, value);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The edits that make `from`, with one voice, into `to`.
    pub(crate) fn making(to: &Synth, from: &Synth) -> Vec<SynthEdit> {
        assert_eq!(from.voices.len(), 1);
        let mut edits = vec![SynthEdit::AddVoice; to.voices.len() - 1];
        for (i, voice) in to.voices.iter().enumerate() {
            let sweep = voice.sweep.map(pitch_text).unwrap_or_default();
            let mut changes = vec![
                VoiceEdit::Wave(wave_index(voice.wave)),
                VoiceEdit::Pitch(pitch_text(voice.pitch)),
                VoiceEdit::Sweep(sweep),
            ];
            changes.extend(Knob::ALL.iter().filter_map(|k| Some(VoiceEdit::Knob(*k, k.of(voice)?))));
            edits.extend(changes.into_iter().map(|change| SynthEdit::Voice(i, change)));
        }
        edits
    }

    fn changed(synth: &Synth, change: VoiceEdit) -> Synth {
        let mut synth = synth.clone();
        edit(&mut synth, SynthEdit::Voice(0, change)).unwrap();
        synth
    }

    #[test]
    fn every_knob_sets_what_it_shows() {
        let mut voice = Voice { vibrato: Some(Vibrato { depth: 1.0, rate: 5.0 }), ..blip() };
        for knob in Knob::ALL {
            if knob == Knob::Seed {
                voice.wave = Wave::Noise;
            }
            let (min, max, step, _) = knob.range();
            let to = min + step * 4.0;
            assert!(to <= max);
            let old = Synth::voice(voice.clone());
            let new = changed(&old, VoiceEdit::Knob(knob, to));
            let shown = knob.of(&new.voices[0]).unwrap();
            assert!((shown - to).abs() < 1e-3, "{knob:?}: {shown} for {to}");
            for other in Knob::ALL.into_iter().filter(|other| *other != knob) {
                assert_eq!(other.of(&new.voices[0]), other.of(&voice), "{knob:?} leaves {other:?}");
            }
            assert_eq!(changed(&new, VoiceEdit::Knob(knob, shown)), new);
        }
        assert_eq!(Knob::Duty.of(&voice), None, "noise has none");
        assert_eq!(Knob::Seed.of(&blip()), None, "only noise has one");
    }

    #[test]
    fn neighbouring_large_seeds_are_different_seeds() {
        let old = Synth::voice(Voice { wave: Wave::Noise, seed: (1 << 24) + 1, ..blip() });
        let new = changed(&old, VoiceEdit::Knob(Knob::Seed, (1 << 24) as f64));
        assert_eq!(new.voices[0].seed, 1 << 24);
    }

    #[test]
    fn vibrato_and_filters_are_off_at_zero() {
        let old = Synth::voice(blip());
        let on = changed(&old, VoiceEdit::Knob(Knob::VibratoDepth, 0.5));
        assert_eq!(on.voices[0].vibrato, Some(Vibrato { depth: 0.5, rate: NEW_VIBRATO_RATE }));
        assert_eq!(changed(&on, VoiceEdit::Knob(Knob::VibratoDepth, 0.0)), old);
        let on = changed(&old, VoiceEdit::Knob(Knob::LowPass, 3.0));
        assert_eq!(on.voices[0].low_pass, Some(20.0), "below that there's nothing left to hear");
        assert_eq!(changed(&on, VoiceEdit::Knob(Knob::LowPass, 0.0)), old);
    }

    #[test]
    fn pitches_are_notes_or_hz() {
        let note = |n| Ok(Pitch::Note(Note(n)));
        assert_eq!((read_pitch("A4"), read_pitch(" c#5 ")), (note(69), note(73)));
        assert_eq!(read_pitch("bb3"), note(58));
        assert_eq!((read_pitch("440"), read_pitch("440.5 Hz")), (Ok(Pitch::Hz(440.0)), Ok(Pitch::Hz(440.5))));
        for bad in ["", "H4", "A", "loud", "é4"] {
            assert!(read_pitch(bad).is_err(), "{bad:?}");
        }
        for pitch in [Pitch::Hz(6000.0), Pitch::Hz(0.1 + 0.2), Pitch::Note(Note(61))] {
            assert_eq!(read_pitch(&pitch_text(pitch)), Ok(pitch));
        }
        let old = Synth::voice(blip());
        let glides = changed(&old, VoiceEdit::Sweep("e5".into()));
        assert_eq!(glides.voices[0].sweep, Some(Pitch::Note(Note(76))));
        assert_eq!(changed(&glides, VoiceEdit::Sweep(" ".into())), old);
    }

    #[test]
    fn voices_are_added_and_all_but_the_last_removed() {
        let mut synth = Synth::voice(Voice { wave: Wave::Noise, ..blip() });
        edit(&mut synth, SynthEdit::AddVoice).unwrap();
        assert_eq!(synth.voices[1], blip());
        edit(&mut synth, SynthEdit::RemoveVoice(0)).unwrap();
        assert_eq!(synth, Synth::voice(blip()));
        edit(&mut synth, SynthEdit::RemoveVoice(0)).unwrap();
        assert_eq!(synth, Synth::voice(blip()));
    }

    #[test]
    fn what_cant_be_played_is_refused() {
        let short = Envelope { attack: Time::ZERO, hold: Time::ZERO, decay: Time::from_secs(1) };
        let synth = Synth::voice(Voice { envelope: short, ..blip() });
        let fails = |change| edit(&mut synth.clone(), SynthEdit::Voice(0, change)).unwrap_err();
        assert!(fails(VoiceEdit::Knob(Knob::Decay, 0.0)).contains("last some time"));
        assert!(fails(VoiceEdit::Knob(Knob::Delay, 9.5)).contains("at most 10 s"));
        assert!(fails(VoiceEdit::Pitch("30000".into())).contains("20 kHz"));
        assert_eq!(edit(&mut synth.clone(), SynthEdit::Voice(7, VoiceEdit::Wave(0))), Ok(()));
    }
}

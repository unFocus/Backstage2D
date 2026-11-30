//! The audio thread must never allocate or free (ADR 0012, "Output"): a
//! counting allocator watches `Mixer::send`, `Mixer::render`, and the
//! device `Adapter` through
//! everything they do, voices starting, stealing, looping, fading, and
//! ending. Its own binary, so no other test allocates meanwhile.

mod common;

use backstage_audio::Message;
use backstage_core::{MusicId, Time};
use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Counting;

static WATCHING: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if WATCHING.load(Ordering::Relaxed) {
            CALLS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WATCHING.load(Ordering::Relaxed) {
            CALLS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn the_mixer_never_allocates_or_frees() {
    let mut m = mixer();
    let mut out = vec![0.0f32; 2 * 512];
    let mut adapter = backstage_audio::Adapter::new(44_100, 2);
    // Everything sent and rendered while watched.
    let script: Vec<Vec<Message>> = (0..40u64)
        .map(|t| match t {
            0 => vec![Message::StartMusic { tick: 0, id: MusicId(0), sound: LOOP }, rate(0, 0.5)],
            1 => (0..80).map(|_| play(1, VARIED)).chain([play(1, TONE), play(1, RAMP)]).collect(),
            5 => vec![rate(5, 0.0), Message::BusVolume(backstage_core::Bus::Music, 0.5)],
            9 => vec![
                rate(9, 2.0),
                Message::StopMusic { tick: 9, id: MusicId(0), fade: Time::from_ratio(1, 20) },
            ],
            20 => vec![Message::Pause],
            22 => vec![Message::Resume],
            _ => vec![],
        })
        .collect();
    WATCHING.store(true, Ordering::Relaxed);
    for (t, messages) in script.iter().enumerate() {
        m.send(Message::Frame(t as u64));
        for &message in messages {
            m.send(message);
        }
        m.render(&mut out);
        m.render(&mut out[..2 * 288]);
        adapter.fill(&mut m, 300, |_, _, _| {});
    }
    WATCHING.store(false, Ordering::Relaxed);
    assert_eq!(CALLS.load(Ordering::Relaxed), 0);
    assert_eq!(m.voices(), 0, "everything played out");
}

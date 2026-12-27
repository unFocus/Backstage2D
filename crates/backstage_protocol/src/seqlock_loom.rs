//! Runs the real `seqlock.rs` under Loom, which tries the orders the threads
//! can run in and the older values a relaxed load may still return. The stress
//! test in `frame_ring.rs` only sees what this machine's CPU happens to do.

mod atomic {
    pub use loom::sync::atomic::{AtomicU64, Ordering, fence};
}
#[expect(clippy::duplicate_mod, reason = "the same source, on Loom's atomics")]
#[path = "seqlock.rs"]
mod seqlock;

use atomic::AtomicU64;
use loom::sync::Arc;
use seqlock::WORD;
// Counted across all of Loom's runs, so not Loom's own atomics.
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

const WORDS: usize = 2;

fn frame(seq: u64) -> Vec<u8> {
    vec![seq as u8; WORDS * WORD]
}

/// A frame is overwritten while it's read. Whatever is accepted must be
/// exactly the frame published under that number.
#[test]
fn no_interleaving_accepts_a_torn_frame() {
    static ACCEPTED: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static REJECTED: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

    loom::model(|| {
        let slot = Arc::new((AtomicU64::new(0), [AtomicU64::new(0), AtomicU64::new(0)]));
        seqlock::write(&slot.0, &slot.1, 1, &frame(1));
        let writer = {
            let slot = slot.clone();
            loom::thread::spawn(move || seqlock::write(&slot.0, &slot.1, 2, &frame(2)))
        };
        for seq in [1, 2] {
            let i = seq as usize - 1;
            match seqlock::read(&slot.0, &slot.1, seq) {
                Some(pixels) => {
                    assert_eq!(pixels, frame(seq), "torn frame for seq {seq}");
                    ACCEPTED[i].fetch_add(1, Relaxed);
                }
                None => _ = REJECTED[i].fetch_add(1, Relaxed),
            }
        }
        writer.join().unwrap();
    });

    for i in 0..2 {
        let seq = i + 1;
        assert!(ACCEPTED[i].load(Relaxed) > 0, "seq {seq} was never accepted");
        assert!(REJECTED[i].load(Relaxed) > 0, "seq {seq} was never rejected");
    }
}

//! The seqlock that guards one frame slot: a sequence number and the frame's
//! pixels, both read and written while the other process may be using them.
//!
//! Pixels are copied as whole words with relaxed atomics, since a plain copy
//! of memory another process is writing is a data race. The fences order those
//! copies against the sequence number. x86 keeps that order anyway; ARM
//! doesn't.
//!
//! The atomics come from `super::atomic`, so `seqlock_loom.rs` can include
//! this same file with Loom's.

use super::atomic::{AtomicU64, Ordering, fence};

/// Bytes in one word. A frame is a whole number of them.
pub const WORD: usize = size_of::<u64>();

/// Copies `pixels` into `words` and publishes them as `value`, which must not
/// be 0: that means "being written". One writer at a time.
pub fn write(seq: &AtomicU64, words: &[AtomicU64], value: u64, pixels: &[u8]) {
    let (chunks, rest) = pixels.as_chunks::<WORD>();
    assert!(rest.is_empty() && chunks.len() == words.len(), "pixels must fill the slot");
    seq.store(0, Ordering::Relaxed);
    // A reader that sees any word stored below also sees the 0 above (or
    // something later) when it checks the number again.
    fence(Ordering::Release);
    for (word, chunk) in words.iter().zip(chunks) {
        word.store(u64::from_ne_bytes(*chunk), Ordering::Relaxed);
    }
    seq.store(value, Ordering::Release);
}

/// Copies the pixels out if they are the ones published as `value`, and still
/// were once copied.
pub fn read(seq: &AtomicU64, words: &[AtomicU64], value: u64) -> Option<Vec<u8>> {
    if seq.load(Ordering::Acquire) != value {
        return None;
    }
    let mut pixels = vec![0; words.len() * WORD];
    for (chunk, word) in pixels.as_chunks_mut::<WORD>().0.iter_mut().zip(words) {
        *chunk = word.load(Ordering::Relaxed).to_ne_bytes();
    }
    // Pairs with the fence in `write`: keeps the loads above before this one.
    fence(Ordering::Acquire);
    (seq.load(Ordering::Relaxed) == value).then_some(pixels)
}

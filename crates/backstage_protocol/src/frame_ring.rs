//! Shared-memory ring of RGBA8 frames, written by the stage and read by tools.
//!
//! Layout: `FRAME_SLOTS` slots, each a 64-byte header (an atomic sequence
//! number) followed by `stride * height` bytes of pixels, a multiple of 8.
//! The writer zeroes the sequence number while writing and publishes the real
//! one afterwards; the reader checks it before and after copying, so a slot
//! overwritten mid-read is detected and dropped instead of shown torn
//! (`seqlock.rs`).

use crate::seqlock::{self, WORD};
use memmap2::MmapRaw;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicU64;

pub const FRAME_SLOTS: u32 = 3;
const SLOT_HEADER: usize = 64;

pub struct FrameRing {
    /// Raw, so that no `&[u8]` is ever made over memory the other process may
    /// be writing.
    map: MmapRaw,
    stride: usize,
    height: usize,
}

impl FrameRing {
    /// Creates (or truncates) the backing file and maps it. Stage side.
    /// Refuses a frame that isn't a whole number of 8-byte words.
    pub fn create(path: &Path, stride: u32, height: u32) -> io::Result<Self> {
        let len = Self::file_len(stride, height)?;
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        file.set_len(len as u64)?;
        Self::map(&file, stride, height)
    }

    /// Maps an existing ring. Tools side. Refuses the sizes [`Self::create`]
    /// does.
    pub fn open(path: &Path, stride: u32, height: u32) -> io::Result<Self> {
        let len = Self::file_len(stride, height)?;
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        if file.metadata()?.len() < len as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame ring too small"));
        }
        Self::map(&file, stride, height)
    }

    /// `file` must be at least [`Self::file_len`] long.
    fn map(file: &File, stride: u32, height: u32) -> io::Result<Self> {
        Ok(Self { map: MmapRaw::map_raw(file)?, stride: stride as usize, height: height as usize })
    }

    fn file_len(stride: u32, height: u32) -> io::Result<usize> {
        let frame = stride as usize * height as usize;
        if !frame.is_multiple_of(WORD) {
            let message = format!("a frame of {stride} x {height} bytes isn't a multiple of {WORD}");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
        }
        Ok(FRAME_SLOTS as usize * (SLOT_HEADER + frame))
    }

    /// The sequence number and the pixels of `slot`.
    fn slot(&self, slot: u32) -> (&AtomicU64, &[AtomicU64]) {
        assert!(slot < FRAME_SLOTS, "slot {slot} out of range");
        let offset = slot as usize * (SLOT_HEADER + self.frame_len());
        // SAFETY: `create` and `open` made the file long enough for every
        // slot, and the mapping lives as long as `self`. Mappings are
        // page-aligned, and the header and `frame_len` are multiples of 8
        // (`file_len` checks), so every word is aligned. Both processes only
        // access these bytes atomically, through these references.
        unsafe {
            let header = self.map.as_mut_ptr().add(offset);
            let pixels = header.add(SLOT_HEADER).cast::<AtomicU64>();
            (AtomicU64::from_ptr(header.cast()), std::slice::from_raw_parts(pixels, self.frame_len() / WORD))
        }
    }

    pub fn frame_len(&self) -> usize {
        self.stride * self.height
    }

    /// Copies `pixels` (exactly [`Self::frame_len`] bytes) into `slot` and
    /// publishes it as `seq`, which must be non-zero.
    pub fn write(&mut self, slot: u32, seq: u64, pixels: &[u8]) {
        assert_ne!(seq, 0, "seq 0 means 'being written'");
        assert_eq!(pixels.len(), self.frame_len());
        let (header, words) = self.slot(slot);
        seqlock::write(header, words, seq, pixels);
    }

    /// Copies the frame in `slot` if it is still the one published as `seq`.
    pub fn read(&self, slot: u32, seq: u64) -> Option<Vec<u8>> {
        let (header, words) = self.slot(slot);
        seqlock::read(header, words, seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// A ring file removed when the test ends.
    struct TempRing(PathBuf);

    impl TempRing {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("backstage-ring-{name}-{}", std::process::id())))
        }
    }

    impl Drop for TempRing {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn write_then_read() {
        let tmp = TempRing::new("rw");
        let mut writer = FrameRing::create(&tmp.0, 8, 2).unwrap();
        let reader = FrameRing::open(&tmp.0, 8, 2).unwrap();
        writer.write(1, 7, &[42; 16]);
        assert_eq!(reader.read(1, 7).unwrap(), vec![42; 16]);
        assert!(reader.read(1, 8).is_none(), "stale seq must be rejected");
        writer.write(1, 9, &[1; 16]);
        assert!(reader.read(1, 7).is_none(), "overwritten slot must be rejected");
    }

    /// On a resize the stage unlinks its previous ring right away while the
    /// tools process may still hold its mapping; Windows allows that too once
    /// the file handles are closed after mapping.
    #[test]
    fn unlinking_while_mapped_hides_the_file_and_keeps_mappings_live() {
        let tmp = TempRing::new("unlink");
        let mut writer = FrameRing::create(&tmp.0, 8, 2).unwrap();
        let reader = FrameRing::open(&tmp.0, 8, 2).unwrap();
        std::fs::remove_file(&tmp.0).unwrap();
        assert!(!tmp.0.exists(), "unlinked ring must disappear from the directory");
        writer.write(0, 3, &[77; 16]);
        assert_eq!(reader.read(0, 3).unwrap(), vec![77; 16]);
    }

    #[test]
    fn open_rejects_a_ring_that_is_too_small() {
        let tmp = TempRing::new("small");
        FrameRing::create(&tmp.0, 8, 2).unwrap();
        assert!(FrameRing::open(&tmp.0, 8, 3).is_err());
    }

    /// Words, and the later slots' sequence numbers, would be misaligned.
    #[test]
    fn a_frame_that_is_not_whole_words_is_refused() {
        let tmp = TempRing::new("words");
        let refused = |ring: io::Result<FrameRing>| ring.err().map(|e| e.kind());
        assert_eq!(refused(FrameRing::create(&tmp.0, 4, 1)), Some(io::ErrorKind::InvalidInput));
        assert!(!tmp.0.exists(), "refused before touching the file");
        // Rows needn't be whole words, only the frame.
        FrameRing::create(&tmp.0, 4, 2).unwrap();
        assert_eq!(refused(FrameRing::open(&tmp.0, 4, 1)), Some(io::ErrorKind::InvalidInput));
        FrameRing::open(&tmp.0, 4, 2).unwrap();
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn slot_out_of_range_panics() {
        let tmp = TempRing::new("range");
        let mut ring = FrameRing::create(&tmp.0, 8, 1).unwrap();
        ring.write(FRAME_SLOTS, 1, &[0; 8]);
    }

    #[test]
    #[should_panic(expected = "seq 0")]
    fn seq_zero_panics() {
        let tmp = TempRing::new("seq0");
        let mut ring = FrameRing::create(&tmp.0, 8, 1).unwrap();
        ring.write(0, 0, &[0; 8]);
    }

    /// The writer laps the reader constantly. Every frame the reader accepts
    /// must be exactly the one published under that seq, never a mix.
    #[test]
    fn concurrent_reader_never_sees_torn_frames() {
        const STRIDE: u32 = 4096;
        const HEIGHT: u32 = 64;
        let tmp = TempRing::new("stress");
        let mut writer = FrameRing::create(&tmp.0, STRIDE, HEIGHT).unwrap();
        let reader = FrameRing::open(&tmp.0, STRIDE, HEIGHT).unwrap();
        let latest = Arc::new(AtomicU64::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let accepted_one = Arc::new(AtomicBool::new(false));

        let writer_thread = {
            let latest = latest.clone();
            let done = done.clone();
            let accepted_one = accepted_one.clone();
            std::thread::spawn(move || {
                let mut frame = vec![0u8; (STRIDE * HEIGHT) as usize];
                // On a busy machine the reader may get no turn in time to
                // accept any of the 3000: keep on until it has one.
                let deadline = Instant::now() + Duration::from_secs(10);
                for seq in 1u64.. {
                    if seq > 3000 && (accepted_one.load(Ordering::Acquire) || Instant::now() > deadline) {
                        break;
                    }
                    frame.fill(seq as u8);
                    writer.write((seq % FRAME_SLOTS as u64) as u32, seq, &frame);
                    latest.store(seq, Ordering::Release);
                }
                done.store(true, Ordering::Release);
            })
        };

        let (mut accepted, mut rejected) = (0u32, 0u32);
        while !done.load(Ordering::Acquire) {
            let seq = latest.load(Ordering::Acquire);
            if seq == 0 {
                continue;
            }
            // Reading an older seq makes collisions with the writer likely.
            let seq = seq.saturating_sub(2).max(1);
            match reader.read((seq % FRAME_SLOTS as u64) as u32, seq) {
                Some(pixels) => {
                    accepted += 1;
                    accepted_one.store(true, Ordering::Release);
                    assert!(pixels.iter().all(|&b| b == seq as u8), "torn frame for seq {seq}");
                }
                None => rejected += 1,
            }
        }
        writer_thread.join().unwrap();
        assert!(accepted > 0, "reader never accepted a frame ({rejected} rejected)");
    }
}

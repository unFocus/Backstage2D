//! A movie can't make the reader take memory its size doesn't justify. Its own
//! binary, so no other test allocates meanwhile.

use backstage_core::movie::{MovieError, read_movie};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Largest;

/// The largest single allocation so far, in bytes.
static LARGEST: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Largest {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Largest = Largest;

#[test]
fn a_tiny_movie_cant_reserve_the_largest_payload() {
    // A header that claims 256 MiB, and 8 bytes of payload.
    let mut movie = b"BS2M\x02\0\0\0".to_vec();
    movie.extend((256u32 * 1024 * 1024).to_le_bytes());
    movie.extend(8u32.to_le_bytes());
    movie.extend([0x78, 0x9c, 0, 0, 0, 0, 0, 0]);
    LARGEST.store(0, Ordering::Relaxed);
    assert!(matches!(read_movie(&movie), Err(MovieError::Corrupt(_))));
    let largest = LARGEST.load(Ordering::Relaxed);
    assert!(largest < 1024 * 1024, "{largest} bytes at once for a {}-byte movie", movie.len());
}

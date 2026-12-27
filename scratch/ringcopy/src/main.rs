//! Scratch benchmark: ways to copy a 4K frame into and out of the frame ring.
//! usage: ringcopy <dir on tmpfs> [frames per round]
//! "safe": needs no unsafe beyond what the ring already has. "ref": would need
//! new unsafe or inline assembly, or (memcpy) is a data race; for comparison.
#![allow(clippy::missing_safety_doc)]
#[cfg(target_arch = "x86_64")]
use std::arch::asm;
use std::sync::atomic::{AtomicU64, Ordering::*, fence};
use std::time::Instant;

type Words = [AtomicU64];
type W = fn(&Words, &[u8]);
type R = fn(&mut [u8], &Words);

// --- safe
fn words_w(d: &Words, s: &[u8]) {
    for (w, c) in d.iter().zip(s.as_chunks::<8>().0) { w.store(u64::from_ne_bytes(*c), Relaxed); }
}
fn words_r(d: &mut [u8], s: &Words) {
    for (c, w) in d.as_chunks_mut::<8>().0.iter_mut().zip(s) { *c = w.load(Relaxed).to_ne_bytes(); }
}
/// Eight words a turn: loads together, then stores together.
fn unroll_w(d: &Words, s: &[u8]) {
    for (w, c) in d.as_chunks::<8>().0.iter().zip(s.as_chunks::<64>().0) {
        let c = c.as_chunks::<8>().0;
        let v: [u64; 8] = std::array::from_fn(|i| u64::from_ne_bytes(c[i]));
        for i in 0..8 { w[i].store(v[i], Relaxed); }
    }
}
fn unroll_r(d: &mut [u8], s: &Words) {
    for (c, w) in d.as_chunks_mut::<64>().0.iter_mut().zip(s.as_chunks::<8>().0) {
        let v: [u64; 8] = std::array::from_fn(|i| w[i].load(Relaxed));
        for (c, v) in c.as_chunks_mut::<8>().0.iter_mut().zip(v) { *c = v.to_ne_bytes(); }
    }
}
fn par_w<const N: usize>(d: &Words, s: &[u8]) {
    let n = d.len().div_ceil(N);
    std::thread::scope(|t| {
        let mut parts = d.chunks(n).zip(s.chunks(n * 8));
        let first = parts.next().unwrap();
        for (d, s) in parts { t.spawn(move || words_w(d, s)); }
        words_w(first.0, first.1);
    });
}
fn par_r<const N: usize>(d: &mut [u8], s: &Words) {
    let n = s.len().div_ceil(N);
    std::thread::scope(|t| {
        let mut parts = d.chunks_mut(n * 8).zip(s.chunks(n));
        let first = parts.next().unwrap();
        for (d, s) in parts { t.spawn(move || words_r(d, s)); }
        words_r(first.0, first.1);
    });
}
// --- reference
fn memcpy_w(d: &Words, s: &[u8]) { unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), d.as_ptr() as *mut u8, s.len()) } }
fn memcpy_r(d: &mut [u8], s: &Words) { unsafe { std::ptr::copy_nonoverlapping(s.as_ptr() as *const u8, d.as_mut_ptr(), d.len()) } }
#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    macro_rules! pair { ($w:ident, $r:ident, $f:ident) => {
        pub fn $w(d: &Words, s: &[u8]) { unsafe { $f(d.as_ptr() as *mut u8, s.as_ptr(), s.len()) } }
        pub fn $r(d: &mut [u8], s: &Words) { unsafe { $f(d.as_mut_ptr(), s.as_ptr() as *const u8, d.len()) } }
    } }
    pair!(sse2_w, sse2_r, sse2); pair!(avx_w, avx_r, avx); pair!(nt_w, nt_r, nt); pair!(movsb_w, movsb_r, movsb);
    unsafe fn sse2(d: *mut u8, s: *const u8, n: usize) { unsafe {
        asm!("2:", "movups {a}, [{s}+{i}]", "movups {b}, [{s}+{i}+16]", "movups {c}, [{s}+{i}+32]", "movups {e}, [{s}+{i}+48]",
             "movups [{d}+{i}], {a}", "movups [{d}+{i}+16], {b}", "movups [{d}+{i}+32], {c}", "movups [{d}+{i}+48], {e}",
             "add {i}, 64", "cmp {i}, {n}", "jb 2b",
             s = in(reg) s, d = in(reg) d, n = in(reg) n, i = inout(reg) 0usize => _,
             a = out(xmm_reg) _, b = out(xmm_reg) _, c = out(xmm_reg) _, e = out(xmm_reg) _, options(nostack)) } }
    #[target_feature(enable = "avx")]
    unsafe fn avx(d: *mut u8, s: *const u8, n: usize) { unsafe {
        asm!("2:", "vmovups {a}, [{s}+{i}]", "vmovups {b}, [{s}+{i}+32]", "vmovups [{d}+{i}], {a}", "vmovups [{d}+{i}+32], {b}",
             "add {i}, 64", "cmp {i}, {n}", "jb 2b", "vzeroupper",
             s = in(reg) s, d = in(reg) d, n = in(reg) n, i = inout(reg) 0usize => _,
             a = out(ymm_reg) _, b = out(ymm_reg) _, options(nostack)) } }
    /// Stores that bypass the cache. Weakly ordered, so an sfence on both sides.
    unsafe fn nt(d: *mut u8, s: *const u8, n: usize) { unsafe {
        if d as usize % 16 != 0 { return sse2(d, s, n); }
        asm!("sfence", "2:", "movups {a}, [{s}+{i}]", "movups {b}, [{s}+{i}+16]", "movups {c}, [{s}+{i}+32]", "movups {e}, [{s}+{i}+48]",
             "movntps [{d}+{i}], {a}", "movntps [{d}+{i}+16], {b}", "movntps [{d}+{i}+32], {c}", "movntps [{d}+{i}+48], {e}",
             "add {i}, 64", "cmp {i}, {n}", "jb 2b", "sfence",
             s = in(reg) s, d = in(reg) d, n = in(reg) n, i = inout(reg) 0usize => _,
             a = out(xmm_reg) _, b = out(xmm_reg) _, c = out(xmm_reg) _, e = out(xmm_reg) _, options(nostack)) } }
    unsafe fn movsb(d: *mut u8, s: *const u8, n: usize) { unsafe {
        asm!("rep movsb", inout("rcx") n => _, inout("rsi") s => _, inout("rdi") d => _, options(nostack, preserves_flags)) } }
}

fn slot(map: &memmap2::MmapRaw, slot: usize) -> (&AtomicU64, &Words) { unsafe {
    let len = map.len() / 3 - 64;
    let p = map.as_mut_ptr().add(slot * (64 + len));
    (AtomicU64::from_ptr(p.cast()), std::slice::from_raw_parts(p.add(64).cast(), len / 8))
} }
fn ms(f: impl FnOnce()) -> f64 { let t = Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 }

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("a tmpfs directory");
    let frames: usize = args.next().map_or(40, |a| a.parse().unwrap());
    for (name, w, h, n) in [("3840x2160", 3840, 2160, frames), ("1280x720", 1280, 720, frames * 4)] { bench(&dir, name, w * 4 * h, n); }
}

fn bench(dir: &str, size: &str, len: usize, frames: usize) {
    let path = std::path::Path::new(dir).join(format!("ringcopy-{}", std::process::id()));
    let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
    f.set_len(3 * (64 + len as u64)).unwrap();
    let (wm, rm) = (memmap2::MmapRaw::map_raw(&f).unwrap(), memmap2::MmapRaw::map_raw(&f).unwrap());
    std::fs::remove_file(&path).unwrap();
    let mut px: Vec<u8> = (0..len).map(|i| (i / 7) as u8).collect();
    #[allow(unused_mut)]
    let mut v: Vec<(&str, W, R)> = vec![
        ("ref  memcpy (before PR 76)", memcpy_w, memcpy_r),
        ("now  words (PR 76)", words_w, words_r),
        ("safe words, 8 a turn", unroll_w, unroll_r),
        ("safe words, 2 threads", par_w::<2>, par_r::<2>),
        ("safe words, 3 threads", par_w::<3>, par_r::<3>),
        ("safe words, 4 threads", par_w::<4>, par_r::<4>),
    ];
    #[cfg(target_arch = "x86_64")]
    {
        v.push(("ref  sse2 asm", x86::sse2_w, x86::sse2_r));
        if is_x86_feature_detected!("avx") { v.push(("ref  avx asm", x86::avx_w, x86::avx_r)); }
        v.push(("ref  cache-bypassing asm", x86::nt_w, x86::nt_r));
        v.push(("ref  rep movsb", x86::movsb_w, x86::movsb_r));
    }
    let mut all = vec![[const { Vec::<f64>::new() }; 3]; v.len()];
    const ROUNDS: usize = 3;
    for _ in 0..ROUNDS {
        for (&(_, wc, rc), all) in v.iter().zip(&mut all) {
            let mut t = [const { Vec::new() }; 3];
            let mut keep = vec![1u8; len];
            for i in 0..frames + 6 {
                let seq = i as u64 + 1;
                px[0] = i as u8;
                let ((ws, ww), (rs, rw)) = (slot(&wm, i % 3), slot(&rm, i % 3));
                let a = ms(|| { ws.store(0, Relaxed); fence(Release); wc(ww, &px); ws.store(seq, Release); });
                let go = |out: &mut [u8]| { assert_eq!(rs.load(Acquire), seq); rc(out, rw); fence(Acquire); assert_eq!(rs.load(Relaxed), seq); };
                let mut out = Vec::new();
                let b = ms(|| { out = vec![0u8; len]; go(&mut out); });
                assert!(i > 2 || out == px);
                drop(out);
                let c = ms(|| go(&mut keep));
                if i >= 6 { for (t, x) in t.iter_mut().zip([a, b, c]) { t.push(x); } }
            }
            for (all, mut t) in all.iter_mut().zip(t) { t.sort_by(f64::total_cmp); all.push(t[t.len() / 2]); }
        }
    }
    println!("{size}, ms per frame: lowest and highest of {ROUNDS} medians of {frames}");
    println!("{:<28} {:>13} {:>13} {:>19}", "", "write", "read", "read, kept buffer");
    for ((name, ..), all) in v.iter().zip(&all) {
        let c = all.clone().map(|a| format!("{:.2}-{:.2}", a.iter().copied().fold(f64::MAX, f64::min), a.iter().copied().fold(0.0, f64::max)));
        println!("{name:<28} {:>13} {:>13} {:>19}", c[0], c[1], c[2]);
    }
}

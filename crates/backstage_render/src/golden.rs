//! Golden images for tests (the `golden` feature): render a frame on the
//! software adapter (lavapipe) and compare it with a checked-in PNG.
//!
//! `BACKSTAGE_BLESS=1` writes the actual image as the new golden instead.
//! On a mismatch, the actual image and a diff (failing pixels magenta, the
//! rest dimmed) go to `target/golden-failures/`. The renderer's own goldens
//! and the template games' replay goldens use this.

use crate::{Frame, HeadlessGpu, OFFSCREEN_FORMAT, OffscreenTarget, Renderer};
pub use image;
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// A channel may differ by this much (rasterizer rounding)…
pub const CHANNEL_TOLERANCE: u8 = 2;
/// …and at most this many pixels may exceed it. Kept small on purpose: a
/// 1px line moving is only ~100 pixels, and a percentage budget hid that.
/// Goldens come from lavapipe; after a Mesa upgrade, review the diff images
/// and re-bless.
pub const MAX_BAD_PIXELS: usize = 16;

/// The software adapter (lavapipe) that every GPU test in this process
/// shares, one at a time: hold the guard while using the GPU. Tests that each
/// made their own device, in parallel, crashed lavapipe now and then in CI
/// (a SIGSEGV in about one run in twelve). A test that needs a device of its
/// own (other features) still holds this while it uses it.
pub fn gpu() -> MutexGuard<'static, HeadlessGpu> {
    static GPU: OnceLock<Mutex<HeadlessGpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        let gpu = pollster::block_on(HeadlessGpu::software("test GPU")).expect("software adapter (lavapipe)");
        Mutex::new(gpu)
    })
    .lock()
    // A test that failed holding it leaves the GPU as good as before.
    .unwrap_or_else(PoisonError::into_inner)
}

/// Renders `frame` into a `size` image on the software adapter.
pub fn render(frame: &Frame, size: (u32, u32)) -> RgbaImage {
    let gpu = gpu();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let mut target = OffscreenTarget::new(&gpu.device, size);
    let stride = target.stride() as usize;
    let mut image = RgbaImage::new(size.0, size.1);
    target
        .render_and_read(&gpu, &mut renderer, frame, |pixels| {
            for (y, row) in pixels.chunks(stride).enumerate() {
                let row = &row[..size.0 as usize * 4];
                let start = y * size.0 as usize * 4;
                image.as_mut()[start..start + row.len()].copy_from_slice(row);
            }
        })
        .expect("rendering offscreen");
    image
}

/// Compares `actual` with `dir/name.png`, or writes it there when
/// `BACKSTAGE_BLESS=1`. Panics on a mismatch, after saving what differs.
///
/// Linux (lavapipe) enforces the tight `MAX_BAD_PIXELS` budget; non-Linux
/// hardware GPUs still diff every pixel against the lavapipe reference using a
/// loose `0.1%` budget to allow minor rasterization differences.
pub fn check(dir: &Path, name: &str, actual: &RgbaImage) {
    let golden_path = dir.join(format!("{name}.png"));
    if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
        if !cfg!(target_os = "linux") {
            panic!("golden images must be blessed on Linux (lavapipe), not {}", std::env::consts::OS);
        }
        std::fs::create_dir_all(dir).unwrap();
        actual.save(&golden_path).unwrap();
        eprintln!("blessed {}", golden_path.display());
        return;
    }
    let golden = image::open(&golden_path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with BACKSTAGE_BLESS=1 to create)", golden_path.display()))
        .to_rgba8();
    assert_eq!(golden.dimensions(), actual.dimensions(), "{name}: size changed");

    let mut diff = RgbaImage::new(actual.width(), actual.height());
    let mut bad = 0usize;
    for ((g, a), d) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let worst = g.0.iter().zip(a.0).map(|(g, a)| g.abs_diff(a)).max().unwrap();
        if worst > CHANNEL_TOLERANCE {
            bad += 1;
            *d = Rgba([255, 0, 255, 255]);
        } else {
            *d = Rgba([a[0] / 4, a[1] / 4, a[2] / 4, 255]);
        }
    }
    // Linux runs on lavapipe (the canonical software reference) and uses the
    // strict pixel budget; hardware GPUs on other platforms get 0.1%.
    let budget = max_bad_pixels(actual.width(), actual.height(), cfg!(target_os = "linux"));
    if bad > budget {
        let ratio = bad as f64 / (actual.width() * actual.height()) as f64;
        let out = failures_dir();
        actual.save(out.join(format!("{name}.actual.png"))).unwrap();
        diff.save(out.join(format!("{name}.diff.png"))).unwrap();
        panic!(
            "{name}: {bad} pixels ({:.3}%) differ (budget {budget}); see {}",
            ratio * 100.0,
            out.display()
        );
    }
}

/// Allowed differing pixels: `MAX_BAD_PIXELS` when `strict` (the canonical
/// Linux/lavapipe software reference), or 0.1% of pixels (at least
/// `MAX_BAD_PIXELS`) on hardware GPUs.
pub fn max_bad_pixels(width: u32, height: u32, strict: bool) -> usize {
    if strict { MAX_BAD_PIXELS } else { (width as usize * height as usize / 1000).max(MAX_BAD_PIXELS) }
}

/// `target/golden-failures/` at the workspace's root.
pub fn failures_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden-failures");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::{MAX_BAD_PIXELS, max_bad_pixels};

    #[test]
    fn hardware_budget_allows_zero_point_one_percent_floored_at_software_limit() {
        assert_eq!(max_bad_pixels(400, 300, true), MAX_BAD_PIXELS);
        assert_eq!(max_bad_pixels(400, 300, false), 120);
        assert_eq!(max_bad_pixels(64, 64, false), MAX_BAD_PIXELS);
    }
}

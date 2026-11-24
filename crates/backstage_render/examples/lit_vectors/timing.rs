//! GPU time per pass, from timestamp queries. Results come back a frame or
//! more late through a small ring of readback buffers, so timing never stalls
//! the frame.

use std::sync::{Arc, Mutex};

/// The passes timed, in the order they run.
pub const PASSES: [&str; 3] = ["art", "light", "final"];
const QUERIES: u32 = PASSES.len() as u32 * 2;
const BYTES: u64 = QUERIES as u64 * 8;
/// Readbacks in flight at once. When all are busy, a frame goes untimed.
const RING: usize = 3;

type Mapped = Arc<Mutex<Option<Result<(), wgpu::BufferAsyncError>>>>;

enum Slot {
    Free,
    /// Resolved into this frame's commands, not yet submitted.
    Copied,
    Mapping(Mapped),
}

pub struct Timer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    buffers: Vec<(wgpu::Buffer, Slot)>,
    /// Nanoseconds per tick.
    period: f32,
}

impl Timer {
    /// `None` when the device wasn't given `TIMESTAMP_QUERY`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("pass times"),
            ty: wgpu::QueryType::Timestamp,
            count: QUERIES,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pass times"),
            size: BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let buffers = (0..RING)
            .map(|_| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("pass times, readback"),
                    size: BYTES,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (buffer, Slot::Free)
            })
            .collect();
        Some(Self { set, resolve, buffers, period: queue.get_timestamp_period() })
    }

    /// Timestamp writes for pass `index` of `PASSES`.
    pub fn writes(&self, index: usize) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(index as u32 * 2),
            end_of_pass_write_index: Some(index as u32 * 2 + 1),
        }
    }

    /// Copies this frame's timestamps out, after the timed passes, if a
    /// readback buffer is free.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some((buffer, slot)) = self.buffers.iter_mut().find(|(_, s)| matches!(s, Slot::Free)) else {
            return;
        };
        encoder.resolve_query_set(&self.set, 0..QUERIES, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, buffer, 0, BYTES);
        *slot = Slot::Copied;
    }

    /// Starts reading back what `resolve` copied. Call after submitting.
    pub fn submitted(&mut self) {
        for (buffer, slot) in &mut self.buffers {
            if matches!(slot, Slot::Copied) {
                let done: Mapped = Arc::default();
                let report = done.clone();
                buffer.map_async(wgpu::MapMode::Read, .., move |r| {
                    *report.lock().unwrap() = Some(r);
                });
                *slot = Slot::Mapping(done);
            }
        }
    }

    /// Milliseconds per pass from the newest readback that has finished, if
    /// any. The device must be polled for readbacks to finish.
    pub fn collect(&mut self) -> Option<[f32; 3]> {
        let mut newest = None;
        for (buffer, slot) in &mut self.buffers {
            let Slot::Mapping(done) = slot else { continue };
            let Some(result) = done.lock().unwrap().take() else { continue };
            if result.is_ok() {
                let ticks: Vec<u64> = {
                    let mapped = buffer.get_mapped_range(..).expect("mapped");
                    bytemuck::cast_slice(&mapped).to_vec()
                };
                buffer.unmap();
                // Several can finish at once; any of them is recent enough.
                newest = pass_millis(&ticks, self.period).or(newest);
            }
            *slot = Slot::Free;
        }
        newest
    }
}

/// Pairs of begin and end ticks, one pair per pass, in milliseconds. `None` if
/// a pass seems to end before it begins (a reset counter, or a pass that
/// didn't run).
pub fn pass_millis(ticks: &[u64], period_ns: f32) -> Option<[f32; 3]> {
    let mut millis = [0.0; 3];
    for (i, pair) in ticks.chunks(2).take(3).enumerate() {
        let [begin, end] = pair else { return None };
        let elapsed = end.checked_sub(*begin)?;
        millis[i] = (elapsed as f64 * period_ns as f64 / 1e6) as f32;
    }
    (ticks.len() >= 6).then_some(millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_become_milliseconds_by_the_period() {
        // NVIDIA's period is 1 ns a tick, Intel's 83.33.
        let ticks = [1_000, 2_001_000, 2_001_000, 2_501_000, 3_000_000, 3_100_000];
        assert_eq!(pass_millis(&ticks, 1.0), Some([2.0, 0.5, 0.1]));
        let ms = pass_millis(&[0, 12_000, 0, 0, 0, 1], 83.333).unwrap();
        assert!((ms[0] - 1.0).abs() < 1e-3, "{ms:?}");
    }

    #[test]
    fn a_pass_ending_before_it_begins_gives_nothing() {
        assert_eq!(pass_millis(&[10, 5, 0, 1, 0, 1], 1.0), None);
        assert_eq!(pass_millis(&[0, 1, 0, 1], 1.0), None);
    }
}

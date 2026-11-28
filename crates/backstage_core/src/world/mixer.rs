//! Mixers: which animations a free-running instance is playing, since when,
//! and how strongly. Small, data-only, serializable. Every time here is on
//! the instance's own clock (`Instance::time`), never global time.

use crate::id::AnimId;
use crate::time::Time;
use serde::{Deserialize, Serialize};

/// How strongly a layer contributes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Weight {
    Fixed(f32),
    /// Linear fade from `from` to `to` over `duration` of the instance's
    /// time, starting at `start`.
    Fade {
        from: f32,
        to: f32,
        start: Time,
        duration: Time,
    },
}

impl Weight {
    pub fn at(self, now: Time) -> f32 {
        match self {
            Weight::Fixed(w) => w,
            Weight::Fade { from, to, start, duration } => {
                if duration <= Time::ZERO {
                    return to;
                }
                let u = ((now - start).flicks() as f64 / duration.flicks() as f64).clamp(0.0, 1.0);
                from + (to - from) * u as f32
            }
        }
    }

    /// True once the weight can no longer change and is zero.
    pub(crate) fn finished_at_zero(self, now: Time) -> bool {
        match self {
            Weight::Fixed(w) => w <= 0.0,
            Weight::Fade { to, start, duration, .. } => to <= 0.0 && now >= start + duration,
        }
    }
}

/// One animation playing in a mixer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub animation: AnimId,
    /// The instance's time at which this layer's clock read zero.
    pub started: Time,
    pub weight: Weight,
}

/// The animations playing on one free-running composition instance, blended
/// by weight. Later layers win ties.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Mixer {
    pub layers: Vec<Layer>,
}

impl Mixer {
    /// `anim` alone at full weight, from `now`.
    pub fn playing(anim: AnimId, now: Time) -> Self {
        Mixer { layers: vec![Layer { animation: anim, started: now, weight: Weight::Fixed(1.0) }] }
    }

    /// The mixer an instance without one behaves as: `default` at weight 1
    /// from time 0.
    pub(crate) fn implicit(default: Option<AnimId>) -> Self {
        Mixer { layers: default.map(|a| Mixer::playing(a, Time::ZERO).layers).unwrap_or_default() }
    }

    /// Fades over to `anim` across `duration`. Every other layer fades out
    /// from wherever it is. If `anim` is already a layer (say, still fading
    /// out), it fades back in without restarting.
    pub fn crossfade(&mut self, anim: AnimId, now: Time, duration: Time) {
        if duration <= Time::ZERO {
            *self = Mixer::playing(anim, now);
            return;
        }
        let mut found = false;
        for layer in &mut self.layers {
            let from = layer.weight.at(now);
            let to = if layer.animation == anim && !found {
                found = true;
                1.0
            } else {
                0.0
            };
            layer.weight = Weight::Fade { from, to, start: now, duration };
        }
        if !found {
            self.layers.push(Layer {
                animation: anim,
                started: now,
                weight: Weight::Fade { from: 0.0, to: 1.0, start: now, duration },
            });
        }
    }

    /// Drops layers that have faded out for good.
    pub fn prune(&mut self, now: Time) {
        self.layers.retain(|l| !l.weight.finished_at_zero(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: i64, d: i64) -> Time {
        Time::from_ratio(n, d)
    }

    #[test]
    fn weights_fade_linearly_and_clamp() {
        let w = Weight::Fade { from: 0.2, to: 1.0, start: s(1, 1), duration: s(1, 2) };
        assert_eq!(w.at(Time::ZERO), 0.2);
        assert_eq!(w.at(s(1, 1)), 0.2);
        assert!((w.at(s(5, 4)) - 0.6).abs() < 1e-6);
        assert_eq!(w.at(s(3, 2)), 1.0);
        assert_eq!(w.at(s(9, 1)), 1.0);
        assert_eq!(Weight::Fixed(0.3).at(s(5, 1)), 0.3);
    }
}

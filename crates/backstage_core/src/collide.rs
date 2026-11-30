//! Collision queries: circles and axis-aligned boxes, as plain values (ADR
//! 0008, "Collision"). Game code builds the shapes it cares about and asks;
//! nothing here reads the world or the art.
//!
//! - **Overlaps** are strict: shapes that only touch don't overlap, so a
//!   shape moved to a hit (left touching) is free to move away again.
//! - **Normals** point from the other shape toward the queried one: the way
//!   to push it out, or the surface it bounced off.
//! - **Sweeps are continuous.** `sweep_circle` and `sweep_aabb` test a
//!   whole motion, so nothing tunnels through a thin shape however fast it
//!   goes or however fast its clock runs. A shape that starts overlapping
//!   hits at `t = 0` when it moves further in, and not at all when it moves
//!   out.
//! - **Determinism:** only `+ - * /` and `sqrt` (both correctly rounded in
//!   IEEE 754), no trigonometry and no fused multiply-adds, and ties broken
//!   by a fixed order. The same inputs give the same bits on every platform.

use crate::geom::Vec2;
use serde::{Deserialize, Serialize};

/// An axis-aligned box, `min` to `max` in stage pixels (y down).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Aabb {
    pub min: Vec2,
    pub max: Vec2,
}

/// A circle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Circle {
    pub center: Vec2,
    pub radius: f32,
}

/// Something to collide with.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Collider {
    Circle(Circle),
    Aabb(Aabb),
}

/// How two overlapping shapes overlap: move the queried shape `depth`
/// along `normal` (a unit vector) and they only touch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub normal: Vec2,
    pub depth: f32,
}

/// Where a sweep first touches: after `t` (0..=1) of the motion, against a
/// surface facing `normal` (a unit vector).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub t: f32,
    pub normal: Vec2,
}

impl Aabb {
    /// The box spanning two corners, in either order.
    pub fn new(a: Vec2, b: Vec2) -> Self {
        Self { min: a.min(b), max: a.max(b) }
    }

    pub fn from_center(center: Vec2, half: Vec2) -> Self {
        Self::new(center - half, center + half)
    }

    pub fn center(&self) -> Vec2 {
        (self.min + self.max) * 0.5
    }

    pub fn half(&self) -> Vec2 {
        (self.max - self.min) * 0.5
    }

    /// The box grown by `by` on every side.
    pub fn expand(&self, by: Vec2) -> Self {
        Self { min: self.min - by, max: self.max + by }
    }

    /// The point in the box (edges included) closest to `p`.
    pub fn closest_point(&self, p: Vec2) -> Vec2 {
        p.clamp(self.min, self.max)
    }

    /// Whether `p` is inside or on the edge.
    pub fn contains(&self, p: Vec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    pub fn overlaps(&self, other: &Aabb) -> bool {
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }

    /// How this box overlaps `other`, pushed out along the axis of least
    /// depth (x on a tie).
    pub fn contact(&self, other: &Aabb) -> Option<Contact> {
        if !self.overlaps(other) {
            return None;
        }
        box_push_out(self.center(), other.expand(self.half()))
    }

    /// The first time this box, moved by `motion`, touches `other`.
    pub fn sweep(&self, motion: Vec2, other: &Aabb) -> Option<Hit> {
        if let Some(contact) = self.contact(other) {
            return entering(contact, motion);
        }
        if motion == Vec2::ZERO {
            return None;
        }
        let entry = slab(self.center(), motion, &other.expand(self.half()))?;
        Some(Hit { t: entry.t.max(0.0), normal: entry.normal })
    }
}

impl Circle {
    pub fn new(center: Vec2, radius: f32) -> Self {
        Self { center, radius }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        self.center.distance_squared(p) <= self.radius * self.radius
    }

    pub fn overlaps_circle(&self, other: &Circle) -> bool {
        let r = self.radius + other.radius;
        self.center.distance_squared(other.center) < r * r
    }

    pub fn overlaps_aabb(&self, other: &Aabb) -> bool {
        self.center.distance_squared(other.closest_point(self.center)) < self.radius * self.radius
    }

    pub fn overlaps(&self, other: &Collider) -> bool {
        match other {
            Collider::Circle(c) => self.overlaps_circle(c),
            Collider::Aabb(b) => self.overlaps_aabb(b),
        }
    }

    /// How this circle overlaps `other`. Concentric circles push out up
    /// (−y).
    pub fn contact_circle(&self, other: &Circle) -> Option<Contact> {
        if !self.overlaps_circle(other) {
            return None;
        }
        let apart = self.center - other.center;
        let distance = apart.length();
        let normal = if distance > 0.0 { apart / distance } else { Vec2::NEG_Y };
        Some(Contact { normal, depth: self.radius + other.radius - distance })
    }

    /// How this circle overlaps `other`. A centre inside the box pushes out
    /// through the nearest side (left, right, top, bottom on a tie).
    pub fn contact_aabb(&self, other: &Aabb) -> Option<Contact> {
        if !self.overlaps_aabb(other) {
            return None;
        }
        let apart = self.center - other.closest_point(self.center);
        let distance = apart.length();
        if distance > 0.0 {
            return Some(Contact { normal: apart / distance, depth: self.radius - distance });
        }
        box_push_out(self.center, other.expand(Vec2::splat(self.radius)))
    }

    pub fn contact(&self, other: &Collider) -> Option<Contact> {
        match other {
            Collider::Circle(c) => self.contact_circle(c),
            Collider::Aabb(b) => self.contact_aabb(b),
        }
    }

    /// The first time this circle, moved by `motion`, touches `other`.
    pub fn sweep(&self, motion: Vec2, other: &Collider) -> Option<Hit> {
        match other {
            Collider::Circle(c) => self.sweep_circle(motion, c),
            Collider::Aabb(b) => self.sweep_aabb(motion, b),
        }
    }

    pub fn sweep_circle(&self, motion: Vec2, other: &Circle) -> Option<Hit> {
        if let Some(contact) = self.contact_circle(other) {
            return entering(contact, motion);
        }
        let t = ray_circle(self.center, motion, other.center, self.radius + other.radius)?;
        let normal = (self.center + motion * t - other.center).normalize_or(Vec2::NEG_Y);
        Some(Hit { t, normal })
    }

    /// A ray from the centre against the box grown by the radius, with
    /// rounded corners.
    pub fn sweep_aabb(&self, motion: Vec2, other: &Aabb) -> Option<Hit> {
        if let Some(contact) = self.contact_aabb(other) {
            return entering(contact, motion);
        }
        if motion == Vec2::ZERO {
            return None;
        }
        let entry = slab(self.center, motion, &other.expand(Vec2::splat(self.radius)))?;
        let at = self.center + motion * entry.t.max(0.0);
        let beyond_x = at.x < other.min.x || at.x > other.max.x;
        let beyond_y = at.y < other.min.y || at.y > other.max.y;
        if !(beyond_x && beyond_y) {
            return Some(Hit { t: entry.t.max(0.0), normal: entry.normal });
        }
        // Entering the grown box by a corner: only its rounded part counts.
        // A ray that misses that quarter circle misses the shape (it would
        // have to cross the circle to reach a side).
        let corner = Vec2::new(
            if at.x < other.min.x { other.min.x } else { other.max.x },
            if at.y < other.min.y { other.min.y } else { other.max.y },
        );
        let t = ray_circle(self.center, motion, corner, self.radius)?;
        let normal = (self.center + motion * t - corner).normalize_or(entry.normal);
        Some(Hit { t, normal })
    }
}

impl Collider {
    pub fn aabb(min: Vec2, max: Vec2) -> Self {
        Collider::Aabb(Aabb::new(min, max))
    }

    pub fn circle(center: Vec2, radius: f32) -> Self {
        Collider::Circle(Circle::new(center, radius))
    }
}

/// The first collider `circle` touches when moved by `motion`, with its key:
/// the earliest hit, and the first in iteration order on a tie.
pub fn first_hit<K>(
    circle: Circle,
    motion: Vec2,
    colliders: impl IntoIterator<Item = (K, Collider)>,
) -> Option<(K, Hit)> {
    let mut best: Option<(K, Hit)> = None;
    for (key, collider) in colliders {
        if let Some(hit) = circle.sweep(motion, &collider)
            && best.as_ref().is_none_or(|(_, b)| hit.t < b.t)
        {
            best = Some((key, hit));
        }
    }
    best
}

/// `v` reflected off a surface facing `normal` (a unit vector).
pub fn reflect(v: Vec2, normal: Vec2) -> Vec2 {
    v - normal * (2.0 * v.dot(normal))
}

/// A hit at once if the motion goes deeper into an overlap, else none.
fn entering(contact: Contact, motion: Vec2) -> Option<Hit> {
    (motion.dot(contact.normal) < 0.0).then_some(Hit { t: 0.0, normal: contact.normal })
}

/// Pushes `p`, inside `grown`, out through the nearest side: left, right,
/// top, bottom on a tie.
fn box_push_out(p: Vec2, grown: Aabb) -> Option<Contact> {
    let sides = [
        (p.x - grown.min.x, Vec2::NEG_X),
        (grown.max.x - p.x, Vec2::X),
        (p.y - grown.min.y, Vec2::NEG_Y),
        (grown.max.y - p.y, Vec2::Y),
    ];
    let mut best = sides[0];
    for side in &sides[1..] {
        if side.0 < best.0 {
            best = *side;
        }
    }
    Some(Contact { normal: best.1, depth: best.0 })
}

/// Where the ray `from + motion * t` enters `aabb` within `t <= 1`, and
/// through which side. `t` may be negative when `from` is already inside.
/// Grazing a side, or leaving at `t <= 0`, is no hit. On an exact corner
/// the y side wins (landing on a top beats hitting a wall).
fn slab(from: Vec2, motion: Vec2, aabb: &Aabb) -> Option<Hit> {
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    let mut normal = Vec2::ZERO;
    for axis in 0..2 {
        let (p, d, lo, hi) = (from[axis], motion[axis], aabb.min[axis], aabb.max[axis]);
        if d == 0.0 {
            if p <= lo || p >= hi {
                return None;
            }
            continue;
        }
        let (near, far) = if d > 0.0 { ((lo - p) / d, (hi - p) / d) } else { ((hi - p) / d, (lo - p) / d) };
        if near > enter || (axis == 1 && near == enter) {
            enter = near;
            normal = Vec2::ZERO;
            normal[axis] = if d > 0.0 { -1.0 } else { 1.0 };
        }
        exit = exit.min(far);
    }
    (enter < exit && exit > 0.0 && enter <= 1.0).then_some(Hit { t: enter, normal })
}

/// The first `t` in 0..=1 at which `from + motion * t` is `radius` from
/// `center`, coming from outside. None when moving away or missing.
fn ray_circle(from: Vec2, motion: Vec2, center: Vec2, radius: f32) -> Option<f32> {
    let m = from - center;
    let a = motion.dot(motion);
    let b = m.dot(motion);
    let c = m.dot(m) - radius * radius;
    if a == 0.0 || b >= 0.0 {
        return None;
    }
    let discriminant = b * b - a * c;
    if discriminant <= 0.0 {
        return None;
    }
    let t = (-b - discriminant.sqrt()) / a;
    (t <= 1.0).then_some(t.max(0.0))
}

#[cfg(test)]
mod tests;

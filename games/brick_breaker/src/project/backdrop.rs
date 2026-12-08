//! The backdrop: a woven plait, made in code, that the ball's light rakes
//! across, with a few self-lit fibres that flare when a tech brick breaks.
//!
//! A weave is a checkerboard of crossings ([`horizontal_over`]), so one
//! tile of 2 × 2 cells holds a whole period: the `Weave tile` composition,
//! instanced in a grid inside the `weave` group. Turned 45°, square strands
//! make a Celtic plait (unturned, a basketweave). An under strand is cut
//! short either side of its crossing, the knotwork gap, and the tile's
//! relief raises each piece, so the gaps read as one strand passing under
//! another.
//!
//! Fibres are thin emissive lines along a few strands, picked from a seed
//! ([`fibre_strands`]) when the project is built, and dashed where their
//! strand is visible. They come in two groups, each its own composition
//! (`Fibres A`, `Fibres B`), drawn white: a scene places the weave and both
//! groups, turned by [`TURN`] about the stage's middle, and tints each, which
//! is how a level colours its threads. Each group's clips (`idle`, the
//! default, and `surge`) brighten it past white, where it glows.

use super::*;

/// A cell of the weave, in its units: one crossing each.
pub const CELL: f32 = 30.0;
/// Tiles across and down the weave (each 2 × 2 cells), enough to cover the
/// stage's diagonal when turned.
pub const TILES: usize = 12;
/// Cells across and down the whole weave.
pub const CELLS: usize = 2 * TILES;
/// How far an under strand stops short of its crossing, each side.
pub const GAP: f32 = 9.0;
/// How far the weave is turned, in degrees.
pub const TURN: f32 = 45.0;
/// The fibres at rest breathe between these (times their emission, below
/// the glow's threshold), out of step; a surge flares them far past it.
pub const IDLE_LOW: f32 = 0.15;
pub const IDLE_HIGH: f32 = 0.3;
/// Picks the fibres.
pub const SEED: u64 = 0x6b6e_6f74;

const EDGE: u32 = 0x0b0c10;
const BODY: u32 = 0x34363c;
const EDGE_WIDTH: f32 = 13.0;
const BODY_WIDTH: f32 = 9.0;

/// The fibre groups' compositions and their `idle` and `surge` clips.
pub const FIBRES: [(CompId, AnimId, AnimId); 2] =
    [(FIBRES_A, FIBRES_A_IDLE, FIBRES_A_SURGE), (FIBRES_B, FIBRES_B_IDLE, FIBRES_B_SURGE)];

/// At the crossing of column `i` and row `j`, whether the horizontal
/// strand goes over. Along any strand, over and under alternate.
pub fn horizontal_over(i: usize, j: usize) -> bool {
    (i + j).is_multiple_of(2)
}

/// A strand, horizontal (a row) or vertical (a column), by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strand {
    pub horizontal: bool,
    pub index: usize,
}

/// Stretches along a strand, `(from, to)`.
pub type Stretches = Vec<(f32, f32)>;

/// The stretches of `strand`, in a weave of `cells` cells whose crossings
/// sit at `first + n × CELL`, where it shows: from `from` to `to` along it,
/// cut short around the crossings where it goes under.
pub fn visible(strand: Strand, cells: usize, first: f32, from: f32, to: f32) -> Stretches {
    let mut pieces = Vec::new();
    let mut start = from;
    for n in 0..cells {
        let over = if strand.horizontal {
            horizontal_over(n, strand.index)
        } else {
            !horizontal_over(strand.index, n)
        };
        if !over {
            let at = first + n as f32 * CELL;
            pieces.push((start, at - GAP));
            start = at + GAP;
        }
    }
    pieces.push((start, to));
    pieces
}

/// A strand's line in the weave: `along` units along it, at `across`.
fn point(strand: Strand, along: f32, across: f32) -> Vec2 {
    if strand.horizontal { Vec2::new(along, across) } else { Vec2::new(across, along) }
}

/// The tile's strands: two rows and two columns, with where each shows,
/// in the tile's own space (centred, crossings at ±CELL / 2).
pub fn tile_pieces() -> Vec<(Strand, f32, Stretches)> {
    let half = CELL;
    let first = -CELL / 2.0;
    let mut strands = Vec::new();
    for horizontal in [true, false] {
        for index in 0..2 {
            let strand = Strand { horizontal, index };
            let across = first + index as f32 * CELL;
            strands.push((strand, across, visible(strand, 2, first, -half, half)));
        }
    }
    strands
}

/// The weave tile: each strand's pieces as a dark edge under a lighter
/// body, raised in relief.
pub fn tile() -> Composition {
    let mut shape = Shape::default();
    let mut relief = Vec::new();
    for layer in [(EDGE, EDGE_WIDTH), (BODY, BODY_WIDTH)] {
        for (strand, across, pieces) in tile_pieces() {
            for &(from, to) in &pieces {
                let path = vec![
                    PathCmd::MoveTo(point(strand, from, across)),
                    PathCmd::LineTo(point(strand, to, across)),
                ];
                let mut stroke = Stroke::solid(rgb(layer.0), layer.1);
                stroke.cap = backstage_core::LineCap::Butt;
                shape.paths.push(StyledPath::new(path, None, Some(stroke)));
                if layer.0 == EDGE {
                    relief.push(ReliefLayer::Line {
                        points: vec![point(strand, from, across), point(strand, to, across)],
                        width: 5.0,
                        amount: 3.5,
                    });
                }
            }
        }
    }
    shape.relief = relief;
    let id = node(WEAVE_TILE, 1);
    composition(WEAVE_TILE, "Weave tile", vec![(id, Node::new("strands", NodeKind::Shape(shape)))], vec![id])
}

/// The strands carrying fibres, for each group of [`FIBRES`], picked by `seed`
/// from those that cross the stage's middle, none twice.
pub fn fibre_strands(seed: u64) -> [Vec<Strand>; 2] {
    let mut candidates = Vec::new();
    for horizontal in [true, false] {
        for index in 5..CELLS - 5 {
            candidates.push(Strand { horizontal, index });
        }
    }
    // A Fisher–Yates shuffle.
    let mut state = seed;
    for n in (1..candidates.len()).rev() {
        let pick = splitmix(&mut state) % (n as u64 + 1);
        candidates.swap(n, pick as usize);
    }
    [candidates[0..3].to_vec(), candidates[3..6].to_vec()]
}

/// Where the whole weave's crossings start, and its ends, in the `weave`
/// group's space (centred on the stage's middle).
fn weave_first() -> f32 {
    -(CELLS as f32) * CELL / 2.0 + CELL / 2.0
}

/// A fibre along `strand`: a thin line where the strand shows.
pub fn fibre(strand: Strand, rgb_: u32) -> Shape {
    let first = weave_first();
    let end = CELLS as f32 * CELL / 2.0;
    let across = first + strand.index as f32 * CELL;
    let mut path = Vec::new();
    for (from, to) in visible(strand, CELLS, first, -end, end) {
        path.push(PathCmd::MoveTo(point(strand, from + 2.0, across)));
        path.push(PathCmd::LineTo(point(strand, to - 2.0, across)));
    }
    let mut stroke = Stroke::solid(rgb(rgb_), 2.5);
    stroke.cap = backstage_core::LineCap::Round;
    Shape { paths: vec![StyledPath::new(path, None, Some(stroke)).with_material(FIBRE)], relief: Vec::new() }
}

/// The weave: the tile in a grid, centred on its origin, unturned (a scene
/// turns it).
pub fn weave() -> Composition {
    let mut nodes = Vec::new();
    let mut tiles = Vec::new();
    let half = TILES as f32 * 2.0 * CELL / 2.0 - CELL;
    for ty in 0..TILES {
        for tx in 0..TILES {
            let id = node(WEAVE, 0x100 + (ty * TILES + tx) as u64);
            let at = Vec2::new(tx as f32 * 2.0 * CELL - half, ty as f32 * 2.0 * CELL - half);
            nodes.push((id, instance(format!("tile {tx}-{ty}"), WEAVE_TILE, None, Props::at(at.x, at.y))));
            tiles.push(id);
        }
    }
    composition(WEAVE, "Weave", nodes, tiles)
}

/// Fibre group `g` (0 or 1, of [`FIBRES`]): white fibres along its strands,
/// in the weave's space, in a `fibres` group its clips brighten. The two
/// groups breathe out of step at rest, and flare on a surge.
pub fn fibres(g: usize) -> Composition {
    let (comp, idle_id, surge_id) = FIBRES[g];
    let mut nodes = Vec::new();
    let mut lines = Vec::new();
    for (k, strand) in fibre_strands(SEED)[g].iter().enumerate() {
        let id = node(comp, 0x400 + k as u64);
        let line = if strand.horizontal { "row" } else { "column" };
        let label = format!("fibre {line} {}", strand.index);
        nodes.push((id, Node::new(label, NodeKind::Shape(fibre(*strand, 0xffffff)))));
        lines.push(id);
    }
    let group = node(comp, 2);
    nodes.push((group, Node::new("fibres", NodeKind::Group).with_children(lines)));
    let name = ["Fibres A", "Fibres B"][g];
    let mut c = composition(comp, name, nodes, vec![group]);

    let ease = Ease::Preset(EasePreset::EaseInOut);
    let rgba = |at: Time, v: f32, ease| Keyframe::new(at, Value::Rgba([v, v, v, 1.0]), ease);
    let track = |keys| Track { node: group, property: Property::ColorMultiply, keys };
    let (from, to) = if g == 0 { (IDLE_LOW, IDLE_HIGH) } else { (IDLE_HIGH, IDLE_LOW) };
    let mut idle = Animation::new("idle", Time::from_secs(4), LoopMode::PingPong);
    idle.tracks.push(track(vec![rgba(Time::ZERO, from, ease), rgba(Time::from_secs(4), to, ease)]));
    let mut surge = Animation::new("surge", SURGE_LENGTH, LoopMode::Once);
    let peak = Time::from_ratio(2, 25);
    let out = Ease::Preset(EasePreset::EaseOut);
    let (top, rest) = [(2.4, IDLE_LOW), (2.0, IDLE_HIGH)][g];
    surge.tracks.push(track(vec![
        rgba(Time::ZERO, IDLE_HIGH, out),
        rgba(peak, top, ease),
        rgba(SURGE_LENGTH, rest, ease),
    ]));
    c.animations.insert(idle_id, idle);
    c.animations.insert(surge_id, surge);
    c.default_animation = Some(idle_id);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn along_any_strand_over_and_under_alternate() {
        for j in 0..CELLS {
            for i in 1..CELLS {
                assert_ne!(horizontal_over(i, j), horizontal_over(i - 1, j), "row {j}");
                assert_ne!(horizontal_over(j, i), horizontal_over(j, i - 1), "column {j}");
            }
        }
    }

    /// At each of the tile's crossings, the strand that goes over runs
    /// through, and the other is cut short either side.
    #[test]
    fn the_tile_gaps_the_strand_that_goes_under() {
        let pieces = tile_pieces();
        let runs_through = |strand: Strand, at: f32| {
            let (_, _, p) = pieces.iter().find(|(s, _, _)| *s == strand).unwrap();
            p.iter().any(|&(from, to)| from < at - GAP && to > at + GAP)
        };
        for i in 0..2 {
            for j in 0..2 {
                let (x, y) = (-CELL / 2.0 + i as f32 * CELL, -CELL / 2.0 + j as f32 * CELL);
                let row = runs_through(Strand { horizontal: true, index: j }, x);
                let column = runs_through(Strand { horizontal: false, index: i }, y);
                assert_eq!((row, column), (horizontal_over(i, j), !horizontal_over(i, j)), "({i}, {j})");
            }
        }
    }

    /// A tile is a whole period: two cells on, the rule repeats, so tiles
    /// side by side carry the weave on.
    #[test]
    fn the_tile_repeats_every_two_cells() {
        for i in 0..CELLS - 2 {
            for j in 0..CELLS - 2 {
                assert_eq!(horizontal_over(i, j), horizontal_over(i + 2, j));
                assert_eq!(horizontal_over(i, j), horizontal_over(i, j + 2));
            }
        }
        // And the pieces meet the tile's edges, to join the next tile's.
        for (_, _, pieces) in tile_pieces() {
            assert_eq!((pieces[0].0, pieces.last().unwrap().1), (-CELL, CELL));
        }
    }

    #[test]
    fn the_seed_picks_distinct_middle_strands_the_same_every_time() {
        let picks = fibre_strands(SEED);
        assert_eq!(picks, fibre_strands(SEED));
        assert_ne!(picks, fibre_strands(SEED + 1), "another seed, another pick");
        let all: Vec<Strand> = picks.iter().flatten().copied().collect();
        assert_eq!(all.len(), 6);
        for (n, s) in all.iter().enumerate() {
            assert!((5..CELLS - 5).contains(&s.index), "{s:?}");
            assert!(!all[..n].contains(s), "{s:?} twice");
        }
    }

    /// A fibre's dashes lie on its strand, and none crosses a crossing
    /// where the strand goes under.
    #[test]
    fn fibres_follow_their_strand_and_stop_where_it_goes_under() {
        let first = weave_first();
        for strand in fibre_strands(SEED).into_iter().flatten() {
            let shape = fibre(strand, 0xffffff);
            let across = first + strand.index as f32 * CELL;
            let ends: Vec<Vec2> = shape.paths[0]
                .path
                .iter()
                .filter_map(|c| match *c {
                    PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(p),
                    _ => None,
                })
                .collect();
            for pair in ends.chunks(2) {
                let (a, b) = if strand.horizontal { (pair[0].x, pair[1].x) } else { (pair[0].y, pair[1].y) };
                let on = |p: Vec2| if strand.horizontal { p.y } else { p.x };
                assert_eq!((on(pair[0]), on(pair[1])), (across, across), "{strand:?}");
                for n in 0..CELLS {
                    let under = if strand.horizontal {
                        !horizontal_over(n, strand.index)
                    } else {
                        horizontal_over(strand.index, n)
                    };
                    let at = first + n as f32 * CELL;
                    assert!(!(under && a < at && b > at), "{strand:?} crosses over at {at} where it's under");
                }
            }
        }
    }

    #[test]
    fn each_fibre_group_idles_by_default_and_can_surge() {
        for (g, (comp, idle, surge)) in FIBRES.into_iter().enumerate() {
            let c = fibres(g);
            assert_eq!(c.id, comp);
            assert_eq!(c.default_animation, Some(idle));
            assert_eq!(c.animation_named("idle"), Some(idle));
            assert_eq!(c.animation_named("surge"), Some(surge));
            assert_eq!(c.animations[&surge].duration, SURGE_LENGTH);
            let group = c.node_named("fibres").unwrap();
            assert_eq!(c.nodes[&group].children.len(), 3, "group {g}");
        }
    }

    /// The fibres are drawn white: the scene's tint is their colour.
    #[test]
    fn the_fibres_are_white_for_the_scene_to_tint() {
        for g in 0..2 {
            for node in fibres(g).nodes.values() {
                if let NodeKind::Shape(shape) = &node.kind {
                    let stroke = shape.paths[0].stroke.as_ref().unwrap();
                    assert_eq!(stroke.paint, Paint::Solid(Color::WHITE), "{}", node.name);
                }
            }
        }
    }
}

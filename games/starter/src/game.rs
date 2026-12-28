//! The game's code. The editor makes what's on the stage; this decides what
//! happens there. `cx` is the engine: the instances on the stage, input,
//! clocks, sounds, and scenes.

use backstage_core::{Cx, Game};
use serde::{Deserialize, Serialize};

/// What the game keeps track of: a score, lives, handles to instances. It's
/// plain data, so that a game can be recorded and replayed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MyGame {}

impl Game for MyGame {
    /// Once, when the game starts.
    fn start(&mut self, _cx: &mut Cx) {}

    /// Each time a scene starts, with its instances already there.
    fn scene_started(&mut self, _cx: &mut Cx) {}

    /// Many times a second, always the same time apart (`cx.dt()`).
    ///
    /// For example, this moves the instance named `ball` to the right at 100
    /// pixels a second (it needs `use backstage_core::Property;`, and `cx`
    /// for `_cx`):
    ///
    /// ```ignore
    /// if let Some(ball) = cx.find("ball") {
    ///     let x = cx.number(ball, Property::X).unwrap_or(0.0);
    ///     cx.set_number(ball, Property::X, x + 100.0 * cx.dt().as_secs_f64() as f32);
    /// }
    /// ```
    fn tick(&mut self, _cx: &mut Cx) {}
}

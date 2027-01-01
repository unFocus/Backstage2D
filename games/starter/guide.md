# Writing this game's code

This folder is a [Backstage2D](https://github.com/unFocus/Backstage2D) project
and a Rust crate. The art, scenes, animations, and sounds are made in the
Backstage2D editor. The code in `src/` decides what happens.

- `src/game.rs`: the game. Start here, and add modules as it grows. It's
  ordinary Rust, and other crates are fine.
- `src/main.rs`: starts the player with the game.
- `NAMES.md`: every name code can use (scenes, instances, animations, actions,
  clocks, sounds). The editor writes it on each save. Read it before writing
  code, and again when the project changed. A name that isn't there does
  nothing.
- `project.ron`, `compositions/`, `assets/`: the editor's. Read them for positions
  and sizes, but don't edit them: the editor doesn't notice, and its next save
  replaces them. If the game needs something that isn't on the stage, ask for
  it to be made in the editor, if the editor can.

Scenes and the transitions between them, input actions, clocks, sound effects,
and songs are made with the + in the editor's Library; ask for those the game
needs.

## Building and running

```sh
cargo check                       # does it compile?
cargo test
cargo run                         # play the project as last saved
cargo run -- --frames 120         # the same, and quit after 120 frames
cargo run -- --record play.ron    # record the input; --replay play.ron plays it
```

Play in the editor (Ctrl+Enter) builds and runs the same code, with unsaved
edits. `eprintln!` shows in the terminal.

Publish in the editor (Shift+F12) makes a folder to give to players: the
program, built with `--release`, and `game.bs2m`, the project it plays. The
project's folder isn't there then, so a file the code needs while it runs has
to be built in, with `include_str!` or `include_bytes!`.

The game runs only on the kind of system it was published on, and needs two
things from a player's machine that Publish doesn't check. On Windows, that's
Microsoft's Visual C++ runtime (the "x64 Redistributable"), which not every PC
has: an installer for the game should install it. On Linux, it's a glibc at
least as new as the one it was built with (`ldd --version`), so publish on the
oldest distribution it should run on.

The engine is the crate `backstage_core`. `cargo doc --no-deps -p backstage_core`
builds its reference: `Cx` has everything below.

## The game and its hooks

A game is a struct that implements `Game`. The engine calls `start` once,
`scene_started` each time a scene is entered (the first one too), and `tick`
at a fixed rate (`NAMES.md` says how often), whatever the screen's.

- **Keep all state in the struct, as plain data.** It has to be `Clone`,
  `Serialize`, and `Deserialize`, so that games can be recorded and replayed. No
  statics, files, threads, or real time.
- **The same input must give the same game.** For random numbers, keep a small
  generator in the struct, with a fixed seed.
- **To wait, keep a timer** in the struct and count it down in `tick`.
- **An instance is known by its `Handle`,** which is `Copy` and can be kept. A
  scene change or `cx.despawn` makes its handles stale: calls with one do
  nothing and return `false` or `None`. So find instances in `scene_started`.
- **Calls that take a name return `false` or `None` when there's no such
  thing.** Check that while developing, or a typo goes unnoticed.

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MyGame {
    ball: Option<Handle>,
    velocity: Vec2,
}

impl Game for MyGame {
    fn scene_started(&mut self, cx: &mut Cx) {
        self.ball = cx.find("ball");
        self.velocity = Vec2::new(200.0, 0.0);
        if self.ball.is_none() {
            eprintln!("no instance named \"ball\" in {:?}", cx.scene());
        }
    }

    fn tick(&mut self, cx: &mut Cx) {
        let Some(ball) = self.ball else { return };
        let dt = cx.dt().as_secs_f64() as f32;
        let x = cx.number(ball, Property::X).unwrap_or(0.0);
        let y = cx.number(ball, Property::Y).unwrap_or(0.0);
        cx.set_position(ball, x + self.velocity.x * dt, y + self.velocity.y * dt);
    }
}
```

## Instances

`cx.find("hud/score")` finds an instance by its path of names from the scene;
`cx.find_in(handle, "score")` starts at another instance, and `cx.root()` is the
scene's own. Names used twice in a composition find only the first.

To inspect instances laid out in the editor without naming each one:

- `cx.children(handle)` returns the live child instances of `handle` in stacking
  order.
- `cx.children_in(handle, "bricks")` returns the live child instances inside a
  named group.
- `cx.name(handle)` returns the instance's placement name.
- `cx.composition_name(handle)` returns the name of the instance's composition
  (for example `"glass"` or `"stone"`).
- `cx.tags(handle)` and `cx.has_tag(handle, "wide")` read the string tags set on
  the node in the editor (listed in `NAMES.md`).

```rust
    fn scene_started(&mut self, cx: &mut Cx) {
        let Some(root) = cx.root() else { return };
        for brick in cx.children_in(root, "bricks") {
            let kind = cx.composition_name(brick).unwrap_or("");
            let wide = cx.has_tag(brick, "wide");
            let x = cx.number(brick, Property::X).unwrap_or(0.0);
            let y = cx.number(brick, Property::Y).unwrap_or(0.0);
            self.bricks.push((brick, kind.to_owned(), wide, x, y));
        }
    }
```

Positions are in pixels, with y down, measured in what holds the instance: its
composition, or the group it's in there, which may itself be moved, turned, or
scaled. `NAMES.md` says which instances are in groups. To move one by stage
positions, have it taken out of its group. Rotation is in degrees. What code sets stays, over any animation, until
`cx.clear` (or `cx.clear_node`, `cx.clear_text`) gives it back.

```rust
fn hide(cx: &mut Cx, handle: Handle) {
    cx.set(handle, Property::Visible, Value::Bool(false));
}

fn show_at(cx: &mut Cx, handle: Handle, x: f32, y: f32) {
    cx.set(handle, Property::Visible, Value::Bool(true));
    cx.set_position(handle, x, y);
    // It jumped there: don't draw it sliding over.
    cx.snap(handle);
}
```

- `cx.set_number` sets one number (`X`, `Y`, `Rotation`, `ScaleX`, `Opacity`, …);
  `cx.get` and `cx.number` read what code set, or else where it was placed.
  They don't see animation, so let code or an animation move a thing, not both.
- `cx.set_node(handle, "flame", …)` sets a property of a shape or group inside an
  instance, and `cx.set_text(handle, "score", "120")` changes a text there.
- For things that come and go (bullets, drops, broken bricks), place as many as
  are ever needed at once in the editor, and show and hide them.
- **Don't use `cx.despawn` to take something off the screen.** It ends the
  instance's own state (its animations and what's inside it), but the editor's
  placement stays and is still drawn, as it was placed. `cx.spawn(parent, "name")`
  starts it afresh there, with a new handle; what code set on the placement, like
  its position, still holds. `cx.exists` says whether a handle is still good.

## Animations

`cx.play(handle, "break")` plays an animation of the instance's composition from
its start. `cx.crossfade(handle, "run", time)` blends into it. `cx.set_rate` makes an
instance slower or faster.

None of them changes what's drawn for an instance that plays in step with what
holds it, though they return `true`. `NAMES.md` marks those "in step". To play
animations on one from code, have its Timing in Properties set to "On its own".

## Input

If `NAMES.md` lists actions, ask for them by name: `cx.held("left")` while it's
down, `cx.pressed("jump")` on the tick it goes down, and `cx.released("jump")` on
the tick it comes up. Without them, read keys (`backstage_core::input::Key`; the
`Key` in `backstage_core` itself is an animation's) and the pointer, which is in
stage pixels:

```rust
/// Left is -1, right 1, and both or neither 0.
fn steering(cx: &Cx) -> f32 {
    let held = |key| f32::from(cx.input().key_held(key));
    held(Key::ArrowRight) - held(Key::ArrowLeft)
}

/// Whether the space bar or the pointer's button went down on this tick.
fn fired(cx: &Cx) -> bool {
    let pressed = &cx.input().pressed;
    pressed.contains(&Binding::Key(Key::Space))
        || pressed.contains(&Binding::Pointer(PointerButton::Primary))
}

fn follow_pointer(cx: &mut Cx, paddle: Handle) {
    if let Some(pointer) = cx.input().pointer() {
        cx.set_number(paddle, Property::X, pointer.x);
    }
}
```

## Time

`cx.dt()` is how long a tick is, and `cx.ticks()` how many there have been. Times
are exact: `Time::from_secs(2)`, `Time::from_ratio(1, 2)`.

Clocks let part of the game slow down or stop while the rest goes on. Move
things that belong to a clock by its time, not by `cx.dt()`:

```rust
fn fall(cx: &mut Cx, drop: Handle, speed: f32) {
    let dt = cx.clock_dt("play").unwrap_or(Time::ZERO).as_secs_f64() as f32;
    let y = cx.number(drop, Property::Y).unwrap_or(0.0);
    cx.set_number(drop, Property::Y, y + speed * dt);
}

fn big_hit(cx: &mut Cx) {
    cx.hit_stop("play", Time::from_ratio(1, 10));
    cx.shake(6.0, Time::from_ratio(3, 10));
}

fn slow_motion(cx: &mut Cx) {
    let half = Rate::new(1, 2).unwrap();
    cx.ramp_clock_rate("play", half, Time::from_ratio(1, 4));
}
```

`cx.set_clock_rate` changes a clock's speed at once (`Rate::ONE` is normal), and
`cx.pause_clock` and `cx.resume_clock` are for a pause.

## Scenes

`cx.scene()` is the current scene's name. `cx.go_to("Over")` changes it at once,
and what's in the old scene is gone; what the game keeps in its struct stays.
Better, if the project has a transition for it, is `cx.raise("lost")`, which leaves
the choice of scene to the editor. `NAMES.md` lists the events it listens for.

## Sound and camera

- `cx.play_sound("hit")` plays a sound once. `cx.play_music("theme")` returns a
  handle to keep, for `cx.music_playing` and `cx.stop_music(music, fade)`. Music
  goes on across scenes.
- `cx.set_camera(x, y)` draws that point of the scene at the stage's top left, and
  `cx.snap_camera()` cuts there instead of sliding. `cx.shake` shakes the view in
  real time, `cx.shake_on` on a clock.

## Collision

The engine has the geometry (`backstage_core::collide`), and the game says what
hits what. Sweep a moving thing along its whole motion, so that it can't pass
through a thin wall: move to the hit, turn, and sweep what's left, a few times at
most.

```rust
/// Moves `ball` for `dt` seconds, bouncing off `walls`.
fn bounce(ball: &mut Circle, velocity: &mut Vec2, walls: &[Collider], dt: f32) {
    let mut left = dt;
    for _ in 0..4 {
        let motion = *velocity * left;
        let Some((_, hit)) = first_hit(*ball, motion, walls.iter().copied().enumerate()) else {
            ball.center += motion;
            return;
        };
        ball.center += motion * hit.t;
        *velocity = reflect(*velocity, hit.normal);
        left *= 1.0 - hit.t;
    }
}
```

## Testing

A test can play the saved project without a window:

```rust
#[test]
fn the_ball_moves() {
    let project = backstage_core::load(env!("CARGO_MANIFEST_DIR").as_ref()).unwrap();
    let mut game = MyGame::default();
    let mut world = backstage_core::game::start(&project, &mut game);
    let ball = game.ball.unwrap();
    let x = |world: &mut World| {
        Cx::new(&project, world, &InputFrame::default()).number(ball, Property::X).unwrap()
    };
    let before = x(&mut world);
    for _ in 0..60 {
        step(&project, &mut world, &mut game, &InputFrame::default());
    }
    assert!(x(&mut world) > before);
}
```

To press keys in a test, fill in an `InputFrame`'s `pressed` and `held`.

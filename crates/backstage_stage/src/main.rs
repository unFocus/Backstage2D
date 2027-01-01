//! Stage process: the editing engine. Renders offscreen with wgpu and streams
//! frames to the tools process, through a shared-memory ring or in textures
//! that both open (`target.rs`).
//!
//! Started by `backstage_tools` as `backstage_stage --connect <addr>`, with
//! the link's token in the environment ([`backstage_protocol::link`]). To
//! share textures it also needs `--share-frames`, with one end of
//! `backstage_protocol::fds::pair` as its standard input on Linux, or an
//! inherited Mach send right (`backstage_protocol::mach_ports`) on macOS. Exits
//! when the connection closes, so it never outlives its tools process. The
//! document arrives with `Load`; the stage is its only writer (see
//! [`DocumentHost`]). See `docs/adr/0002-stage-process-isolation.md`.

#![forbid(unsafe_code)]

mod draw;
mod grid_paint;
mod handles;
mod listen;
mod pen;
mod pick;
mod points;
mod selection;
mod target;
mod transport;
mod view;

use anyhow::{Context, Result, bail};
use backstage_core::{Color, CompId, EditorPrefs, NodeId, Project, Scene, Vec2, evaluate_from};
use backstage_edit::outline::PointEdit;
use backstage_edit::{self as edit, At, Command, DrawMode, DrawPaint, Entry, Figure};
use backstage_protocol::{
    CursorKind, DocumentHost, Modifiers, PROTOCOL_VERSION, PenAction, PenState, PickMode, PointerAt,
    PointerEvent, PointsState, StampBrush, TOKEN_ENV, ToStage, ToTools, Token, Tool, Zoom, read_message,
    write_message,
};
use backstage_render::pick::Rect;
use backstage_render::{
    Frame, Framing, HOVER, HeadlessGpu, LIGHT_MARKER_RADIUS, MARQUEE, OFFSCREEN_FORMAT, Overlay,
    Presentation, Renderer, SELECTION, STAGE_MARGIN, frame_stage,
};
use draw::{Drawing, Sketch};
use grid_paint::GridPaint;
use handles::{Grip, Handles};
use pen::{Aim, On, Pen};
use points::{Grab, PointDrag, Selected, Target as Points};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use target::Target;

const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
/// How far off a stroke a click still hits it, in logical pixels.
const PICK_SLOP: f32 = 3.0;
/// How far the pointer moves, in logical pixels, before a press on empty
/// space becomes a marquee rather than a click.
const DRAG_THRESHOLD: f32 = 3.0;
/// Several nodes' shared box sits this far outside them, in logical
/// pixels: clear of their own boxes.
const SHARED_OUTSET: f32 = 6.0;
/// Shift rotates in steps of this many degrees.
const ROTATE_SNAP: f32 = 15.0;
/// Where the preview light rests while the pointer is away, in a
/// composition without lights: this far across and down the view.
const LIGHT_REST: Vec2 = Vec2::new(0.25, 0.2);
/// Selection and hover boxes sit this far outside the bounds, in logical
/// pixels, so they stay visible on edges shared with the stage.
const BOX_OUTSET: f32 = 2.0;

fn main() -> Result<()> {
    match run() {
        // The tools process went away mid-write: that's a normal shutdown.
        Err(e) if is_disconnect(&e) => Ok(()),
        result => result,
    }
}

fn is_disconnect(e: &anyhow::Error) -> bool {
    e.chain().filter_map(|c| c.downcast_ref::<std::io::Error>()).any(|e| {
        matches!(
            e.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
        )
    })
}

fn run() -> Result<()> {
    let Args { connect, share_frames } = parse_args(std::env::args().skip(1))?;
    let token = std::env::var(TOKEN_ENV)
        .ok()
        .and_then(|hex| Token::from_hex(&hex))
        .with_context(|| format!("{TOKEN_ENV} must hold the link's token (32 hex digits)"))?;
    let mut socket = TcpStream::connect(connect).with_context(|| format!("connecting to {connect}"))?;
    socket.set_nodelay(true)?;
    token.send(&mut socket)?;
    let inbox = spawn_reader(socket.try_clone()?);

    let gpu = pollster::block_on(HeadlessGpu::new("stage"))
        .map_err(|e| anyhow::anyhow!("initializing GPU: {e}"))?;
    eprintln!("backstage_stage: using {}", gpu.adapter_name);
    write_message(
        &mut socket,
        &ToTools::Hello {
            version: PROTOCOL_VERSION,
            pid: std::process::id(),
            adapter: gpu.adapter_name.clone(),
        },
    )?;

    let mut stage = Stage::new(gpu, socket, target::Sharing::new(share_frames)?);
    let mut next_tick = Instant::now();
    let mut next_heartbeat = Instant::now();

    // Frames are drawn when something changed (input, an edit, the
    // transport) and on a 60 Hz tick while playing. Input is drawn as soon
    // as it arrives instead of waiting for the tick; everything queued is
    // handled first, so a burst of pointer moves makes one frame.
    loop {
        let mut wake = if stage.transport.playing() { next_tick.min(next_heartbeat) } else { next_heartbeat };
        if stage.listen.is_busy() {
            // The editor follows a song as it plays, so it's told soon.
            wake = wake.min(Instant::now() + FRAME_INTERVAL);
        }
        match inbox.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(msg) => {
                if stage.handle(msg)? == Flow::Exit {
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
        loop {
            match inbox.try_recv() {
                Ok(msg) => {
                    if stage.handle(msg)? == Flow::Exit {
                        return Ok(());
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }

        let now = Instant::now();
        if stage.transport.playing() && now >= next_tick {
            stage.dirty = true;
            next_tick += FRAME_INTERVAL;
            if next_tick < now {
                next_tick = now + FRAME_INTERVAL; // fell behind; don't try to catch up
            }
        }
        if stage.dirty {
            stage.draw()?;
        }
        let gone = stage.host.project().and_then(|p| stage.listen.keep_to(p));
        for news in gone.into_iter().chain(stage.listen.news()) {
            stage.send(&news)?;
        }
        if now >= next_heartbeat {
            stage.send(&ToTools::Heartbeat)?;
            next_heartbeat = now + HEARTBEAT_INTERVAL;
        }
    }
}

/// Whether the main loop carries on after a message.
#[derive(Debug, PartialEq)]
enum Flow {
    Continue,
    Exit,
}

/// Everything the stage process holds between messages.
struct Stage {
    gpu: HeadlessGpu,
    socket: TcpStream,
    host: DocumentHost,
    renderer: Renderer,
    target: Option<Target>,
    /// Whether frames go out in shared textures.
    sharing: target::Sharing,
    generation: u64,
    seq: u64,
    scale: f64,
    /// The primary button is down (between `Down` and `Up`).
    held: bool,
    /// Where it last went down, and the instance a double-click ending with
    /// that press enters. `None` once the press is a drag or is cancelled.
    entering: Option<(PointerAt, CompId, NodeId)>,
    /// The node a click would pick right now (stage state, ADR 0005).
    hover: Option<NodeId>,
    /// Where the pointer is over the view; `None` once it leaves. The
    /// preview light follows it (DE-50).
    pointer: Option<PointerAt>,
    /// The press-drag-release in progress, if any (stage state).
    gesture: Option<Gesture>,
    /// The path being drawn with the Pen tool, from its first point until
    /// it's finished (stage state): unlike a gesture, it outlasts a release.
    pen: Option<Pen>,
    /// The last `ToTools::Pen` sent.
    pen_sent: PenState,
    /// The cursor the editor was last asked for.
    cursor: CursorKind,
    transport: transport::Transport,
    /// The editor's selection (ADR 0005), changed here first by picks.
    selection: selection::Selection,
    /// The editor's prefs (ADR 0005): the spatial grid drawn and snapped to.
    prefs: EditorPrefs,
    /// The editor's tool (ADR 0005): what a press does.
    tool: Tool,
    /// What the drawing tools paint with (ADR 0005).
    paint: DrawPaint,
    /// What the Grid tool stamps or erases (ADR 0005).
    stamp: StampBrush,
    /// What a drawn shape does to those it's over (ADR 0005).
    mode: DrawMode,
    /// The Points tool's selected points (stage state).
    points: Selected,
    /// The last `ToTools::Points` sent.
    points_sent: PointsState,
    /// The editor's zoom (ADR 0005), and the id it came with, which each
    /// `Framing` echoes.
    zoom: Zoom,
    zoom_id: u64,
    /// The composition `Zoom::Fit` framed the art of, the stage point it
    /// centred, and its scale: held, so a drag or playback doesn't move the
    /// view.
    fitted: Option<(CompId, Vec2, f32)>,
    /// Something shown changed since the last frame.
    dirty: bool,
    /// The last `ToTools::Framing` sent, to send it again only on a change.
    framing_sent: Option<ToTools>,
    /// What the editor listens to.
    listen: listen::Listen,
}

impl Stage {
    fn new(gpu: HeadlessGpu, socket: TcpStream, sharing: target::Sharing) -> Self {
        let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        Self {
            gpu,
            socket,
            host: DocumentHost::default(),
            renderer,
            target: None,
            sharing,
            generation: 0,
            seq: 0,
            scale: 1.0,
            held: false,
            entering: None,
            hover: None,
            pointer: None,
            gesture: None,
            pen: None,
            pen_sent: PenState::default(),
            cursor: CursorKind::Default,
            transport: transport::Transport::new(Instant::now()),
            selection: selection::Selection::default(),
            prefs: EditorPrefs::default(),
            tool: Tool::default(),
            paint: DrawPaint::default(),
            stamp: StampBrush::default(),
            mode: DrawMode::default(),
            points: Selected::default(),
            points_sent: PointsState::default(),
            zoom: Zoom::default(),
            zoom_id: 0,
            fitted: None,
            dirty: true,
            framing_sent: None,
            listen: listen::Listen::default(),
        }
    }

    fn send(&mut self, msg: &ToTools) -> Result<()> {
        Ok(write_message(&mut self.socket, msg)?)
    }

    /// Starts a new generation of frames of `size`, and draws one.
    fn new_target(&mut self, size: (u32, u32)) -> Result<()> {
        self.generation += 1;
        let (target, problem) = Target::new(&self.gpu.device, size, self.generation, &mut self.sharing)?;
        if let Some(why) = problem {
            self.send(&ToTools::Log(format!("copying frames: {why}")))?;
        }
        self.send(&target.announcement())?;
        self.target = Some(target);
        self.dirty = true;
        Ok(())
    }

    fn handle(&mut self, msg: ToStage) -> Result<Flow> {
        match msg {
            ToStage::Hello { version } if version != PROTOCOL_VERSION => {
                bail!("protocol mismatch: tools {version}, stage {PROTOCOL_VERSION}")
            }
            ToStage::Hello { .. } => {}
            ToStage::Resize { width, height, scale } => {
                self.scale = scale;
                self.dirty = true;
                if width == 0 || height == 0 {
                    self.target = None;
                    return Ok(Flow::Continue);
                }
                if self.target.as_ref().is_some_and(|t| t.size() == (width, height)) {
                    return Ok(Flow::Continue);
                }
                self.new_target((width, height))?;
            }
            ToStage::ShareFrames { modifiers } => {
                self.sharing.offer(modifiers);
                if let Some(size) = self.target.as_ref().map(Target::size) {
                    self.new_target(size)?;
                }
            }
            ToStage::ShareD3d12 { adapter } => {
                self.sharing.offer_d3d12(adapter);
                if let Some(size) = self.target.as_ref().map(Target::size) {
                    self.new_target(size)?;
                }
            }
            ToStage::ShareIoSurface => {
                self.sharing.offer_iosurface();
                if let Some(size) = self.target.as_ref().map(Target::size) {
                    self.new_target(size)?;
                }
            }
            ToStage::Release { generation, slot } => {
                if let Some(target) = self.target.as_mut().filter(|t| t.generation() == generation) {
                    target.release(slot);
                }
            }
            ToStage::Pointer(event) => self.on_pointer(event)?,
            ToStage::CancelGesture => {
                if matches!(self.gesture, Some(Gesture::GridPaint(_))) {
                    self.renderer.clear_cache();
                }
                self.gesture = None;
                self.entering = None;
                self.cancel_pen_press();
                self.dirty = true;
            }
            ToStage::Selection { comp, nodes } => {
                let selection = selection::Selection::set(comp, nodes);
                // The editor's echo of our own pick changes nothing; any
                // other selection ends a move of the old one.
                if selection != self.selection {
                    self.cancel_edit();
                }
                self.selection = selection;
                self.dirty = true;
            }
            ToStage::Transport { composition, animation, time, playing } => {
                let comp_changed = self.transport.composition() != composition;
                self.transport =
                    transport::Transport::set(composition, animation, time, playing, Instant::now());
                self.dirty = true;
                // Now, not at the next frame: the next message may leave.
                self.follow_root();
                if comp_changed && matches!(self.gesture, Some(Gesture::GridPaint(_))) {
                    self.gesture = None;
                    self.renderer.clear_cache();
                }
                self.leave_pen()?;
            }
            ToStage::Load { base, assets, log } => match self.host.load(&base, &assets, &log) {
                Ok(reply) => {
                    self.renderer.typesetter().set_files(self.host.assets());
                    self.gesture = None;
                    self.pen = None;
                    self.points = Selected::default();
                    self.zoom = Zoom::Fit;
                    self.fitted = None;
                    self.renderer.clear_cache();
                    if let Some(over) = self.listen.stop() {
                        self.send(&over)?;
                    }
                    self.dirty = true;
                    self.send(&reply)?;
                }
                Err(e) => {
                    // Tell the tools process why, then fail (its
                    // supervisor decides whether to retry).
                    let _ = self.send(&ToTools::Log(e.clone()));
                    bail!(e);
                }
            },
            ToStage::Submit { request, entry } => {
                let reply = self.host.submit(request, &entry);
                let committed = matches!(reply, ToTools::Committed { .. });
                if committed {
                    // Meshes are cached by shape address, which adding or
                    // removing nodes can move or reuse.
                    self.renderer.clear_cache();
                    self.dirty = true;
                    // A move previews on the document as it was.
                    self.cancel_edit();
                }
                self.send(&reply)?;
                if committed {
                    // A path being drawn goes on, on the new document.
                    self.leave_pen()?;
                    self.rebase_pen();
                }
            }
            ToStage::PutAssets(bytes) => {
                if let Err(e) = self.host.put_assets(&bytes) {
                    let _ = self.send(&ToTools::Log(e.clone()));
                    bail!(e);
                }
                self.renderer.typesetter().set_files(self.host.assets());
            }
            ToStage::Prefs { prefs } => {
                self.prefs = prefs;
                self.dirty = true;
            }
            ToStage::Tool(tool) => {
                if tool != self.tool {
                    self.finish_pen(false, true)?;
                    self.tool = tool;
                    // A gesture belongs to the tool that started it.
                    if matches!(self.gesture, Some(Gesture::GridPaint(_))) {
                        self.renderer.clear_cache();
                    }
                    self.gesture = None;
                    self.hover = None;
                    self.dirty = true;
                    if self.pointer.is_some() {
                        let places = tool.makes() || tool == Tool::Text;
                        let cursor = if places { CursorKind::Crosshair } else { CursorKind::Default };
                        self.set_cursor(cursor)?;
                    }
                }
            }
            ToStage::Paint(paint) => {
                // Another drawing tool's shape shows it at the next move.
                self.paint = paint;
                self.show_pen();
            }
            ToStage::Stamp(brush) => {
                self.stamp = brush;
                self.dirty = true;
            }
            ToStage::DrawMode(mode) => {
                self.mode = mode;
                self.show_pen();
            }
            ToStage::Pen(action) => self.pen_action(action)?,
            ToStage::Points(action) => {
                let target = self.points_target().filter(|_| self.gesture.is_none());
                if let Some((target, _)) = target
                    && let Some(edit) = target.action(self.points.within(&target), action)
                {
                    self.edit_points(&target, &edit)?;
                }
            }
            ToStage::Zoom { id, zoom } => {
                self.zoom = zoom;
                self.zoom_id = id;
                self.fitted = None;
                // Answered even when nothing moves: the editor waits for it.
                self.framing_sent = None;
                self.dirty = true;
                // What's under a still pointer changed: the hover and the
                // cursor, or where a drag has got to.
                if let Some(at) = self.pointer {
                    self.on_pointer(PointerEvent::Move(at))?;
                }
            }
            ToStage::DoubleClick(at) => {
                if let Some((pressed, comp, node)) = self.entering.take()
                    && !dragged(pressed, at)
                {
                    if self.is_text(comp, node) {
                        self.edit_text(comp, node)?;
                    } else {
                        self.send(&ToTools::Enter { comp, node })?;
                    }
                }
            }
            ToStage::Menu(at) => self.open_menu(at)?,
            ToStage::Listen(what) => {
                let project = self.host.project();
                let over = project.and_then(|p| self.listen.play(p, self.host.assets(), what));
                if let Some(over) = over {
                    self.send(&over)?;
                }
            }
            ToStage::Sync(id) => self.send(&ToTools::Synced(id))?,
            ToStage::Shutdown => return Ok(Flow::Exit),
        }
        Ok(Flow::Continue)
    }

    fn on_pointer(&mut self, event: PointerEvent) -> Result<()> {
        self.dirty = true;
        self.pointer = event.at();
        match event {
            PointerEvent::Down(at) => {
                self.held = true;
                // Found now, not when the double-click is reported: by then,
                // playback may have moved something else here.
                self.entering = self.opened_at(at).map(|(comp, node)| (at, comp, node));
                self.hover = None;
                let Some(hit) = self.hit(at) else { return Ok(()) };
                if self.tool == Tool::Points {
                    return self.press_points(&hit, at);
                }
                if self.tool == Tool::Light {
                    self.gesture = self.start_placing(&hit).map(|p| Gesture::Place(Box::new(p)));
                    return Ok(());
                }
                if self.tool == Tool::Pen {
                    self.press_pen(&hit, at.modifiers);
                    return Ok(());
                }
                if self.tool == Tool::Bucket {
                    return self.pour(at);
                }
                if self.tool == Tool::Text {
                    return self.press_text(&hit, at);
                }
                if self.tool == Tool::Grid {
                    return self.press_grid(&hit, at.modifiers);
                }
                if let Some(figure) = self.tool.figure() {
                    self.gesture = self.stage_to_root(hit.comp, hit.origin).map(|into_root| {
                        let drawing = Drawing::new(hit.comp, figure, hit.point, hit.origin, into_root);
                        Gesture::Draw(Box::new(drawing))
                    });
                    return Ok(());
                }
                // The handles come before what's under them.
                if let Some((handles, nodes)) = self.selection_handles()
                    && let Some(grip) = handles.grip_at(self.screen(at), hit.view, self.scale as f32)
                {
                    // The press is the handle's, not what's under it, unless
                    // that's selected: its own handles can cover it.
                    let composition = self.host.project().and_then(|p| p.compositions.get(&hit.comp));
                    self.entering = self
                        .entering
                        .filter(|(_, _, node)| composition.is_some_and(|c| is_within(c, *node, &nodes)));
                    let centre = handles.pivot;
                    // How far the press is from the handle's true point (the
                    // box is drawn padded): the handle keeps that offset.
                    let grab = |handle: Vec2| hit.point - handles.world.transform_point2(handle);
                    let kind = match (grip, &nodes[..]) {
                        (Grip::Scale { handle, anchor, corner, .. }, [node]) if !handles.corners_only => {
                            let grab = grab(handle);
                            DragKind::Scale {
                                node: *node,
                                handle,
                                anchor,
                                pivot: handles.pivot,
                                corner,
                                grab,
                            }
                        }
                        (Grip::Rotate, [node]) if !handles.corners_only => DragKind::Rotate { node: *node },
                        (Grip::Scale { handle, anchor, .. }, _) => {
                            DragKind::SharedScale { handle, anchor, centre, grab: grab(handle) }
                        }
                        (Grip::Rotate, _) => DragKind::SharedRotate { centre },
                    };
                    self.gesture = Some(Gesture::Edit(Box::new(EditDrag {
                        comp: hit.comp,
                        kind,
                        from: hit.point,
                        origin: hit.origin,
                        nodes,
                        at: None,
                        command: None,
                        preview: None,
                    })));
                    return Ok(());
                }
                if let Some(picked) = self.pick_on_press(&hit, at.modifiers.shift) {
                    self.send(&picked)?;
                }
                let selected =
                    self.host.project().map(|p| self.selection.shown(p, hit.comp)).unwrap_or_default();
                if let Some(node) = hit.node
                    && selected.contains(&node)
                {
                    self.gesture = Some(Gesture::Edit(Box::new(EditDrag {
                        comp: hit.comp,
                        kind: DragKind::Move,
                        from: hit.point,
                        origin: hit.origin,
                        nodes: selected,
                        at: None,
                        command: None,
                        preview: None,
                    })));
                } else if hit.node.is_none() {
                    self.gesture = Some(Gesture::Marquee {
                        comp: hit.comp,
                        from: hit.point,
                        to: hit.point,
                        shift: at.modifiers.shift,
                        deep: at.modifiers.ctrl,
                        live: false,
                    });
                }
            }
            PointerEvent::Move(at) if !self.held => {
                self.hover = self.hover_at(at);
                self.update_cursor(at)?;
            }
            PointerEvent::Move(at) => {
                self.entering = self.entering.filter(|(pressed, ..)| !dragged(*pressed, at));
                let Some(hit) = self.hit(at) else { return Ok(()) };
                self.drag_pen(&hit, at.modifiers);
                let mut grid_notice = None;
                match &mut self.gesture {
                    Some(Gesture::Marquee { from, to, deep, live, .. }) => {
                        *to = hit.point;
                        *deep = at.modifiers.ctrl;
                        *live |= from.distance(*to) >= DRAG_THRESHOLD * hit.per_pixel;
                    }
                    Some(Gesture::Place(placing)) => placing.update(hit.point, hit.per_pixel),
                    Some(Gesture::Draw(_)) => self.draw_to(&hit, at.modifiers),
                    Some(Gesture::Points(drag)) => {
                        let (spacing, project) = (snap_spacing(&self.prefs), self.host.project());
                        drag.drag.live |=
                            drag.drag.from.distance(hit.point) >= DRAG_THRESHOLD * hit.per_pixel;
                        drag.drag.alone = at.modifiers.alt;
                        if let Some(document) = project.filter(|_| drag.drag.live) {
                            drag.command = drag.drag.command(document, hit.point, hit.origin, spacing);
                            if drag.preview.is_none() {
                                // Meshes go by address, which an earlier
                                // preview's may have been.
                                self.renderer.clear_cache();
                            }
                            let shown = Preview::show(&mut drag.preview, document, &drag.command);
                            if let Some(shape) = shape_of(shown, &drag.drag.target) {
                                self.renderer.redraft_shape(shown, shape);
                            }
                        }
                    }
                    Some(Gesture::Edit(drag)) => {
                        // The playhead is taken when the drag goes live, so a
                        // pause the press caused has arrived by then.
                        if drag.at.is_none()
                            && drag.from.distance(hit.point) >= DRAG_THRESHOLD * hit.per_pixel
                        {
                            drag.at = Some(self.transport.at(Instant::now()));
                        }
                        if let Some(document) = self.host.project() {
                            drag.update(document, snap_spacing(&self.prefs), hit.point, at.modifiers);
                        }
                    }
                    Some(Gesture::GridPaint(paint)) if hit.comp == paint.comp => {
                        let outcome = paint.visit(hit.point - hit.origin);
                        grid_notice = outcome.notice;
                        if outcome.changed {
                            self.renderer.clear_cache();
                        }
                    }
                    _ => {}
                }
                if let Some(msg) = grid_notice {
                    self.send(&ToTools::Notice(msg))?;
                }
            }
            PointerEvent::Up(at) => {
                self.held = false;
                // A drawing is as the release has it: a key pressed since the
                // last move counts.
                if matches!(self.gesture, Some(Gesture::Draw(_)))
                    && let Some(hit) = self.hit(at)
                {
                    self.draw_to(&hit, at.modifiers);
                }
                if self.pen.is_some() {
                    if let Some(hit) = self.hit(at) {
                        self.drag_pen(&hit, at.modifiers);
                    }
                    if self.pen.as_mut().is_some_and(Pen::release) {
                        self.finish_pen(true, true)?;
                    }
                }
                if matches!(self.gesture, Some(Gesture::GridPaint(_)))
                    && let Some(hit) = self.hit(at)
                    && let Some(Gesture::GridPaint(paint)) = &mut self.gesture
                    && hit.comp == paint.comp
                {
                    let outcome = paint.visit(hit.point - hit.origin);
                    if outcome.changed {
                        self.renderer.clear_cache();
                    }
                    if let Some(msg) = outcome.notice {
                        self.send(&ToTools::Notice(msg))?;
                    }
                }
                match self.gesture.take() {
                    Some(Gesture::Marquee { comp, from, to, shift, deep, live: true }) => {
                        if let Some(picked) =
                            self.pick_marquee(comp, Rect::around([from, to]).unwrap(), shift, deep)
                        {
                            self.send(&picked)?;
                        }
                    }
                    Some(Gesture::Place(placing)) => {
                        if let Some(command) = self.host.project().and_then(|d| placing.command(d)) {
                            self.commit_new(command, placing.comp, placing.id, true)?;
                        }
                    }
                    Some(Gesture::Draw(drawing)) => {
                        // A click, or a drag with no size, draws nothing.
                        let Sketch { comp, id, command, .. } = drawing.sketch;
                        if let Some(command) = command {
                            self.commit_drawn(command, comp, id, true)?;
                        }
                    }
                    Some(Gesture::Points(drag)) => self.release_points(*drag)?,
                    Some(Gesture::Edit(drag)) if drag.command.is_some() => {
                        let command = drag.command.unwrap();
                        // The stage is the document's only writer (ADR 0004):
                        // it commits the drag itself, as one entry.
                        let reply = match self.host.commit(&Entry::Do(command)) {
                            Ok(committed) => committed,
                            Err(e) => ToTools::Log(format!("the drag couldn't be committed: {e}")),
                        };
                        self.renderer.clear_cache();
                        self.send(&reply)?;
                    }
                    Some(Gesture::GridPaint(paint)) if !paint.commands.is_empty() => {
                        let command = Command::batch(paint.commands);
                        let reply = match self.host.commit(&Entry::Do(command)) {
                            Ok(committed) => committed,
                            Err(e) => ToTools::Log(format!("the grid paint couldn't be committed: {e}")),
                        };
                        self.renderer.clear_cache();
                        self.send(&reply)?;
                    }
                    _ => {}
                }
                self.hover = self.hover_at(at);
                self.update_cursor(at)?;
            }
            PointerEvent::Leave => self.hover = None,
        }
        Ok(())
    }

    /// A press with the Grid tool: starts a level-grid paint or erase stroke.
    fn press_grid(&mut self, hit: &Hit, modifiers: Modifiers) -> Result<()> {
        let Some(project) = self.host.project() else { return Ok(()) };
        let at = self.transport.at(Instant::now());
        match GridPaint::start(
            project,
            hit.comp,
            at,
            &self.prefs.level_grid,
            &self.stamp,
            modifiers,
            hit.point - hit.origin,
        ) {
            grid_paint::Start::Started(paint, notice) => {
                if let Some(msg) = notice {
                    self.send(&ToTools::Notice(msg))?;
                }
                if !paint.commands.is_empty() {
                    self.renderer.clear_cache();
                }
                self.gesture = Some(Gesture::GridPaint(paint));
            }
            grid_paint::Start::Notice(msg) => {
                self.send(&ToTools::Notice(msg))?;
            }
            grid_paint::Start::None => {}
        }
        Ok(())
    }

    /// A press with the light tool (DE-40): a new light there, shown on a
    /// copy of the document until the release places it. `None` with no
    /// document, or no root to put it under.
    fn start_placing(&self, hit: &Hit) -> Option<Placing> {
        let into_root = self.stage_to_root(hit.comp, hit.origin)?;
        let document = self.host.project()?;
        let s = &document.settings;
        let light = edit::new_light(Vec2::new(s.stage_width as f32, s.stage_height as f32));
        let mut placing = Placing {
            comp: hit.comp,
            id: NodeId::new(),
            from: hit.point,
            at: into_root.transform_point2(hit.point),
            into_root,
            default_radius: light.radius,
            light,
            live: false,
            preview: document.clone(),
        };
        let command = placing.command(document)?;
        command.apply(&mut placing.preview).ok()?;
        Some(placing)
    }

    /// Draws from a drawing tool's press to `hit`, once that's far enough.
    fn draw_to(&mut self, hit: &Hit, modifiers: Modifiers) {
        let Some(Gesture::Draw(drawing)) = &mut self.gesture else { return };
        drawing.live |= drawing.from.distance(hit.point) >= DRAG_THRESHOLD * hit.per_pixel;
        let Some(document) = self.host.project().filter(|_| drawing.live) else { return };
        let paint = preview_paint(self.mode, &self.paint, self.tool.figure() == Some(Figure::Line));
        if drawing.update(document, &paint, &self.prefs, hit.point, modifiers) {
            // Meshes go by address, which an earlier preview's may have been.
            self.renderer.clear_cache();
        }
        if let (Some(shown), Some(shape)) = (drawing.sketch.preview(), drawing.sketch.shape()) {
            self.renderer.redraft_shape(shown, shape);
        }
    }

    /// The pointer over the stage, for the pen.
    fn aim(&self, at: Vec2, per_pixel: f32, modifiers: Modifiers) -> Aim {
        Aim { at, modifiers, spacing: snap_spacing(&self.prefs), per_pixel }
    }

    /// A press with the Pen tool: starts a path, or goes on with it.
    fn press_pen(&mut self, hit: &Hit, modifiers: Modifiers) {
        if self.pen.is_none() {
            let into_root = self.stage_to_root(hit.comp, hit.origin);
            self.pen = into_root.map(|into_root| Pen::new(hit.comp, hit.origin, into_root));
        }
        let aim = self.aim(hit.point, hit.per_pixel, modifiers);
        if let Some(pen) = &mut self.pen {
            pen.press(&aim);
            self.show_pen();
        }
    }

    /// The pointer is at `hit` with the button down.
    fn drag_pen(&mut self, hit: &Hit, modifiers: Modifiers) {
        let aim = self.aim(hit.point, hit.per_pixel, modifiers);
        if let Some(pen) = &mut self.pen {
            pen.drag(&aim, DRAG_THRESHOLD);
            self.show_pen();
        }
    }

    /// Keeps the path where it was clicked, also when the playhead has
    /// moved the root since. Whether that changed where it goes. Once
    /// another composition is shown, it stays as it last was.
    fn place_pen(&mut self) -> bool {
        let (Some(pen), Some(document)) = (&self.pen, self.host.project()) else { return false };
        let (comp, origin) = (pen.sketch.comp, pen.origin);
        if Shown::now(document, &self.transport).comp != comp {
            return false;
        }
        let into_root = self.stage_to_root(comp, origin);
        match (&mut self.pen, into_root) {
            (Some(pen), Some(into_root)) if pen.into_root != into_root => {
                pen.into_root = into_root;
                true
            }
            _ => false,
        }
    }

    /// The playhead may have moved the root under the path being drawn:
    /// shows the path where it was.
    fn follow_root(&mut self) {
        if self.place_pen() {
            self.show_pen();
        }
    }

    /// Shows the path being drawn as it is now.
    fn show_pen(&mut self) {
        self.place_pen();
        let (Some(pen), Some(document)) = (&mut self.pen, self.host.project()) else { return };
        self.dirty = true;
        let paint = preview_paint(self.mode, &self.paint, !pen.closing());
        if pen.show(document, &paint, false) {
            // Meshes go by address, which an earlier preview's may have been.
            self.renderer.clear_cache();
        }
        if let (Some(shown), Some(shape)) = (pen.sketch.preview(), pen.sketch.shape()) {
            self.renderer.redraft_shape(shown, shape);
        }
    }

    /// Drops the pen's press, if one is held, and the path if that was its
    /// first point: whether one was.
    fn cancel_pen_press(&mut self) -> bool {
        let held = self.pen.as_mut().is_some_and(Pen::cancel_press);
        self.pen.take_if(|pen| pen.is_empty());
        self.show_pen();
        held
    }

    /// A key or button of the Pen tool. With a press held, taking back the
    /// last point takes back the press.
    fn pen_action(&mut self, action: PenAction) -> Result<()> {
        match action {
            PenAction::Finish => self.finish_pen(false, true),
            PenAction::Close => self.finish_pen(true, true),
            PenAction::RemoveLast => {
                if !self.cancel_pen_press()
                    && let Some(pen) = &mut self.pen
                {
                    pen.remove_last();
                    self.pen.take_if(|pen| pen.is_empty());
                    self.show_pen();
                }
                self.dirty = true;
                Ok(())
            }
        }
    }

    /// Ends the path being drawn, if there is one, without the press held:
    /// commits it as one entry, and with `select` selects it. A lone point
    /// is dropped.
    fn finish_pen(&mut self, closed: bool, select: bool) -> Result<()> {
        self.place_pen();
        let Some(mut pen) = self.pen.take() else { return Ok(()) };
        pen.cancel_press();
        self.dirty = true;
        if let Some(document) = self.host.project() {
            pen.show(document, &self.paint, closed);
        }
        let Sketch { comp, id, command, .. } = pen.sketch;
        match command {
            Some(command) => self.commit_drawn(command, comp, id, select),
            None => Ok(()),
        }
    }

    /// Finishes the path if its composition isn't the one shown any more.
    /// It isn't selected: the editor's selection is in the new one.
    fn leave_pen(&mut self) -> Result<()> {
        let left = self
            .pen
            .as_ref()
            .zip(self.host.project())
            .is_some_and(|(pen, project)| Shown::now(project, &self.transport).comp != pen.sketch.comp);
        if left { self.finish_pen(false, false) } else { Ok(()) }
    }

    /// The document changed under the path being drawn: shows it there.
    fn rebase_pen(&mut self) {
        let Some(pen) = &mut self.pen else { return };
        pen.sketch.stale();
        self.show_pen();
    }

    /// Stage coordinates to the root's own, as drawn (moved to `origin`,
    /// and by any transform the root has). `None` with no document or root.
    fn stage_to_root(&self, comp: CompId, origin: Vec2) -> Option<glam::Affine2> {
        let document = self.host.project()?;
        let shown = Shown::now(document, &self.transport);
        let root = document.compositions.get(&comp)?.root;
        let world = shown.scene.nodes.get(&root).map(|s| s.world);
        Some(world.unwrap_or(glam::Affine2::from_translation(origin)).inverse())
    }

    /// Commits the shape `command` adds, as the drawing mode has it (DE-7):
    /// joined to others, cut from them, or by itself. With `select`,
    /// selects what it became.
    fn commit_drawn(&mut self, command: Command, comp: CompId, id: NodeId, select: bool) -> Result<()> {
        let Some(document) = self.host.project() else { return Ok(()) };
        let selected = self.selection.shown(document, comp);
        let at = self.transport.at(Instant::now());
        let mode = self.mode;
        let drawn = busy(&mut self.socket, HEARTBEAT_INTERVAL, || {
            edit::draw_into(document, comp, &at, command, mode, &selected)
        })?;
        self.dirty = true;
        match (drawn.command, drawn.select) {
            (Some(command), made) => {
                self.commit_new(command, comp, made.unwrap_or(id), select && made.is_some())?
            }
            (None, Some(node)) if select => self.pick_only(comp, node)?,
            (None, _) => {}
        }
        self.send(&ToTools::Notice(drawn.notice))
    }

    /// Selects `node`, and nothing else.
    fn pick_only(&mut self, comp: CompId, node: NodeId) -> Result<()> {
        let nodes = vec![node];
        self.selection = selection::Selection::set(comp, nodes.clone());
        self.send(&ToTools::Picked { comp, nodes, mode: PickMode::Replace })
    }

    /// Commits `command`, which makes node `id` of `comp` (the stage is the
    /// document's only writer, ADR 0004), and with `select` selects it.
    fn commit_new(&mut self, command: Command, comp: CompId, id: NodeId, select: bool) -> Result<()> {
        let reply = match self.host.commit(&Entry::Do(command)) {
            Ok(committed) => committed,
            Err(e) => {
                return self.send(&ToTools::Log(format!("the new node couldn't be added: {e}")));
            }
        };
        self.renderer.clear_cache();
        self.send(&reply)?;
        if !select {
            return Ok(());
        }
        self.pick_only(comp, id)
    }

    /// The shape whose points the Points tool shows (the only node
    /// selected, as a drag has it), and the stage's place on the screen.
    fn points_target(&self) -> Option<(Points, glam::Affine2)> {
        if self.tool != Tool::Points {
            return None;
        }
        let project = shown_project(&self.gesture, &self.pen, &self.host)?;
        let shown = Shown::now(project, &self.transport);
        let [node] = self.selection.shown(project, shown.comp)[..] else { return None };
        Some((Points::of(project, &shown.scene, shown.comp, node)?, self.framing(project)?.view))
    }

    /// The point, handle, or edge under the pointer, with the Points tool.
    fn grab_at(&self, at: PointerAt) -> Option<Grab> {
        let (target, view) = self.points_target()?;
        target.grab_at(self.points.within(&target), view, self.screen(at), self.scale as f32)
    }

    /// A press with the Points tool: takes hold of a point, handle, or edge
    /// of the selected shape, or (Alt) edits it at once. Elsewhere it lets
    /// go of the points, and picks the shape there.
    fn press_points(&mut self, hit: &Hit, at: PointerAt) -> Result<()> {
        let shift = at.modifiers.shift;
        let Some((target, view)) = self.points_target() else {
            return self.pick_shape(hit, shift);
        };
        let selected = self.points.within(&target).to_vec();
        let Some(grab) = target.grab_at(&selected, view, self.screen(at), self.scale as f32) else {
            self.points = Selected::default();
            // On nothing, the points go first and the shape next.
            let only_points = hit.node.is_none() && !selected.is_empty();
            return if only_points { Ok(()) } else { self.pick_shape(hit, shift) };
        };
        if at.modifiers.alt
            && let Some(edit) = target.alt_press(grab)
        {
            if let Grab::Point(id) = grab {
                self.points = Selected::of(&target, vec![id]);
            }
            return self.edit_points(&target, &edit);
        }
        let mut points = selected;
        if let Grab::Point(id) = grab {
            if shift && points.contains(&id) {
                points.retain(|p| *p != id);
                self.points = Selected::of(&target, points);
                return Ok(());
            }
            if !points.contains(&id) {
                if !shift {
                    points.clear();
                }
                points.push(id);
                self.points = Selected::of(&target, points.clone());
            }
        }
        let drag =
            PointDrag { target, grab, points, from: hit.point, alone: at.modifiers.alt, shift, live: false };
        self.gesture = Some(Gesture::Points(Box::new(PointsGesture { drag, command: None, preview: None })));
        Ok(())
    }

    /// The composition, shape, and path the Bucket would paint at `at`.
    fn fillable_at(&self, at: PointerAt) -> Option<(CompId, NodeId, usize)> {
        let hit = self.hit(at)?;
        let project = self.host.project()?;
        let shown = Shown::now(project, &self.transport);
        let comp = &project.compositions[&hit.comp];
        // Markers aren't art, so their reach doesn't matter.
        let picker = pick::Picker::new(comp, self.renderer.typesetter(), 0.0);
        let (node, path) = picker.fillable(&shown.scene, hit.point, PICK_SLOP * hit.per_pixel)?;
        Some((hit.comp, node, path))
    }

    /// A press with the Bucket (DE-6): gives the path there the current
    /// fill, as one entry. The selection stays.
    fn pour(&mut self, at: PointerAt) -> Result<()> {
        let command = self.fillable_at(at).and_then(|(comp, node, path)| {
            edit::fill_path(self.host.project()?, comp, node, path, self.paint.fill)
        });
        if let Some(command) = command {
            self.commit_shape(command, "the path couldn't be filled")?;
        }
        Ok(())
    }

    /// A press with the Text tool (EP-35): on a text, inside groups too, has
    /// its words edited, and anywhere else has the editor add one there, on
    /// the grid with snapping on.
    fn press_text(&mut self, hit: &Hit, at: PointerAt) -> Result<()> {
        if let Some((comp, node)) = self.text_at(at) {
            return self.edit_text(comp, node);
        }
        let comp = hit.comp;
        let Some(into_root) = self.stage_to_root(comp, hit.origin) else { return Ok(()) };
        let on_grid = hit.origin + edit::snap(hit.point - hit.origin, snap_spacing(&self.prefs));
        let Vec2 { x, y } = into_root.transform_point2(on_grid);
        self.send(&ToTools::AddText { comp, x, y })
    }

    /// Selects text `node` alone, and has the editor edit its words.
    fn edit_text(&mut self, comp: CompId, node: NodeId) -> Result<()> {
        let Some(project) = self.host.project() else { return Ok(()) };
        if self.selection.shown(project, comp) != [node] {
            self.selection = selection::Selection::set(comp, vec![node]);
            self.send(&ToTools::Picked { comp, nodes: vec![node], mode: PickMode::Replace })?;
        }
        self.send(&ToTools::EditText { comp, node })
    }

    fn is_text(&self, comp: CompId, node: NodeId) -> bool {
        let comp = self.host.project().and_then(|p| p.compositions.get(&comp));
        let node = comp.and_then(|c| c.nodes.get(&node));
        node.is_some_and(|n| matches!(n.kind, backstage_core::NodeKind::Text(_)))
    }

    /// Picks as the select tool does, and starts nothing.
    fn pick_shape(&mut self, hit: &Hit, shift: bool) -> Result<()> {
        match self.pick_on_press(hit, shift) {
            Some(picked) => self.send(&picked),
            None => Ok(()),
        }
    }

    /// Releases a point, handle, or edge: commits the drag, or as a click
    /// selects the point (letting go of the others) or the edge's ends.
    fn release_points(&mut self, gesture: PointsGesture) -> Result<()> {
        let PointsGesture { drag, command, .. } = gesture;
        if let Some(command) = command {
            self.commit_points(command)?;
        } else if !drag.live {
            match drag.grab {
                Grab::Point(id) if !drag.shift => self.points = Selected::of(&drag.target, vec![id]),
                Grab::Edge(edge, _) => {
                    let mut points = if drag.shift { drag.points } else { Vec::new() };
                    points.extend(drag.target.ends(edge));
                    self.points = Selected::of(&drag.target, points);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Makes `edit` to the shape's points, as one entry, and selects any
    /// point it added.
    fn edit_points(&mut self, target: &Points, edit: &PointEdit) -> Result<()> {
        let command = self.host.project().and_then(|p| edit::edit_points(p, target.comp, target.node, edit));
        let Some(command) = command else { return Ok(()) };
        if self.commit_points(command)?
            && let Some(made) = points::after(edit)
            && let Some((changed, _)) = self.points_target()
        {
            self.points = Selected::of(&changed, made);
        }
        Ok(())
    }

    /// Commits an edit of a shape's points: whether it was made.
    fn commit_points(&mut self, command: Command) -> Result<bool> {
        self.commit_shape(command, "the points couldn't be edited")
    }

    /// Commits an edit of a shape's drawing (the stage is the document's
    /// only writer, ADR 0004): whether it was made. `failed` is logged if not.
    fn commit_shape(&mut self, command: Command, failed: &str) -> Result<bool> {
        self.dirty = true;
        let result = self.host.commit(&Entry::Do(command));
        self.renderer.clear_cache();
        let made = result.is_ok();
        self.send(&result.unwrap_or_else(|e| ToTools::Log(format!("{failed}: {e}"))))?;
        Ok(made)
    }

    /// Asks the editor for `cursor`, if it isn't the one shown.
    fn set_cursor(&mut self, cursor: CursorKind) -> Result<()> {
        if cursor != self.cursor {
            self.cursor = cursor;
            self.send(&ToTools::Cursor(cursor))?;
        }
        Ok(())
    }

    /// The pointer in physical pixels of the surface.
    fn screen(&self, at: PointerAt) -> Vec2 {
        Vec2::new(at.x, at.y) * self.scale as f32
    }

    /// What a press at `at` would pick, which is marked: nothing with the
    /// tools that make things, which pick nothing.
    fn hover_at(&self, at: PointerAt) -> Option<NodeId> {
        match self.tool {
            Tool::Points if self.grab_at(at).is_some() => None,
            Tool::Bucket => self.fillable_at(at).map(|(_, node, _)| node),
            Tool::Text => self.text_at(at).map(|(_, node)| node),
            tool if tool.makes() => None,
            _ => self.hit(at).and_then(|hit| hit.node),
        }
    }

    /// The selection's handles, and the nodes they act on: one node's own,
    /// or several nodes' shared box.
    fn selection_handles(&self) -> Option<(Handles, Vec<NodeId>)> {
        let project = shown_project(&self.gesture, &self.pen, &self.host)?;
        let shown = Shown::now(project, &self.transport);
        let nodes = self.selection.shown(project, shown.comp);
        let view = self.framing(project)?.view;
        let marker = marker_reach(view, self.scale as f32);
        let picker =
            pick::Picker::new(&project.compositions[&shown.comp], self.renderer.typesetter(), marker);
        let handles = match nodes[..] {
            [] => return None,
            // A light alone is moved, not scaled or turned on the stage:
            // its marker is too small for handles. Properties sets its reach.
            [node] if picker.draws_only_lights(&shown.scene, node) => return None,
            [node] => handles_for(&picker, &shown.scene, node, view, self.scale as f32)?,
            _ => shared_handles_for(&picker, &shown.scene, &nodes, view, self.scale as f32)?,
        };
        Some((handles, nodes))
    }

    /// Tells the editor which cursor to show for what's under the pointer,
    /// if that changed: a handle's, or whether a press would move or pick.
    fn update_cursor(&mut self, at: PointerAt) -> Result<()> {
        if self.tool.makes() {
            // Over the first point, a press closes the pen's path.
            let closes = self.hit(at).zip(self.pen.as_ref()).is_some_and(|(hit, pen)| {
                pen.on(&self.aim(hit.point, hit.per_pixel, at.modifiers)) == On::First
            });
            return self.set_cursor(if closes { CursorKind::Pointer } else { CursorKind::Crosshair });
        }
        if self.tool == Tool::Points {
            return self.set_cursor(match self.grab_at(at) {
                Some(Grab::Point(_) | Grab::Handle(..)) => CursorKind::Move,
                Some(Grab::Edge(..)) => CursorKind::Pointer,
                None if self.hover.is_some() => CursorKind::Pointer,
                None => CursorKind::Default,
            });
        }
        if self.tool == Tool::Text {
            let over = self.text_at(at).is_some();
            return self.set_cursor(if over { CursorKind::Text } else { CursorKind::Crosshair });
        }
        if self.tool == Tool::Bucket {
            let paints = self.fillable_at(at).is_some();
            return self.set_cursor(if paints { CursorKind::Crosshair } else { CursorKind::Default });
        }
        let Some(hit) = self.hit(at) else { return Ok(()) };
        let grip = self.selection_handles().and_then(|(handles, _)| {
            let grip = handles.grip_at(self.screen(at), hit.view, self.scale as f32)?;
            Some(handles.cursor(grip, hit.view))
        });
        let selected = self.host.project().map(|p| self.selection.shown(p, hit.comp)).unwrap_or_default();
        let cursor = match (grip, hit.node) {
            (Some(cursor), _) => cursor,
            (None, Some(node)) if selected.contains(&node) => CursorKind::Move,
            (None, Some(_)) => CursorKind::Pointer,
            (None, None) => CursorKind::Default,
        };
        self.set_cursor(cursor)
    }

    /// Drops a move, scale, rotate, drawing, or grid paint in progress, and its preview.
    fn cancel_edit(&mut self) {
        if matches!(
            self.gesture,
            Some(Gesture::Edit(_) | Gesture::Points(_) | Gesture::Draw(_) | Gesture::GridPaint(_))
        ) {
            if matches!(self.gesture, Some(Gesture::GridPaint(_))) {
                self.renderer.clear_cache();
            }
            self.gesture = None;
            self.dirty = true;
        }
    }

    /// What's under the pointer, or `None` with nothing to pick from yet
    /// (no document or surface).
    fn hit(&self, at: PointerAt) -> Option<Hit> {
        let project = shown_project(&self.gesture, &self.pen, &self.host)?;
        let framing = self.framing(project)?;
        let shown = Shown::now(project, &self.transport);
        let marker = marker_reach(framing.view, self.scale as f32);
        let picker =
            pick::Picker::new(&project.compositions[&shown.comp], self.renderer.typesetter(), marker);
        let point = framing.view.inverse().transform_point2(Vec2::new(at.x, at.y) * self.scale as f32);
        // The view maps stage units to physical pixels.
        let per_pixel = self.scale as f32 / framing.view.matrix2.x_axis.x;
        // Points are a shape's, so that tool reaches into groups.
        let deep = at.modifiers.ctrl || self.tool == Tool::Points;
        let node = picker.pick(&shown.scene, point, deep, PICK_SLOP * per_pixel);
        let origin = shown.origin.unwrap_or(Vec2::ZERO);
        Some(Hit { comp: shown.comp, node, point, per_pixel, view: framing.view, origin })
    }

    /// What a double-click pressed at `at` opens, inside groups too: an
    /// instance to enter, or a text whose words to edit. None with another
    /// tool, or with Shift (which toggles the selection).
    fn opened_at(&self, at: PointerAt) -> Option<(CompId, NodeId)> {
        if self.tool != Tool::Select || at.modifiers.shift {
            return None;
        }
        self.any_instance_at(at).or_else(|| self.text_at(at))
    }

    /// The text at `at`, inside groups too, with any tool.
    fn text_at(&self, at: PointerAt) -> Option<(CompId, NodeId)> {
        let deep = PointerAt { modifiers: Modifiers { ctrl: true, ..at.modifiers }, ..at };
        let hit = self.hit(deep)?;
        hit.node.filter(|n| self.is_text(hit.comp, *n)).map(|node| (hit.comp, node))
    }

    /// The instance at `at`, inside groups too, with any tool.
    fn any_instance_at(&self, at: PointerAt) -> Option<(CompId, NodeId)> {
        // Ctrl picks the deepest node; an instance's own content isn't
        // the edited composition's, so that's never deeper than it.
        let deep = PointerAt { modifiers: Modifiers { ctrl: true, ..at.modifiers }, ..at };
        let hit = self.hit(deep)?;
        let node = hit.node?;
        let kind = &self.host.project()?.compositions.get(&hit.comp)?.nodes.get(&node)?.kind;
        matches!(kind, backstage_core::NodeKind::Instance(_)).then_some((hit.comp, node))
    }

    /// A right-click (EP-25): picks as a plain press does, with any tool,
    /// starts nothing, and asks the editor for its menu.
    fn open_menu(&mut self, at: PointerAt) -> Result<()> {
        if self.held || self.pen.is_some() {
            return Ok(());
        }
        let Some(hit) = self.hit(at) else { return Ok(()) };
        if !self.keeps_selection(&hit, at) {
            self.pick_shape(&hit, false)?;
        }
        self.dirty = true;
        let instance = self.any_instance_at(at).map(|(_, node)| node);
        self.send(&ToTools::Menu { comp: hit.comp, x: at.x, y: at.y, instance })
    }

    /// Whether a right-click at `at` leaves the selection alone: it's on a
    /// selected node, or one inside a selected node. That's by the deepest
    /// node there, since a plain press (or one with the Points tool) may pick
    /// a group around the selected node (or something inside it). With Ctrl,
    /// which asks for the deepest node, only if that one is selected.
    fn keeps_selection(&self, hit: &Hit, at: PointerAt) -> bool {
        let Some(project) = self.host.project() else { return false };
        let Some(comp) = project.compositions.get(&hit.comp) else { return false };
        let selected = self.selection.shown(project, hit.comp);
        let deep = PointerAt { modifiers: Modifiers { ctrl: true, ..at.modifiers }, ..at };
        let node = self.hit(deep).and_then(|h| h.node);
        node.is_some_and(|n| {
            if at.modifiers.ctrl { selected.contains(&n) } else { is_within(comp, n, &selected) }
        })
    }

    /// A press picks (ADR 0005): the stage changes its mirror at once and
    /// returns the `Picked` to report, or `None` if the selection stays.
    /// - On a node: it becomes the selection, unless already selected (so
    ///   a drag can move a whole multi-selection). Shift toggles it.
    /// - On nothing: clears the selection. Shift leaves it alone.
    fn pick_on_press(&mut self, hit: &Hit, shift: bool) -> Option<ToTools> {
        let comp = hit.comp;
        let current = self.selection.shown(self.host.project()?, comp);
        let (nodes, mode) = match hit.node {
            Some(n) if shift => (vec![n], PickMode::Toggle),
            Some(n) if current.contains(&n) => return None,
            Some(n) => (vec![n], PickMode::Replace),
            None if shift || current.is_empty() => return None,
            None => (Vec::new(), PickMode::Replace),
        };
        self.selection = selection::Selection::set(comp, mode.apply(&current, &nodes));
        Some(ToTools::Picked { comp, nodes, mode })
    }

    /// A marquee over stage rect `rect` picks what it touches: replacing
    /// the selection (already cleared by the press), or adding with Shift.
    /// `None` if that changes nothing, or `comp` is no longer shown.
    fn pick_marquee(&mut self, comp: CompId, rect: Rect, shift: bool, deep: bool) -> Option<ToTools> {
        let project = self.host.project()?;
        let shown = Shown::now(project, &self.transport);
        if shown.comp != comp {
            return None;
        }
        let marker = marker_reach(self.framing(project)?.view, self.scale as f32);
        let nodes = pick::Picker::new(&project.compositions[&comp], self.renderer.typesetter(), marker)
            .in_rect(&shown.scene, rect, deep);
        let current = self.selection.shown(project, comp);
        let mode = if shift { PickMode::Add } else { PickMode::Replace };
        let after = mode.apply(&current, &nodes);
        if after == current {
            return None;
        }
        self.selection = selection::Selection::set(comp, after);
        Some(ToTools::Picked { comp, nodes, mode })
    }

    /// Where the stage sits in the current surface.
    fn framing(&self, project: &Project) -> Option<Framing> {
        let size = self.target.as_ref()?.size();
        let s = &project.settings;
        let stage = (s.stage_width as f32, s.stage_height as f32);
        let scale = self.scale as f32;
        let (center, zoom) = match self.zoom {
            Zoom::At { center, scale } if Vec2::from(center).is_finite() && scale.is_finite() => {
                (center.into(), scale.clamp(Zoom::MIN, Zoom::MAX))
            }
            _ => match self.fit_art(project, size) {
                Some((_, center, zoom)) => (center, zoom),
                None => return Some(frame_stage(size, stage, scale, Presentation::Editor, s.pixel_art)),
            },
        };
        Some(Framing::around(size, stage, center, zoom * scale))
    }

    /// What `Zoom::Fit` shows of a composition that isn't a scene's, in
    /// a surface of `size` physical pixels: the composition, the stage point
    /// at the middle of its art, and the logical pixels per stage unit that
    /// fit it, or its origin at 100% if it draws nothing. `None` for
    /// a scene's, where the whole stage fits.
    fn fit_art(&self, project: &Project, size: (u32, u32)) -> Option<(CompId, Vec2, f32)> {
        let shown = Shown::now(project, &self.transport);
        let origin = shown.origin?;
        if let Some(held) = self.fitted.filter(|(comp, ..)| *comp == shown.comp) {
            return Some(held);
        }
        let comp = &project.compositions[&shown.comp];
        // A light's marker has no size of its own: just where it is.
        let picker = pick::Picker::new(comp, self.renderer.typesetter(), 0.0);
        let Some(art) = picker.bounds(&shown.scene, comp.root) else {
            return Some((shown.comp, origin, 1.0));
        };
        let room = Vec2::new(size.0 as f32, size.1 as f32) / self.scale as f32 - 2.0 * STAGE_MARGIN;
        let extent = art.max - art.min;
        let zoom = if extent.max_element() > 1e-3 { (room / extent).min_element() } else { 1.0 };
        Some((shown.comp, (art.min + art.max) / 2.0, zoom.clamp(Zoom::MIN, Zoom::MAX)))
    }

    /// Draws a frame and announces it. Nothing to show until there's a
    /// surface, a document, and a texture that the editor isn't using; it
    /// stays dirty until then.
    fn draw(&mut self) -> Result<()> {
        let size = self.target.as_ref().map(Target::size);
        if let (Zoom::Fit, Some(project), Some(size)) = (self.zoom, self.host.project(), size) {
            self.fitted = self.fit_art(project, size);
        }
        self.follow_root();
        // Tell the editor where the stage is first, if that changed, so it
        // can map what this frame shows.
        let framing = self.host.project().and_then(|p| self.framing(p));
        if let Some(framing) = framing {
            let s = self.scale as f32;
            let origin = framing.view.translation / s;
            let msg = ToTools::Framing {
                origin: (origin.x, origin.y),
                scale: framing.view.matrix2.x_axis.x / s,
                zoom: self.zoom_id,
            };
            if self.framing_sent.as_ref() != Some(&msg) {
                self.send(&msg)?;
                self.framing_sent = Some(msg);
            }
        }
        // And which points are selected, for the tool's buttons.
        let points = self.points_target().map(|(target, _)| target);
        let state = points.as_ref().map(|t| t.state(self.points.within(t))).unwrap_or_default();
        if state != self.points_sent {
            self.send(&ToTools::Points(state))?;
            self.points_sent = state;
        }
        // And how far along the pen's path is, for its keys and buttons.
        let state = self.pen.as_ref().map(Pen::state).unwrap_or_default();
        if state != self.pen_sent {
            self.send(&ToTools::Pen(state))?;
            self.pen_sent = state;
        }
        let aim = self.pointer.zip(framing).map(|(at, framing)| {
            let point = framing.view.inverse().transform_point2(self.screen(at));
            self.aim(point, self.scale as f32 / framing.view.matrix2.x_axis.x, at.modifiers)
        });
        let project = shown_project(&self.gesture, &self.pen, &self.host);
        let (Some(t), Some(project), Some(framing)) = (self.target.as_mut(), project, framing) else {
            return Ok(());
        };
        let Some(slot) = t.free_slot(self.seq + 1) else { return Ok(()) };
        let shown = Shown::now(project, &self.transport);
        let view = framing.view;
        let marker = marker_reach(view, self.scale as f32);
        let picker =
            pick::Picker::new(&project.compositions[&shown.comp], self.renderer.typesetter(), marker);
        let selected = self.selection.shown(project, shown.comp);
        // A live marquee previews what it would pick; otherwise the hover.
        let marquee = match &self.gesture {
            Some(Gesture::Marquee { comp, from, to, deep, live: true, .. }) if *comp == shown.comp => {
                Rect::around([*from, *to]).map(|rect| (rect, *deep))
            }
            _ => None,
        };
        let preview = match marquee {
            Some((rect, deep)) => picker.in_rect(&shown.scene, rect, deep),
            None => self.hover.into_iter().collect(),
        };
        let hovered = preview.into_iter().filter(|n| !selected.contains(n));
        let hovered: Vec<NodeId> = hovered.collect();
        let placing = match &self.gesture {
            Some(Gesture::Place(placing)) => Some(placing.id),
            _ => None,
        };
        // Lights first, under the selection's marks: a marker each, and the
        // rings of those selected, hovered, or being placed.
        let mut overlay = light_marks(&shown.scene, |light| {
            if placing == Some(light.node) || selected.contains(&light.top) {
                Some(SELECTION)
            } else if hovered.contains(&light.top) {
                Some(HOVER)
            } else {
                None
            }
        });
        let marks = selected.iter().map(|&n| (n, SELECTION)).chain(hovered.iter().map(|&n| (n, HOVER)));
        // One selected node gets its handles instead of a box, with the
        // tool that drags them.
        let handles = match selected[..] {
            [] => None,
            _ if self.tool != Tool::Select => None,
            [node] if picker.draws_only_lights(&shown.scene, node) => None,
            [node] => handles_for(&picker, &shown.scene, node, view, self.scale as f32),
            _ => shared_handles_for(&picker, &shown.scene, &selected, view, self.scale as f32),
        };
        let single = handles.as_ref().filter(|h| !h.corners_only);
        let bare = single.is_some() || points.is_some();
        let boxed = marks.filter(|(n, color)| !(bare && *color == SELECTION && selected == [*n]));
        overlay.extend(boxed.filter_map(|(n, color)| {
            Some(Overlay::Box { rect: picker.bounds(&shown.scene, n)?, color, outset: BOX_OUTSET })
        }));
        if let Some(handles) = &handles {
            overlay.extend(handles.overlay());
        }
        if let Some(target) = &points {
            overlay.extend(target.marks(self.points.within(target), view, self.scale as f32));
        }
        if let Some(pen) = &self.pen {
            overlay.extend(pen.marks(aim.as_ref(), view, self.scale as f32));
        }
        if let Some(Gesture::Draw(drawing)) = &self.gesture
            && self.mode == DrawMode::Cut
        {
            overlay.extend(drawing.cut_marks(&shown.scene, view, self.scale as f32));
        }
        if let Some((rect, _)) = marquee {
            overlay.push(Overlay::Fill { rect, color: MARQUEE });
            overlay.push(Overlay::Box { rect, color: SELECTION, outset: 0.0 });
        }
        let active_grid = match &self.gesture {
            Some(Gesture::GridPaint(paint)) => &paint.grid,
            _ => &self.prefs.level_grid,
        };
        let comp_origin = shown.origin.unwrap_or(Vec2::ZERO);
        if self.tool == Tool::Grid
            && let Some(at) = self.pointer
            && (!self.held || matches!(self.gesture, Some(Gesture::GridPaint(_))))
        {
            let pointer_stage = view.inverse().transform_point2(Vec2::new(at.x, at.y) * self.scale as f32);
            let erase = match &self.gesture {
                Some(Gesture::GridPaint(paint)) => paint.erase,
                _ => self.stamp.erase || at.modifiers.alt,
            };
            if let Some(marks) = grid_paint::cell_overlay(active_grid, comp_origin, pointer_stage, erase) {
                overlay.extend(marks);
            }
        }
        let grid = if self.tool == Tool::Grid {
            grid_paint::frame_grid(active_grid, comp_origin)
        } else {
            self.prefs.spatial_snap.then_some(backstage_render::Grid {
                spacing: Vec2::splat(self.prefs.spatial_grid),
                origin: comp_origin,
            })
        };
        let frame = Frame {
            project,
            assets: self.host.assets(),
            scene: &shown.scene,
            scale: self.scale as f32,
            presentation: Presentation::Editor,
            framing: Some(framing),
            outlines: &shown.outlines,
            origin_marker: shown.origin,
            overlay: &overlay,
            grid,
            view: self.prefs.view,
            preview_light: self
                .prefs
                .preview_light
                .then(|| {
                    let size = t.size();
                    let rest = Vec2::new(size.0 as f32, size.1 as f32) * LIGHT_REST;
                    // With no light of its own, the composition would go
                    // dark whenever the pointer left.
                    let p = self.pointer.map(|at| Vec2::new(at.x, at.y) * self.scale as f32);
                    p.or(shown.scene.lights.is_empty().then_some(rest))
                })
                .flatten()
                .map(|p| view.inverse().transform_point2(p)),
        };
        self.seq += 1;
        t.draw(&self.gpu, &mut self.renderer, &frame, slot, self.seq)?;
        let ready = ToTools::FrameReady { generation: t.generation(), slot, seq: self.seq };
        self.dirty = false;
        self.send(&ready)
    }
}

/// Does `work`, which can take seconds, with a heartbeat every `interval`
/// meanwhile: the editor kills a stage it doesn't hear from.
fn busy<T: Send>(
    socket: &mut impl std::io::Write,
    interval: Duration,
    work: impl FnOnce() -> T + Send,
) -> Result<T> {
    std::thread::scope(|scope| {
        let (done, wait) = mpsc::channel();
        let worker = scope.spawn(move || {
            let _ = done.send(work());
        });
        loop {
            match wait.recv_timeout(interval) {
                Ok(result) => return Ok(result),
                Err(mpsc::RecvTimeoutError::Timeout) => write_message(socket, &ToTools::Heartbeat)?,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let Err(panic) = worker.join() else { bail!("the work ended without a result") };
                    std::panic::resume_unwind(panic)
                }
            }
        }
    })
}

/// What a shape being drawn is shown with: one that cuts, unless it's a
/// `line`, only leaves a hole, so it has no paint, and its edge is marked.
fn preview_paint(mode: DrawMode, paint: &DrawPaint, line: bool) -> DrawPaint {
    if mode != DrawMode::Cut || line {
        return *paint;
    }
    DrawPaint { fill: Color::rgba8(0, 0, 0, 0), filled: true, outlined: false, ..*paint }
}

/// What's under the pointer.
struct Hit {
    /// The composition shown.
    comp: CompId,
    /// The node a click there picks (Ctrl: the deepest one).
    node: Option<NodeId>,
    /// The pointer in stage coordinates.
    point: Vec2,
    /// Stage units per logical pixel.
    per_pixel: f32,
    /// Stage coordinates to physical pixels.
    view: glam::Affine2,
    /// Where the shown composition's origin is drawn (not at the top-left
    /// corner when the editor entered a composition).
    origin: Vec2,
}

/// Whether a press at `from` is a drag once the pointer is at `to`.
fn dragged(from: PointerAt, to: PointerAt) -> bool {
    Vec2::new(to.x - from.x, to.y - from.y).length() >= DRAG_THRESHOLD
}

/// Whether `node` is one of `tops` or below one.
fn is_within(comp: &backstage_core::Composition, node: NodeId, tops: &[NodeId]) -> bool {
    tops.contains(&node)
        || tops.iter().filter_map(|top| comp.nodes.get(top)).any(|top| is_within(comp, node, &top.children))
}

/// A press-drag-release in progress on the stage. Stage state (ADR 0005):
/// lost if the stage restarts, and dropped by `CancelGesture`.
enum Gesture {
    /// Pressed on empty space at `from` (stage coordinates): a marquee to
    /// `to`, once the pointer has moved far enough to be `live`. `shift`
    /// was held at the press (add, don't replace); `deep` is Ctrl now.
    Marquee { comp: CompId, from: Vec2, to: Vec2, shift: bool, deep: bool, live: bool },
    /// Pressed on a selected node (moves the selection) or on one of its
    /// handles (scales or rotates it), once the pointer has moved far
    /// enough. Boxed: it holds the preview project.
    Edit(Box<EditDrag>),
    /// Pressed with the light tool: a light placed at the press, its
    /// radius following a drag. Boxed: it holds the preview project.
    Place(Box<Placing>),
    /// Pressed with a drawing tool (DE-2). Boxed: it holds the preview
    /// project.
    Draw(Box<Drawing>),
    /// Pressed with the Points tool on a point, handle, or edge (DE-4).
    /// Boxed: it holds the preview project.
    Points(Box<PointsGesture>),
    /// Pressed with the Grid tool: stamps or erases composition instances across
    /// visited cells. Boxed: it holds the preview project.
    GridPaint(Box<GridPaint>),
}

/// A press or drag with the Points tool, what releasing it commits, and the
/// document with that in.
struct PointsGesture {
    drag: PointDrag,
    command: Option<Command>,
    preview: Option<Preview>,
}

/// The shape `target` names, in `project`.
fn shape_of<'p>(project: &'p Project, target: &Points) -> Option<&'p backstage_core::Shape> {
    match &project.compositions.get(&target.comp)?.nodes.get(&target.node)?.kind {
        backstage_core::NodeKind::Shape(shape) => Some(shape),
        _ => None,
    }
}

/// The light tool's press (DE-40): where the light goes, and the document
/// with it in, shown until the release commits it.
struct Placing {
    comp: CompId,
    /// The new node's ID, picked here (commands never pick IDs).
    id: NodeId,
    /// Where the press was, in stage coordinates.
    from: Vec2,
    /// Stage coordinates to the root's own, where the light goes.
    into_root: glam::Affine2,
    /// Where the light goes, in the root's own space.
    at: Vec2,
    light: backstage_core::Light,
    /// The new light's radius when the press doesn't drag.
    default_radius: f32,
    /// The pointer has moved far enough to be setting the radius.
    live: bool,
    preview: Project,
}

impl Placing {
    /// What releasing commits, against `document`.
    fn command(&self, document: &Project) -> Option<Command> {
        edit::place_light(document, self.comp, self.id, self.at, self.light)
    }

    /// The pointer is at stage point `to`: once it has moved far enough,
    /// its distance from the press is the radius (back to the default if
    /// it returns). `per_pixel`: stage units per logical pixel.
    fn update(&mut self, to: Vec2, per_pixel: f32) {
        let reach = self.into_root.transform_vector2(to - self.from).length();
        self.live |= self.from.distance(to) >= DRAG_THRESHOLD * per_pixel;
        self.light.radius = if self.live { reach.max(1.0) } else { self.default_radius };
        let node = self.preview.compositions.get_mut(&self.comp).and_then(|c| c.nodes.get_mut(&self.id));
        if let Some(node) = node {
            node.kind = backstage_core::NodeKind::Light(self.light);
        }
    }
}

/// How far a light's marker reaches from its centre in stage units, under
/// `view` (stage to physical pixels) at `scale` physical pixels per
/// logical one.
fn marker_reach(view: glam::Affine2, scale: f32) -> f32 {
    LIGHT_MARKER_RADIUS * scale / view.matrix2.x_axis.x
}

/// The lights' marks (DE-40): a marker for each, in its colour, and for
/// those `rings` gives a colour, its radius as a ring and its height as a
/// fainter dashed one inside.
fn light_marks(
    scene: &Scene,
    rings: impl Fn(&backstage_core::LightItem) -> Option<[f32; 4]>,
) -> Vec<Overlay> {
    let mut marks = Vec::new();
    for light in &scene.lights {
        if let Some(color) = rings(light) {
            let faint = [color[0], color[1], color[2], color[3] * 0.6];
            marks.push(Overlay::Circle {
                center: light.position,
                radius: light.radius,
                color,
                dashed: false,
            });
            marks.push(Overlay::Circle {
                center: light.position,
                radius: light.height,
                color: faint,
                dashed: true,
            });
        }
    }
    for light in &scene.lights {
        let c = light.color;
        marks.push(Overlay::LightMarker { at: light.position, color: [c.r, c.g, c.b, 1.0] });
    }
    marks
}

/// Dragging selected nodes or their handles: a live preview on a copy of
/// the document, and the command to commit on release.
struct EditDrag {
    comp: CompId,
    kind: DragKind,
    /// Where the press was, in stage coordinates.
    from: Vec2,
    /// Where the composition's origin is drawn: subtracted from stage
    /// points to get the composition's own coordinates.
    origin: Vec2,
    nodes: Vec<NodeId>,
    /// The playhead the edit is made at, once the drag is live.
    at: Option<At>,
    /// What releasing commits: the move so far, if it changes anything.
    command: Option<Command>,
    preview: Option<Preview>,
}

/// The document with a drag's provisional command applied, and how to take
/// it back off before applying the next one.
struct Preview {
    project: Project,
    undo: Option<Command>,
}

impl Preview {
    /// Shows `document` with `command` in place of the one shown before:
    /// the project to draw.
    fn show<'p>(
        preview: &'p mut Option<Preview>,
        document: &Project,
        command: &Option<Command>,
    ) -> &'p Project {
        let preview = preview.get_or_insert_with(|| Preview { project: document.clone(), undo: None });
        if let Some(undo) = preview.undo.take() {
            undo.apply(&mut preview.project).expect("undoing the last preview step");
        }
        if let Some(command) = command {
            preview.undo = command.apply(&mut preview.project).ok();
        }
        &preview.project
    }
}

/// What an edit drag does.
enum DragKind {
    /// The whole selection follows the pointer.
    Move,
    /// A scale handle: `handle` follows the pointer while `anchor` (the
    /// opposite handle; Alt: the pivot) stays. Shift keeps a corner's aspect.
    /// All in the node's own space; `grab` is where the press was from the
    /// handle, on the stage.
    Scale { node: NodeId, handle: Vec2, anchor: Vec2, pivot: Vec2, corner: bool, grab: Vec2 },
    /// A rotate zone: turns about the pivot (Shift: in 15° steps).
    Rotate { node: NodeId },
    /// A corner of several nodes' shared box: they all scale evenly about
    /// the opposite corner (Alt: the centre). Stage coordinates.
    SharedScale { handle: Vec2, anchor: Vec2, centre: Vec2, grab: Vec2 },
    /// Past a corner of the shared box: they all turn about its centre
    /// (Shift: in 15° steps).
    SharedRotate { centre: Vec2 },
}

/// The grid drags snap to, or 0 when snapping is off.
fn snap_spacing(prefs: &EditorPrefs) -> f32 {
    if prefs.spatial_snap { prefs.spatial_grid } else { 0.0 }
}

impl EditDrag {
    /// The pointer is at `to` with `modifiers` held: rebuilds the command
    /// against `document` and the preview, once live. `spacing` is the
    /// grid to snap to, in the composition's own space (0: no snapping).
    fn update(&mut self, document: &Project, spacing: f32, to: Vec2, modifiers: Modifiers) {
        let Some(at) = self.at else { return };
        let (from, to_local) = (self.from - self.origin, to - self.origin);
        self.command = match self.kind {
            DragKind::Move => {
                let mut delta = to - self.from;
                if let Some(&primary) = self.nodes.last() {
                    delta = edit::snapped_move(document, self.comp, &at, primary, delta, spacing);
                }
                edit::move_nodes(document, self.comp, &at, &self.nodes, delta)
            }
            DragKind::Scale { node, handle, anchor, pivot, corner, grab } => {
                let anchor = if modifiers.alt { pivot } else { anchor };
                let uniform = modifiers.shift && corner;
                let target = edit::snap(to_local - grab, spacing);
                edit::scale_node(document, self.comp, &at, node, handle, anchor, target, uniform)
            }
            DragKind::Rotate { node } => {
                let snap = modifiers.shift.then_some(ROTATE_SNAP);
                edit::rotate_node(document, self.comp, &at, node, from, to_local, snap)
            }
            DragKind::SharedScale { handle, anchor, centre, grab } => {
                let anchor = if modifiers.alt { centre } else { anchor };
                let target = edit::snap(to_local - grab, spacing) + self.origin;
                let (span, reach) = (handle - anchor, target - anchor);
                let factor =
                    if span.length_squared() > 1e-9 { reach.dot(span) / span.length_squared() } else { 1.0 };
                let factor = if factor.abs() < 1e-3 { 1e-3f32.copysign(factor) } else { factor };
                let about = anchor - self.origin;
                edit::transform_nodes(document, self.comp, &at, &self.nodes, about, 0.0, factor)
            }
            DragKind::SharedRotate { centre } => {
                let angle = |p: Vec2| (p - centre).to_angle();
                let mut swept = (angle(to) - angle(self.from)).to_degrees();
                if modifiers.shift {
                    swept = (swept / ROTATE_SNAP).round() * ROTATE_SNAP;
                }
                edit::transform_nodes(document, self.comp, &at, &self.nodes, centre - self.origin, swept, 1.0)
            }
        };
        Preview::show(&mut self.preview, document, &self.command);
    }
}

/// The handles for `node`: its box in its own space, padded by
/// `BOX_OUTSET` logical pixels on screen (so it clears edges it shares with
/// the stage), its world transform, and its pivot. `view` maps the stage to
/// physical pixels, `scale` of them per logical pixel.
fn handles_for(
    picker: &pick::Picker,
    scene: &Scene,
    node: NodeId,
    view: glam::Affine2,
    scale: f32,
) -> Option<Handles> {
    let local = picker.local_bounds(scene, node)?;
    let state = scene.nodes.get(&node)?;
    // Physical pixels per local unit, along each of the node's axes.
    let m = (view * state.world).matrix2;
    let per_unit = Vec2::new(m.x_axis.length(), m.y_axis.length()).max(Vec2::splat(1e-6));
    let pad = Vec2::splat(BOX_OUTSET * scale) / per_unit;
    Some(Handles { local, pad, world: state.world, pivot: state.props.transform.pivot, corners_only: false })
}

/// Several nodes' shared handles: a stage-aligned box around them all,
/// padded clear of their own boxes, with its centre as the pivot.
fn shared_handles_for(
    picker: &pick::Picker,
    scene: &Scene,
    nodes: &[NodeId],
    view: glam::Affine2,
    scale: f32,
) -> Option<Handles> {
    let rect = nodes.iter().filter_map(|&n| picker.bounds(scene, n)).reduce(Rect::union)?;
    let pad = Vec2::splat(SHARED_OUTSET * scale / view.matrix2.x_axis.x);
    let centre = (rect.min + rect.max) / 2.0;
    Some(Handles { local: rect, pad, world: glam::Affine2::IDENTITY, pivot: centre, corners_only: true })
}

/// What the stage shows: the drag's preview while a move is live, the
/// document with the path being drawn, or the document.
fn shown_project<'a>(
    gesture: &'a Option<Gesture>,
    pen: &'a Option<Pen>,
    host: &'a DocumentHost,
) -> Option<&'a Project> {
    match gesture {
        Some(Gesture::Edit(drag)) if drag.preview.is_some() => drag.preview.as_ref().map(|p| &p.project),
        Some(Gesture::Place(placing)) => Some(&placing.preview),
        Some(Gesture::Draw(drawing)) => drawing.sketch.preview().or(host.project()),
        Some(Gesture::Points(drag)) if drag.preview.is_some() => drag.preview.as_ref().map(|p| &p.project),
        Some(Gesture::GridPaint(paint)) => Some(&paint.preview),
        _ => pen.as_ref().and_then(|pen| pen.sketch.preview()).or(host.project()),
    }
}

/// The edited composition as the editor shows it right now: the root
/// unless the editor entered another one, which is shown on its own with
/// its origin at the stage centre. Hidden nodes are left out.
struct Shown<'p> {
    comp: CompId,
    scene: Scene<'p>,
    outlines: Vec<Option<Color>>,
    /// Where the origin was moved to, if it was.
    origin: Option<Vec2>,
}

impl<'p> Shown<'p> {
    fn now(project: &'p Project, transport: &transport::Transport) -> Self {
        let comp = transport.composition().filter(|c| project.compositions.contains_key(c));
        let comp = comp.unwrap_or(project.home());
        let now = Instant::now();
        let scene = evaluate_from(project, &transport.state(comp, now), comp, transport.now(now));
        let origin = edit::shown_origin(project, comp);
        // Hide and outline: editor-only, so applied here, never in evaluate.
        let (scene, outlines) = view::editor_view(project, comp, scene, origin.unwrap_or(Vec2::ZERO));
        Self { comp, scene, outlines, origin }
    }
}

/// Command-line arguments: `--connect <addr>`, the tools process's loopback
/// listener, and `--share-frames` if a texture-sharing channel was handed over
/// (standard input on Linux via `backstage_protocol::fds`, or an inherited
/// Mach port on macOS via `backstage_protocol::mach_ports`).
#[derive(Debug, PartialEq)]
struct Args {
    connect: SocketAddr,
    share_frames: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args> {
    let usage = "usage: backstage_stage --connect <addr> [--share-frames]";
    let mut connect = None;
    let mut share_frames = false;
    while let Some(flag) = args.next() {
        if flag == "--share-frames" && !share_frames {
            share_frames = true;
            continue;
        }
        if flag != "--connect" {
            bail!("unknown argument {flag:?}; {usage}");
        }
        let value = args.next().with_context(|| format!("{flag} needs a value; {usage}"))?;
        let addr: SocketAddr =
            value.parse().with_context(|| format!("{value:?} is not an address; {usage}"))?;
        if connect.replace(addr).is_some() {
            bail!("{flag} given twice; {usage}");
        }
    }
    Ok(Args { connect: connect.context(usage)?, share_frames })
}

/// Forwards incoming messages to the main loop. The channel disconnects when
/// the connection closes, which the main loop treats as shutdown.
fn spawn_reader(mut socket: TcpStream) -> mpsc::Receiver<ToStage> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(msg) = read_message::<ToStage>(&mut socket) {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::{Args, ToTools, busy, is_disconnect, parse_args, read_message};
    use anyhow::Context;
    use std::io;
    use std::time::Duration;

    fn args(list: &[&str]) -> impl Iterator<Item = String> {
        list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn long_work_keeps_the_heart_beating() {
        let mut sent = Vec::new();
        let work = || {
            std::thread::sleep(Duration::from_millis(200));
            7
        };
        assert_eq!(busy(&mut sent, Duration::from_millis(20), work).unwrap(), 7);
        let first: ToTools = read_message(&mut sent.as_slice()).unwrap();
        assert_eq!(first, ToTools::Heartbeat);
    }

    #[test]
    fn recognizes_peer_disconnect_errors_including_winsock_abort() {
        for kind in
            [io::ErrorKind::BrokenPipe, io::ErrorKind::ConnectionReset, io::ErrorKind::ConnectionAborted]
        {
            let bare = anyhow::Error::new(io::Error::new(kind, "peer gone"));
            assert!(is_disconnect(&bare), "{kind:?}");
            let wrapped = Err::<(), _>(io::Error::new(kind, "peer gone")).context("writing").unwrap_err();
            assert!(is_disconnect(&wrapped), "wrapped {kind:?}");
        }
        let other = anyhow::Error::new(io::Error::new(io::ErrorKind::TimedOut, "slow"));
        assert!(!is_disconnect(&other));
    }

    #[test]
    fn parses_connect() {
        assert_eq!(
            parse_args(args(&["--connect", "127.0.0.1:4321"])).unwrap(),
            Args { connect: "127.0.0.1:4321".parse().unwrap(), share_frames: false }
        );
        assert!(parse_args(args(&["--share-frames", "--connect", "127.0.0.1:4321"])).unwrap().share_frames);
    }

    #[test]
    fn rejects_bad_arguments() {
        for bad in [
            &[][..],
            &["--connect"],
            &["--conn", "127.0.0.1:1"],
            &["--connect", "/run/x.sock"],
            &["--connect", "127.0.0.1:1", "extra"],
            &["--project", "p", "--connect", "127.0.0.1:1"],
            &["--connect", "127.0.0.1:1", "--connect", "127.0.0.1:2"],
            &["--socket", "/x"],
            &["--share-frames"],
            &["--connect", "127.0.0.1:1", "--share-frames", "--share-frames"],
        ] {
            assert!(parse_args(args(bad)).is_err(), "{bad:?}");
        }
    }
}

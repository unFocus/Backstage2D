//! Integration tests: the real stage binary on the software adapter, driven
//! over the real protocol.

mod common;

use backstage_core::sample::{self, ids};
use backstage_core::{
    Asset, AssetId, AssetKind, Color, Node, NodeId, NodeKind, ProjectSettings, Props, Text, Time,
};
use backstage_edit::{Command, Document, Entry};
use backstage_protocol::{AssetBytes, PointerAt, PointerEvent, Snapshot, ToStage, ToTools, Token, link};
use backstage_render::{HOVER, PASTEBOARD};
use common::{Launch, StageHarness, color_close};
use std::io;
use std::time::{Duration, Instant};

fn pasteboard() -> [f32; 4] {
    [PASTEBOARD.r as f32, PASTEBOARD.g as f32, PASTEBOARD.b as f32, 1.0]
}

fn resize(stage: &mut StageHarness, width: u32, height: u32) -> u64 {
    stage.send(&ToStage::Resize { width, height, scale: 1.0 });
    stage.recv_until(|m| match m {
        ToTools::Surface { generation, width: w, height: h, stride, .. } => {
            assert_eq!((*w, *h), (width, height));
            assert!(*stride >= width * 4 && stride % 256 == 0, "stride {stride}");
            Some(*generation)
        }
        _ => None,
    })
}

fn stage_interior(stage: &mut StageHarness) -> [u8; 4] {
    // Near the stage's top-left corner, where the sample draws nothing.
    stage.next_frame().pixel(60, 45)
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

fn set_background(color: Color) -> Entry {
    let settings = ProjectSettings { background: color, ..sample::bounce().settings };
    Entry::Do(Command::SetSettings(settings))
}

#[test]
fn shows_nothing_until_a_document_is_loaded() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    resize(&mut stage, 64, 64);
    // Well over a second of 60 Hz ticks: heartbeats, but no frames.
    let mut heartbeats = 0;
    while heartbeats < 2 {
        match stage.recv() {
            ToTools::FrameReady { .. } => panic!("frame before Load"),
            ToTools::Heartbeat => heartbeats += 1,
            _ => {}
        }
    }
    stage.load_sample();
    stage.next_frame();
}

#[test]
fn loads_a_project_directory() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples/bounce.bs2d");
    let project = backstage_core::load(std::path::Path::new(dir)).unwrap();
    let mut stage = StageHarness::spawn();
    stage.handshake();
    let (seq, hash) = stage.load(Snapshot::of(&project).unwrap(), vec![]);
    assert_eq!((seq, hash), (0, Document::new(project).hash()));
    resize(&mut stage, 550, 400);
    // The sample's green ground strip spans the stage's bottom (stage y 340..400).
    let frame = stage.next_frame();
    assert!(
        color_close(
            frame.pixel(275, 360),
            [0x6a as f32 / 255.0, 0xbf as f32 / 255.0, 0x4b as f32 / 255.0, 1.0]
        ),
        "{:?}",
        frame.pixel(275, 360)
    );
}

#[test]
fn load_replays_the_log() {
    let log = vec![set_background(Color::rgb8(255, 0, 0)), Entry::Undo, Entry::Redo];
    let expected = Document::replay(sample::bounce(), &log).unwrap();
    let mut stage = StageHarness::spawn();
    stage.handshake();
    let loaded = stage.load(Snapshot::of(&sample::bounce()).unwrap(), log);
    assert_eq!(loaded, (3, expected.hash()));
    resize(&mut stage, 320, 200);
    assert!(color_close(stage_interior(&mut stage), RED));
}

#[test]
fn committed_edits_undo_and_redo_show_on_stage() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 320, 200);
    assert!(color_close(stage_interior(&mut stage), [1.0; 4]));

    let red = set_background(Color::rgb8(255, 0, 0));
    assert_eq!(stage.submit(7, red.clone()), ToTools::Committed { seq: 1, request: Some(7), entry: red });
    assert!(color_close(stage_interior(&mut stage), RED));

    assert_eq!(
        stage.submit(8, Entry::Undo),
        ToTools::Committed { seq: 2, request: Some(8), entry: Entry::Undo }
    );
    assert!(color_close(stage_interior(&mut stage), [1.0; 4]));

    assert_eq!(
        stage.submit(9, Entry::Redo),
        ToTools::Committed { seq: 3, request: Some(9), entry: Entry::Redo }
    );
    assert!(color_close(stage_interior(&mut stage), RED));
}

/// A font, and a big red line of text in it on the sample's stage: one
/// entry that declares the asset and uses it.
fn add_text() -> (AssetBytes, Entry) {
    let font = AssetId::from_raw(0xf0_0001);
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf"
    ))
    .unwrap();
    let asset = Asset { name: "font".into(), path: "assets/font.ttf".into(), kind: AssetKind::Font };
    let text = Text::new("HHH", font, 200.0, Color::rgb8(255, 0, 0));
    let node = Node::new("label", NodeKind::Text(text)).with_rest(Props::at(20.0, 250.0));
    let entry = Entry::Do(Command::Batch(vec![
        Command::AddAsset { id: font, asset },
        Command::AddNode {
            comp: ids::STAGE,
            parent: ids::STAGE_ROOT,
            index: 0,
            id: NodeId::from_raw(0xf0_1000),
            node: Box::new(node),
        },
    ]));
    (AssetBytes { files: vec![(font.raw(), bytes)] }, entry)
}

#[test]
fn assets_arrive_before_the_entry_that_declares_them() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 320, 200);
    assert_eq!(stage.next_frame().count(RED), 0);

    let (bytes, entry) = add_text();
    let ToTools::Rejected { request: 1, reason } = stage.submit(1, entry.clone()) else {
        panic!("committed an asset with no bytes")
    };
    assert!(reason.contains("no bytes"), "{reason}");

    stage.send(&ToStage::PutAssets(bytes.clone()));
    // Sending the same bytes again is fine.
    stage.send(&ToStage::PutAssets(bytes.clone()));
    assert_eq!(
        stage.submit(2, entry.clone()),
        ToTools::Committed { seq: 1, request: Some(2), entry: entry.clone() }
    );
    let red = stage.next_frame().count(RED);
    assert!(red > 500, "the text drew {red} red pixels");

    // A new stage replays the log, with the bytes sent in `Load`.
    let mut again = StageHarness::spawn();
    again.handshake();
    let expected = Document::replay(sample::bounce(), std::slice::from_ref(&entry)).unwrap();
    assert_eq!(
        again.load_with(Snapshot::of(&sample::bounce()).unwrap(), bytes, vec![entry]),
        (1, expected.hash())
    );
    resize(&mut again, 320, 200);
    // The sample plays with no transport, so its balls cover a little more
    // or less of the text by now.
    let replayed = again.next_frame().count(RED);
    assert!(replayed > 500, "the replayed text drew {replayed} red pixels");
}

/// Sets the playhead, and returns once every later frame reflects it: the
/// stage answers requests in order, so a rejected no-op makes a barrier.
/// A paused stage draws only when something changes, and its frame for the
/// new playhead may come before the barrier's answer, so a pointer `Leave`
/// after the barrier makes sure one more frame follows it.
fn transport(stage: &mut StageHarness, animation: Option<backstage_core::AnimId>, secs: f64, playing: bool) {
    show(stage, None, animation, secs, playing);
}

/// Like [`transport`], also choosing the composition shown.
fn show(
    stage: &mut StageHarness,
    composition: Option<backstage_core::CompId>,
    animation: Option<backstage_core::AnimId>,
    secs: f64,
    playing: bool,
) {
    stage.send(&ToStage::Transport { composition, animation, time: Time::from_secs_f64(secs), playing });
    stage.send(&ToStage::Submit { request: u64::MAX, entry: Entry::Redo });
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    stage.recv_until(|m| matches!(m, ToTools::Rejected { request: u64::MAX, .. }).then_some(()));
}

#[test]
fn another_composition_is_shown_on_its_own_around_the_stage_centre() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 550, 400);
    let orange = |p: [u8; 4]| p[0] > 200 && (90..200).contains(&p[1]) && p[2] < 100;
    // The editor frames a 550 × 400 stage in a 550 × 400 viewport with a
    // margin; the stage centre is the viewport centre either way. Sample
    // just off it, clear of the origin mark's arms but inside the ball.
    let centre = |stage: &mut StageHarness| stage.next_frame().pixel(283, 208);

    show(&mut stage, None, None, 0.0, false);
    assert!(!orange(centre(&mut stage)), "the root has nothing at the centre: {:?}", centre(&mut stage));

    // At 0.5 s the bounce lands: the body sits on its origin.
    show(&mut stage, Some(ids::BALL), None, 0.5, false);
    assert!(orange(centre(&mut stage)), "the ball, centred: {:?}", centre(&mut stage));

    show(&mut stage, Some(backstage_core::CompId::from_raw(1)), None, 0.5, false);
    assert!(!orange(centre(&mut stage)), "an unknown composition falls back to the root");
}

#[test]
fn the_transport_pauses_seeks_and_picks_the_animation() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 275, 200);

    transport(&mut stage, None, 0.5, false);
    let paused = stage.next_frame().pixels;

    transport(&mut stage, None, 1.5, false);
    assert!(stage.next_frame().pixels != paused, "seeking moves the scene");

    transport(&mut stage, Some(ids::STAGE_MAIN), 0.5, false);
    assert!(stage.next_frame().pixels == paused, "`main` is the root's default animation");
    transport(&mut stage, Some(backstage_core::AnimId::from_raw(1)), 0.5, false);
    assert!(stage.next_frame().pixels != paused, "an animation the root doesn't have keys nothing");

    transport(&mut stage, None, 0.5, true);
    let first = stage.next_frame().pixels;
    std::thread::sleep(Duration::from_millis(100));
    assert!(stage.next_frame().pixels != first, "a playing stage moves");
}

#[test]
fn hidden_nodes_leave_the_editor_stage_and_undo_brings_them_back() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 550, 400);
    let green = [0x6a as f32 / 255.0, 0xbf as f32 / 255.0, 0x4b as f32 / 255.0, 1.0];
    // The ground strip, inside the editor's framing of the stage.
    let ground = |stage: &mut StageHarness| stage.next_frame().pixel(275, 360);
    assert!(color_close(ground(&mut stage), green), "{:?}", ground(&mut stage));

    let hide = Entry::Do(Command::SetNodeFlags {
        comp: ids::STAGE,
        node: ids::GROUND,
        flags: backstage_core::NodeFlags { hidden: true, ..Default::default() },
    });
    assert!(matches!(stage.submit(1, hide), ToTools::Committed { seq: 1, .. }));
    assert!(color_close(ground(&mut stage), [1.0; 4]), "hidden: the white stage shows");

    assert!(matches!(stage.submit(2, Entry::Undo), ToTools::Committed { seq: 2, .. }));
    assert!(color_close(ground(&mut stage), green), "shown again");
}

#[test]
fn rejected_entries_use_no_sequence_number() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Rejected { request: 1, .. }), "before Load");
    stage.load_sample();
    let bad = Entry::Do(Command::RemoveNode { comp: ids::STAGE, node: ids::STAGE_ROOT });
    let ToTools::Rejected { request: 2, reason } = stage.submit(2, bad) else { panic!("expected Rejected") };
    assert!(reason.contains("root node"), "{reason}");
    assert!(matches!(stage.submit(3, set_background(Color::BLACK)), ToTools::Committed { seq: 1, .. }));
}

#[test]
fn bad_document_is_reported_and_fails() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.send(&ToStage::Load { base: Snapshot { files: vec![] }, assets: Default::default(), log: vec![] });
    let log = stage.recv_until(|m| match m {
        ToTools::Log(line) => Some(line.clone()),
        _ => None,
    });
    assert!(log.contains("project.ron"), "{log}");
    assert!(!stage.wait_exit().success());
}

#[test]
fn handshake_reports_adapter() {
    let mut stage = StageHarness::spawn();
    assert!(!stage.handshake().is_empty());
}

#[test]
fn streams_frames_after_resize() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 320, 200);
    let frame = stage.next_frame();
    assert_eq!((frame.width, frame.height), (320, 200));
    assert_eq!(frame.pixel(160, 100)[3], 255, "opaque");
    assert!(color_close(frame.pixel(2, 2), pasteboard()), "corner {:?}", frame.pixel(2, 2));
    // Stage interior near its top-left corner is white (no quad goes there).
    assert!(color_close(frame.pixel(60, 45), [1.0; 4]), "stage {:?}", frame.pixel(60, 45));
}

#[test]
fn resize_starts_a_new_generation_and_drops_the_old_ring() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    let first = resize(&mut stage, 320, 200);
    stage.next_frame();
    let second = resize(&mut stage, 400, 300);
    assert!(second > first);
    let frame = stage.next_frame();
    assert_eq!((frame.width, frame.height), (400, 300));
    let files = stage.wait_for_ring_files(|f| f.len() == 1);
    assert_eq!(files.len(), 1, "old ring not removed: {files:?}");
    assert!(files[0].ends_with(&format!("-{second}.frames")), "{files:?}");
}

/// Asks for shared textures that software drawing can make.
#[cfg(target_os = "linux")]
fn offer() -> ToStage {
    ToStage::ShareFrames { modifiers: vec![0] } // plain rows
}

#[cfg(windows)]
fn offer() -> ToStage {
    ToStage::ShareD3d12 { adapter: backstage_share::adapter(&common::software_gpu().device).unwrap() }
}

#[cfg(target_os = "macos")]
fn offer() -> ToStage {
    ToStage::ShareIoSurface
}

/// The generation and size of the shared textures `msg` announces.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn announced(msg: &ToTools) -> Option<(u64, (u32, u32))> {
    match msg {
        ToTools::Shared { generation, width, height, .. }
        | ToTools::SharedD3d12 { generation, width, height, .. }
        | ToTools::SharedIoSurface { generation, width, height, .. } => {
            Some((*generation, (*width, *height)))
        }
        _ => None,
    }
}

/// Asks for shared textures, and returns their generation.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn share(stage: &mut StageHarness) -> u64 {
    stage.send(&offer());
    stage.recv_until(|m| match m {
        ToTools::Shared { .. } | ToTools::SharedD3d12 { .. } | ToTools::SharedIoSurface { .. } => {
            announced(m).map(|(generation, _)| generation)
        }
        ToTools::Surface { .. } => panic!("the stage didn't share its frames"),
        _ => None,
    })
}

/// The slot of the next frame in a shared texture.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn next_shared(stage: &mut StageHarness) -> u32 {
    let current = stage.shared.as_ref().unwrap().generation;
    stage.recv_until(|m| match m {
        ToTools::FrameReady { generation, slot, .. } if *generation == current => Some(*slot),
        _ => None,
    })
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn rows(frame: &common::Frame) -> Vec<&[u8]> {
    let row = frame.width as usize * 4;
    frame.pixels.chunks(frame.stride as usize).map(|r| &r[..row]).collect()
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[test]
fn shared_frames_are_the_ones_the_ring_carries() {
    if !common::can_share() {
        return;
    }
    let mut stage = StageHarness::spawn_sharing();
    stage.handshake();
    stage.load_sample();
    let first = resize(&mut stage, 333, 201);
    transport(&mut stage, None, 0.5, false);
    let copied = stage.next_frame();

    let second = share(&mut stage);
    assert!(second > first);
    let slot = next_shared(&mut stage);
    let shared = stage.shared.as_ref().unwrap().read(slot);
    assert_eq!((shared.width, shared.height), (333, 201));
    assert!(shared.count([1.0; 4]) > 1000, "the sample's white stage shows");
    assert!(rows(&shared) == rows(&copied), "a shared frame differs from a copied one");
    assert_eq!(stage.wait_for_ring_files(|f| f.is_empty()), Vec::<String>::new());

    // A resize keeps sharing.
    stage.send(&ToStage::Resize { width: 128, height: 96, scale: 1.0 });
    let third = stage.recv_until(|m| match m {
        ToTools::Surface { .. } => panic!("a resize ended sharing"),
        _ => announced(m).filter(|(_, size)| *size == (128, 96)).map(|(generation, _)| generation),
    });
    assert!(third > second);
    next_shared(&mut stage);

    // And back to the ring, without a restart.
    stage.send(&ToStage::ShareFrames { modifiers: vec![] });
    stage.recv_until(|m| matches!(m, ToTools::Surface { width: 128, height: 96, .. }).then_some(()));
    resize(&mut stage, 333, 201);
    assert!(rows(&stage.next_frame()) == rows(&copied));
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[test]
fn a_shared_texture_is_left_alone_until_its_released() {
    if !common::can_share() {
        return;
    }
    let mut stage = StageHarness::spawn_sharing();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 64, 64);
    let generation = share(&mut stage);
    // Playing, so it always has a frame to draw.
    let mut held: Vec<u32> = (0..4).map(|_| next_shared(&mut stage)).collect();
    let last = held[3];
    held.sort();
    assert_eq!(held, [0, 1, 2, 3], "a texture was drawn into while in use");
    assert_eq!(stage.frames_for(Duration::from_millis(300)), 0, "nothing is free to draw into");

    stage.send(&ToStage::Release { generation: generation - 1, slot: 1 });
    stage.send(&ToStage::Release { generation, slot: 99 });
    assert_eq!(stage.frames_for(Duration::from_millis(300)), 0, "those weren't its textures");

    // The editor still hears where the stage is, which it asked for.
    stage.send(&ToStage::Zoom { id: 77, zoom: backstage_protocol::Zoom::Fit });
    stage.recv_until(|m| match m {
        ToTools::Framing { zoom: 77, .. } => Some(()),
        ToTools::FrameReady { .. } => panic!("drew into a texture in use"),
        _ => None,
    });

    let slot = (last + 2) % 4;
    stage.send(&ToStage::Release { generation, slot });
    assert_eq!(next_shared(&mut stage), slot);
}

/// Frames go on through the ring when they can't be shared, and the log says
/// why.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[test]
fn a_stage_that_cannot_share_copies() {
    if !common::can_share() {
        return;
    }
    let falls_back = |mut stage: StageHarness, offer: ToStage, reason: &str| {
        stage.handshake();
        stage.load_sample();
        resize(&mut stage, 64, 64);
        stage.send(&offer);
        let mut said = String::new();
        stage.recv_until(|m| match m {
            ToTools::Log(line) => {
                said.clone_from(line);
                None
            }
            ToTools::Shared { .. } | ToTools::SharedD3d12 { .. } | ToTools::SharedIoSurface { .. } => {
                panic!("shared anyway")
            }
            ToTools::Surface { .. } => Some(()),
            _ => None,
        });
        assert!(said.starts_with("copying frames: ") && said.contains(reason), "{said:?}");
        stage.next_frame();
    };
    #[cfg(target_os = "linux")]
    {
        let unknown = ToStage::ShareFrames { modifiers: vec![0xdead] };
        falls_back(StageHarness::spawn_sharing(), unknown, "can't read any texture layout");
        falls_back(StageHarness::spawn(), offer(), "no socket");
    }
    #[cfg(windows)]
    falls_back(StageHarness::spawn(), ToStage::ShareD3d12 { adapter: u64::MAX }, "different GPUs");
    #[cfg(target_os = "macos")]
    falls_back(StageHarness::spawn(), offer(), "no Mach port");
}

/// However fast the size changes, every announced texture can still be opened.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn textures_can_be_taken_after_the_next_ones_are_made() {
    let mut stage = StageHarness::spawn_sharing();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 64, 64);
    share(&mut stage);
    for i in 0..20 {
        stage.send(&ToStage::Resize { width: 100 + i, height: 80, scale: 1.0 });
    }
    // The harness takes each as it reads of it, long after the stage moved on.
    std::thread::sleep(Duration::from_millis(500));
    stage.recv_until(|m| announced(m).filter(|(_, size)| *size == (119, 80)));
    // One it has finished drawing, by now.
    let slot = next_shared(&mut stage);
    assert_eq!(stage.shared.as_ref().unwrap().read(slot).width, 119);
}

#[test]
fn same_size_resize_is_ignored() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    resize(&mut stage, 320, 200);
    stage.send(&ToStage::Resize { width: 320, height: 200, scale: 1.0 });
    // Follow the duplicate resize on the same stream with a synchronous
    // request, so its reply proves the stage already processed `Resize`
    // without waiting on heartbeats.
    stage.send(&ToStage::Submit { request: 1, entry: Entry::Undo });
    stage.recv_until(|m| match m {
        ToTools::Surface { .. } => panic!("same-size resize created a second surface"),
        ToTools::Rejected { request: 1, .. } => Some(()),
        _ => None,
    });
}

#[test]
fn shutdown_exits_cleanly_and_removes_files() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, 64, 64);
    stage.next_frame();
    stage.send(&ToStage::Shutdown);
    assert!(stage.wait_exit().success());
    assert_eq!(stage.ring_files(), Vec::<String>::new());
}

#[test]
fn closing_the_socket_stops_the_stage() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    resize(&mut stage, 64, 64);
    stage.close_socket();
    assert!(stage.wait_exit().success(), "tools going away is a clean shutdown");
    assert_eq!(stage.ring_files(), Vec::<String>::new());
}

#[test]
fn a_stage_with_the_wrong_token_is_never_accepted() {
    let launch = std::cell::RefCell::new(Launch::new(true, Some(&Token([9; 16]).to_hex())));
    let listener = launch.borrow().listener.try_clone().unwrap();
    // Turned away by `accept_until`, the stage sees its socket closed and
    // exits, ending the wait right away instead of sitting out a timeout.
    let err = link::accept_until(&listener, &common::TOKEN, common::TIMEOUT, &|| {
        launch.borrow_mut().child.try_wait().unwrap().is_some()
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotConnected);
}

#[test]
fn a_stage_without_a_token_refuses_to_start() {
    let mut launch = Launch::new(true, None);
    assert!(!launch.wait_exit().success());
}

#[test]
fn protocol_mismatch_is_an_error() {
    let mut stage = StageHarness::spawn();
    stage.send(&ToStage::Hello { version: 9999 });
    assert!(!stage.wait_exit().success());
}

#[test]
fn moving_onto_a_node_draws_its_hover_box() {
    let mut stage = ready_to_click();
    let (x, y) = stage_to_view(VIEW, centre_of(ids::GROUND));
    stage.send(&move_to(x, y));
    let (ex, ey) = hover_edge(VIEW);
    let deadline = Instant::now() + common::TIMEOUT;
    while Instant::now() < deadline {
        if hovered(stage.next_frame().pixel(ex, ey)) {
            return;
        }
    }
    panic!("the hover box never appeared");
}

/// The pixel on the top edge of the ground's hover box (2 px above the
/// strip, on white) in a `size` viewport at scale 1.
fn hover_edge(size: (u32, u32)) -> (u32, u32) {
    let (x, y) = stage_to_view(size, backstage_core::Vec2::new(275.0, 340.0));
    (x as u32, (y - 2.0).floor() as u32)
}

fn hovered(pixel: [u8; 4]) -> bool {
    color_close(pixel, mix(HOVER, [1.0; 4]))
}

fn move_to(x: f32, y: f32) -> ToStage {
    ToStage::Pointer(PointerEvent::Move(PointerAt::new(x, y)))
}

/// Paused and untouched, the stage draws nothing; input is drawn right
/// away, in one frame, without waiting for a tick.
#[test]
fn a_paused_stage_idles_until_input_arrives() {
    let mut stage = ready_to_click();
    // The barrier may leave one more frame in flight; let it land.
    stage.next_frame();
    stage.frames_for(Duration::from_millis(200));
    stage.assert_no_frame_for(Duration::from_millis(300));

    let (x, y) = stage_to_view(VIEW, centre_of(ids::GROUND));
    let (ex, ey) = hover_edge(VIEW);
    stage.send(&move_to(x, y));
    assert!(hovered(stage.next_frame().pixel(ex, ey)), "the move, in the next frame");
    stage.assert_no_frame_for(Duration::from_millis(100));

    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    assert!(!hovered(stage.next_frame().pixel(ex, ey)), "gone after Leave");
    stage.assert_no_frame_for(Duration::from_millis(100));
}

/// Pointer → frame latency on the stage side: time from sending `Pointer`
/// until a published frame shows its effect (the ground's hover box
/// appearing or going). Excludes the GTK upload
/// and compositor. Uses the real GPU unless BACKSTAGE_WGPU_FALLBACK=1.
///
/// `cargo test -p backstage_stage --test stage_protocol -- --ignored --nocapture latency`
#[test]
#[ignore]
fn latency_probe() {
    let fallback = std::env::var(backstage_render::FALLBACK_ENV).is_ok_and(|v| v == "1");
    let mut stage = StageHarness::spawn_with_fallback(fallback);
    let adapter = stage.handshake();
    stage.load_sample();
    resize(&mut stage, 1280, 720);
    // Paused, as the editor's stage starts: only input makes frames.
    transport(&mut stage, None, 0.0, false);
    stage.next_frame();

    // Alternate onto the ground and off it, onto the pasteboard: its hover
    // box comes and goes (picking and drawing both count).
    let size = (1280, 720);
    let ground = stage_to_view(size, centre_of(ids::GROUND));
    let (ex, ey) = hover_edge(size);
    let mut samples = Vec::new();
    for i in 0..60u32 {
        let on = i % 2 == 0;
        let (x, y) = if on { ground } else { (20.0, 20.0) };
        stage.send(&move_to(x, y));
        let sent = Instant::now();
        loop {
            if hovered(stage.next_frame().pixel(ex, ey)) == on {
                samples.push(sent.elapsed());
                break;
            }
            assert!(sent.elapsed() < Duration::from_secs(2), "the hover box never changed");
        }
    }
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "latency on {adapter}: min {:.1} ms, median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        ms(samples[0]),
        ms(samples[samples.len() / 2]),
        ms(samples[samples.len() * 95 / 100]),
        ms(samples[samples.len() - 1]),
    );
}

/// Where stage point `p` is in a `size` viewport at scale 1, in the
/// editor's framing: what the tools process would report for it.
fn stage_to_view(size: (u32, u32), p: backstage_core::Vec2) -> (f32, f32) {
    let s = sample::bounce().settings;
    let framing = backstage_render::frame_stage(
        size,
        (s.stage_width as f32, s.stage_height as f32),
        1.0,
        backstage_render::Presentation::Editor,
        false,
    );
    framing.view.transform_point2(p).into()
}

/// The centre of everything `node` (a node of the sample's stage) draws at
/// time zero, in stage coordinates.
fn centre_of(node: backstage_core::NodeId) -> backstage_core::Vec2 {
    let b = bounds_of(node);
    (b.min + b.max) / 2.0
}

/// The bounds of everything `node` draws at time zero.
fn bounds_of(node: backstage_core::NodeId) -> backstage_render::pick::Rect {
    let project = sample::bounce();
    let scene = backstage_core::evaluate(&project, &backstage_core::World::default(), Time::ZERO);
    scene
        .items
        .iter()
        .filter(|i| i.top == node)
        .filter_map(|i| backstage_render::pick::item_bounds(i, &Default::default()))
        .reduce(backstage_render::pick::Rect::union)
        .unwrap()
}

const VIEW: (u32, u32) = (550, 400);

/// A click (press and release) at stage point `p`.
fn click(stage: &mut StageHarness, p: backstage_core::Vec2, modifiers: backstage_protocol::Modifiers) {
    let (x, y) = stage_to_view(VIEW, p);
    let at = PointerAt { x, y, modifiers };
    stage.send(&ToStage::Pointer(PointerEvent::Down(at)));
    stage.send(&ToStage::Pointer(PointerEvent::Up(at)));
}

/// The `Picked` messages the stage sent before answering a barrier.
fn picks(stage: &mut StageHarness) -> Vec<ToTools> {
    stage.send(&ToStage::Submit { request: u64::MAX, entry: Entry::Redo });
    let mut picked = Vec::new();
    stage.recv_until(|m| match m {
        ToTools::Picked { .. } => {
            picked.push(m.clone());
            None
        }
        ToTools::Rejected { request: u64::MAX, .. } => Some(()),
        _ => None,
    });
    picked
}

fn picked(nodes: Vec<backstage_core::NodeId>, mode: backstage_protocol::PickMode) -> Vec<ToTools> {
    vec![ToTools::Picked { comp: ids::STAGE, nodes, mode }]
}

fn ready_to_click() -> StageHarness {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, VIEW.0, VIEW.1);
    transport(&mut stage, None, 0.0, false);
    stage
}

#[test]
fn clicks_pick_toggle_and_clear_the_selection() {
    use backstage_protocol::{Modifiers, PickMode};
    let shift = Modifiers { shift: true, ..Default::default() };
    let mut stage = ready_to_click();
    let (ground, ball) = (centre_of(ids::GROUND), centre_of(ids::FREE_BALL));

    click(&mut stage, ground, Modifiers::default());
    assert_eq!(picks(&mut stage), picked(vec![ids::GROUND], PickMode::Replace));
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(picks(&mut stage), [], "already selected: unchanged");

    click(&mut stage, ball, shift);
    assert_eq!(picks(&mut stage), picked(vec![ids::FREE_BALL], PickMode::Toggle));
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(picks(&mut stage), [], "part of a multi-selection: kept for a drag");
    click(&mut stage, ground, shift);
    assert_eq!(picks(&mut stage), picked(vec![ids::GROUND], PickMode::Toggle), "toggled out");

    let empty = backstage_core::Vec2::new(10.0, 10.0);
    click(&mut stage, empty, shift);
    assert_eq!(picks(&mut stage), [], "Shift on nothing: unchanged");
    click(&mut stage, empty, Modifiers::default());
    assert_eq!(picks(&mut stage), picked(vec![], PickMode::Replace), "cleared");
    click(&mut stage, empty, Modifiers::default());
    assert_eq!(picks(&mut stage), [], "already empty");
}

/// The `Enter` messages the stage sent before answering a barrier.
fn enters(stage: &mut StageHarness) -> Vec<backstage_core::NodeId> {
    stage.send(&ToStage::Submit { request: u64::MAX, entry: Entry::Redo });
    let mut nodes = Vec::new();
    stage.recv_until(|m| match m {
        ToTools::Enter { comp: ids::STAGE, node } => {
            nodes.push(*node);
            None
        }
        ToTools::Rejected { request: u64::MAX, .. } => Some(()),
        _ => None,
    });
    nodes
}

#[test]
fn double_clicking_an_instance_asks_to_enter_it() {
    use backstage_core::{Node, NodeId, NodeKind, Vec2};
    use backstage_protocol::{Modifiers, Tool};
    let double = |stage: &mut StageHarness, p: Vec2, modifiers| {
        click(stage, p, modifiers);
        click(stage, p, modifiers);
        let (x, y) = stage_to_view(VIEW, p);
        stage.send(&ToStage::DoubleClick(PointerAt { x, y, modifiers }));
        enters(stage)
    };
    let plain = Modifiers::default();
    let mut stage = ready_to_click();
    let ball = centre_of(ids::FREE_BALL);

    assert_eq!(double(&mut stage, ball, plain), [ids::FREE_BALL]);
    assert_eq!(double(&mut stage, centre_of(ids::GROUND), plain), [], "a shape");
    assert_eq!(double(&mut stage, Vec2::splat(10.0), plain), [], "nothing there");
    assert_eq!(double(&mut stage, ball, Modifiers { shift: true, ..plain }), [], "Shift toggles");

    // The second click was a short drag.
    click(&mut stage, ball, plain);
    let (x, y) = stage_to_view(VIEW, ball);
    stage.send(&ToStage::DoubleClick(PointerAt::new(x + 5.0, y)));
    assert_eq!(enters(&mut stage), []);

    stage.send(&ToStage::Tool(Tool::Points));
    assert_eq!(double(&mut stage, ball, plain), [], "another tool");
    stage.send(&ToStage::Tool(Tool::Select));

    // Inside a group, where a click selects the group.
    let group = NodeId::from_raw(0x6709);
    let node = Box::new(Node::new("Group", NodeKind::Group));
    let into = Entry::Do(Command::Batch(vec![
        Command::AddNode { comp: ids::STAGE, parent: ids::STAGE_ROOT, index: 0, id: group, node },
        Command::MoveNode { comp: ids::STAGE, node: ids::FREE_BALL, parent: group, index: 0 },
    ]));
    assert!(matches!(stage.submit(1, into), ToTools::Committed { .. }));
    assert_eq!(double(&mut stage, ball, plain), [ids::FREE_BALL]);
}

/// Right-clicks stage point `p`: what the stage picked, and the instance
/// its `Menu` named, if it answered with one.
fn right_click(
    stage: &mut StageHarness,
    p: backstage_core::Vec2,
    modifiers: backstage_protocol::Modifiers,
) -> (Vec<ToTools>, Option<Option<backstage_core::NodeId>>) {
    let (x, y) = stage_to_view(VIEW, p);
    stage.send(&ToStage::Menu(PointerAt { x, y, modifiers }));
    stage.send(&ToStage::Sync(77));
    let (mut picked, mut menu) = (Vec::new(), None);
    stage.recv_until(|m| {
        match m {
            ToTools::Picked { .. } => {
                assert!(menu.is_none(), "the menu is for what was picked");
                picked.push(m.clone());
            }
            ToTools::Menu { comp: ids::STAGE, x: at_x, y: at_y, instance } => {
                assert_eq!((*at_x, *at_y), (x, y));
                menu = Some(*instance);
            }
            ToTools::Synced(77) => return Some(()),
            _ => {}
        }
        None
    });
    (picked, menu)
}

#[test]
fn a_right_click_picks_whats_there_then_asks_for_the_menu() {
    use backstage_core::{Node, NodeId, NodeKind, Vec2};
    use backstage_protocol::{Modifiers, PickMode, Tool};
    let plain = Modifiers::default();
    let mut stage = ready_to_click();
    let (ground, ball, nowhere) = (centre_of(ids::GROUND), centre_of(ids::FREE_BALL), Vec2::splat(10.0));
    let replaced = |nodes| picked(nodes, PickMode::Replace);

    assert_eq!(right_click(&mut stage, ground, plain), (replaced(vec![ids::GROUND]), Some(None)));
    assert_eq!(
        right_click(&mut stage, ball, plain),
        (replaced(vec![ids::FREE_BALL]), Some(Some(ids::FREE_BALL)))
    );
    // Part of a multi-selection: all of it stays.
    click(&mut stage, ground, Modifiers { shift: true, ..plain });
    assert_eq!(picks(&mut stage).len(), 1);
    assert_eq!(right_click(&mut stage, ball, plain), (vec![], Some(Some(ids::FREE_BALL))));
    assert_eq!(right_click(&mut stage, ground, plain), (vec![], Some(None)));
    assert_eq!(right_click(&mut stage, nowhere, plain), (replaced(vec![]), Some(None)));
    assert_eq!(right_click(&mut stage, nowhere, plain), (vec![], Some(None)), "nothing to clear");

    // With another tool it still only picks.
    stage.send(&ToStage::Tool(Tool::Rectangle));
    assert_eq!(right_click(&mut stage, ground, plain), (replaced(vec![ids::GROUND]), Some(None)));
    stage.send(&ToStage::Tool(Tool::Select));

    // Inside a group: the group is picked, or with Ctrl what's in it. Either
    // way the instance can be entered.
    let group = NodeId::from_raw(0x6709);
    let node = Box::new(Node::new("Group", NodeKind::Group));
    let into = Entry::Do(Command::Batch(vec![
        Command::AddNode { comp: ids::STAGE, parent: ids::STAGE_ROOT, index: 0, id: group, node },
        Command::MoveNode { comp: ids::STAGE, node: ids::FREE_BALL, parent: group, index: 0 },
    ]));
    assert!(matches!(stage.submit(1, into), ToTools::Committed { .. }));
    assert_eq!(right_click(&mut stage, ball, plain), (replaced(vec![group]), Some(Some(ids::FREE_BALL))));
    let ctrl = Modifiers { ctrl: true, ..plain };
    assert_eq!(
        right_click(&mut stage, ball, ctrl),
        (replaced(vec![ids::FREE_BALL]), Some(Some(ids::FREE_BALL)))
    );
    // It's selected now, so a plain right-click keeps it, not its group.
    assert_eq!(right_click(&mut stage, ball, plain), (vec![], Some(Some(ids::FREE_BALL))));
    // And a selected group stays with the Points tool, which reaches into it.
    right_click(&mut stage, nowhere, plain);
    assert_eq!(right_click(&mut stage, ball, plain).0, replaced(vec![group]));
    stage.send(&ToStage::Tool(Tool::Points));
    assert_eq!(right_click(&mut stage, ball, plain), (vec![], Some(Some(ids::FREE_BALL))));
}

#[test]
fn a_right_click_waits_out_drags_and_paths() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, PenAction, Tool};
    let plain = Modifiers::default();
    let mut stage = ready_to_click();
    let (ground, ball) = (centre_of(ids::GROUND), centre_of(ids::FREE_BALL));
    press_and_move(&mut stage, ball, ball + Vec2::new(20.0, 0.0));
    assert_eq!(picks(&mut stage).len(), 1);
    assert_eq!(right_click(&mut stage, ground, plain), (vec![], None), "during a drag");
    stage.send(&ToStage::CancelGesture);
    release(&mut stage, ball);

    stage.send(&ToStage::Tool(Tool::Pen));
    click(&mut stage, Vec2::splat(20.0), plain);
    assert_eq!(right_click(&mut stage, ground, plain), (vec![], None), "a path is being drawn");
    stage.send(&ToStage::Pen(PenAction::RemoveLast));
    assert_eq!(right_click(&mut stage, ground, plain).1, Some(None));
}

#[test]
fn a_double_click_enters_what_the_second_press_was_on() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let plain = Modifiers::default();
    let at = |p| {
        let (x, y) = stage_to_view(VIEW, p);
        PointerAt::new(x, y)
    };
    let mut stage = ready_to_click();

    // Playback moves the ball on before the double-click is reported.
    let ball = centre_of(ids::SYNCED_BALL);
    click(&mut stage, ball, plain);
    assert!(centre_at(ids::SYNCED_BALL, 0.25).distance(ball) > 60.0, "elsewhere by then");
    click(&mut stage, ball, plain);
    transport(&mut stage, None, 0.25, false);
    stage.send(&ToStage::DoubleClick(at(ball)));
    assert_eq!(enters(&mut stage), [ids::SYNCED_BALL], "where it was pressed");
    transport(&mut stage, None, 0.0, false);

    // A drag that comes back to where it started is still a drag.
    let ball = centre_of(ids::FREE_BALL);
    click(&mut stage, ball, plain);
    press_and_move(&mut stage, ball, ball + Vec2::new(20.0, 0.0));
    stage.send(&ToStage::Pointer(PointerEvent::Move(at(ball))));
    release(&mut stage, ball);
    stage.send(&ToStage::DoubleClick(at(ball)));
    assert_eq!(enters(&mut stage), [], "dragged there and back");

    // Escape during the second press.
    click(&mut stage, ball, plain);
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(ball))));
    stage.send(&ToStage::CancelGesture);
    release(&mut stage, ball);
    stage.send(&ToStage::DoubleClick(at(ball)));
    assert_eq!(enters(&mut stage), [], "cancelled");
}

#[test]
fn double_clicking_a_handle_enters_only_what_is_selected() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let plain = Modifiers::default();
    let double = |stage: &mut StageHarness, p: Vec2| {
        click(stage, p, plain);
        click(stage, p, plain);
        let (x, y) = stage_to_view(VIEW, p);
        stage.send(&ToStage::DoubleClick(PointerAt::new(x, y)));
        enters(stage)
    };
    let mut stage = ready_to_click();

    // The free ball, moved onto the handle in the middle of the ground's top.
    let b = handle_box(ids::GROUND);
    let handle = Vec2::new((b.min.x + b.max.x) / 2.0, b.min.y);
    let mut rest = sample::bounce().compositions[&ids::STAGE].nodes[&ids::FREE_BALL].rest;
    rest.transform.position += handle - centre_of(ids::FREE_BALL);
    let onto = Entry::Do(Command::SetRest { comp: ids::STAGE, node: ids::FREE_BALL, rest });
    assert!(matches!(stage.submit(1, onto), ToTools::Committed { .. }));

    click(&mut stage, Vec2::new(b.min.x + 20.0, (b.min.y + b.max.y) / 2.0), plain);
    assert_eq!(picks(&mut stage), picked(vec![ids::GROUND], backstage_protocol::PickMode::Replace));
    assert_eq!(double(&mut stage, handle), [], "the ground's handle");
    assert_eq!(picks(&mut stage), [], "which picked nothing");

    // With the ground not selected, the ball is what's there; then its own
    // handle, over it, still enters it.
    click(&mut stage, Vec2::new(10.0, 10.0), plain);
    assert_eq!(double(&mut stage, handle), [ids::FREE_BALL]);
    let ball = bounds_of(ids::FREE_BALL);
    let edge = handle + Vec2::new((ball.max.x - ball.min.x) / 2.0 - 1.0, 0.0);
    assert_eq!(double(&mut stage, edge), [ids::FREE_BALL], "its own handle");
}

#[test]
fn locked_nodes_let_clicks_through() {
    use backstage_protocol::{Modifiers, PickMode};
    let mut stage = ready_to_click();
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    assert_eq!(picks(&mut stage), picked(vec![ids::FREE_BALL], PickMode::Replace));

    let lock = Entry::Do(Command::SetNodeFlags {
        comp: ids::STAGE,
        node: ids::GROUND,
        flags: backstage_core::NodeFlags { locked: true, ..Default::default() },
    });
    assert!(matches!(stage.submit(1, lock), ToTools::Committed { .. }));
    click(&mut stage, centre_of(ids::GROUND), Modifiers::default());
    assert_eq!(picks(&mut stage), picked(vec![], PickMode::Replace), "nothing under the locked ground");
}

/// A pixel on the top edge of the box around stage rect `min..max`, drawn
/// 2 px outside it: a quarter of the way along, clear of the handles.
fn top_edge(min: backstage_core::Vec2, max: backstage_core::Vec2) -> (u32, u32) {
    let (x0, y0) = stage_to_view(VIEW, min);
    let (x1, _) = stage_to_view(VIEW, max);
    ((x0 + (x1 - x0) / 4.0) as u32, (y0 - 2.0).floor() as u32)
}

#[test]
fn the_selection_and_hover_get_boxes_without_waiting_for_the_editor() {
    use backstage_protocol::Modifiers;
    use backstage_render::{HOVER, SELECTION};
    let mut stage = ready_to_click();
    // The ground strip covers stage y 340..400 across the whole stage.
    let edge = top_edge(backstage_core::Vec2::new(0.0, 340.0), backstage_core::Vec2::new(550.0, 400.0));
    let ground = centre_of(ids::GROUND);

    // The box's row is just above the ground, on white.
    let under = stage.next_frame().pixel(edge.0, edge.1).map(|c| c as f32 / 255.0);
    let (x, y) = stage_to_view(VIEW, ground);
    stage.send(&ToStage::Pointer(PointerEvent::Move(PointerAt::new(x, y))));
    let hovered = stage.next_frame().pixel(edge.0, edge.1);
    assert!(color_close(hovered, mix(HOVER, under)), "hover box over {under:?}: {hovered:?}");

    // The stage shows the pick at once; the editor's echo comes later.
    click(&mut stage, ground, Modifiers::default());
    assert!(color_close(stage.next_frame().pixel(edge.0, edge.1), SELECTION));

    stage.send(&ToStage::Selection { comp: ids::STAGE, nodes: vec![] });
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    // A frame can come between the two (the ground hovered, no longer
    // selected): read one drawn after both, past a barrier.
    picks(&mut stage);
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    let plain = stage.next_frame().pixel(edge.0, edge.1);
    assert!(color_close(plain, under), "no box: {plain:?}");
}

/// `top` (straight alpha) blended over opaque `under`.
fn mix(top: [f32; 4], under: [f32; 4]) -> [f32; 4] {
    let a = top[3];
    [0, 1, 2]
        .map(|i| top[i] * a + under[i] * (1.0 - a))
        .into_iter()
        .chain([1.0])
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

/// The `Framing` the stage reports next.
fn framing(stage: &mut StageHarness) -> ((f32, f32), f32) {
    stage.recv_until(|m| match m {
        ToTools::Framing { origin, scale, .. } => Some((*origin, *scale)),
        _ => None,
    })
}

#[test]
fn the_stage_reports_where_it_sits_in_logical_pixels() {
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    resize(&mut stage, VIEW.0, VIEW.1);
    let (origin, scale) = framing(&mut stage);
    let (x, y) = stage_to_view(VIEW, backstage_core::Vec2::ZERO);
    assert_eq!(origin, (x, y), "the stage's top-left corner");
    let (x1, _) = stage_to_view(VIEW, backstage_core::Vec2::new(550.0, 0.0));
    assert!((scale - (x1 - x) / 550.0).abs() < 1e-5, "{scale}");

    // The same section at scale 2: twice the pixels, the same logical
    // layout, so nothing new to report before its first frame.
    stage.send(&ToStage::Resize { width: VIEW.0 * 2, height: VIEW.1 * 2, scale: 2.0 });
    let generation = stage.recv_until(|m| match m {
        ToTools::Surface { generation, .. } => Some(*generation),
        _ => None,
    });
    let mut reported = Vec::new();
    stage.recv_until(|m| match m {
        ToTools::Framing { .. } => {
            reported.push(m.clone());
            None
        }
        ToTools::FrameReady { generation: g, .. } if *g == generation => Some(()),
        _ => None,
    });
    assert_eq!(reported, [], "unchanged");

    // A new stage size moves it.
    let settings = ProjectSettings { stage_width: 275, ..sample::bounce().settings };
    assert!(matches!(stage.submit(1, Entry::Do(Command::SetSettings(settings))), ToTools::Committed { .. }));
    assert_ne!(framing(&mut stage), (origin, scale));
}

/// A drag from stage point `from` to `to`, with moves in between, as GTK
/// reports one.
fn drag(
    stage: &mut StageHarness,
    from: backstage_core::Vec2,
    to: backstage_core::Vec2,
    modifiers: backstage_protocol::Modifiers,
) {
    let at = |p| {
        let (x, y) = stage_to_view(VIEW, p);
        PointerAt { x, y, modifiers }
    };
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(from))));
    for t in [0.25, 0.5, 1.0] {
        stage.send(&ToStage::Pointer(PointerEvent::Move(at(from.lerp(to, t)))));
    }
    stage.send(&ToStage::Pointer(PointerEvent::Up(at(to))));
}

#[test]
fn a_marquee_selects_what_it_touches() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, PickMode};
    let shift = Modifiers { shift: true, ..Default::default() };
    let mut stage = ready_to_click();
    click(&mut stage, centre_of(ids::GROUND), Modifiers::default());
    picks(&mut stage);

    // From an empty corner to just past the free ball's centre.
    let corner = Vec2::new(300.0, 10.0);
    drag(&mut stage, corner, centre_of(ids::FREE_BALL), Modifiers::default());
    assert_eq!(
        picks(&mut stage),
        [picked(vec![], PickMode::Replace), picked(vec![ids::FREE_BALL], PickMode::Replace)].concat(),
        "cleared on the press, then the marquee"
    );

    // Shift adds, and its press clears nothing.
    let synced = centre_of(ids::SYNCED_BALL);
    drag(&mut stage, Vec2::new(10.0, 10.0), synced, shift);
    assert_eq!(picks(&mut stage), picked(vec![ids::SYNCED_BALL], PickMode::Add));
    drag(&mut stage, Vec2::new(10.0, 10.0), synced, shift);
    assert_eq!(picks(&mut stage), [], "nothing new to add");

    // Too short to be a marquee: just a click on empty stage. It's inside
    // the free ball's bounds, off the ball, so a marquee would pick it.
    let corner = bounds_of(ids::FREE_BALL).min + Vec2::splat(2.0);
    drag(&mut stage, corner, corner + Vec2::splat(1.0), Modifiers::default());
    assert_eq!(picks(&mut stage), picked(vec![], PickMode::Replace), "only the press's clear");
}

#[test]
fn a_marquee_is_drawn_while_dragging_and_can_be_cancelled() {
    use backstage_core::Vec2;
    use backstage_render::MARQUEE;
    let mut stage = ready_to_click();
    let inside = stage_to_view(VIEW, Vec2::new(60.0, 60.0));
    let pixel = |stage: &mut StageHarness| stage.next_frame().pixel(inside.0 as u32, inside.1 as u32);
    let white = pixel(&mut stage);

    let at = |p: Vec2| {
        let (x, y) = stage_to_view(VIEW, p);
        PointerAt::new(x, y)
    };
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(Vec2::new(10.0, 10.0)))));
    stage.send(&ToStage::Pointer(PointerEvent::Move(at(Vec2::new(120.0, 120.0)))));
    let tinted = mix(MARQUEE, white.map(|c| c as f32 / 255.0));
    // Each message may get a frame of its own: wait for the last one's.
    let shows = |stage: &mut StageHarness, color| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if color_close(pixel(stage), color) {
                return true;
            }
        }
        false
    };
    assert!(shows(&mut stage, tinted), "the marquee's fill");

    stage.send(&ToStage::CancelGesture);
    assert!(shows(&mut stage, white.map(|c| c as f32 / 255.0)), "gone");
    stage.send(&ToStage::Pointer(PointerEvent::Up(at(Vec2::new(120.0, 120.0)))));
    assert_eq!(picks(&mut stage), [], "a cancelled marquee picks nothing");
}

/// The picks and commits the stage sent before answering a barrier: an
/// entry always rejected (a redo could commit, after an undo).
fn edits(stage: &mut StageHarness) -> Vec<ToTools> {
    let never = Entry::Do(Command::RemoveNode { comp: ids::STAGE, node: ids::STAGE_ROOT });
    stage.send(&ToStage::Submit { request: u64::MAX, entry: never });
    let mut seen = Vec::new();
    stage.recv_until(|m| match m {
        ToTools::Picked { .. } | ToTools::Committed { .. } => {
            seen.push(m.clone());
            None
        }
        ToTools::Rejected { request: u64::MAX, .. } => Some(()),
        _ => None,
    });
    seen
}

/// The single drag commit among `edits`.
fn drag_commit(edits: &[ToTools]) -> Command {
    let commits: Vec<_> = edits
        .iter()
        .filter_map(|m| match m {
            ToTools::Committed { request: None, entry: Entry::Do(command), .. } => Some(command.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(commits.len(), 1, "{edits:?}");
    commits[0].clone()
}

/// Waits (up to 5 s of frames) for the pixel at stage point `p` to satisfy
/// `ok`.
fn frames_show(stage: &mut StageHarness, p: backstage_core::Vec2, ok: impl Fn([u8; 4]) -> bool) -> bool {
    let (x, y) = stage_to_view(VIEW, p);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if ok(stage.next_frame().pixel(x as u32, y as u32)) {
            return true;
        }
    }
    false
}

fn green(p: [u8; 4]) -> bool {
    color_close(p, [0x6a as f32 / 255.0, 0xbf as f32 / 255.0, 0x4b as f32 / 255.0, 1.0])
}

fn press_and_move(stage: &mut StageHarness, from: backstage_core::Vec2, to: backstage_core::Vec2) {
    let at = |p| {
        let (x, y) = stage_to_view(VIEW, p);
        PointerAt::new(x, y)
    };
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(from))));
    stage.send(&ToStage::Pointer(PointerEvent::Move(at(from.lerp(to, 0.5)))));
    stage.send(&ToStage::Pointer(PointerEvent::Move(at(to))));
}

fn release(stage: &mut StageHarness, p: backstage_core::Vec2) {
    let (x, y) = stage_to_view(VIEW, p);
    stage.send(&ToStage::Pointer(PointerEvent::Up(PointerAt::new(x, y))));
}

#[test]
fn dragging_a_node_commits_one_undoable_move() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_click();
    let ground = centre_of(ids::GROUND);
    drag(&mut stage, ground, ground + Vec2::new(30.0, 0.0), Modifiers::default());
    let edits = edits(&mut stage);
    assert!(matches!(&edits[0], ToTools::Picked { nodes, .. } if nodes == &[ids::GROUND]), "{edits:?}");
    let command = drag_commit(&edits);
    let Command::SetRest { node: ids::GROUND, rest, .. } = &command else { panic!("{command:?}") };
    assert!(rest.transform.position.abs_diff_eq(Vec2::new(30.0, 0.0), 1e-2), "{rest:?}");

    // One entry, so one undo takes it all back.
    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Committed { .. }));
    let undone = Document::replay(sample::bounce(), &[Entry::Do(command), Entry::Undo]).unwrap();
    assert_eq!(undone.project(), &sample::bounce());

    // A press and release without moving changes nothing.
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(self::edits(&mut stage), [], "already selected, not moved");
}

/// The centre of what `node` draws at `secs` on the stage's main animation.
fn centre_at(node: backstage_core::NodeId, secs: f64) -> backstage_core::Vec2 {
    let project = sample::bounce();
    let scene =
        backstage_core::evaluate(&project, &backstage_core::World::default(), Time::from_secs_f64(secs));
    let b = scene
        .items
        .iter()
        .filter(|i| i.top == node)
        .filter_map(|i| backstage_render::pick::item_bounds(i, &Default::default()))
        .reduce(backstage_render::pick::Rect::union)
        .unwrap();
    (b.min + b.max) / 2.0
}

#[test]
fn dragging_an_animated_node_keys_it_at_the_playhead() {
    use backstage_core::{Property, Vec2};
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_click();
    transport(&mut stage, None, 1.0, false);
    // The synced ball's X is animated on `main`; its Y isn't.
    let ball = centre_at(ids::SYNCED_BALL, 1.0);
    drag(&mut stage, ball, ball + Vec2::new(20.0, 10.0), Modifiers::default());
    let command = drag_commit(&edits(&mut stage));
    let Command::Batch(parts) = &command else { panic!("{command:?}") };
    assert!(
        matches!(&parts[..], [
            Command::SetKey { node: ids::SYNCED_BALL, property: Property::X, key, .. },
            Command::SetRest { node: ids::SYNCED_BALL, .. },
        ] if key.at == Time::from_secs(1)),
        "a key for X at 1 s, the rest for Y: {parts:?}"
    );
}

#[test]
fn a_drag_previews_live_and_can_be_cancelled() {
    use backstage_core::Vec2;
    let mut stage = ready_to_click();
    let ground = centre_of(ids::GROUND);
    // 60 up, the strip (stage y 340..400) covers y 300. Off to the side,
    // clear of the pointer's crosshair.
    let above = Vec2::new(100.0, 300.0);
    press_and_move(&mut stage, ground, ground - Vec2::new(0.0, 60.0));
    assert!(frames_show(&mut stage, above, green), "the ground moved up, before any commit");
    assert!(drag_commits(&edits(&mut stage)).is_empty(), "nothing committed while dragging");

    stage.send(&ToStage::CancelGesture);
    assert!(frames_show(&mut stage, above, |p| color_close(p, [1.0; 4])), "back in place");
    release(&mut stage, ground - Vec2::new(0.0, 60.0));
    assert!(drag_commits(&edits(&mut stage)).is_empty(), "a cancelled drag commits nothing");
}

#[test]
fn an_edit_committed_mid_drag_cancels_it() {
    use backstage_core::Vec2;
    let mut stage = ready_to_click();
    let ground = centre_of(ids::GROUND);
    press_and_move(&mut stage, ground, ground + Vec2::new(40.0, 0.0));
    assert!(matches!(stage.submit(1, set_background(Color::BLACK)), ToTools::Committed { .. }));
    release(&mut stage, ground + Vec2::new(40.0, 0.0));
    assert!(drag_commits(&edits(&mut stage)).is_empty(), "the drag was on the old document");
}

/// The stage's own commits among `edits`.
fn drag_commits(edits: &[ToTools]) -> Vec<&ToTools> {
    edits.iter().filter(|m| matches!(m, ToTools::Committed { request: None, .. })).collect()
}

/// `node`'s handle box on the stage, for an unturned node: its bounds,
/// padded 2 logical px as the stage draws it.
fn handle_box(node: backstage_core::NodeId) -> backstage_render::pick::Rect {
    let fit =
        stage_to_view(VIEW, backstage_core::Vec2::X).0 - stage_to_view(VIEW, backstage_core::Vec2::ZERO).0;
    let pad = backstage_core::Vec2::splat(2.0 / fit);
    let b = bounds_of(node);
    backstage_render::pick::Rect { min: b.min - pad, max: b.max + pad }
}

/// The node's rest transform after `command`.
fn transform_after(command: &Command, node: backstage_core::NodeId) -> backstage_core::Transform {
    let mut project = sample::bounce();
    command.apply(&mut project).unwrap();
    project.compositions[&ids::STAGE].nodes[&node].rest.transform
}

#[test]
fn an_edge_handle_scales_one_axis_about_the_opposite_edge() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_click();
    click(&mut stage, centre_of(ids::GROUND), Modifiers::default());
    let b = handle_box(ids::GROUND);
    let right = Vec2::new(b.max.x, (b.min.y + b.max.y) / 2.0);
    drag(&mut stage, right, right + Vec2::new(50.0, 30.0), Modifiers::default());
    let command = drag_commit(&edits(&mut stage));
    let t = transform_after(&command, ids::GROUND);
    // Pressed on the drawn handle (padded out), it moves the true edge by
    // as much as the pointer moved.
    let true_box = bounds_of(ids::GROUND);
    let width = true_box.max.x - true_box.min.x;
    let expected = (width + 50.0) / width;
    assert!((t.scale.x - expected).abs() < 1e-3 && t.scale.y == 1.0, "only X: {t:?}");
    // The left edge stays where it was.
    let left = t.position.x + t.scale.x * true_box.min.x;
    assert!((left - true_box.min.x).abs() < 1e-2, "left edge at {left}");
}

#[test]
fn a_corner_with_shift_scales_evenly() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let shift = Modifiers { shift: true, ..Default::default() };
    let mut stage = ready_to_click();
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    let corner = handle_box(ids::FREE_BALL).max;
    drag(&mut stage, corner, corner + Vec2::new(40.0, 10.0), shift);
    let t = transform_after(&drag_commit(&edits(&mut stage)), ids::FREE_BALL);
    assert!((t.scale.x - t.scale.y).abs() < 1e-5 && t.scale.x > 1.0, "{t:?}");
}

#[test]
fn just_outside_a_corner_rotates_in_steps_with_shift() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let shift = Modifiers { shift: true, ..Default::default() };
    let mut stage = ready_to_click();
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    // Past the top-right corner, then swept around the pivot.
    let b = handle_box(ids::FREE_BALL);
    let outside = Vec2::new(b.max.x, b.min.y) + Vec2::new(8.0, -8.0);
    drag(&mut stage, outside, outside + Vec2::new(40.0, 60.0), shift);
    let t = transform_after(&drag_commit(&edits(&mut stage)), ids::FREE_BALL);
    assert!(t.rotation != 0.0 && (t.rotation / 15.0).fract() == 0.0, "a multiple of 15: {}", t.rotation);
    assert_eq!(
        t.position,
        sample::bounce().compositions[&ids::STAGE].nodes[&ids::FREE_BALL].rest.transform.position
    );
}

/// The next `Cursor` the stage asks for.
fn cursor(stage: &mut StageHarness) -> backstage_protocol::CursorKind {
    stage.recv_until(|m| match m {
        ToTools::Cursor(c) => Some(*c),
        _ => None,
    })
}

#[test]
fn the_cursor_shows_what_a_press_would_do() {
    use backstage_core::Vec2;
    use backstage_protocol::{CursorKind, Modifiers};
    let mut stage = ready_to_click();
    let over = |stage: &mut StageHarness, p: Vec2| {
        let (x, y) = stage_to_view(VIEW, p);
        stage.send(&move_to(x, y));
    };
    over(&mut stage, centre_of(ids::FREE_BALL));
    assert_eq!(cursor(&mut stage), CursorKind::Pointer, "a node to pick");
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    over(&mut stage, centre_of(ids::FREE_BALL) + Vec2::new(1.0, 0.0));
    assert_eq!(cursor(&mut stage), CursorKind::Move, "selected: a press moves it");
    over(&mut stage, handle_box(ids::FREE_BALL).min);
    assert_eq!(cursor(&mut stage), CursorKind::ResizeNwse, "the top-left handle");
    over(&mut stage, handle_box(ids::FREE_BALL).min - Vec2::splat(8.0));
    assert_eq!(cursor(&mut stage), CursorKind::Rotate, "past the corner");
    over(&mut stage, Vec2::new(10.0, 10.0));
    assert_eq!(cursor(&mut stage), CursorKind::Default);
}

/// Selects both balls and returns their shared handle box.
fn both_balls(stage: &mut StageHarness) -> backstage_render::pick::Rect {
    use backstage_protocol::Modifiers;
    click(stage, centre_of(ids::FREE_BALL), Modifiers::default());
    click(stage, centre_of(ids::SYNCED_BALL), Modifiers { shift: true, ..Default::default() });
    // Padded 6 logical px, clear of each ball's own box.
    let fit =
        stage_to_view(VIEW, backstage_core::Vec2::X).0 - stage_to_view(VIEW, backstage_core::Vec2::ZERO).0;
    let pad = backstage_core::Vec2::splat(6.0 / fit);
    let (a, b) = (bounds_of(ids::FREE_BALL), bounds_of(ids::SYNCED_BALL));
    backstage_render::pick::Rect { min: a.min.min(b.min) - pad, max: a.max.max(b.max) + pad }
}

#[test]
fn a_shared_corner_scales_several_nodes_evenly() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_click();
    let shared = both_balls(&mut stage);
    drag(&mut stage, shared.max, shared.max + Vec2::new(60.0, 20.0), Modifiers::default());
    let command = drag_commit(&edits(&mut stage));
    let (free, synced) =
        (transform_after(&command, ids::FREE_BALL), transform_after(&command, ids::SYNCED_BALL));
    assert!(free.scale.x > 1.0 && free.scale.x == free.scale.y, "{free:?}");
    assert_eq!(free.scale, synced.scale, "the same factor");
    let rest = |n| sample::bounce().compositions[&ids::STAGE].nodes[&n].rest.transform.position;
    assert_ne!(free.position, rest(ids::FREE_BALL), "moved away from the fixed corner");
}

#[test]
fn past_a_shared_corner_turns_several_nodes_together() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let shift = Modifiers { shift: true, ..Default::default() };
    let mut stage = ready_to_click();
    let shared = both_balls(&mut stage);
    let outside = shared.max + Vec2::splat(8.0);
    drag(&mut stage, outside, outside + Vec2::new(-60.0, 60.0), shift);
    let command = drag_commit(&edits(&mut stage));
    for node in [ids::FREE_BALL, ids::SYNCED_BALL] {
        let t = transform_after(&command, node);
        assert!(t.rotation != 0.0 && (t.rotation / 15.0).fract() == 0.0, "{node:?}: {}", t.rotation);
    }
    assert_eq!(
        transform_after(&command, ids::FREE_BALL).rotation,
        transform_after(&command, ids::SYNCED_BALL).rotation,
        "the same turn"
    );
}

/// Turns spatial snapping on (or off) with a 10 px grid.
fn snapping(stage: &mut StageHarness, on: bool) {
    let prefs = backstage_core::EditorPrefs { spatial_snap: on, spatial_grid: 10.0, ..Default::default() };
    stage.send(&ToStage::Prefs { prefs });
}

/// Prefs are editor state the stage mirrors (ADR 0005), not edits: they
/// take no sequence number and leave nothing to undo.
#[test]
fn prefs_are_not_edits() {
    let mut stage = ready_to_click();
    snapping(&mut stage, true);
    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Rejected { request: 1, .. }), "nothing to undo");
    let hide = Entry::Do(Command::SetNodeFlags {
        comp: ids::STAGE,
        node: ids::GROUND,
        flags: backstage_core::NodeFlags { hidden: true, ..Default::default() },
    });
    assert!(matches!(stage.submit(2, hide), ToTools::Committed { seq: 1, .. }), "the first edit");
}

#[test]
fn with_snapping_a_move_puts_the_pivot_on_the_grid() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let ground = centre_of(ids::GROUND);
    for (on, expected) in [(true, Vec2::new(10.0, 10.0)), (false, Vec2::new(13.0, 7.0))] {
        let mut stage = ready_to_click();
        snapping(&mut stage, on);
        drag(&mut stage, ground, ground + Vec2::new(13.0, 7.0), Modifiers::default());
        let t = transform_after(&drag_commit(&edits(&mut stage)), ids::GROUND);
        assert!(t.position.abs_diff_eq(expected, 0.05), "snapping {on}: {}", t.position);
    }
}

#[test]
fn with_snapping_a_handle_puts_the_true_corner_on_the_grid() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_click();
    snapping(&mut stage, true);
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    let corner = handle_box(ids::FREE_BALL).max;
    drag(&mut stage, corner, corner + Vec2::new(23.0, 17.0), Modifiers::default());
    let command = drag_commit(&edits(&mut stage));
    let mut project = sample::bounce();
    command.apply(&mut project).unwrap();
    let scene = backstage_core::evaluate(&project, &backstage_core::World::default(), Time::ZERO);
    let ball = scene
        .items
        .iter()
        .filter(|i| i.top == ids::FREE_BALL)
        .filter_map(|i| backstage_render::pick::item_bounds(i, &Default::default()))
        .reduce(backstage_render::pick::Rect::union)
        .unwrap();
    let on_grid = |v: f32| ((v / 10.0).round() * 10.0 - v).abs() < 0.05;
    assert!(on_grid(ball.max.x) && on_grid(ball.max.y), "the corner at {}", ball.max);
}

#[test]
fn the_grid_shows_while_snapping_is_on() {
    use backstage_core::Vec2;
    let mut stage = ready_to_click();
    // A vertical grid line at stage x 100 (between horizontal ones), and a
    // spot between lines, both
    // on white, clear of the sample.
    let line = stage_to_view(VIEW, Vec2::new(100.0, 45.0));
    let between = stage_to_view(VIEW, Vec2::new(105.0, 45.0));
    let at = |frame: &common::Frame, (x, y): (f32, f32)| frame.pixel(x.floor() as u32, y as u32);
    let white = [1.0; 4];
    let frame = stage.next_frame();
    assert!(color_close(at(&frame, line), white), "no grid while snapping is off");
    snapping(&mut stage, true);
    // The next frame can be one drawn before the stage heard.
    let grid = mix(backstage_render::GRID, white);
    let deadline = Instant::now() + Duration::from_secs(5);
    let frame = loop {
        let frame = stage.next_frame();
        if color_close(at(&frame, line), grid) {
            break frame;
        }
        assert!(Instant::now() < deadline, "a grid line: {:?}", at(&frame, line));
    };
    assert!(color_close(at(&frame, between), white), "white between lines");
}

/// Waits (up to 5 s of frames) for the stage interior to satisfy `ok`, and
/// returns it.
fn interior_shows(stage: &mut StageHarness, ok: impl Fn([u8; 4]) -> bool) -> Option<[u8; 4]> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let p = stage_interior(stage);
        if ok(p) {
            return Some(p);
        }
    }
    None
}

fn brightness(p: [u8; 4]) -> u32 {
    p[..3].iter().map(|&c| c as u32).sum()
}

/// The preview light (DE-50) follows the pointer over a lit stage and goes
/// when it leaves; the unlit view (DE-51) shows the art's own colours. Both
/// are prefs the stage mirrors.
#[test]
fn the_preview_light_follows_the_pointer_and_the_view_switches() {
    let mut stage = ready_to_click();
    let unlit = stage_interior(&mut stage);
    let lighting = backstage_core::Lighting::new(Color::rgb8(0x30, 0x30, 0x30));
    let settings = ProjectSettings { lighting: Some(lighting), ..sample::bounce().settings };
    assert!(matches!(stage.submit(1, Entry::Do(Command::SetSettings(settings))), ToTools::Committed { .. }));
    let dark = interior_shows(&mut stage, |p| brightness(p) < brightness(unlit) / 2).expect("lit dimly");

    let prefs = |view, preview_light| ToStage::Prefs {
        prefs: backstage_core::EditorPrefs { view, preview_light, ..Default::default() },
    };
    stage.send(&prefs(backstage_core::ViewMode::Lit, true));
    stage.send(&move_to(60.0, 45.0));
    let near = interior_shows(&mut stage, |p| brightness(p) > brightness(dark) + 30);
    let near = near.expect("the light is at the pointer");
    // With no lights of its own, the composition keeps the light when the
    // pointer leaves, resting toward the upper left.
    stage.send(&move_to(VIEW.0 as f32 - 5.0, VIEW.1 as f32 - 5.0));
    // Dimmer than beside it: not a frame from before the move.
    let far = interior_shows(&mut stage, |p| brightness(p) + 30 < brightness(near)).expect("it moved away");
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    assert!(
        interior_shows(&mut stage, |p| brightness(p) > brightness(far) + 30).is_some(),
        "it rests nearer than the far corner"
    );
    let dim = backstage_core::Light::new(Color::BLACK, 0.0, 10.0, 10.0);
    let (at, id) = (backstage_core::Vec2::new(500.0, 380.0), NodeId::from_raw(0x77));
    let project = sample::bounce();
    let light = backstage_edit::place_light(&project, ids::STAGE, id, at, dim).unwrap();
    assert!(matches!(stage.submit(2, Entry::Do(light)), ToTools::Committed { .. }));
    assert!(interior_shows(&mut stage, |p| p == dark).is_some(), "beside another light, it goes");

    stage.send(&prefs(backstage_core::ViewMode::Unlit, false));
    assert!(interior_shows(&mut stage, |p| p == unlit).is_some(), "unlit shows the art's own colours");
}

/// The light tool (DE-40): a press-drag places a light whose radius is the
/// drag, a click one of the default radius, each one entry the stage
/// commits and selects; with the select tool, the same press adds nothing.
#[test]
fn the_light_tool_places_a_light_and_selects_it() {
    use backstage_core::{Light, Vec2};
    use backstage_protocol::{CursorKind, Modifiers, PickMode, Tool};
    let mut stage = ready_to_click();
    let spot = Vec2::new(60.0, 60.0);
    click(&mut stage, spot, Modifiers::default());
    assert_eq!(edits(&mut stage), [], "the select tool adds nothing on empty stage");

    stage.send(&ToStage::Tool(Tool::Light));
    let (x, y) = stage_to_view(VIEW, spot);
    stage.send(&move_to(x, y));
    stage.recv_until(|m| matches!(m, ToTools::Cursor(CursorKind::Crosshair)).then_some(()));

    let placed = |edits: &[ToTools]| -> (NodeId, Node) {
        match drag_commit(edits) {
            Command::AddNode { comp, parent, id, node, .. } => {
                assert_eq!((comp, parent), (ids::STAGE, ids::STAGE_ROOT));
                assert_eq!(edits.last(), Some(&picked(vec![id], PickMode::Replace)[0]), "then selected");
                (id, *node)
            }
            other => panic!("not a new node: {other:?}"),
        }
    };
    drag(&mut stage, spot, spot + Vec2::new(30.0, 40.0), Modifiers::default());
    let (first, node) = placed(&edits(&mut stage));
    let NodeKind::Light(Light { radius, color, intensity, .. }) = node.kind else { panic!("{node:?}") };
    assert!((radius - 50.0).abs() < 1e-3, "the drag's length: {radius}");
    assert_eq!((color, intensity), (Color::WHITE, 1.0));
    assert!(node.rest.transform.position.abs_diff_eq(spot, 1e-3), "{:?}", node.rest.transform.position);
    assert_eq!(node.name, "Light");

    // Its marker shows where it was put: the ray below its centre is dark
    // (7 to 9 logical pixels down, whatever the zoom).
    let (x, y) = stage_to_view(VIEW, spot);
    stage.send(&ToStage::Pointer(PointerEvent::Leave)); // `edits` may have had the last frame.
    let frame = stage.next_frame();
    let ray = (7..=9).map(|dy| frame.pixel(x as u32, y as u32 + dy));
    assert!(ray.clone().all(|p| p[0] < 0x60), "the marker's ray: {:?}", ray.collect::<Vec<_>>());

    click(&mut stage, Vec2::new(200.0, 60.0), Modifiers::default());
    let (second, node) = placed(&edits(&mut stage));
    assert_ne!(second, first);
    let NodeKind::Light(light) = node.kind else { panic!("{node:?}") };
    assert_eq!((light.radius, light.height), (100.0, 50.0), "a quarter and an eighth of the stage's height");
    assert_eq!(node.name, "Light 2");

    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Committed { .. }), "one entry, undone");
}

/// The Text tool (EP-35): a press where there's no text asks the editor to
/// add one, and on one selects it and asks to edit its words, which a
/// double-click with the Select tool does too.
#[test]
fn the_text_tool_asks_for_a_new_text_or_the_words_of_one() {
    use backstage_core::{EditorPrefs, Vec2};
    use backstage_protocol::{CursorKind, Modifiers, PickMode, Tool};
    let plain = Modifiers::default();
    let asked = |stage: &mut StageHarness| {
        stage.send(&ToStage::Sync(77));
        let mut seen = Vec::new();
        stage.recv_until(|m| match m {
            ToTools::AddText { .. } | ToTools::EditText { .. } | ToTools::Picked { .. } => {
                seen.push(m.clone());
                None
            }
            ToTools::Committed { .. } => panic!("the stage adds nothing itself: {m:?}"),
            ToTools::Synced(77) => Some(()),
            _ => None,
        });
        seen
    };
    let mut stage = ready_to_click();
    let (bytes, entry) = add_text();
    stage.send(&ToStage::PutAssets(bytes));
    assert!(matches!(stage.submit(1, entry), ToTools::Committed { .. }));
    let label = NodeId::from_raw(0xf0_1000);
    // On its left edge, and clear of it.
    let (on, off) = (Vec2::new(24.0, 200.0), Vec2::new(503.0, 42.0));
    let edit = ToTools::EditText { comp: ids::STAGE, node: label };
    let pick = picked(vec![label], PickMode::Replace).remove(0);

    stage.send(&ToStage::Tool(Tool::Text));
    let prefs = EditorPrefs { spatial_snap: true, spatial_grid: 10.0, ..Default::default() };
    stage.send(&ToStage::Prefs { prefs });
    let (x, y) = stage_to_view(VIEW, off);
    stage.send(&move_to(x, y));
    stage.recv_until(|m| matches!(m, ToTools::Cursor(CursorKind::Crosshair)).then_some(()));
    click(&mut stage, off, plain);
    let added = asked(&mut stage);
    let [ToTools::AddText { comp: ids::STAGE, x, y }] = added[..] else { panic!("{added:?}") };
    assert!(Vec2::new(x, y).abs_diff_eq(Vec2::new(500.0, 40.0), 1e-3), "on the grid: {x}, {y}");

    let (x, y) = stage_to_view(VIEW, on);
    stage.send(&move_to(x, y));
    stage.recv_until(|m| matches!(m, ToTools::Cursor(CursorKind::Text)).then_some(()));
    click(&mut stage, on, plain);
    assert_eq!(asked(&mut stage), [pick.clone(), edit.clone()]);
    click(&mut stage, on, plain);
    assert_eq!(asked(&mut stage), std::slice::from_ref(&edit), "selected already");
    stage.send(&ToStage::Tool(Tool::Select));
    stage.send(&ToStage::Selection { comp: ids::STAGE, nodes: vec![] });
    click(&mut stage, on, plain);
    click(&mut stage, on, plain);
    let (x, y) = stage_to_view(VIEW, on);
    stage.send(&ToStage::DoubleClick(PointerAt::new(x, y)));
    assert_eq!(asked(&mut stage), [pick, edit]);
}

/// The one shape `edits` drew in `comp`, which must then be selected: its
/// name, position, and only path.
fn drawn(
    edits: &[ToTools],
    comp: backstage_core::CompId,
) -> (String, backstage_core::Vec2, backstage_core::StyledPath) {
    use backstage_protocol::PickMode;
    let Command::AddNode { comp: at, id, node, .. } = drag_commit(edits) else { panic!("{edits:?}") };
    assert_eq!(at, comp);
    let selected = ToTools::Picked { comp, nodes: vec![id], mode: PickMode::Replace };
    assert_eq!(edits.last(), Some(&selected), "then selected");
    let NodeKind::Shape(mut shape) = node.kind else { panic!("{node:?}") };
    assert_eq!(shape.paths.len(), 1);
    (node.name, node.rest.transform.position, shape.paths.remove(0))
}

/// How far a path's points reach from its node's origin, each way.
fn reach(path: &[backstage_core::PathCmd]) -> backstage_core::Vec2 {
    let outline = backstage_edit::outline::Outline::of(path);
    outline.contours.iter().flat_map(|c| c.points()).fold(backstage_core::Vec2::ZERO, |r, p| r.max(p.abs()))
}

/// The drawing tools (DE-2): a drag over whatever is there draws one shape
/// with the current paint, as one entry, and selects it; a click draws
/// nothing. They're drawn over one another, each to be itself.
#[test]
fn each_drawing_tool_draws_one_shape_and_selects_it() {
    use backstage_core::{Paint, Stroke, Vec2};
    use backstage_edit::DrawPaint;
    use backstage_protocol::{CursorKind, Modifiers, Tool};
    let mut stage = ready_to_click();
    stage.send(&ToStage::DrawMode(backstage_edit::DrawMode::Separate));
    let (red, blue) = (Color::rgb8(0xff, 0, 0), Color::rgb8(0, 0, 0xff));
    stage.send(&ToStage::Paint(DrawPaint {
        fill: red,
        filled: true,
        stroke: blue,
        outlined: true,
        width: 4.0,
    }));
    let from = centre_of(ids::GROUND);
    let (x, y) = stage_to_view(VIEW, from);
    stage.send(&move_to(x, y));
    let (plain, shift, alt) = (
        Modifiers::default(),
        Modifiers { shift: true, ..Default::default() },
        Modifiers { alt: true, ..Default::default() },
    );
    let by = Vec2::new(-40.0, -20.0);
    let (red, blue) = (Some(Paint::Solid(red)), Some(Stroke::solid(blue, 4.0)));
    for (tool, name, fill) in [
        (Tool::Rectangle, "Rectangle", red.clone()),
        (Tool::Ellipse, "Ellipse", red),
        (Tool::Line, "Line", None),
    ] {
        stage.send(&ToStage::Tool(tool));
        if tool == Tool::Rectangle {
            stage.recv_until(|m| matches!(m, ToTools::Cursor(CursorKind::Crosshair)).then_some(()));
        }
        click(&mut stage, from, plain);
        assert_eq!(edits(&mut stage), [], "{name}: a click draws nothing, and picks nothing");
        for (n, modifiers, middle, half) in [
            (1, plain, from + by / 2.0, Vec2::new(20.0, 10.0)),
            (2, shift, from - Vec2::splat(20.0), Vec2::splat(20.0)),
            (3, alt, from, Vec2::new(40.0, 20.0)),
        ] {
            drag(&mut stage, from, from + by, modifiers);
            let (named, at, path) = drawn(&edits(&mut stage), ids::STAGE);
            assert_eq!(named, if n == 1 { name.to_owned() } else { format!("{name} {n}") });
            assert!(at.abs_diff_eq(middle, 1e-2), "{named}: {at}, not {middle}");
            assert!(reach(&path.path).abs_diff_eq(half, 1e-2), "{named}: {:?}", path.path);
            assert_eq!((&path.fill, &path.stroke), (&fill, &blue), "{named}");
        }
    }
    for n in 0..9 {
        assert!(matches!(stage.submit(n, Entry::Undo), ToTools::Committed { .. }), "an entry each");
    }
    assert!(matches!(stage.submit(9, Entry::Undo), ToTools::Rejected { .. }), "and no more");
}

/// The drawing modes (DE-7), on the ground: a shape drawn over it cuts it,
/// joins it, only leaves a hole, or leaves it alone, each in one entry.
#[test]
fn a_drawing_mode_says_what_a_shape_does_to_those_its_over() {
    use backstage_core::Vec2;
    use backstage_edit::{DrawMode, DrawPaint};
    use backstage_protocol::{Modifiers, PickMode, Tool};
    let mut stage = ready_to_click();
    let fill = Color::rgb8(0xff, 0, 0);
    let red = |p| color_close(p, [1.0, 0.0, 0.0, 1.0]);
    stage.send(&ToStage::Paint(DrawPaint { fill, outlined: false, ..Default::default() }));
    stage.send(&ToStage::Tool(Tool::Rectangle));
    let middle = centre_of(ids::GROUND);
    let half = Vec2::new(20.0, 10.0);
    // Below the ground, and into it.
    let edge = Vec2::new(middle.x, bounds_of(ids::GROUND).min.y);
    let just = |node| ToTools::Picked { comp: ids::STAGE, nodes: vec![node], mode: PickMode::Replace };
    let batch = |edits: &[ToTools]| {
        let Command::Batch(commands) = drag_commit(edits) else { panic!("{edits:?}") };
        commands
    };

    drag(&mut stage, middle - half, middle + half, Modifiers::default());
    let after = edits(&mut stage);
    let [Command::SetNodeKind { node: ids::GROUND, .. }, Command::AddNode { id, .. }] = batch(&after)[..]
    else {
        panic!("a merge cuts what looks different: {after:?}")
    };
    assert_eq!(after.last(), Some(&just(id)));
    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Committed { .. }), "one entry");

    stage.send(&ToStage::DrawMode(DrawMode::Add));
    drag(&mut stage, edge - half, edge + half, Modifiers::default());
    let after = edits(&mut stage);
    assert!(matches!(batch(&after)[..], [Command::SetNodeKind { node: ids::GROUND, .. }]), "{after:?}");
    assert_eq!(after.last(), Some(&just(ids::GROUND)), "what it joined");
    stage.send(&ToStage::Pointer(PointerEvent::Leave)); // `edits` may have had the last frame.
    assert!(frames_show(&mut stage, edge - Vec2::new(0.0, 5.0), green), "in its colour");
    assert!(matches!(stage.submit(2, Entry::Undo), ToTools::Committed { .. }), "one entry");

    stage.send(&ToStage::DrawMode(DrawMode::Cut));
    press_and_move(&mut stage, middle - half, middle + half);
    assert!(frames_show(&mut stage, middle, green), "no paint while it's drawn");
    release(&mut stage, middle + half);
    let after = edits(&mut stage);
    assert!(matches!(batch(&after)[..], [Command::SetNodeKind { node: ids::GROUND, .. }]), "{after:?}");
    assert_eq!(after.len(), 1, "the selection stays: {after:?}");
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    assert!(frames_show(&mut stage, middle, |p| !green(p)), "a hole");
    drag(&mut stage, Vec2::new(20.0, 20.0), Vec2::new(40.0, 40.0), Modifiers::default());
    let notice = stage.recv_until(|m| match m {
        ToTools::Notice(text) if text.starts_with("No") => Some(text.clone()),
        _ => None,
    });
    assert_eq!(notice, "No unlocked shape there to cut");
    assert!(matches!(stage.submit(3, Entry::Undo), ToTools::Committed { .. }), "one entry");

    // The pen's closed path does as a rectangle does.
    stage.send(&ToStage::Tool(Tool::Pen));
    let corners = [Vec2::new(-20.0, -10.0), Vec2::new(20.0, -10.0), Vec2::new(0.0, 10.0)];
    for by in corners.iter().chain(&corners[..1]) {
        click(&mut stage, middle + *by, Modifiers::default());
    }
    let after = edits(&mut stage);
    assert!(matches!(batch(&after)[..], [Command::SetNodeKind { node: ids::GROUND, .. }]), "{after:?}");
    assert!(matches!(stage.submit(4, Entry::Undo), ToTools::Committed { .. }), "one entry");

    stage.send(&ToStage::DrawMode(DrawMode::Separate));
    stage.send(&ToStage::Tool(Tool::Rectangle));
    drag(&mut stage, middle - half, middle + half, Modifiers::default());
    drawn(&edits(&mut stage), ids::STAGE);
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    assert!(frames_show(&mut stage, middle, red));
    assert!(matches!(stage.submit(5, Entry::Undo), ToTools::Committed { .. }));
    assert!(matches!(stage.submit(6, Entry::Undo), ToTools::Rejected { .. }), "and no more");
}

/// A shape being drawn shows as it grows, and Escape takes it away. The
/// press here is on a corner of the selected ball, which would scale it with
/// the select tool.
#[test]
fn drawing_previews_live_and_escape_puts_it_back() {
    use backstage_core::Vec2;
    use backstage_edit::DrawPaint;
    use backstage_protocol::Tool;
    let mut stage = ready_to_click();
    stage.send(&ToStage::Tool(Tool::Rectangle));
    let fill = Color::rgb8(0xff, 0, 0);
    stage.send(&ToStage::Paint(DrawPaint { fill, outlined: false, ..Default::default() }));
    stage.send(&ToStage::Selection { comp: ids::STAGE, nodes: vec![ids::FREE_BALL] });
    let red = |p| color_close(p, [1.0, 0.0, 0.0, 1.0]);
    let from = handle_box(ids::FREE_BALL).min;
    let (near, far) = (from + Vec2::splat(10.0), from + Vec2::splat(50.0));
    press_and_move(&mut stage, from, from + Vec2::splat(20.0));
    assert!(frames_show(&mut stage, near, red), "the first of it");
    let (x, y) = stage_to_view(VIEW, from + Vec2::splat(60.0));
    stage.send(&move_to(x, y));
    assert!(frames_show(&mut stage, far, red), "it grows");
    stage.send(&ToStage::CancelGesture);
    assert!(frames_show(&mut stage, near, |p| !red(p)), "gone");
    release(&mut stage, far);
    assert_eq!(edits(&mut stage), []);
}

/// The release has the last word: Shift pressed after the last move makes a
/// square, and the shape reaches where the button came up.
#[test]
fn a_drawing_ends_as_the_release_has_it() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, Tool};
    let mut stage = ready_to_click();
    // They're drawn over other art.
    stage.send(&ToStage::DrawMode(backstage_edit::DrawMode::Separate));
    stage.send(&ToStage::Tool(Tool::Rectangle));
    let from = Vec2::new(40.0, 40.0);
    for (shift, to, half) in [
        (true, Vec2::new(40.0, 20.0), Vec2::splat(20.0)),
        (false, Vec2::new(60.0, 30.0), Vec2::new(30.0, 15.0)),
    ] {
        press_and_move(&mut stage, from, from + Vec2::new(40.0, 20.0));
        let (x, y) = stage_to_view(VIEW, from + to);
        let modifiers = Modifiers { shift, ..Default::default() };
        stage.send(&ToStage::Pointer(PointerEvent::Up(PointerAt { x, y, modifiers })));
        let (_, _, path) = drawn(&edits(&mut stage), ids::STAGE);
        assert!(reach(&path.path).abs_diff_eq(half, 1e-2), "{:?}", path.path);
    }
}

#[test]
fn an_edit_committed_while_drawing_cancels_it() {
    use backstage_core::Vec2;
    use backstage_protocol::Tool;
    let mut stage = ready_to_click();
    stage.send(&ToStage::Tool(Tool::Ellipse));
    let to = Vec2::new(90.0, 90.0);
    press_and_move(&mut stage, Vec2::new(40.0, 40.0), to);
    assert!(matches!(stage.submit(1, set_background(Color::WHITE)), ToTools::Committed { .. }));
    release(&mut stage, to);
    assert_eq!(edits(&mut stage), []);
}

/// On the grid, both ends land on it; in an entered composition, zoomed in,
/// a shape goes where it was drawn, in the composition's own space.
#[test]
fn drawing_snaps_and_works_zoomed_in_inside_a_composition() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, Tool};
    let mut stage = ready_to_click();
    // They're drawn over other art.
    stage.send(&ToStage::DrawMode(backstage_edit::DrawMode::Separate));
    stage.send(&ToStage::Tool(Tool::Rectangle));
    snapping(&mut stage, true);
    drag(&mut stage, Vec2::new(42.0, 38.0), Vec2::new(97.0, 71.0), Modifiers::default());
    let (_, at, path) = drawn(&edits(&mut stage), ids::STAGE);
    assert!(at.abs_diff_eq(Vec2::new(70.0, 55.0), 1e-3), "(40, 40) to (100, 70): {at}");
    assert!(reach(&path.path).abs_diff_eq(Vec2::new(30.0, 15.0), 1e-3), "{:?}", path.path);

    snapping(&mut stage, false);
    show(&mut stage, Some(ids::BALL), None, 0.5, false);
    // The ball's origin is drawn at the stage's centre.
    let centre = Vec2::new(275.0, 200.0);
    let (origin, scale) = zoom_to(&mut stage, centre, 8.0);
    let at = |p: Vec2| {
        let p = Vec2::from(origin) + (centre + p) * scale;
        PointerAt::new(p.x, p.y)
    };
    let (from, to) = (Vec2::new(2.0, 3.0), Vec2::new(8.0, 5.0));
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(from))));
    stage.send(&ToStage::Pointer(PointerEvent::Move(at(to))));
    stage.send(&ToStage::Pointer(PointerEvent::Up(at(to))));
    let (_, middle, path) = drawn(&edits(&mut stage), ids::BALL);
    assert!(middle.abs_diff_eq(Vec2::new(5.0, 4.0), 1e-3), "{middle}");
    assert!(reach(&path.path).abs_diff_eq(Vec2::new(3.0, 1.0), 1e-3), "{:?}", path.path);
}

/// The Bucket (DE-6): a click gives the path there the current fill, also when
/// new shapes get none, as one entry, and leaves the selection alone.
#[test]
fn the_bucket_fills_the_path_clicked() {
    use backstage_core::{Paint, Vec2};
    use backstage_edit::DrawPaint;
    use backstage_protocol::{CursorKind, Modifiers, Tool};
    let mut stage = ready_to_click();
    let fill = Color::rgb8(0xff, 0, 0);
    let red = |p| color_close(p, [1.0, 0.0, 0.0, 1.0]);
    stage.send(&ToStage::Tool(Tool::Bucket));
    stage.send(&ToStage::Paint(DrawPaint { fill, filled: false, ..Default::default() }));
    let filled = |command: Command| {
        let Command::SetNodeKind { comp, node, kind } = command else { panic!("{command:?}") };
        let NodeKind::Shape(shape) = *kind else { panic!("{kind:?}") };
        (comp, node, shape.paths[0].fill.clone())
    };
    let ground = centre_of(ids::GROUND);
    let (x, y) = stage_to_view(VIEW, ground);
    stage.send(&move_to(x, y));
    assert_eq!(cursor(&mut stage), CursorKind::Crosshair, "something to fill");
    click(&mut stage, ground, Modifiers::default());
    let after = edits(&mut stage);
    assert_eq!(after.len(), 1, "nothing is picked: {after:?}");
    assert_eq!(filled(drag_commit(&after)), (ids::STAGE, ids::GROUND, Some(Paint::Solid(fill))));
    stage.send(&ToStage::Pointer(PointerEvent::Leave)); // `edits` may have had the last frame.
    assert!(frames_show(&mut stage, ground, red));
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(edits(&mut stage), [], "it has that fill already");
    let (x, y) = stage_to_view(VIEW, Vec2::new(10.0, 10.0));
    stage.send(&move_to(x, y));
    assert_eq!(cursor(&mut stage), CursorKind::Default, "nothing there");
    click(&mut stage, centre_of(ids::FREE_BALL), Modifiers::default());
    assert_eq!(edits(&mut stage), [], "an instance's art is another composition's");

    // Zoomed in, inside the ball's own composition.
    show(&mut stage, Some(ids::BALL), None, 0.5, false);
    let centre = Vec2::new(275.0, 200.0);
    let (origin, scale) = zoom_to(&mut stage, centre, 8.0);
    let p = Vec2::from(origin) + centre * scale;
    for event in [PointerEvent::Down, PointerEvent::Up] {
        stage.send(&ToStage::Pointer(event(PointerAt::new(p.x, p.y))));
    }
    let (comp, _, paint) = filled(drag_commit(&edits(&mut stage)));
    assert_eq!((comp, paint), (ids::BALL, Some(Paint::Solid(fill))));

    // An entry each. Back to the stage first: `show` needs nothing to redo.
    show(&mut stage, None, None, 0.0, false);
    send_zoom(&mut stage, backstage_protocol::Zoom::Fit);
    for n in 0..2 {
        assert!(matches!(stage.submit(n, Entry::Undo), ToTools::Committed { .. }));
    }
    assert!(frames_show(&mut stage, ground, green), "undone");
    assert!(matches!(stage.submit(2, Entry::Undo), ToTools::Rejected { .. }), "and no more");
}

/// The Pen tool, with a red fill and no stroke on closed paths.
fn ready_to_draw_paths() -> StageHarness {
    use backstage_edit::DrawPaint;
    let mut stage = ready_to_click();
    stage.send(&ToStage::Tool(backstage_protocol::Tool::Pen));
    let fill = Color::rgb8(0xff, 0, 0);
    stage.send(&ToStage::Paint(DrawPaint { fill, outlined: false, width: 12.0, ..Default::default() }));
    stage
}

/// Waits until the stage says the path has `points`.
fn pen_has(stage: &mut StageHarness, points: u32) {
    if stage.pen.points != points {
        stage.recv_until(|m| matches!(m, ToTools::Pen(state) if state.points == points).then_some(()));
    }
}

/// Clicks at each of `at` with the Pen tool.
fn pen_clicks(stage: &mut StageHarness, at: &[(f32, f32)]) {
    for &p in at {
        click(stage, p.into(), backstage_protocol::Modifiers::default());
    }
}

/// How many commits are among `edits`.
fn commits(edits: &[ToTools]) -> usize {
    edits.iter().filter(|m| matches!(m, ToTools::Committed { .. })).count()
}

const BEND: [(f32, f32); 3] = [(40.0, 40.0), (140.0, 40.0), (140.0, 140.0)];

/// The pen (DE-2): clicks make corners and a drag a curve, nothing is
/// committed until the path is finished, and then it's one entry: closed on
/// the first point with the fill, or open with the stroke alone.
#[test]
fn the_pen_draws_one_path_closed_or_open() {
    use backstage_core::{Paint, PathCmd, Stroke, Vec2};
    use backstage_protocol::{Modifiers, PenAction, PenState};
    let mut stage = ready_to_draw_paths();
    // They're drawn over other art.
    stage.send(&ToStage::DrawMode(backstage_edit::DrawMode::Separate));
    let red = Some(Paint::Solid(Color::rgb8(0xff, 0, 0)));
    let stroke = Some(Stroke::solid(Color::BLACK, 12.0));

    pen_clicks(&mut stage, &BEND);
    assert_eq!(edits(&mut stage), [], "nothing yet, and nothing picked");
    pen_has(&mut stage, 3);
    assert_eq!(stage.pen, PenState { points: 3, drawable: true });
    pen_clicks(&mut stage, &BEND[..1]);
    let (name, at, path) = drawn(&edits(&mut stage), ids::STAGE);
    assert_eq!((name.as_str(), path.fill, path.stroke), ("Path", red, None));
    assert!(at.abs_diff_eq(Vec2::splat(90.0), 1e-2), "its middle: {at}");
    assert_eq!(path.path.len(), 4, "{:?}", path.path);
    assert_eq!(path.path.last(), Some(&PathCmd::Close));
    pen_has(&mut stage, 0);

    // A curve: straight down out of the second point, so out to the right.
    pen_clicks(&mut stage, &BEND[..1]);
    drag(&mut stage, Vec2::new(140.0, 40.0), Vec2::new(140.0, 80.0), Modifiers::default());
    pen_clicks(&mut stage, &[(40.0, 90.0)]);
    stage.send(&ToStage::Pen(PenAction::Finish));
    let (name, at, path) = drawn(&edits(&mut stage), ids::STAGE);
    assert_eq!((name.as_str(), path.fill, path.stroke), ("Path 2", None, stroke));
    let [PathCmd::MoveTo(_), PathCmd::CubicTo(_, before, p), PathCmd::CubicTo(after, ..)] = path.path[..]
    else {
        panic!("{:?}", path.path)
    };
    assert!((at + p).abs_diff_eq(Vec2::new(140.0, 40.0), 1e-2));
    assert!((before - p).abs_diff_eq(Vec2::new(0.0, -40.0), 1e-2), "{before}");
    assert!((after - p).abs_diff_eq(Vec2::new(0.0, 40.0), 1e-2), "{after}");

    // The button closes too, and a second finish has nothing to end.
    pen_clicks(&mut stage, &BEND);
    stage.send(&ToStage::Pen(PenAction::Close));
    stage.send(&ToStage::Pen(PenAction::Finish));
    let (_, _, path) = drawn(&edits(&mut stage), ids::STAGE);
    assert_eq!(path.path.last(), Some(&PathCmd::Close));
    for n in 0..3 {
        assert!(matches!(stage.submit(n, Entry::Undo), ToTools::Committed { .. }), "an entry each");
    }
    assert!(matches!(stage.submit(3, Entry::Undo), ToTools::Rejected { .. }), "and no more");
}

/// The path shows as it grows, with its fill while a press closes it.
/// Escape during that press opens it again; taking back every point leaves
/// nothing.
#[test]
fn a_pen_press_can_be_cancelled_and_points_taken_back() {
    use backstage_core::Vec2;
    use backstage_protocol::PenAction;
    let mut stage = ready_to_draw_paths();
    let red = |p| color_close(p, [1.0, 0.0, 0.0, 1.0]);
    let black = |p| color_close(p, [0.0, 0.0, 0.0, 1.0]);
    let (inside, edge) = (Vec2::new(120.0, 60.0), Vec2::new(136.0, 90.0));
    pen_clicks(&mut stage, &BEND);
    assert!(frames_show(&mut stage, edge, black), "the stroke so far");
    press_and_move(&mut stage, Vec2::new(40.0, 40.0), Vec2::new(41.0, 40.0));
    assert!(frames_show(&mut stage, inside, red), "closed while held");
    stage.send(&ToStage::CancelGesture);
    assert!(frames_show(&mut stage, inside, |p| !red(p)), "open again");
    release(&mut stage, Vec2::new(40.0, 40.0));
    assert_eq!(edits(&mut stage), [], "the cancelled press closed nothing");
    pen_has(&mut stage, 3);

    stage.send(&ToStage::Pen(PenAction::RemoveLast));
    pen_has(&mut stage, 2);
    assert!(frames_show(&mut stage, edge, |p| !black(p)), "its edge went");
    stage.send(&ToStage::Pen(PenAction::RemoveLast));
    stage.send(&ToStage::Pen(PenAction::Finish));
    pen_has(&mut stage, 0);
    assert_eq!(edits(&mut stage), [], "a lone point is nothing");
    // A first press cancelled leaves no path either.
    press_and_move(&mut stage, Vec2::new(40.0, 40.0), Vec2::new(60.0, 40.0));
    pen_has(&mut stage, 1);
    stage.send(&ToStage::CancelGesture);
    pen_has(&mut stage, 0);
}

/// A panel's edit, a zoom, and playing leave the path being drawn; another
/// tool, or another composition, finishes it.
#[test]
fn a_path_outlasts_edits_and_zooms_and_is_finished_by_leaving() {
    use backstage_core::Vec2;
    use backstage_protocol::{Tool, Zoom};
    let mut stage = ready_to_draw_paths();
    pen_clicks(&mut stage, &BEND[..2]);
    assert!(matches!(stage.submit(1, set_background(Color::WHITE)), ToTools::Committed { .. }));
    assert!(
        frames_show(&mut stage, Vec2::new(90.0, 44.0), |p| color_close(p, [0.0, 0.0, 0.0, 1.0])),
        "still there"
    );
    transport(&mut stage, None, 0.5, true);
    transport(&mut stage, None, 0.0, false);
    // Zoomed in, the next point still lands where it's clicked.
    let (origin, scale) = zoom_to(&mut stage, Vec2::new(140.0, 140.0), 4.0);
    let p = Vec2::from(origin) + Vec2::new(140.0, 140.0) * scale;
    for event in [PointerEvent::Down, PointerEvent::Up] {
        stage.send(&ToStage::Pointer(event(PointerAt::new(p.x, p.y))));
    }
    send_zoom(&mut stage, Zoom::Fit);
    assert_eq!(edits(&mut stage), []);
    stage.send(&ToStage::Tool(Tool::Points));
    let (_, at, path) = drawn(&edits(&mut stage), ids::STAGE);
    assert!(at.abs_diff_eq(Vec2::splat(90.0), 1e-2), "{at}");
    assert_eq!(path.path.len(), 3, "open: {:?}", path.path);

    stage.send(&ToStage::Tool(Tool::Pen));
    pen_clicks(&mut stage, &BEND);
    stage.send(&ToStage::Transport {
        composition: Some(ids::BALL),
        animation: None,
        time: backstage_core::Time::ZERO,
        playing: false,
    });
    let after = edits(&mut stage);
    assert!(matches!(drag_commit(&after), Command::AddNode { comp: ids::STAGE, .. }), "where it was drawn");
    assert_eq!((after.len(), commits(&after)), (1, 1), "and not selected in the other: {after:?}");
}

/// A path goes where it was clicked, also when an animation moves the root
/// between its points: finished by a key, or by leaving the composition.
#[test]
fn a_path_stays_where_it_was_clicked_when_the_root_moves() {
    use backstage_core::animation::{Ease, Key, LoopMode, Property, Track, Value};
    use backstage_core::{AnimId, Animation, Vec2};
    use backstage_protocol::PenAction;
    let mut project = sample::bounce();
    let slide = AnimId::new();
    let comp = project.compositions.get_mut(&ids::STAGE).unwrap();
    let mut animation = Animation::new("slide", Time::from_secs_f64(1.0), LoopMode::Once);
    let key = |secs, x| Key::new(Time::from_secs_f64(secs), Value::Number(x), Ease::Linear);
    let keys = vec![key(0.0, 0.0), key(1.0, 100.0)];
    animation.tracks.push(Track { node: comp.root, property: Property::X, keys });
    comp.animations.insert(slide, animation);
    let mut stage = ready_to_draw_paths();
    stage.load(Snapshot::of(&project).unwrap(), vec![]);

    // Where the root is at 1 s, the clicks are 100 further left in it.
    let there = Vec2::new(-10.0, 90.0);
    for leave in [false, true] {
        transport(&mut stage, Some(slide), 0.0, false);
        pen_clicks(&mut stage, &BEND);
        pen_has(&mut stage, 3);
        if leave {
            // No frame between the two: not `transport`, which waits.
            let time = Time::from_secs_f64(1.0);
            stage.send(&ToStage::Transport {
                composition: None,
                animation: Some(slide),
                time,
                playing: false,
            });
            stage.send(&ToStage::Transport {
                composition: Some(ids::BALL),
                animation: None,
                time: Time::ZERO,
                playing: false,
            });
        } else {
            transport(&mut stage, Some(slide), 1.0, false);
            let ink = |p| color_close(p, [0.0, 0.0, 0.0, 1.0]);
            assert!(frames_show(&mut stage, Vec2::new(136.0, 90.0), ink), "shown there meanwhile");
            stage.send(&ToStage::Pen(PenAction::Finish));
        }
        let edits = edits(&mut stage);
        let Command::AddNode { node, .. } = drag_commit(&edits) else { panic!("{edits:?}") };
        let at = node.rest.transform.position;
        assert!(at.abs_diff_eq(there, 1e-2), "leaving {leave}: {at}");
    }
}

/// Zooms so that stage point `center` is in the middle and waits for the
/// stage to say it did (an earlier framing can still be on its way):
/// where it sits then.
fn zoom_to(stage: &mut StageHarness, center: backstage_core::Vec2, scale: f32) -> ((f32, f32), f32) {
    use backstage_protocol::Zoom;
    let id = send_zoom(stage, Zoom::At { center: center.into(), scale });
    let scale = scale.clamp(Zoom::MIN, Zoom::MAX);
    let origin = backstage_core::Vec2::new(VIEW.0 as f32, VIEW.1 as f32) / 2.0 - center * scale;
    let answer = stage.recv_until(|m| match m {
        ToTools::Framing { origin, scale, zoom } if *zoom == id => Some((*origin, *scale)),
        _ => None,
    });
    assert_eq!(answer, (origin.into(), scale), "the framing that answers zoom {id}");
    (origin.into(), scale)
}

/// Sends a zoom with a new id, as the editor does: the id.
fn send_zoom(stage: &mut StageHarness, zoom: backstage_protocol::Zoom) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    stage.send(&ToStage::Zoom { id, zoom });
    id
}

/// Waits for a `Framing` with the stage's corner at `origin`.
fn framed_at(stage: &mut StageHarness, origin: (f32, f32)) {
    stage.recv_until(|m| matches!(m, ToTools::Framing { origin: o, .. } if *o == origin).then_some(()));
}

/// Every zoom is answered with where it put the stage, also one that moves
/// nothing (the editor waits for it); out-of-range ones are held in range.
#[test]
fn a_zoom_is_answered_with_its_framing() {
    use backstage_core::Vec2;
    use backstage_protocol::Zoom;
    let mut stage = ready_to_click();
    let spot = Vec2::new(100.0, 50.0);
    for _ in 0..2 {
        zoom_to(&mut stage, spot, 8.0);
    }
    zoom_to(&mut stage, spot, 1e9);

    // Nonsense fits. Fitting the home composition follows the section's size.
    send_zoom(&mut stage, Zoom::At { center: (f32::NAN, 0.0), scale: 2.0 });
    framed_at(&mut stage, stage_to_view(VIEW, Vec2::ZERO));
    send_zoom(&mut stage, Zoom::Fit);
    resize(&mut stage, VIEW.0 / 2, VIEW.1 / 2);
    framed_at(&mut stage, stage_to_view((VIEW.0 / 2, VIEW.1 / 2), Vec2::ZERO));
}

/// Entering a composition fits its art, with a margin; the view then stays
/// put while the art changes, until the next fit.
#[test]
fn entering_a_composition_frames_its_art_and_holds_it() {
    use backstage_core::Vec2;
    use backstage_protocol::Zoom;
    let mut stage = ready_to_click();
    // Not `show`: it would read past the framings.
    let go = |stage: &mut StageHarness, composition, secs| {
        let time = Time::from_secs_f64(secs);
        stage.send(&ToStage::Transport { composition, animation: None, time, playing: false });
    };
    // As the editor enters one: the transport, then a fit. The framing that
    // answers the fit is of the composition entered, never the one left.
    go(&mut stage, Some(ids::BALL), 0.5);
    let fit = send_zoom(&mut stage, Zoom::Fit);
    let home = stage_to_view(VIEW, Vec2::ZERO);
    let entered = stage.recv_until(|m| match m {
        ToTools::Framing { origin, scale, zoom } if *zoom == fit => Some((*origin, *scale)),
        _ => None,
    });
    assert_ne!(entered.0, home, "the ball's art, not the whole stage");

    let project = sample::bounce();
    let at = backstage_edit::At { anim: None, clock: Time::from_secs_f64(0.5) };
    let state = at.state(ids::BALL);
    let scene = backstage_core::evaluate_from(&project, &state, ids::BALL, at.clock);
    let typesetter = backstage_render::text::Typesetter::new();
    let centre = Vec2::new(275.0, 200.0);
    let items = scene.items.iter().filter_map(|i| backstage_render::pick::item_bounds(i, &typesetter));
    let art = items.reduce(backstage_render::pick::Rect::union).unwrap();
    let on_screen = |p: Vec2| Vec2::from(entered.0) + (p + centre) * entered.1;
    let (min, max) = (on_screen(art.min), on_screen(art.max));
    let view = Vec2::new(VIEW.0 as f32, VIEW.1 as f32);
    assert!(((min + max) / 2.0).abs_diff_eq(view / 2.0, 0.1), "centred: {min}..{max}");
    let margin = min.min(view - max).min_element();
    assert!((margin - backstage_render::STAGE_MARGIN).abs() < 0.1, "fills it but for the margin: {margin}");

    // The art moves; the view doesn't: no framing up to a frame drawn after
    // the barrier.
    go(&mut stage, Some(ids::BALL), 0.0);
    stage.send(&ToStage::Submit { request: u64::MAX, entry: Entry::Redo });
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    let (mut passed, mut moved) = (false, Vec::new());
    stage.recv_until(|m| {
        passed |= matches!(m, ToTools::Rejected { request: u64::MAX, .. });
        moved.extend(matches!(m, ToTools::Framing { .. }).then(|| m.clone()));
        (passed && matches!(m, ToTools::FrameReady { .. })).then_some(())
    });
    assert_eq!(moved, []);
    let fit = send_zoom(&mut stage, Zoom::Fit);
    let refit = stage.recv_until(|m| match m {
        ToTools::Framing { origin, scale, zoom } if *zoom == fit => Some((*origin, *scale)),
        _ => None,
    });
    assert_ne!(refit, entered, "until the next fit");

    go(&mut stage, None, 0.0);
    framed_at(&mut stage, home); // The whole stage again.
}

/// At 800% a press picks what's under it, a drag moves it by what it covers
/// on the stage, and a handle is grabbed as close on screen as ever.
#[test]
fn picks_drags_and_handles_work_zoomed_in() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, PickMode};
    let mut stage = ready_to_click();
    let b = bounds_of(ids::FREE_BALL);
    let corner = b.max;
    let (origin, scale) = zoom_to(&mut stage, corner, 8.0);
    let on_screen = |p: Vec2| Vec2::from(origin) + p * scale;
    let at = |p: Vec2| PointerAt { x: p.x, y: p.y, modifiers: Modifiers::default() };

    // Inside the ball, as near its corner as is in view.
    let inside = on_screen((b.min + b.max) / 2.0).max(Vec2::splat(4.0));
    stage.send(&ToStage::Pointer(PointerEvent::Down(at(inside))));
    for by in [8.0, 80.0] {
        stage.send(&ToStage::Pointer(PointerEvent::Move(at(inside + Vec2::new(by, 0.0)))));
    }
    stage.send(&ToStage::Pointer(PointerEvent::Up(at(inside + Vec2::new(80.0, 0.0)))));
    let sent = edits(&mut stage);
    assert!(sent.contains(&picked(vec![ids::FREE_BALL], PickMode::Replace)[0]), "{sent:?}");
    let before = sample::bounce().compositions[&ids::STAGE].nodes[&ids::FREE_BALL].rest.transform;
    let after = transform_after(&drag_commit(&sent), ids::FREE_BALL);
    assert!((after.position - before.position).abs_diff_eq(Vec2::new(10.0, 0.0), 1e-2), "80 px is 10 units");

    // The corner's handle is 2 px outside the art: 3 px from there it
    // resizes; 40 px from it (5 units) is empty stage.
    let handle = on_screen(corner + Vec2::new(10.0, 0.0)) + Vec2::splat(2.0);
    stage.send(&move_to(handle.x + 2.0, handle.y + 2.0));
    use backstage_protocol::CursorKind;
    assert_eq!(cursor(&mut stage), CursorKind::ResizeNwse);
    stage.send(&move_to(handle.x + 40.0, handle.y + 40.0));
    assert_eq!(cursor(&mut stage), CursorKind::Default);
}

/// Zooming under a still pointer updates what it's over.
#[test]
fn the_cursor_follows_a_zoom_under_a_still_pointer() {
    use backstage_protocol::CursorKind;
    let mut stage = ready_to_click();
    stage.send(&move_to(VIEW.0 as f32 / 2.0, VIEW.1 as f32 / 2.0));
    // The cursor comes before the framing that answers the zoom.
    let mut zoom = |center: (f32, f32)| {
        send_zoom(&mut stage, backstage_protocol::Zoom::At { center, scale: 4.0 });
        cursor(&mut stage)
    };
    assert_eq!(zoom(centre_of(ids::GROUND).into()), CursorKind::Pointer);
    assert_eq!(zoom((275.0, 1000.0)), CursorKind::Default);
}

/// Where the ground's points are on the stage, in `project`.
fn ground_points(project: &backstage_core::Project) -> Vec<backstage_core::Vec2> {
    use backstage_core::{NodeKind, World, evaluate};
    use backstage_edit::outline::Outline;
    let scene = evaluate(project, &World::default(), Time::ZERO);
    let item = scene.items.iter().find(|i| i.top == ids::GROUND).unwrap();
    let NodeKind::Shape(shape) = &project.compositions[&ids::STAGE].nodes[&ids::GROUND].kind else {
        panic!()
    };
    let outline = Outline::of(&shape.paths[0].path);
    outline.contours[0].points().iter().map(|&p| item.transform.transform_point2(p)).collect()
}

/// `project` after the one edit among `edits`, which only changed the
/// ground's art.
fn edited(project: &backstage_core::Project, edits: &[ToTools]) -> backstage_core::Project {
    let command = drag_commit(edits);
    assert!(matches!(command, Command::SetNodeKind { node: ids::GROUND, .. }), "{command:?}");
    Document::replay(project.clone(), &[Entry::Do(command)]).unwrap().project().clone()
}

/// The latest `ToTools::Points` once `ok` holds: one that came while the
/// test waited for something else (`edits`), or the next.
fn points_state(
    stage: &mut StageHarness,
    ok: impl Fn(&backstage_protocol::PointsState) -> bool,
) -> backstage_protocol::PointsState {
    if let Some(state) = stage.points.filter(&ok) {
        return state;
    }
    stage.recv_until(|m| match m {
        ToTools::Points(state) if ok(state) => Some(*state),
        _ => None,
    })
}

/// The Points tool, with the ground picked: its inside pressed.
fn ready_to_edit_points() -> StageHarness {
    use backstage_protocol::{Modifiers, Tool};
    let mut stage = ready_to_click();
    stage.send(&ToStage::Tool(Tool::Points));
    click(&mut stage, centre_of(ids::GROUND), Modifiers::default());
    assert_eq!(edits(&mut stage), picked(vec![ids::GROUND], backstage_protocol::PickMode::Replace));
    let state = points_state(&mut stage, |s| s.shape);
    assert_eq!(state.selected, 0);
    stage
}

#[test]
fn dragging_a_point_moves_it_as_one_undoable_edit() {
    use backstage_core::Vec2;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_edit_points();
    let start = sample::bounce();
    let before = ground_points(&start);
    let to = before[0] + Vec2::new(40.0, -30.0);
    drag(&mut stage, before[0], to, Modifiers::default());
    let after = ground_points(&edited(&start, &edits(&mut stage)));
    assert!(after[0].abs_diff_eq(to, 1e-2), "{after:?}");
    assert_eq!(after[1..], before[1..]);
    assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Committed { .. }), "one entry");

    // Shift adds a point, and both move.
    let shift = Modifiers { shift: true, ..Default::default() };
    click(&mut stage, before[0], Modifiers::default());
    click(&mut stage, before[1], shift);
    assert_eq!(edits(&mut stage), [], "clicks edit nothing");
    drag(&mut stage, before[1], before[1] + Vec2::new(0.0, -20.0), Modifiers::default());
    let after = ground_points(&edited(&start, &edits(&mut stage)));
    for i in 0..2 {
        assert!(after[i].abs_diff_eq(before[i] + Vec2::new(0.0, -20.0), 1e-2), "{after:?}");
    }
}

#[test]
fn dragging_an_edge_bends_it_live_and_escape_puts_it_back() {
    use backstage_core::{NodeKind, Vec2};
    use backstage_edit::outline::Outline;
    use backstage_protocol::Modifiers;
    let mut stage = ready_to_edit_points();
    let start = sample::bounce();
    let p = ground_points(&start);
    let mid = (p[0] + p[1]) / 2.0;
    // One place the drag's first step reaches, and one only the next does.
    let to = mid - Vec2::new(0.0, 60.0);
    let (near, inside) = (mid + Vec2::new(15.0, -15.0), mid + Vec2::new(15.0, -45.0));
    // A paused stage draws only when something changes, and `edits` may have
    // had its last frame.
    stage.send(&ToStage::Pointer(PointerEvent::Leave));
    let bare = {
        let (x, y) = stage_to_view(VIEW, inside);
        stage.next_frame().pixel(x as u32, y as u32)
    };
    press_and_move(&mut stage, mid, mid.lerp(to, 0.5));
    assert!(frames_show(&mut stage, near, |p| p != bare), "the first step shows");
    let (x, y) = stage_to_view(VIEW, to);
    stage.send(&move_to(x, y));
    assert!(frames_show(&mut stage, inside, |p| p != bare), "the bulge shows while dragging");
    stage.send(&ToStage::CancelGesture);
    assert!(frames_show(&mut stage, inside, |p| p == bare), "and goes");
    release(&mut stage, to);
    assert_eq!(edits(&mut stage), []);

    drag(&mut stage, mid, to, Modifiers::default());
    let after = edited(&start, &edits(&mut stage));
    assert_eq!(ground_points(&after), p, "its ends stay");
    let NodeKind::Shape(shape) = &after.compositions[&ids::STAGE].nodes[&ids::GROUND].kind else { panic!() };
    assert!(!Outline::of(&shape.paths[0].path).contours[0].is_line(0));
}

#[test]
fn alt_adds_and_switches_points_and_the_buttons_act_on_them() {
    use backstage_core::Vec2;
    use backstage_protocol::{Modifiers, PointsAction};
    let alt = Modifiers { alt: true, ..Default::default() };
    let mut stage = ready_to_edit_points();
    let start = sample::bounce();
    let p = ground_points(&start);
    let spot = p[0].lerp(p[1], 0.25);
    click(&mut stage, spot, alt);
    let added = edited(&start, &edits(&mut stage));
    let points = ground_points(&added);
    assert_eq!(points.len(), p.len() + 1);
    assert!(points[1].abs_diff_eq(spot, 0.5), "{points:?}");
    let state = points_state(&mut stage, |s| s.selected == 1);
    assert!(state.smooth && state.add && !state.corner, "the new point is selected: {state:?}");

    // Smooth, by its button, then a corner again, by Alt.
    stage.send(&ToStage::Points(PointsAction::Smooth));
    let smooth = edited(&added, &edits(&mut stage));
    let state = points_state(&mut stage, |s| s.corner);
    assert!(!state.smooth);
    click(&mut stage, spot, alt);
    let corner = edited(&smooth, &edits(&mut stage));
    assert_eq!(corner, added, "its edges are straight again");

    stage.send(&ToStage::Points(PointsAction::Nudge(0.0, -10.0)));
    let nudged = edited(&corner, &edits(&mut stage));
    assert!(ground_points(&nudged)[1].abs_diff_eq(points[1] - Vec2::new(0.0, 10.0), 1e-2));
    stage.send(&ToStage::Points(PointsAction::Delete));
    let deleted = edited(&nudged, &edits(&mut stage));
    assert_eq!(ground_points(&deleted), p);
    stage.send(&ToStage::Points(PointsAction::Delete));
    assert_eq!(edits(&mut stage), [], "no points left selected, and never the node");
}

#[test]
fn alt_pressed_while_dragging_a_handle_frees_it_from_its_partner() {
    use backstage_core::{NodeKind, Project, Vec2};
    use backstage_edit::outline::{Outline, Side};
    use backstage_protocol::{Modifiers, PointsAction};
    let contour = |project: &Project| {
        let NodeKind::Shape(shape) = &project.compositions[&ids::STAGE].nodes[&ids::GROUND].kind else {
            panic!()
        };
        Outline::of(&shape.paths[0].path).contours[0].clone()
    };
    let mut stage = ready_to_edit_points();
    let start = sample::bounce();
    click(&mut stage, ground_points(&start)[0], Modifiers::default());
    points_state(&mut stage, |s| s.selected == 1);
    stage.send(&ToStage::Points(PointsAction::Smooth));
    let smooth = edited(&start, &edits(&mut stage));
    let before = contour(&smooth);
    assert!(before.is_smooth(0));
    // The ground is moved, not turned or scaled.
    let place = ground_points(&smooth)[0] - before.points()[0];
    let from = before.handle(0, Side::Out).unwrap() + place;
    let to = from + Vec2::new(-20.0, -40.0);
    for alt in [true, false] {
        // Pressed the other way about: what's held at the release counts.
        let at = |p, alt| {
            let (x, y) = stage_to_view(VIEW, p);
            PointerAt { x, y, modifiers: Modifiers { alt, ..Default::default() } }
        };
        stage.send(&ToStage::Pointer(PointerEvent::Down(at(from, !alt))));
        stage.send(&ToStage::Pointer(PointerEvent::Move(at(from.lerp(to, 0.5), !alt))));
        stage.send(&ToStage::Pointer(PointerEvent::Move(at(to, alt))));
        stage.send(&ToStage::Pointer(PointerEvent::Up(at(to, alt))));
        let after = contour(&edited(&smooth, &edits(&mut stage)));
        assert_eq!(after.is_smooth(0), !alt);
        assert_eq!(after.handle(0, Side::In) == before.handle(0, Side::In), alt);
        assert!(matches!(stage.submit(1, Entry::Undo), ToTools::Committed { .. }));
    }
}

#[test]
fn the_points_tool_reaches_into_groups_and_leaves_locked_shapes() {
    use backstage_core::{Node, NodeFlags, NodeKind};
    use backstage_protocol::{Modifiers, PickMode, Tool};
    let group = NodeId::from_raw(0x9999);
    let mut stage = ready_to_click();
    let node = Box::new(Node::new("art", NodeKind::Group));
    let add = Command::AddNode { comp: ids::STAGE, parent: ids::STAGE_ROOT, index: 0, id: group, node };
    let into = Command::MoveNode { comp: ids::STAGE, node: ids::GROUND, parent: group, index: 0 };
    stage.submit(1, Entry::Do(add));
    stage.submit(2, Entry::Do(into));
    let ground = centre_of(ids::GROUND);
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(edits(&mut stage), picked(vec![group], PickMode::Replace), "the select tool picks the group");
    stage.send(&ToStage::Tool(Tool::Points));
    click(&mut stage, ground, Modifiers::default());
    assert_eq!(edits(&mut stage), picked(vec![ids::GROUND], PickMode::Replace));

    let flags = NodeFlags { locked: true, ..Default::default() };
    stage.submit(3, Entry::Do(Command::SetNodeFlags { comp: ids::STAGE, node: ids::GROUND, flags }));
    let p = ground_points(&sample::bounce())[0];
    drag(&mut stage, p, p + backstage_core::Vec2::new(0.0, -30.0), Modifiers::default());
    assert!(!edits(&mut stage).iter().any(|m| matches!(m, ToTools::Committed { .. })));
}

/// What the editor holds until `Synced` must see what a release came to.
#[test]
fn a_sync_is_answered_after_what_the_release_before_it_did() {
    let mut stage = ready_to_click();
    stage.send(&ToStage::DrawMode(backstage_edit::DrawMode::Merge));
    stage.send(&ToStage::Tool(backstage_protocol::Tool::Rectangle));
    stage.send(&ToStage::Pointer(PointerEvent::Down(PointerAt::new(100.0, 100.0))));
    stage.send(&ToStage::Pointer(PointerEvent::Move(PointerAt::new(200.0, 180.0))));
    stage.send(&ToStage::Pointer(PointerEvent::Up(PointerAt::new(200.0, 180.0))));
    stage.send(&ToStage::Sync(7));
    let (mut committed, mut picked) = (false, false);
    stage.recv_until(|m| {
        committed |= matches!(m, ToTools::Committed { .. });
        picked |= matches!(m, ToTools::Picked { .. });
        matches!(m, ToTools::Synced(7)).then_some(())
    });
    assert!(committed && picked, "committed: {committed}, picked: {picked}");
}

#[test]
fn a_sound_that_cant_be_heard_says_why() {
    use backstage_core::{Envelope, Note, Pitch, Sound, SoundId, Synth, Voice, Wave};
    use backstage_protocol::Heard;
    let mut stage = StageHarness::spawn();
    stage.handshake();
    stage.load_sample();
    let id = SoundId::from_raw(1);
    let envelope = Envelope { decay: Time::from_ratio(1, 10), ..Envelope::default() };
    let sound = Sound::synth("hit", Synth::voice(Voice::new(Wave::Sine, Pitch::Note(Note(69)), envelope)));
    let add = Command::SetSound { id, sound: Some(Box::new(sound)) };
    assert!(matches!(stage.submit(1, Entry::Do(add)), ToTools::Committed { .. }));
    // One that's gone says nothing, nor does stopping.
    stage.send(&ToStage::Listen(Some(Heard::Sound(SoundId::from_raw(2)))));
    stage.send(&ToStage::Listen(None));
    stage.send(&ToStage::Listen(Some(Heard::Sound(id))));
    let mut said = Vec::new();
    stage.recv_until(|m| {
        said.extend(matches!(m, ToTools::Notice(_)).then(|| format!("{m:?}")));
        said.first().map(|_| ())
    });
    assert!(said[0].contains("Can't play it: audio is off"), "{said:?}");
}

#[test]
fn grid_tool_paints_replaces_erases_cancels_and_undoes_as_one_stroke() {
    use backstage_core::{CompId, Composition, EditorPrefs, LevelGrid, NodeKind, Vec2};
    use backstage_edit::{At, Command, Document, Entry, level_grid};
    use backstage_protocol::{CursorKind, Modifiers, StampBrush, Tool};

    let at_zero = At { anim: None, clock: Time::ZERO };
    let mut stage = ready_to_click();

    // Add a second composition so we can test replacing a cell with a different composition.
    let alt_comp = CompId::from_raw(0x6701_0001);
    let alt_root = NodeId::from_raw(0x6701_0002);
    let add_comp =
        Entry::Do(Command::AddComposition(Box::new(Composition::new(alt_comp, "AltTile", alt_root))));
    assert!(matches!(stage.submit(1, add_comp.clone()), ToTools::Committed { .. }));
    let mut log = vec![add_comp];
    let mut doc = Document::replay(sample::bounce(), &log).unwrap();

    let level_grid = LevelGrid {
        cell_w: 52.0,
        cell_h: 22.0,
        origin_x: 10.0,
        origin_y: 20.0,
        prefix: "brick".into(),
        group: "bricks".into(),
    };
    let prefs = EditorPrefs { level_grid: level_grid.clone(), ..Default::default() };
    stage.send(&ToStage::Prefs { prefs });

    // Move pointer onto the stage first so switching to Tool::Grid emits CursorKind::Crosshair.
    let (mx, my) = stage_to_view(VIEW, Vec2::new(36.0, 31.0));
    stage.send(&move_to(mx, my));
    stage.send(&ToStage::Tool(Tool::Grid));
    stage.recv_until(|m| matches!(m, ToTools::Cursor(CursorKind::Crosshair)).then_some(()));

    // Pressing without a selected composition emits a notice and commits nothing.
    let c00 = level_grid::cell_center(&level_grid, 0, 0);
    let c10 = level_grid::cell_center(&level_grid, 1, 0);
    let c01 = level_grid::cell_center(&level_grid, 0, 1);
    click(&mut stage, c00, Modifiers::default());
    let notice = stage.recv_until(|m| match m {
        ToTools::Notice(msg) => Some(msg.clone()),
        _ => None,
    });
    assert_eq!(notice, "Pick a composition to paint.");
    assert_eq!(edits(&mut stage), []);

    // Painting the current composition into itself sends a notice once per stroke and commits nothing.
    stage.send(&ToStage::Stamp(StampBrush { comp: Some(ids::STAGE), tags: vec![], erase: false }));
    drag(&mut stage, c00, c10, Modifiers::default());
    let mut notices = Vec::new();
    stage.send(&ToStage::Sync(41));
    stage.recv_until(|m| match m {
        ToTools::Notice(msg) => {
            notices.push(msg.clone());
            None
        }
        ToTools::Synced(41) => Some(()),
        _ => None,
    });
    assert_eq!(notices.len(), 1, "error notice sent once per stroke: {notices:?}");
    assert!(notices[0].contains("can't go inside itself"), "{notices:?}");
    assert_eq!(edits(&mut stage), []);

    // Paint across cells (0, 0) and (1, 0) with BALL and tag "wide".
    stage.send(&ToStage::Stamp(StampBrush {
        comp: Some(ids::BALL),
        tags: vec!["wide".into()],
        erase: false,
    }));
    drag(&mut stage, c00, c10, Modifiers::default());
    let committed = edits(&mut stage);
    assert_eq!(committed.len(), 1, "whole stroke commits as one entry: {committed:?}");
    let ToTools::Committed { entry, .. } = &committed[0] else { panic!() };
    doc.apply(entry).unwrap();
    log.push(entry.clone());

    let comp = &doc.project().compositions[&ids::STAGE];
    let group_id = level_grid::target_parent(comp, &level_grid).expect("bricks group auto-created");
    assert_eq!(comp.nodes[&group_id].name, "bricks");
    assert!(matches!(comp.nodes[&group_id].kind, NodeKind::Group));

    let (_, id00) =
        level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 0, 0).expect("cell (0, 0)");
    let (_, id10) =
        level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 1, 0).expect("cell (1, 0)");
    assert_eq!(comp.nodes[&id00].name, "brick 0-0");
    assert_eq!(comp.nodes[&id00].tags, vec!["wide"]);
    assert_eq!(comp.nodes[&id00].rest.transform.position, c00);
    assert!(matches!(&comp.nodes[&id00].kind, NodeKind::Instance(i) if i.comp == ids::BALL));

    assert_eq!(comp.nodes[&id10].name, "brick 0-1");
    assert_eq!(comp.nodes[&id10].tags, vec!["wide"]);
    assert_eq!(comp.nodes[&id10].rest.transform.position, c10);
    assert!(matches!(&comp.nodes[&id10].kind, NodeKind::Instance(i) if i.comp == ids::BALL));

    // Single click on cell (0, 1) without moving also paints.
    click(&mut stage, c01, Modifiers::default());
    let click_edits = edits(&mut stage);
    assert_eq!(click_edits.len(), 1);
    let ToTools::Committed { entry: click_entry, .. } = &click_edits[0] else { panic!() };
    doc.apply(click_entry).unwrap();
    log.push(click_entry.clone());
    let comp = &doc.project().compositions[&ids::STAGE];
    let (_, id01) =
        level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 0, 1).expect("cell (0, 1)");
    assert_eq!(comp.nodes[&id01].name, "brick 1-0");

    // Replace cell (1, 0) with alt_comp and new tags.
    stage.send(&ToStage::Stamp(StampBrush {
        comp: Some(alt_comp),
        tags: vec!["hard".into(), "bonus".into()],
        erase: false,
    }));
    click(&mut stage, c10, Modifiers::default());
    let replace_edits = edits(&mut stage);
    assert_eq!(replace_edits.len(), 1);
    let ToTools::Committed { entry: replace_entry, .. } = &replace_edits[0] else { panic!() };
    doc.apply(replace_entry).unwrap();
    log.push(replace_entry.clone());
    let comp = &doc.project().compositions[&ids::STAGE];
    let (_, replaced_id) =
        level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 1, 0).expect("replaced (1, 0)");
    assert_eq!(comp.nodes[&replaced_id].name, "brick 0-1");
    assert_eq!(comp.nodes[&replaced_id].tags, vec!["hard", "bonus"]);
    assert!(matches!(&comp.nodes[&replaced_id].kind, NodeKind::Instance(i) if i.comp == alt_comp));

    // CancelGesture discards a stroke in progress without committing.
    let c20 = level_grid::cell_center(&level_grid, 2, 0);
    let (x20, y20) = stage_to_view(VIEW, c20);
    let at20 = PointerAt { x: x20, y: y20, modifiers: Modifiers::default() };
    stage.send(&ToStage::Pointer(PointerEvent::Down(at20)));
    stage.send(&ToStage::CancelGesture);
    stage.send(&ToStage::Pointer(PointerEvent::Up(at20)));
    assert_eq!(edits(&mut stage), []);

    // Erase cell (0, 1) with Alt held (while stamp.erase is false).
    click(&mut stage, c01, Modifiers { alt: true, ..Default::default() });
    let alt_erase = edits(&mut stage);
    assert_eq!(alt_erase.len(), 1);
    let ToTools::Committed { entry: alt_erase_entry, .. } = &alt_erase[0] else { panic!() };
    doc.apply(alt_erase_entry).unwrap();
    log.push(alt_erase_entry.clone());
    assert!(
        level_grid::instance_in_cell(
            &doc.project().compositions[&ids::STAGE],
            &at_zero,
            group_id,
            &level_grid,
            0,
            1
        )
        .is_none()
    );

    // Erase cells (0, 0) and (1, 0) in one stroke with erase: true, then undo the whole erase in one Undo.
    stage.send(&ToStage::Stamp(StampBrush { comp: None, tags: vec![], erase: true }));
    drag(&mut stage, c00, c10, Modifiers::default());
    let erase_edits = edits(&mut stage);
    assert_eq!(erase_edits.len(), 1);
    let ToTools::Committed { entry: erase_entry, .. } = &erase_edits[0] else { panic!() };
    doc.apply(erase_entry).unwrap();
    log.push(erase_entry.clone());
    let comp = &doc.project().compositions[&ids::STAGE];
    assert!(level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 0, 0).is_none());
    assert!(level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 1, 0).is_none());

    // Undo the 2-cell erase stroke in one Undo, restoring both instances.
    assert!(matches!(stage.submit(99, Entry::Undo), ToTools::Committed { .. }));
    doc.apply(&Entry::Undo).unwrap();
    log.push(Entry::Undo);
    let comp = &doc.project().compositions[&ids::STAGE];
    assert!(level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 0, 0).is_some());
    assert!(level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 1, 0).is_some());
    assert_eq!(stage.load(Snapshot::of(&sample::bounce()).unwrap(), log).1, doc.hash());

    // Also verify undoing the original 2-cell paint stroke removes both instances and the auto-created group.
    let mut stage2 = ready_to_click();
    stage2.send(&ToStage::Prefs {
        prefs: EditorPrefs { level_grid: level_grid.clone(), ..Default::default() },
    });
    stage2.send(&ToStage::Tool(Tool::Grid));
    stage2.send(&ToStage::Stamp(StampBrush {
        comp: Some(ids::BALL),
        tags: vec!["wide".into()],
        erase: false,
    }));
    drag(&mut stage2, c00, c10, Modifiers::default());
    assert_eq!(edits(&mut stage2).len(), 1);
    assert!(matches!(stage2.submit(100, Entry::Undo), ToTools::Committed { .. }));
    let empty_hash = Document::new(sample::bounce()).hash();
    assert_eq!(
        stage2.submit(101, Entry::Undo),
        ToTools::Rejected { request: 101, reason: "nothing to undo".into() }
    );
    assert_eq!(stage2.load(Snapshot::of(&sample::bounce()).unwrap(), vec![]).1, empty_hash);

    // A fast jump directly from column 0 to column 3 paints (and erases) columns 0, 1, 2, 3 without gaps.
    let c30 = level_grid::cell_center(&level_grid, 3, 0);
    let (x00, y00) = stage_to_view(VIEW, c00);
    let (x30, y30) = stage_to_view(VIEW, c30);
    let at00 = PointerAt { x: x00, y: y00, modifiers: Modifiers::default() };
    let at30 = PointerAt { x: x30, y: y30, modifiers: Modifiers::default() };
    stage2.send(&ToStage::Pointer(PointerEvent::Down(at00)));
    stage2.send(&ToStage::Pointer(PointerEvent::Move(at30)));
    stage2.send(&ToStage::Pointer(PointerEvent::Up(at30)));
    let jump_paint = edits(&mut stage2);
    assert_eq!(jump_paint.len(), 1);
    let ToTools::Committed { entry: jump_paint_entry, .. } = &jump_paint[0] else { panic!() };
    let mut doc2 = Document::replay(sample::bounce(), std::slice::from_ref(jump_paint_entry)).unwrap();
    let comp2 = &doc2.project().compositions[&ids::STAGE];
    let group2 = level_grid::target_parent(comp2, &level_grid).unwrap();
    for col in 0..=3 {
        assert!(
            level_grid::instance_in_cell(comp2, &at_zero, group2, &level_grid, col, 0).is_some(),
            "fast jump paint skipped column {col}"
        );
    }

    stage2.send(&ToStage::Stamp(StampBrush { comp: None, tags: vec![], erase: true }));
    stage2.send(&ToStage::Pointer(PointerEvent::Down(at30)));
    stage2.send(&ToStage::Pointer(PointerEvent::Move(at00)));
    stage2.send(&ToStage::Pointer(PointerEvent::Up(at00)));
    let jump_erase = edits(&mut stage2);
    assert_eq!(jump_erase.len(), 1);
    let ToTools::Committed { entry: jump_erase_entry, .. } = &jump_erase[0] else { panic!() };
    doc2.apply(jump_erase_entry).unwrap();
    let comp2 = &doc2.project().compositions[&ids::STAGE];
    for col in 0..=3 {
        assert!(
            level_grid::instance_in_cell(comp2, &at_zero, group2, &level_grid, col, 0).is_none(),
            "fast jump erase skipped column {col}"
        );
    }
}

#[test]
fn grid_tool_draws_level_grid_cell_hover_and_live_preview() {
    use backstage_core::{EditorPrefs, LevelGrid, NodeKind, Vec2};
    use backstage_edit::{At, Document, level_grid};
    use backstage_protocol::{Modifiers, StampBrush, Tool};
    use backstage_render::{GRID, MARQUEE};

    let at_zero = At { anim: None, clock: Time::ZERO };
    let mut stage = ready_to_click();
    let level_grid = LevelGrid {
        cell_w: 52.0,
        cell_h: 22.0,
        origin_x: 10.0,
        origin_y: 20.0,
        prefix: "brick".into(),
        group: "bricks".into(),
    };
    let prefs = EditorPrefs { spatial_snap: false, level_grid: level_grid.clone(), ..Default::default() };
    stage.send(&ToStage::Prefs { prefs });
    stage.send(&ToStage::Tool(Tool::Grid));

    let at = |frame: &common::Frame, p: Vec2| {
        let (x, y) = stage_to_view(VIEW, p);
        frame.pixel(x.floor() as u32, y as u32)
    };
    let white = [1.0; 4];
    let grid_line_color = mix(GRID, white);
    // Vertical grid line at origin_x + 1 * cell_w = 62.0, between horizontal lines (y = 31.0).
    let grid_line = Vec2::new(62.0, 31.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = stage.next_frame();
        if color_close(at(&frame, grid_line), grid_line_color) {
            break;
        }
        assert!(Instant::now() < deadline, "level grid line never appeared: {:?}", at(&frame, grid_line));
    }

    // Hovering cell (0, 0) fills it with the accent tint while cell (1, 0) stays white.
    let c00 = level_grid::cell_center(&level_grid, 0, 0);
    let c10 = level_grid::cell_center(&level_grid, 1, 0);
    let (hx, hy) = stage_to_view(VIEW, c00);
    stage.send(&ToStage::Pointer(PointerEvent::Move(PointerAt {
        x: hx,
        y: hy,
        modifiers: Modifiers::default(),
    })));
    let hover_paint = mix(MARQUEE, white);
    let deadline = Instant::now() + Duration::from_secs(5);
    let frame = loop {
        let frame = stage.next_frame();
        if color_close(at(&frame, c00), hover_paint) {
            break frame;
        }
        assert!(Instant::now() < deadline, "paint hover fill never appeared: {:?}", at(&frame, c00));
    };
    assert!(color_close(at(&frame, c10), white), "unhovered cell stays white");

    // Holding Alt switches hover to the erase tint.
    stage.send(&ToStage::Pointer(PointerEvent::Move(PointerAt {
        x: hx,
        y: hy,
        modifiers: Modifiers { alt: true, ..Default::default() },
    })));
    let erase_tint = mix([0.95, 0.25, 0.25, 0.15], white);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = stage.next_frame();
        if color_close(at(&frame, c00), erase_tint) {
            break;
        }
        assert!(Instant::now() < deadline, "erase hover fill never appeared: {:?}", at(&frame, c00));
    }

    // Pressing with BALL shows it before Up is sent. At time zero its body is
    // 180 above its node, so it's painted in a cell low enough to see it.
    let low = level_grid::cell_center(&level_grid, 0, 10);
    let body = low - Vec2::new(0.0, 180.0);
    assert!(color_close(at(&frame, body), white), "nothing there before");
    let (lx, ly) = stage_to_view(VIEW, low);
    let press = PointerAt { x: lx, y: ly, modifiers: Modifiers::default() };
    stage.send(&ToStage::Stamp(StampBrush { comp: Some(ids::BALL), tags: vec![], erase: false }));
    stage.send(&ToStage::Pointer(PointerEvent::Down(press)));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = stage.next_frame();
        // Orange: every tint and the stage are bright in blue.
        let px = at(&frame, body);
        if px[2] < 160 {
            break;
        }
        assert!(Instant::now() < deadline, "live preview never appeared at {body:?}: {px:?}");
    }
    stage.send(&ToStage::Pointer(PointerEvent::Up(press)));
    assert_eq!(edits(&mut stage).len(), 1);

    // Entering another composition (non-zero shown.origin) still places at composition-local cell centers.
    let target_comp = backstage_core::CompId::from_raw(0x6702_0001);
    let target_root = NodeId::from_raw(0x6702_0002);
    let add_comp = Entry::Do(Command::AddComposition(Box::new(backstage_core::Composition::new(
        target_comp,
        "Level",
        target_root,
    ))));
    assert!(matches!(stage.submit(200, add_comp.clone()), ToTools::Committed { .. }));
    stage.send(&ToStage::Transport {
        composition: Some(target_comp),
        animation: None,
        time: Time::ZERO,
        playing: false,
    });
    // Zoom::Fit on an empty non-scene composition centers its origin at 100% zoom; switch to explicit At zoom
    // so stage_to_view matches the framing and click cell (0, 0) shifted by shown.origin.
    let origin = backstage_edit::shown_origin(&sample::bounce(), target_comp).unwrap();
    let s = sample::bounce().settings;
    stage.send(&ToStage::Zoom {
        id: 1,
        zoom: backstage_protocol::Zoom::At {
            center: (s.stage_width as f32 / 2.0, s.stage_height as f32 / 2.0),
            scale: 1.0,
        },
    });
    click(&mut stage, origin + c00, Modifiers::default());
    let comp_edits = edits(&mut stage);
    assert_eq!(comp_edits.len(), 1);
    let ToTools::Committed { entry: comp_entry, .. } = &comp_edits[0] else { panic!() };
    let doc = Document::replay(sample::bounce(), &[add_comp, comp_entry.clone()]).unwrap();
    let comp = &doc.project().compositions[&target_comp];
    let group_id = level_grid::target_parent(comp, &level_grid).unwrap();
    let (_, inst_id) = level_grid::instance_in_cell(comp, &at_zero, group_id, &level_grid, 0, 0)
        .expect("placed at comp-local cell center");
    assert!(matches!(&comp.nodes[&inst_id].kind, NodeKind::Instance(i) if i.comp == ids::BALL));
}

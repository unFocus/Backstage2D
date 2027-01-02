//! The outliner: the edited composition's node tree, as the timeline's
//! left column (the timeline draws each row's keys beside it). It owns
//! structure: selection, expanding and collapsing, renaming, and the
//! editor-only hide/lock/outline toggles. Rows are
//! [`crate::tree::visible_rows`], the same ones the timeline's keys follow.

use crate::context_menu;
use crate::delete_key::DeleteKey;
use crate::layer_drop::{self, EXPANDER_W, INDENT, MARGIN, Mark, NAMES, Over, Target};
use crate::properties::commit_typing;
use crate::tree::TreeRow;
use backstage_core::{CompId, NodeFlags, NodeId, Project, editor};
use backstage_edit::{Command, Entry, Spot};
use backstage_protocol::PickMode;
use gtk::{gdk, glib, prelude::*};
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long a drag stays on a closed group before it opens.
const SPRING: Duration = Duration::from_millis(700);
/// How often a drag near the list's edge scrolls it.
const SCROLL_EVERY: Duration = Duration::from_millis(30);
/// The deepest level a drop's line is drawn at.
const DEEPEST: usize = 12;

/// Ctrl, or Cmd on macOS.
const PRIMARY_MASK: gdk::ModifierType =
    if cfg!(target_os = "macos") { gdk::ModifierType::META_MASK } else { gdk::ModifierType::CONTROL_MASK };

/// One of a node's editor-only flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Hidden,
    Locked,
    Outline,
}

/// `flag` among `flags`.
fn flag_in(flags: &mut NodeFlags, flag: Flag) -> &mut bool {
    match flag {
        Flag::Hidden => &mut flags.hidden,
        Flag::Locked => &mut flags.locked,
        Flag::Outline => &mut flags.outline,
    }
}

/// Turns `flag` on or off for the last of `nodes`, the primary, and makes the
/// others the same, as one entry. `None` if the primary doesn't exist.
pub fn flags_edit(project: &Project, comp: CompId, nodes: &[NodeId], flag: Flag) -> Option<Entry> {
    let of = |node: &NodeId| Some(project.compositions.get(&comp)?.nodes.get(node)?.editor);
    let on = !*flag_in(&mut of(nodes.last()?)?, flag);
    let set = nodes.iter().filter_map(|&node| {
        let mut flags = of(&node)?;
        let was = std::mem::replace(flag_in(&mut flags, flag), on);
        (was != on).then_some(Command::SetNodeFlags { comp, node, flags })
    });
    Some(Entry::Do(Command::batch(set.collect())))
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayersModel {
    pub rows: Vec<TreeRow>,
    /// The editor's selection, primary last.
    pub selected: Vec<NodeId>,
}

pub struct Layers {
    model: LayersModel,
    /// Called after the rows are rebuilt: the timeline redraws its keys.
    rebuilt: Box<dyn Fn()>,
    /// The row whose name is being edited.
    renaming: Option<usize>,
    /// The node a Shift+click selects from: the last one picked without Shift.
    anchor: Option<NodeId>,
    /// The nodes whose rows are being dragged, and where to.
    dragged: Vec<NodeId>,
    target: Option<Target>,
    /// The closed group the drag is on, which opens if it stays.
    spring: Option<NodeId>,
    /// Counts the closed groups the drag came on and off, to tell a stay from
    /// an earlier one.
    hover: u32,
    /// Set while the list is changed from the model, so its selection
    /// signals aren't taken for clicks.
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum LayersMsg {
    SetModel(LayersModel),
    /// A row was clicked, or the space below them all.
    Clicked(Option<usize>, Click),
    /// The keyboard changed the list's selected rows; it's on `at`.
    RowsSelected {
        rows: Vec<usize>,
        at: Option<usize>,
    },
    ToggleExpand(usize),
    ToggleFlag(usize, Flag),
    /// Double-click on an instance: edit its composition.
    Enter(usize),
    /// Double-click: edit the row's name.
    StartRename(usize),
    /// F2: edit the primary's.
    RenamePrimary,
    CommitRename(String),
    CancelRename,
    /// Delete or Backspace on a row; `repeat` if it's held down, `cut` with
    /// Shift.
    Delete {
        repeat: bool,
        cut: bool,
    },
    /// A right-click on a row, or below them all, at this point of the window.
    Menu(Option<usize>, (f32, f32)),
    /// This row is being dragged, with the others if it's selected.
    DragStart(usize),
    /// The drag moved, or left the list.
    DragOver(Option<Over>),
    /// The drag stayed on a closed group, if [`Layers::hover`] is still this.
    SpringOpen(u32),
    Drop(Over),
    DragEnd,
}

/// What a dragged row carries: only that it's one of the outliner's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "BackstageDraggedLayers")]
struct DraggedLayers;

/// What a click on a row does to the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    /// Selects only it.
    Only,
    /// Ctrl (Cmd on macOS): adds it, or takes it out.
    Toggle,
    /// Shift: selects every row from the last one picked to it.
    Range,
}

impl Click {
    fn with(state: gdk::ModifierType) -> Self {
        if state.contains(gdk::ModifierType::SHIFT_MASK) {
            Self::Range
        } else if state.contains(PRIMARY_MASK) {
            Self::Toggle
        } else {
            Self::Only
        }
    }
}

#[derive(Debug)]
pub enum LayersOutput {
    /// Pick these, the primary last.
    Select(Vec<NodeId>, PickMode),
    ToggleExpand(NodeId),
    ToggleFlag(NodeId, Flag),
    Rename {
        node: NodeId,
        name: String,
    },
    /// Move these in the order, or to another group.
    Move {
        nodes: Vec<NodeId>,
        to: Spot,
    },
    /// Edit this composition (an instance row was double-clicked).
    Enter(CompId),
    /// Delete what's selected, or cut it out of what's under it; `repeat` if
    /// the key is held down.
    Delete {
        repeat: bool,
        cut: bool,
    },
    /// Open the right-click menu for `node` (`None`: below the rows), or for
    /// the selection if it's in it, at this point of the window. `enters`:
    /// the composition it shows, if it's an instance.
    Menu {
        node: Option<NodeId>,
        enters: Option<CompId>,
        at: (f32, f32),
    },
}

pub struct LayersWidgets {
    list: gtk::ListBox,
    /// What the list was last built from.
    built: Option<(Vec<TreeRow>, Option<usize>)>,
    /// What shows where a drop would go, and the row it's shown on.
    marked: Option<(Mark, gtk::ListBoxRow)>,
}

impl SimpleComponent for Layers {
    /// What to call after the rows are rebuilt, and the window's Delete key.
    type Init = (Box<dyn Fn()>, DeleteKey);
    type Input = LayersMsg;
    type Output = LayersOutput;
    /// The bare list: the timeline puts it in its scroller, beside the keys.
    type Root = gtk::ListBox;
    type Widgets = LayersWidgets;

    fn init_root() -> Self::Root {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Multiple);
        // Rows aren't activated: clicks are handled below.
        list.set_activate_on_single_click(false);
        list.add_css_class("backstage-layers");
        list.set_vexpand(true);
        list
    }

    fn init(
        (rebuilt, delete_key): Self::Init,
        list: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Layers {
            model: LayersModel::default(),
            rebuilt,
            renaming: None,
            anchor: None,
            dragged: Vec::new(),
            target: None,
            spring: None,
            hover: 0,
            quiet: Rc::default(),
        };

        let (s, quiet) = (sender.clone(), model.quiet.clone());
        list.connect_selected_rows_changed(move |list| {
            if !quiet.get() {
                let at = list.focus_child().and_downcast::<gtk::ListBoxRow>();
                s.input(LayersMsg::RowsSelected {
                    rows: list.selected_rows().iter().map(|r| r.index() as usize).collect(),
                    at: at.map(|r| r.index() as usize),
                });
            }
        });
        // Clicks are ours, not the list's: its own selection doesn't know of
        // selected nodes without a row (in a collapsed group), or which is
        // the primary. On release, so a press can become a drag.
        let click = gtk::GestureClick::new();
        let pressed = Rc::<RefCell<Option<gtk::ListBoxRow>>>::default();
        let (l, press) = (list.clone(), pressed.clone());
        click.connect_pressed(move |_, _, _, y| *press.borrow_mut() = l.row_at_y(y as i32));
        let (s, l) = (sender.clone(), list.clone());
        click.connect_released(move |g, clicks, x, y| {
            // Let go anywhere else, it's called off.
            let pressed = pressed.take();
            let inside = (0.0..l.width() as f64).contains(&x);
            let Some(row) = l.row_at_y(y as i32).filter(|r| inside && pressed.as_ref() == Some(r)) else {
                return;
            };
            g.set_state(gtk::EventSequenceState::Claimed);
            let how = Click::with(g.current_event_state());
            // The second of a double-click changes nothing more, but each
            // Ctrl+click counts.
            if clicks == 1 || how != Click::Only {
                row.grab_focus();
                s.input(LayersMsg::Clicked(Some(row.index() as usize), how));
            }
        });
        list.add_controller(click);
        drag_rows(&list, &sender);
        let keys = gtk::EventControllerKey::new();
        let (s, l) = (sender.clone(), list.clone());
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            if key == gdk::Key::F2 {
                s.input(LayersMsg::RenamePrimary);
                return glib::Propagation::Stop;
            }
            // GTK's own way to add the focused row or take it out, which would
            // drop selected nodes that have no row.
            if matches!(key, gdk::Key::space | gdk::Key::KP_Space)
                && state.contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(row) = l.focus_child().and_downcast::<gtk::ListBoxRow>()
            {
                if row.is_selectable() {
                    s.input(LayersMsg::Clicked(Some(row.index() as usize), Click::Toggle));
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        list.add_controller(keys);
        // While renaming, Delete and Backspace edit the name.
        let (s, l) = (sender.clone(), list.clone());
        let typing = move || l.root().and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Text>());
        delete_key.connect(
            &list,
            move || !typing(),
            move |repeat, cut| s.input(LayersMsg::Delete { repeat, cut }),
        );
        // A press below the last row clears the selection.
        let below = gtk::GestureClick::new();
        let (s, l) = (sender.clone(), list.clone());
        below.connect_pressed(move |g, _, _, y| {
            let how = Click::with(g.current_event_state());
            if l.row_at_y(y as i32).is_none() && how == Click::Only {
                s.input(LayersMsg::Clicked(None, how));
            }
        });
        list.add_controller(below);
        let (s, l) = (sender.clone(), list.clone());
        context_menu::on_right_click(&list, move |x, y| {
            let row = l.row_at_y(y as i32);
            // A name or a field being edited commits.
            if let Some(row) = &row {
                row.grab_focus();
            } else {
                context_menu::drop_focus(&l);
            }
            s.input(LayersMsg::Menu(row.map(|r| r.index() as usize), context_menu::in_window(&l, x, y)));
        });

        ComponentParts { model, widgets: LayersWidgets { list, built: None, marked: None } }
    }

    fn update(&mut self, msg: LayersMsg, sender: ComponentSender<Self>) {
        match msg {
            LayersMsg::SetModel(model) => {
                if model.rows != self.model.rows {
                    self.renaming = None;
                }
                self.model = model;
            }
            LayersMsg::Clicked(i, how) => {
                let node = i.and_then(|i| self.model.rows.get(i)).map(|r| r.node);
                let (nodes, mode) = match (node, how) {
                    (Some(node), Click::Toggle) => (vec![node], PickMode::Toggle),
                    (Some(node), Click::Range) => {
                        (range(&self.model.rows, self.anchor(), node), PickMode::Replace)
                    }
                    _ => (node.into_iter().collect(), PickMode::Replace),
                };
                if how != Click::Range {
                    self.anchor = node;
                }
                self.pick(nodes, mode, &sender);
            }
            LayersMsg::RowsSelected { rows, at } => {
                let nodes = keyboard_picks(&self.model.rows, &rows, at);
                if let [only] = nodes[..] {
                    self.anchor = Some(only);
                }
                self.pick(nodes, PickMode::Replace, &sender);
            }
            LayersMsg::ToggleExpand(i) => {
                if let Some(row) = self.model.rows.get(i) {
                    let _ = sender.output(LayersOutput::ToggleExpand(row.node));
                }
            }
            LayersMsg::ToggleFlag(i, flag) => {
                if let Some(row) = self.model.rows.get(i) {
                    let _ = sender.output(LayersOutput::ToggleFlag(row.node, flag));
                }
            }
            LayersMsg::Enter(i) => {
                if let Some(comp) = self.model.rows.get(i).and_then(|r| r.enters) {
                    let _ = sender.output(LayersOutput::Enter(comp));
                }
            }
            LayersMsg::StartRename(i) => {
                self.renaming = self.model.rows.get(i).filter(|r| r.property.is_none()).map(|_| i);
            }
            LayersMsg::RenamePrimary => {
                let primary = self.model.selected.last();
                self.renaming = primary.and_then(|&n| row_of(&self.model.rows, n));
            }
            LayersMsg::CommitRename(name) => {
                // Enter, then the focus leaving, both commit: only the first counts.
                if let Some(row) = self.renaming.take().and_then(|i| self.model.rows.get(i)) {
                    let _ = sender.output(LayersOutput::Rename { node: row.node, name });
                }
            }
            LayersMsg::CancelRename => self.renaming = None,
            LayersMsg::Delete { repeat, cut } => {
                let _ = sender.output(LayersOutput::Delete { repeat, cut });
            }
            LayersMsg::Menu(i, at) => {
                let row = i.and_then(|i| self.model.rows.get(i));
                let (node, enters) = (row.map(|r| r.node), row.and_then(|r| r.enters));
                let _ = sender.output(LayersOutput::Menu { node, enters, at });
            }
            LayersMsg::DragStart(i) => {
                let Some(node) = self.model.rows.get(i).map(|r| r.node) else { return };
                self.dragged = vec![node];
                if self.model.selected.contains(&node) {
                    self.dragged = self.model.selected.clone();
                } else {
                    self.anchor = Some(node);
                    self.pick(vec![node], PickMode::Replace, &sender);
                }
            }
            LayersMsg::DragOver(over) => {
                self.target = over.and_then(|o| layer_drop::target(&self.model.rows, &self.dragged, o));
                let on = match self.target.map(|t| t.mark) {
                    Some(Mark::Row(i)) => self.model.rows.get(i),
                    _ => None,
                };
                let closed = on.filter(|r| r.expands && !r.expanded).map(|r| r.node);
                if closed != self.spring {
                    self.spring = closed;
                    self.hover += 1;
                    if closed.is_some() {
                        let (s, hover) = (sender.clone(), self.hover);
                        glib::timeout_add_local_once(SPRING, move || s.input(LayersMsg::SpringOpen(hover)));
                    }
                }
            }
            LayersMsg::SpringOpen(hover) => {
                if hover == self.hover
                    && let Some(node) = self.spring.take()
                {
                    let _ = sender.output(LayersOutput::ToggleExpand(node));
                }
            }
            LayersMsg::Drop(over) => {
                let target = layer_drop::target(&self.model.rows, &self.dragged, over);
                let nodes = std::mem::take(&mut self.dragged);
                (self.target, self.spring) = (None, None);
                if let Some(Target { spot: to, .. }) = target
                    && !nodes.is_empty()
                {
                    let _ = sender.output(LayersOutput::Move { nodes, to });
                }
            }
            LayersMsg::DragEnd => {
                self.dragged.clear();
                (self.target, self.spring) = (None, None);
            }
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, sender: ComponentSender<Self>) {
        self.quiet.set(true);
        let key = (self.model.rows.clone(), self.renaming);
        if w.built.as_ref() != Some(&key) {
            let focused = w.list.focus_child().and_downcast::<gtk::ListBoxRow>().map(|r| r.index() as usize);
            while let Some(child) = w.list.first_child() {
                w.list.remove(&child);
            }
            for (i, row) in self.model.rows.iter().enumerate() {
                w.list.append(&row_widget(i, row, self.renaming == Some(i), &sender));
                // A click on a property's row selects its node instead.
                if row.property.is_some()
                    && let Some(line) = w.list.row_at_index(i as i32)
                {
                    line.set_selectable(false);
                }
            }
            // Left to GTK, the focus would go to some row once its own is
            // gone, and select it in place of all that are.
            let again = focused
                .zip(w.built.as_ref())
                .and_then(|(at, (before, _))| refocus(before, at, &self.model.rows));
            if let Some(row) = again.and_then(|i| w.list.row_at_index(i as i32)) {
                // It has no place yet, so scrolling to it would go to the top.
                let viewport = w.list.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>();
                let scrolls = viewport.as_ref().is_some_and(|v| v.is_scroll_to_focus());
                if let Some(v) = &viewport {
                    v.set_scroll_to_focus(false);
                }
                row.grab_focus();
                if let Some(v) = &viewport {
                    v.set_scroll_to_focus(scrolls);
                }
            }
            w.built = Some(key);
            (self.rebuilt)();
        }
        self.show_selection(&w.list);
        show_mark(w, self.target.map(|t| t.mark));
        self.quiet.set(false);
    }
}

impl Layers {
    /// Where a range starts: the last node picked, while it's selected, or
    /// else the primary (picked on the stage, say).
    fn anchor(&self) -> Option<NodeId> {
        self.anchor.filter(|n| self.model.selected.contains(n)).or(self.model.selected.last().copied())
    }

    fn pick(&self, nodes: Vec<NodeId>, mode: PickMode, sender: &ComponentSender<Self>) {
        if mode.apply(&self.model.selected, &nodes) != self.model.selected {
            let _ = sender.output(LayersOutput::Select(nodes, mode));
        }
    }

    /// Selects the rows of the selected nodes, if others are. The anchor's
    /// goes last: Shift and the arrow keys select from there.
    fn show_selection(&self, list: &gtk::ListBox) {
        let selected: Vec<usize> = (0..self.model.rows.len())
            .filter(|&i| {
                let row = &self.model.rows[i];
                row.property.is_none() && self.model.selected.contains(&row.node)
            })
            .collect();
        let shown: Vec<usize> = list.selected_rows().iter().map(|r| r.index() as usize).collect();
        if shown == selected {
            return;
        }
        list.unselect_all();
        let anchor = self.anchor();
        let (last, first): (Vec<usize>, Vec<usize>) =
            selected.iter().partition(|&&i| Some(self.model.rows[i].node) == anchor);
        for i in first.into_iter().chain(last) {
            list.select_row(list.row_at_index(i as i32).as_ref());
        }
    }
}

/// Lets rows be dragged, and dropped on the list.
fn drag_rows(list: &gtk::ListBox, sender: &ComponentSender<Layers>) {
    let drag = gtk::DragSource::new();
    drag.set_actions(gdk::DragAction::MOVE);
    let row = Rc::new(Cell::new(0));
    let (l, picked) = (list.clone(), row.clone());
    drag.connect_prepare(move |drag, x, y| {
        let row = l.row_at_y(y as i32).filter(|r| r.is_selectable())?;
        // In a name being edited, dragging selects text.
        if l.pick(x, y, gtk::PickFlags::DEFAULT)?.ancestor(gtk::Entry::static_type()).is_some() {
            return None;
        }
        picked.set(row.index() as usize);
        // It goes with the pointer, held where it was pressed.
        let top = row.compute_point(&l, &gtk::graphene::Point::zero())?.y();
        // A still: opening a group rebuilds the rows.
        let picture = gtk::WidgetPaintable::new(Some(&row)).current_image();
        drag.set_icon(Some(&picture), x as i32, y as i32 - top as i32);
        Some(gdk::ContentProvider::for_value(&DraggedLayers.to_value()))
    });
    let (s, l) = (sender.clone(), list.clone());
    drag.connect_drag_begin(move |_, _| {
        // A value being typed is for the nodes as they are.
        commit_typing(&l);
        s.input(LayersMsg::DragStart(row.get()));
    });
    let s = sender.clone();
    drag.connect_drag_end(move |_, _, _| s.input(LayersMsg::DragEnd));
    list.add_controller(drag);

    let drop = gtk::DropTarget::new(DraggedLayers::static_type(), gdk::DragAction::MOVE);
    // Where the drag is, while it's over the list.
    let at: Rc<Cell<Option<(f64, f64)>>> = Rc::default();
    let (s, l, here) = (sender.clone(), list.clone(), at.clone());
    let scrolling = Rc::new(Cell::new(false));
    drop.connect_enter(move |_, x, y| {
        here.set(Some((x, y)));
        // Scrolling goes on without the pointer moving. Back before the last
        // one stopped, that one goes on.
        if !scrolling.replace(true) {
            let (s, l, here, scrolling) = (s.clone(), l.clone(), here.clone(), scrolling.clone());
            glib::timeout_add_local(SCROLL_EVERY, move || {
                let Some((x, y)) = here.get() else {
                    scrolling.set(false);
                    return glib::ControlFlow::Break;
                };
                let by = scroll_near_edge(&l, y);
                if by != 0.0 {
                    here.set(Some((x, y + by)));
                    s.input(LayersMsg::DragOver(Some(over(&l, x, y + by))));
                }
                glib::ControlFlow::Continue
            });
        }
        gdk::DragAction::MOVE
    });
    let (s, l, here) = (sender.clone(), list.clone(), at.clone());
    drop.connect_motion(move |_, x, y| {
        here.set(Some((x, y)));
        s.input(LayersMsg::DragOver(Some(over(&l, x, y))));
        gdk::DragAction::MOVE
    });
    let (s, here) = (sender.clone(), at.clone());
    drop.connect_leave(move |_| {
        here.set(None);
        s.input(LayersMsg::DragOver(None));
    });
    let (s, l) = (sender.clone(), list.clone());
    drop.connect_drop(move |_, _, x, y| {
        at.set(None);
        s.input(LayersMsg::Drop(over(&l, x, y)));
        true
    });
    list.add_controller(drop);
}

/// What a point of the list is over.
fn over(list: &gtk::ListBox, x: f64, y: f64) -> Over {
    let row = list.row_at_y(y as i32);
    let down = row.as_ref().and_then(|r| {
        let top = r.compute_point(list, &gtk::graphene::Point::zero())?.y();
        Some((y - top as f64) / r.height().max(1) as f64)
    });
    Over { row: row.map(|r| r.index() as usize), down: down.unwrap_or(0.0), x }
}

/// Scrolls the list a little if `y`, a point of it, is near an edge of what
/// shows. Returns how far it went.
fn scroll_near_edge(list: &gtk::ListBox, y: f64) -> f64 {
    let scroller = list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
    let Some(scroller) = scroller else { return 0.0 };
    let point = gtk::graphene::Point::new(0.0, y as f32);
    let Some(shown) = list.compute_point(&scroller, &point) else { return 0.0 };
    let adjustment = scroller.vadjustment();
    let was = adjustment.value();
    adjustment.set_value(was + layer_drop::scroll_by(shown.y() as f64, scroller.height() as f64));
    adjustment.value() - was
}

/// Shows where a drop would go, in place of what was shown.
fn show_mark(w: &mut LayersWidgets, mark: Option<Mark>) {
    let place = mark.and_then(|mark| {
        let last = w.built.as_ref()?.0.len().checked_sub(1)?;
        let (Mark::Row(i) | Mark::Line { over: i, .. }) = mark;
        Some((mark, w.list.row_at_index(i.min(last) as i32)?))
    });
    if place == w.marked {
        return;
    }
    if let Some((mark, row)) = w.marked.take() {
        mark_classes(mark, &row).iter().for_each(|class| row.remove_css_class(class));
    }
    if let Some((mark, row)) = &place {
        mark_classes(*mark, row).iter().for_each(|class| row.add_css_class(class));
    }
    w.marked = place;
}

fn mark_classes(mark: Mark, row: &gtk::ListBoxRow) -> Vec<String> {
    match mark {
        Mark::Row(_) => vec!["backstage-drop-into".into()],
        Mark::Line { over, depth } => {
            let side = if over == row.index() as usize { "over" } else { "under" };
            vec![format!("backstage-drop-{side}"), format!("backstage-drop-{}", depth.min(DEEPEST))]
        }
    }
}

/// The styles of [`mark_classes`].
pub fn drop_css() -> String {
    let mut css = String::from(
        "
.backstage-layers:drop(active) {
    border-color: transparent;
    box-shadow: none;
}
.backstage-layers row.backstage-drop-into {
    box-shadow: inset 0 0 0 2px @theme_fg_color;
}
.backstage-layers row.backstage-drop-over, .backstage-layers row.backstage-drop-under {
    background-image: linear-gradient(@theme_fg_color, @theme_fg_color);
    background-repeat: no-repeat;
    background-size: 100% 2px;
}
",
    );
    for depth in 0..=DEEPEST {
        let x = NAMES + depth as f64 * INDENT;
        for (side, y) in [("over", "0"), ("under", "100%")] {
            let row = format!(".backstage-layers row.backstage-drop-{side}.backstage-drop-{depth}");
            css += &format!("{row} {{ background-position: {x}px {y}; }}\n");
        }
    }
    css
}

/// The row of `node` itself, not of one of its properties.
fn row_of(rows: &[TreeRow], node: NodeId) -> Option<usize> {
    rows.iter().position(|r| r.node == node && r.property.is_none())
}

/// Where the focus goes when rows `before`, with it on row `at`, become
/// `after`: to the same row, or else the group it was folded into, or one
/// about where it was.
fn refocus(before: &[TreeRow], at: usize, after: &[TreeRow]) -> Option<usize> {
    let row = before.get(at)?;
    let same = after.iter().position(|r| (r.node, r.property) == (row.node, row.property));
    let mut depth = row.depth;
    let mut above = before[..at].iter().rev().filter(|r| {
        let holds = r.depth < depth;
        depth = depth.min(r.depth);
        holds
    });
    same.or_else(|| above.find_map(|r| row_of(after, r.node)))
        .or_else(|| Some(at.min(after.len().checked_sub(1)?)))
}

/// The nodes with rows from `from`'s to `to`'s, which is the primary. Only
/// `to`, if `from` has no row.
fn range(rows: &[TreeRow], from: Option<NodeId>, to: NodeId) -> Vec<NodeId> {
    let (Some(a), Some(b)) = (from.and_then(|n| row_of(rows, n)), row_of(rows, to)) else { return vec![to] };
    let between = rows[a.min(b)..=a.max(b)].iter().filter(|r| r.property.is_none()).map(|r| r.node);
    let mut nodes: Vec<NodeId> = between.collect();
    if b < a {
        nodes.reverse();
    }
    nodes
}

/// The nodes of `picked` rows, the one the keyboard is on (`at`) last: it's
/// the primary.
fn keyboard_picks(rows: &[TreeRow], picked: &[usize], at: Option<usize>) -> Vec<NodeId> {
    let mut picked = picked.to_vec();
    picked.sort_by_key(|i| Some(*i) == at);
    picked.iter().filter_map(|&i| rows.get(i)).map(|r| r.node).collect()
}

/// The nodes a flag's button on `node`'s row is for: all that are selected if
/// it's one of them, with it last, so the others follow it.
pub fn flagged(selected: &[NodeId], node: NodeId) -> Vec<NodeId> {
    let others = selected.iter().copied().filter(|n| *n != node && selected.contains(&node));
    others.chain([node]).collect()
}

/// Whether a right-click on `node`'s row picks it first: not if it's selected
/// already, so the menu can be for several.
pub fn menu_picks(selected: &[NodeId], node: Option<NodeId>) -> bool {
    node.map_or(!selected.is_empty(), |n| !selected.contains(&n))
}

/// One row: indentation, an expander (if it has something to show), and the
/// name, or an entry while renaming. A property's row is only its name.
fn row_widget(i: usize, row: &TreeRow, renaming: bool, sender: &ComponentSender<Layers>) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    line.set_margin_start((MARGIN + row.depth as f64 * INDENT) as i32);
    line.set_margin_end(6);
    line.set_margin_top(1);
    line.set_margin_bottom(1);

    // A fixed-width slot, so names line up whether or not there's an expander.
    let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    slot.set_size_request(EXPANDER_W as i32, -1);
    if row.expands {
        let icon = if row.expanded { "pan-down-symbolic" } else { "pan-end-symbolic" };
        let expander = gtk::Image::from_icon_name(icon);
        expander.set_halign(gtk::Align::Center);
        expander.set_tooltip_text(Some(if row.expanded { "Collapse" } else { "Expand" }));
        let click = gtk::GestureClick::new();
        let s = sender.clone();
        click.connect_pressed(move |g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            // It doesn't take the focus, and the panels are about to be
            // shown again.
            if let Some(expander) = g.widget() {
                commit_typing(&expander);
            }
            s.input(LayersMsg::ToggleExpand(i));
        });
        expander.add_controller(click);
        slot.append(&expander);
    }
    line.append(&slot);

    if renaming {
        let (s, cancel) = (sender.clone(), sender.clone());
        line.append(&rename_entry(
            &row.name,
            move |name| s.input(LayersMsg::CommitRename(name)),
            move || cancel.input(LayersMsg::CancelRename),
        ));
    } else {
        let name = gtk::Label::new(Some(&row.name));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        if row.effective.hidden || row.effective.locked {
            name.add_css_class("dim-label");
        }
        // Double-click: an instance enters its composition; anything else
        // is renamed (F2 renames instances too).
        let enters = row.enters.is_some();
        if enters {
            name.set_tooltip_text(Some("Double-click to edit its composition (F2 to rename)"));
        }
        if row.property.is_some() {
            name.add_css_class("backstage-property-row");
            line.append(&name);
            return line;
        }
        let click = gtk::GestureClick::new();
        let s = sender.clone();
        click.connect_pressed(move |g, n, _, _| {
            if n == 2 && Click::with(g.current_event_state()) == Click::Only {
                s.input(if enters { LayersMsg::Enter(i) } else { LayersMsg::StartRename(i) });
            }
        });
        name.add_controller(click);
        line.append(&name);
    }
    for flag in [Flag::Hidden, Flag::Locked, Flag::Outline] {
        line.append(&flag_toggle(i, row, flag, sender));
    }
    line
}

/// A small flat button showing one flag. On if the node's own flag is set;
/// faded if only an ancestor's is.
fn flag_toggle(i: usize, row: &TreeRow, flag: Flag, sender: &ComponentSender<Layers>) -> gtk::Button {
    let (own, effective) = match flag {
        Flag::Hidden => (row.flags.hidden, row.effective.hidden),
        Flag::Locked => (row.flags.locked, row.effective.locked),
        Flag::Outline => (row.flags.outline, row.effective.outline),
    };
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("backstage-flag");
    match flag {
        Flag::Hidden => {
            button.set_icon_name(if effective { "view-conceal-symbolic" } else { "view-reveal-symbolic" });
            button.set_tooltip_text(Some(if own { "Show in the editor" } else { "Hide in the editor" }));
        }
        Flag::Locked => {
            button.set_icon_name(if effective {
                "changes-prevent-symbolic"
            } else {
                "changes-allow-symbolic"
            });
            button.set_tooltip_text(Some(if own { "Unlock" } else { "Lock" }));
        }
        Flag::Outline => {
            // A square in the node's outline colour: filled when outlined.
            let swatch = gtk::DrawingArea::new();
            swatch.set_content_width(12);
            swatch.set_content_height(12);
            let [r, g, b, _] = editor::outline_color(row.node).to_rgba8();
            swatch.set_draw_func(move |_, cr, w, h| {
                cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
                cr.rectangle(1.5, 1.5, w as f64 - 3.0, h as f64 - 3.0);
                if effective {
                    let _ = cr.fill();
                } else {
                    cr.set_line_width(1.0);
                    let _ = cr.stroke();
                }
            });
            button.set_child(Some(&swatch));
            button.set_tooltip_text(Some(if own { "Draw normally" } else { "Show as outlines" }));
        }
    }
    // Off, or only inherited: faded, so the node's own settings stand out.
    button.set_opacity(if own {
        1.0
    } else if effective {
        0.55
    } else {
        0.3
    });
    let s = sender.clone();
    button.connect_clicked(move |_| s.input(LayersMsg::ToggleFlag(i, flag)));
    button
}

/// A field over a row's name, focused, to edit it in place. Enter or leaving
/// it commits, so `commit` may be called twice; Escape cancels.
pub(crate) fn rename_entry(
    name: &str,
    commit: impl Fn(String) + Clone + 'static,
    cancel: impl Fn() + 'static,
) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_text(name);
    entry.set_hexpand(true);
    let c = commit.clone();
    entry.connect_activate(move |e| c(e.text().to_string()));
    let focus = gtk::EventControllerFocus::new();
    let e = entry.clone();
    focus.connect_leave(move |_| commit(e.text().to_string()));
    entry.add_controller(focus);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            cancel();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    entry.add_controller(keys);
    let e = entry.clone();
    glib::idle_add_local_once(move || {
        e.grab_focus();
        e.select_region(0, -1);
    });
    entry
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    use crate::tree::{
        tests::{GROUP, grouped},
        visible_rows,
    };
    use backstage_core::{Property, Track};

    /// scenery's two rows of keys, then its children, under the two balls.
    fn rows() -> Vec<TreeRow> {
        let mut project = grouped();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let tracks = &mut stage.animations.get_mut(&STAGE_MAIN).unwrap().tracks;
        tracks.push(Track { node: GROUP, property: Property::Y, keys: Vec::new() });
        visible_rows(stage, stage.animations.get(&STAGE_MAIN), &[GROUP].into())
    }

    #[test]
    fn a_shift_click_selects_every_node_from_the_last_one_picked() {
        let rows = rows();
        assert_eq!(rows[3].property, Some(Property::Y), "a row between that isn't a node's");
        assert_eq!(range(&rows, Some(FREE_BALL), EYES), [FREE_BALL, GROUP, EYES]);
        assert_eq!(range(&rows, Some(EYES), FREE_BALL), [EYES, GROUP, FREE_BALL], "the clicked one last");
        assert_eq!(range(&rows, Some(EYES), EYES), [EYES]);
        assert_eq!(range(&rows, None, EYES), [EYES]);
        assert_eq!(range(&rows, Some(NodeId::from_raw(1)), EYES), [EYES], "without a row");
    }

    #[test]
    fn the_focus_stays_on_its_row_or_goes_to_the_group_folded_over_it() {
        let open = rows();
        let nodes: Vec<_> = open.iter().map(|r| r.node).collect();
        assert_eq!(nodes, [SYNCED_BALL, FREE_BALL, GROUP, GROUP, EYES, GROUND]);
        let closed: Vec<_> = open[..3].to_vec();
        assert_eq!(refocus(&open, 5, &open), Some(5));
        assert_eq!(refocus(&open, 1, &closed), Some(1));
        assert_eq!(refocus(&open, 5, &closed), Some(2), "past the group's other rows");
        assert_eq!(refocus(&open, 3, &closed), Some(2), "a property's row");
        assert_eq!(refocus(&open, 1, &open[2..]), Some(1), "deleted: about there");
        assert_eq!(refocus(&open, 0, &[]), None);
    }

    #[test]
    fn the_row_the_keyboard_is_on_is_the_primary() {
        let rows = rows();
        assert_eq!(keyboard_picks(&rows, &[0, 1, 2], Some(0)), [FREE_BALL, GROUP, SYNCED_BALL]);
        assert_eq!(keyboard_picks(&rows, &[0, 1], None), [SYNCED_BALL, FREE_BALL]);
        assert_eq!(keyboard_picks(&rows, &[], Some(3)), [], "on a row that can't be selected");
    }

    #[test]
    fn a_flags_button_is_for_the_whole_selection_if_its_row_is_in_it() {
        assert_eq!(flagged(&[GROUND, EYES, FREE_BALL], GROUND), [EYES, FREE_BALL, GROUND]);
        assert_eq!(flagged(&[GROUND, EYES], FREE_BALL), [FREE_BALL]);
        assert_eq!(flagged(&[], FREE_BALL), [FREE_BALL]);
    }

    #[test]
    fn flag_edits_toggle_one_flag_and_undo_exactly() {
        let project = sample::bounce();
        for flag in [Flag::Hidden, Flag::Locked, Flag::Outline] {
            let Some(Entry::Do(cmd)) = flags_edit(&project, STAGE, &[GROUND], flag) else { panic!() };
            let mut edited = project.clone();
            let inverse = cmd.apply(&mut edited).unwrap();
            let flags = edited.compositions[&STAGE].nodes[&GROUND].editor;
            assert_eq!(
                [flags.hidden, flags.locked, flags.outline].iter().filter(|f| **f).count(),
                1,
                "{flag:?}"
            );
            let Some(Entry::Do(back)) = flags_edit(&edited, STAGE, &[GROUND], flag) else { panic!() };
            let mut again = edited.clone();
            back.apply(&mut again).unwrap();
            assert_eq!(again, project, "toggling twice turns it off again");
            inverse.apply(&mut edited).unwrap();
            assert_eq!(edited, project);
        }
        assert_eq!(flags_edit(&project, STAGE, &[NodeId::from_raw(1)], Flag::Hidden), None);
        assert_eq!(flags_edit(&project, STAGE, &[], Flag::Hidden), None);
    }

    #[test]
    fn several_nodes_follow_the_primary_ones_flag_as_one_entry() {
        let project = sample::bounce();
        let hidden =
            |p: &Project| [GROUND, FREE_BALL].map(|n| p.compositions[&STAGE].nodes[&n].editor.hidden);
        let toggle = |p: &Project, nodes: &[NodeId]| {
            let Some(Entry::Do(command)) = flags_edit(p, STAGE, nodes, Flag::Hidden) else { panic!() };
            let mut edited = p.clone();
            let inverse = command.apply(&mut edited).unwrap();
            let mut undone = edited.clone();
            inverse.apply(&mut undone).unwrap();
            assert_eq!(&undone, p);
            edited
        };
        let one = toggle(&project, &[GROUND]);
        assert_eq!(hidden(&one), [true, false]);
        assert_eq!(hidden(&toggle(&one, &[GROUND, FREE_BALL])), [true, true]);
        assert_eq!(hidden(&toggle(&one, &[FREE_BALL, GROUND])), [false, false]);
    }

    #[test]
    fn a_right_click_keeps_a_selection_its_row_is_in() {
        let both = [GROUND, FREE_BALL];
        assert!(!menu_picks(&both, Some(GROUND)));
        assert!(menu_picks(&both, Some(EYES)));
        assert!(menu_picks(&both, None), "below the rows");
        assert!(!menu_picks(&[], None));
    }
}

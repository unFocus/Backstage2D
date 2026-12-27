//! The outliner: the edited composition's node tree, as the timeline's
//! left column (the timeline draws each row's keys beside it). It owns
//! structure: selection, expanding and collapsing, renaming, and the
//! editor-only hide/lock/outline toggles. Rows are
//! [`crate::tree::visible_rows`], the same ones the timeline's keys follow.

use crate::context_menu;
use crate::delete_key::DeleteKey;
use crate::properties::commit_typing;
use crate::tree::TreeRow;
use backstage_core::{CompId, NodeFlags, NodeId, Project, editor};
use backstage_edit::{Command, Entry};
use gtk::{gdk, glib, prelude::*};
use relm4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// Width of the expander slot at the start of each row.
const EXPANDER_W: i32 = 20;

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
    /// The editor's selection, primary last. The list shows the primary
    /// (multi-select UI comes later).
    pub selected: Vec<NodeId>,
}

pub struct Layers {
    model: LayersModel,
    /// Called after the rows are rebuilt: the timeline redraws its keys.
    rebuilt: Box<dyn Fn()>,
    /// The row whose name is being edited.
    renaming: Option<usize>,
    /// Set while the list is changed from the model, so its selection
    /// signals aren't taken for clicks.
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum LayersMsg {
    SetModel(LayersModel),
    /// A row was clicked, or the list's selected row changed (by the
    /// keyboard, say).
    RowSelected(Option<usize>),
    ToggleExpand(usize),
    ToggleFlag(usize, Flag),
    /// Double-click on an instance: edit its composition.
    Enter(usize),
    /// Double-click or F2: edit the row's name.
    StartRename(Option<usize>),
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
}

#[derive(Debug)]
pub enum LayersOutput {
    Select(Option<NodeId>),
    ToggleExpand(NodeId),
    ToggleFlag(NodeId, Flag),
    Rename {
        node: NodeId,
        name: String,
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
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.add_css_class("backstage-layers");
        list.set_vexpand(true);
        list
    }

    fn init(
        (rebuilt, delete_key): Self::Init,
        list: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Layers { model: LayersModel::default(), rebuilt, renaming: None, quiet: Rc::default() };

        let (s, quiet) = (sender.clone(), model.quiet.clone());
        list.connect_row_selected(move |_, row| {
            if !quiet.get() {
                s.input(LayersMsg::RowSelected(row.map(|r| r.index() as usize)));
            }
        });
        // A click on the row already selected: only this says so.
        let s = sender.clone();
        list.connect_row_activated(move |_, row| s.input(LayersMsg::RowSelected(Some(row.index() as usize))));
        let keys = gtk::EventControllerKey::new();
        let (s, l) = (sender.clone(), list.clone());
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::F2 {
                s.input(LayersMsg::StartRename(l.selected_row().map(|r| r.index() as usize)));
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
        below.connect_pressed(move |_, _, _, y| {
            if l.row_at_y(y as i32).is_none() {
                s.input(LayersMsg::RowSelected(None));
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

        ComponentParts { model, widgets: LayersWidgets { list, built: None } }
    }

    fn update(&mut self, msg: LayersMsg, sender: ComponentSender<Self>) {
        match msg {
            LayersMsg::SetModel(model) => {
                if model.rows != self.model.rows {
                    self.renaming = None;
                }
                self.model = model;
            }
            LayersMsg::RowSelected(i) => {
                let node = i.and_then(|i| self.model.rows.get(i)).map(|r| r.node);
                if picks(&self.model.selected, node) {
                    let _ = sender.output(LayersOutput::Select(node));
                }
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
                let names_node = |i: &usize| self.model.rows.get(*i).is_some_and(|r| r.property.is_none());
                self.renaming = i.filter(names_node);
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
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, sender: ComponentSender<Self>) {
        self.quiet.set(true);
        let key = (self.model.rows.clone(), self.renaming);
        if w.built.as_ref() != Some(&key) {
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
            w.built = Some(key);
            (self.rebuilt)();
        }
        let primary = self.model.selected.last().copied();
        let selected =
            primary.and_then(|n| self.model.rows.iter().position(|r| r.node == n && r.property.is_none()));
        match selected.and_then(|i| w.list.row_at_index(i as i32)) {
            Some(row) => w.list.select_row(Some(&row)),
            None => w.list.unselect_all(),
        }
        self.quiet.set(false);
    }
}

/// Whether picking `node`'s row (`None`: no row) changes the selection. The
/// list shows only the primary, but picking that row still drops the others:
/// what's picked here is what Delete deletes.
fn picks(selected: &[NodeId], node: Option<NodeId>) -> bool {
    selected != node.as_slice()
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
    line.set_margin_start(4 + row.depth as i32 * 14);
    line.set_margin_end(6);
    line.set_margin_top(1);
    line.set_margin_bottom(1);

    // A fixed-width slot, so names line up whether or not there's an expander.
    let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    slot.set_size_request(EXPANDER_W, -1);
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
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                s.input(if enters { LayersMsg::Enter(i) } else { LayersMsg::StartRename(Some(i)) });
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

    #[test]
    fn picking_the_primary_row_drops_the_rest_of_the_selection() {
        assert!(picks(&[GROUND, FREE_BALL], Some(FREE_BALL)), "the row already shown selected");
        assert!(picks(&[GROUND], Some(FREE_BALL)));
        assert!(picks(&[GROUND], None));
        assert!(!picks(&[FREE_BALL], Some(FREE_BALL)));
        assert!(!picks(&[], None));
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

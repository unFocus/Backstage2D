//! The right-click menu (EP-25), on the stage, the outliner, the
//! timeline's keys, and the Library: what it lists and which of it would do something, worked out from
//! the project, and the popover that shows it. The app carries it out.

use crate::actions;
use crate::app::primary_accel;
use crate::arrange::{self, Arrange, Clipboard};
use crate::clocks;
use crate::code_files::CodeId;
use crate::imports;
use crate::keys::{self, KeyEdit, PickedKeys};
use crate::layers::{self, Flag};
use crate::library;
use crate::properties;
use crate::scenes;
use crate::songs::{self, Row, SongEdit};
use backstage_core::{
    AssetId, ClockId, CompId, MaterialId, NodeId, NodeKind, Project, Property, SoundId, StateId, Vec2,
};
use backstage_edit::{self as edit, At, Restack};
use gtk::{gdk, gio, glib, graphene, prelude::*};
use relm4::gtk;
use std::borrow::Cow;

/// What an item does. All but the Library's and the keys' act on the
/// selected nodes.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Edit this composition, entered from the one being edited.
    Enter(CompId),
    /// Edit this composition, straight from the root.
    Edit(CompId),
    Arrange(Arrange),
    /// Delete the nodes, whatever the tool.
    Delete,
    /// Turn it on or off for all, as `layers::flags_edit` does.
    Flag(Flag),
    /// To the picked keys.
    Keys(KeyEdit),
    /// Give a keyed property the value it has at the playhead as its rest
    /// value.
    RestFromHere {
        node: NodeId,
        property: Property,
        at: At,
    },
    ZoomFit,
    NewComposition,
    /// Edit this composition's name in the Library.
    RenameComposition(CompId),
    RemoveComposition(CompId),
    /// Put an instance of this composition in the middle of the view.
    PlaceComposition(CompId),
    NewMaterial,
    RemoveMaterial(MaterialId),
    /// Edit what this scene shows.
    EditScene(StateId),
    NewScene,
    NewSound,
    NewSong,
    /// Edit its notes.
    OpenSong(SoundId),
    /// Change this song.
    Song(SoundId, SongEdit),
    RemoveSound(SoundId),
    /// Play it.
    Listen(SoundId),
    RemoveScene(StateId),
    NewAction,
    RemoveAction(String),
    NewClock,
    RemoveClock(ClockId),
    RemoveAsset(AssetId),
    /// Open this file in the user's code editor.
    OpenCode(CodeId),
    /// Show this file in the system's file manager.
    ShowCode(CodeId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: Cow<'static, str>,
    pub what: Do,
    /// It would do something. Off otherwise.
    pub on: bool,
    /// The key that does the same, if any.
    pub accel: Option<String>,
}

fn item(label: impl Into<Cow<'static, str>>, what: Do, on: bool) -> Item {
    let label = label.into();
    Item { label, what, on, accel: None }
}

/// What a menu for the edited composition is made from.
pub struct Target<'a> {
    pub project: &'a Project,
    pub comp: CompId,
    pub at: At,
    pub selection: &'a [NodeId],
    pub clipboard: &'a Clipboard,
    /// The stage takes edits.
    pub ready: bool,
}

impl Target<'_> {
    /// Whether `what` would do something, by trying it.
    fn does(&self, what: Arrange) -> bool {
        let Self { project, comp, ref at, selection, clipboard, ready } = *self;
        let new = &mut NodeId::new;
        match what {
            Arrange::Copy => edit::copy_nodes(project, comp, at, selection).is_ok(),
            Arrange::SelectAll => {
                let all = edit::selectable_nodes(project, comp, at);
                !all.is_empty() && all != selection
            }
            _ if !ready => false,
            Arrange::Cut => edit::cut_nodes(project, comp, at, selection).is_ok(),
            Arrange::Paste => clipboard.next().is_some_and(|(clip, offset)| {
                if selection.is_empty() && clipboard.back_in_place() {
                    edit::put_back_nodes(project, comp, at, clip, new).is_ok()
                } else {
                    let above = selection.last().copied();
                    edit::paste_nodes(project, comp, at, clip, above, offset, new).is_ok()
                }
            }),
            Arrange::Duplicate => {
                edit::duplicate_nodes(project, comp, at, selection, arrange::STEP, new).is_ok()
            }
            Arrange::Restack(how) => edit::restack(project, comp, selection, how).is_ok(),
            Arrange::Group => edit::group_nodes(project, comp, at, selection, NodeId::new()).is_ok(),
            Arrange::MakeComposition => {
                edit::make_composition(project, comp, at, selection, arrange::made_ids()).is_ok()
            }
            Arrange::Ungroup => edit::ungroup_nodes(project, comp, at, selection).is_ok(),
        }
    }

    fn arrange(&self, what: Arrange) -> Item {
        let listed = arrange::items().find(|i| i.what == what).expect("every command is listed");
        let accel = Some(listed.accel(listed.key));
        Item { accel, ..item(listed.label, Do::Arrange(what), self.does(what)) }
    }

    /// The menu for the selection, or for empty space with nothing selected.
    /// `enters`: the composition of the instance that was clicked.
    pub fn menu(&self, enters: Option<CompId>) -> Vec<Vec<Item>> {
        let nodes = self.project.compositions.get(&self.comp).map(|c| &c.nodes);
        let node = |id: &NodeId| nodes.and_then(|nodes| nodes.get(id));
        let Some(primary) = self.selection.last().and_then(node) else {
            let fit =
                Item { accel: Some(primary_accel(false, "0")), ..item("Zoom to Fit", Do::ZoomFit, true) };
            return vec![vec![self.arrange(Arrange::Paste), self.arrange(Arrange::SelectAll)], vec![fit]];
        };
        let deletes = edit::remove_nodes(self.project, self.comp, self.selection).is_some();
        let delete =
            Item { accel: Some("Delete".into()), ..item("Delete", Do::Delete, self.ready && deletes) };
        let mut grouping = vec![self.arrange(Arrange::Group)];
        if self.selection.iter().filter_map(node).any(|n| matches!(n.kind, NodeKind::Group)) {
            grouping.push(self.arrange(Arrange::Ungroup));
        }
        grouping.push(self.arrange(Arrange::MakeComposition));
        let flags = primary.editor;
        let flag = |label, flag| item(label, Do::Flag(flag), self.ready);
        let mut menu = vec![
            vec![
                self.arrange(Arrange::Cut),
                self.arrange(Arrange::Copy),
                self.arrange(Arrange::Paste),
                self.arrange(Arrange::Duplicate),
                delete,
            ],
            vec![
                self.arrange(Arrange::Restack(Restack::Forward)),
                self.arrange(Arrange::Restack(Restack::Backward)),
            ],
            grouping,
            vec![
                flag(if flags.hidden { "Show" } else { "Hide" }, Flag::Hidden),
                flag(if flags.locked { "Unlock" } else { "Lock" }, Flag::Locked),
            ],
        ];
        if let Some(comp) = enters {
            menu.insert(0, vec![item("Edit Composition", Do::Enter(comp), true)]);
        }
        menu
    }
}

/// The Library's menu, on `row`, or below them all and from its + button.
pub fn library_menu(
    project: &Project,
    editing: Option<CompId>,
    at: At,
    row: Option<library::Item>,
    ready: bool,
    drawing: bool,
) -> Vec<Vec<Item>> {
    let own = match row {
        Some(library::Item::Composition(c)) => {
            let unused = edit::remove_composition(project, c).is_ok();
            let places = editing.is_some_and(|into| {
                edit::place_composition(project, into, &at, c, NodeId::new(), Vec2::ZERO).is_ok()
            });
            vec![
                item("Edit Composition", Do::Edit(c), editing != Some(c)),
                item("Place on Stage", Do::PlaceComposition(c), ready && !drawing && places),
                Item { accel: Some("F2".into()), ..item("Rename", Do::RenameComposition(c), ready) },
                Item {
                    accel: Some("Delete".into()),
                    ..item("Delete", Do::RemoveComposition(c), ready && unused)
                },
            ]
        }
        Some(library::Item::Material(m)) => {
            let unused = properties::remove_material(project, m).is_ok();
            let delete = item("Delete", Do::RemoveMaterial(m), ready && unused);
            vec![Item { accel: Some("Delete".into()), ..delete }]
        }
        Some(library::Item::Code(file)) => vec![
            item("Open in Code Editor", Do::OpenCode(file), true),
            item("Show in Folder", Do::ShowCode(file), true),
        ],
        Some(library::Item::Asset(a)) => {
            let unused = imports::remove_asset(project, a).is_ok();
            let delete = item("Delete", Do::RemoveAsset(a), ready && unused);
            vec![Item { accel: Some("Delete".into()), ..delete }]
        }
        Some(library::Item::Scene(s)) => {
            let comp = project.director.states.get(&s).map(|scene| scene.comp);
            let removable = scenes::remove_scene(project, s).is_ok();
            let delete = item("Delete", Do::RemoveScene(s), ready && removable);
            vec![
                item("Edit Scene", Do::EditScene(s), comp.is_some() && editing != comp),
                Item { accel: Some("Delete".into()), ..delete },
            ]
        }
        Some(library::Item::Action(name)) => {
            let unused = actions::remove_action(project, &name).is_ok();
            let delete = item("Delete", Do::RemoveAction(name), ready && unused);
            vec![Item { accel: Some("Delete".into()), ..delete }]
        }
        Some(library::Item::Clock(c)) => {
            let unused = clocks::remove_clock(project, c).is_ok();
            let delete = item("Delete", Do::RemoveClock(c), ready && unused);
            vec![Item { accel: Some("Delete".into()), ..delete }]
        }
        Some(library::Item::Sound(s)) => {
            let there = ready && project.sounds.contains_key(&s);
            let delete = item("Delete", Do::RemoveSound(s), there);
            let mut items =
                vec![item("Listen", Do::Listen(s), there), Item { accel: Some("Delete".into()), ..delete }];
            if songs::song(project, s).is_some() {
                items.insert(0, item("Edit Song", Do::OpenSong(s), true));
            }
            items
        }
        Some(library::Item::Instrument(..)) | None => vec![],
    };
    let new = vec![
        item("New Composition", Do::NewComposition, ready),
        item("New Material", Do::NewMaterial, ready),
        item("New Sound Effect", Do::NewSound, ready),
        item("New Song", Do::NewSong, ready),
        item("New Scene", Do::NewScene, ready),
        item("New Input Action", Do::NewAction, ready),
        item("New Clock", Do::NewClock, ready),
    ];
    [own, new].into_iter().filter(|section| !section.is_empty()).collect()
}

/// The menu of the pattern at `block` on `row` of song `id`, or with none, the
/// one that adds a pattern there.
pub fn song_menu(
    project: &Project,
    id: SoundId,
    row: Row,
    block: Option<usize>,
    ready: bool,
) -> Vec<Vec<Item>> {
    let Some(song) = songs::song(project, id) else { return vec![] };
    let on = |label: &str, edit| item(label.to_owned(), Do::Song(id, edit), ready);
    let names = song.patterns.iter().map(|p| p.name.clone());
    // An underscore alone would mark a key for the letter after it.
    let play = names.map(|name| on(&name.replace('_', "__"), SongEdit::Play(row, name.clone()))).collect();
    let add = vec![vec![on("New Pattern", SongEdit::PlayNew(row))], play];
    let Some(at) = block else { return add };
    let played = row.part.and_then(|part| song.parts.get(part)?.patterns.get(at));
    let Some(name) = played else { return add };
    let remove = on("Remove from Song", SongEdit::Unplay(row, at));
    vec![vec![
        on("Play Again at the End", SongEdit::Play(row, name.clone())),
        Item { accel: Some("Delete".into()), ..remove },
    ]]
}

/// The menu of `row`'s instrument.
pub fn instrument_menu(id: SoundId, row: Row, ready: bool) -> Vec<Vec<Item>> {
    let remove = item("Remove Instrument", Do::Song(id, SongEdit::RemoveRow(row)), ready);
    vec![vec![Item { accel: Some("Delete".into()), ..remove }]]
}

/// The picked keys' menu.
pub fn keys_menu(project: &Project, comp: CompId, picked: &PickedKeys, ready: bool) -> Vec<Vec<Item>> {
    let listed = |i: &keys::Item| {
        item(i.label, Do::Keys(i.what), ready && picked.command(project, comp, i.what).is_ok())
    };
    let delete = Item { accel: Some("Delete".into()), ..listed(&keys::DELETE) };
    vec![keys::EASES.iter().map(listed).collect(), vec![delete]]
}

/// The menu of a keyed property's ◆ in Properties.
pub fn property_menu(
    project: &Project,
    comp: CompId,
    at: At,
    node: NodeId,
    property: Property,
    ready: bool,
) -> Vec<Vec<Item>> {
    let does = edit::rest_from_here(project, comp, &at, node, property).is_ok();
    vec![vec![item("Use as Rest Value", Do::RestFromHere { node, property, at }, ready && does)]]
}

/// Calls `f` with where `widget` was pressed with the secondary button.
pub fn on_right_click(widget: &impl IsA<gtk::Widget>, f: impl Fn(f64, f64) + 'static) {
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_SECONDARY);
    click.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        f(x, y);
    });
    widget.add_controller(click);
}

/// Takes the focus from a field being edited, which commits, for a right-click
/// on nothing that could have it.
pub fn drop_focus(widget: &impl IsA<gtk::Widget>) {
    if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
    }
}

/// Point (`x`, `y`) of `widget` in its window: where `show` wants it.
pub fn in_window(widget: &impl IsA<gtk::Widget>, x: f64, y: f64) -> (f32, f32) {
    let point = graphene::Point::new(x as f32, y as f32);
    let there = widget.root().and_then(|root| widget.compute_point(&root, &point)).unwrap_or(point);
    (there.x(), there.y())
}

/// A menu that `show` opened, or is about to.
pub struct Shown(gtk::PopoverMenu);

impl Shown {
    /// Closes it, if it's still there.
    pub fn close(self) {
        if self.0.is_visible() {
            self.0.popdown();
        } else if self.0.parent().is_some() {
            self.0.unparent();
        }
    }
}

/// Opens `menu` at `at` in `window`, calling `chosen` with what's picked.
/// Closed, it gives the focus back to what had it, or to `stage` if that's
/// gone (a row that was rebuilt). It
/// hangs off the window: the panels rebuild their rows, and a popover's
/// events also reach the controllers of what it hangs off, the stage's drag
/// among them.
pub fn show(
    window: &gtk::ApplicationWindow,
    stage: &impl IsA<gtk::Widget>,
    at: (f32, f32),
    menu: &[Vec<Item>],
    chosen: impl Fn(Do) + Clone + 'static,
) -> Shown {
    let (model, actions) = (gio::Menu::new(), gio::SimpleActionGroup::new());
    for (i, items) in menu.iter().enumerate() {
        let section = gio::Menu::new();
        for (j, item) in items.iter().enumerate() {
            let name = format!("item-{i}-{j}");
            let action = gio::SimpleAction::new(&name, None);
            action.set_enabled(item.on);
            let (chosen, what) = (chosen.clone(), item.what.clone());
            action.connect_activate(move |_, _| chosen(what.clone()));
            actions.add_action(&action);
            let entry = gio::MenuItem::new(Some(&item.label), Some(&format!("context.{name}")));
            if let Some(accel) = &item.accel {
                entry.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            section.append_item(&entry);
        }
        model.append_section(None, &section);
    }
    let popover = gtk::PopoverMenu::from_model(Some(&model));
    popover.insert_action_group("context", Some(&actions));
    popover.set_parent(window);
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(at.0 as i32, at.1 as i32, 1, 1)));
    // The focus goes back to what had it, so keys act where the click was. GTK
    // would give it to the window's first button. What was picked runs after
    // this, and may move the focus on; so does the popover's removal wait.
    let focused = gtk::prelude::GtkWindowExt::focus(window);
    let stage = stage.clone().upcast::<gtk::Widget>();
    popover.connect_closed(move |popover| {
        focused.as_ref().filter(|w| w.is_mapped()).unwrap_or(&stage).grab_focus();
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    // GTK adds the lines between sections when idle. Opened before that, the
    // menu is too short for them and cuts off its last item.
    let opening = popover.clone();
    glib::idle_add_local_once(move || {
        // Unless it was closed first.
        if opening.parent().is_some() {
            opening.popup();
        }
    });
    Shown(popover)
}

/// The entry turning `flag` on or off for the whole selection.
pub fn flag_entry(target: &Target, flag: Flag) -> Option<edit::Entry> {
    layers::flags_edit(target.project, target.comp, target.selection, flag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_files;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Material, Time};
    use backstage_edit::Entry;

    const AT: At = At { anim: None, clock: Time::ZERO };

    fn target<'a>(project: &'a Project, selection: &'a [NodeId], clipboard: &'a Clipboard) -> Target<'a> {
        Target { project, comp: STAGE, at: AT, selection, clipboard, ready: true }
    }

    fn labels(menu: &[Vec<Item>]) -> Vec<Vec<&str>> {
        menu.iter().map(|s| s.iter().map(|i| &*i.label).collect()).collect()
    }

    /// The labels of what's on.
    fn on(menu: &[Vec<Item>]) -> Vec<&str> {
        menu.iter().flatten().filter(|i| i.on).map(|i| &*i.label).collect()
    }

    fn apply(project: &mut Project, entry: Option<Entry>) {
        let Some(Entry::Do(command)) = entry else { panic!("{entry:?}") };
        command.apply(project).unwrap();
    }

    #[test]
    fn a_node_lists_what_can_be_done_to_it() {
        let project = sample::bounce();
        let clipboard = Clipboard::default();
        let menu = target(&project, &[GROUND], &clipboard).menu(None);
        assert_eq!(
            labels(&menu),
            [
                vec!["Cut", "Copy", "Paste", "Duplicate", "Delete"],
                vec!["Bring Forward", "Send Backward"],
                vec!["Group", "Make Composition"],
                vec!["Hide", "Lock"],
            ]
        );
        assert!(!on(&menu).contains(&"Paste"), "nothing was copied");
        let menu = target(&project, &[FREE_BALL], &clipboard).menu(Some(BLINKER));
        assert_eq!(menu[0], [item("Edit Composition", Do::Enter(BLINKER), true)]);
    }

    #[test]
    fn stacking_is_off_at_the_ends_of_the_order() {
        let project = sample::bounce();
        let clipboard = Clipboard::default();
        let order = &project.compositions[&STAGE].nodes[&STAGE_ROOT].children;
        let stacks = |node: NodeId| {
            let menu = target(&project, &[node], &clipboard).menu(None);
            (menu[1][0].on, menu[1][1].on)
        };
        assert_eq!(stacks(order[0]), (true, false), "at the back");
        assert_eq!(stacks(*order.last().unwrap()), (false, true), "at the front");
    }

    #[test]
    fn empty_space_pastes_selects_all_and_fits() {
        let mut project = sample::bounce();
        let mut clipboard = Clipboard::default();
        let menu = target(&project, &[], &clipboard).menu(None);
        assert_eq!(labels(&menu), [vec!["Paste", "Select All"], vec!["Zoom to Fit"]]);
        assert_eq!(on(&menu), ["Select All", "Zoom to Fit"]);

        let clip = edit::copy_nodes(&project, STAGE, &AT, &[GROUND]).unwrap();
        clipboard.copied(clip);
        assert_eq!(on(&target(&project, &[], &clipboard).menu(None)).len(), 3);
        let waiting = Target { ready: false, ..target(&project, &[], &clipboard) };
        assert_eq!(on(&waiting.menu(None)), ["Select All", "Zoom to Fit"], "the stage takes no edits");

        // Everything locked: nothing to select.
        let all = edit::selectable_nodes(&project, STAGE, &AT);
        let entry = flag_entry(&target(&project, &all, &clipboard), Flag::Locked);
        apply(&mut project, entry);
        assert_eq!(on(&target(&project, &[], &clipboard).menu(None)), ["Paste", "Zoom to Fit"]);
    }

    #[test]
    fn a_locked_node_is_only_copied_and_unlocked() {
        let mut project = sample::bounce();
        let clipboard = Clipboard::default();
        let entry = flag_entry(&target(&project, &[GROUND], &clipboard), Flag::Locked);
        apply(&mut project, entry);
        let menu = target(&project, &[GROUND], &clipboard).menu(None);
        assert_eq!(on(&menu), ["Copy", "Duplicate", "Hide", "Unlock"]);
    }

    #[test]
    fn a_group_can_be_ungrouped() {
        let mut project = sample::bounce();
        let clipboard = Clipboard::default();
        let group = NodeId::from_raw(0x6709);
        let made = edit::group_nodes(&project, STAGE, &AT, &[GROUND, FREE_BALL], group).unwrap();
        made.command.apply(&mut project).unwrap();
        let menu = target(&project, &[group], &clipboard).menu(None);
        assert_eq!(labels(&menu)[2], ["Group", "Ungroup", "Make Composition"]);
        assert!(on(&menu).contains(&"Ungroup"));
    }

    #[test]
    fn a_songs_menus_add_and_remove_patterns() {
        let (mut project, id) = (sample::bounce(), SoundId::from_raw(0x50));
        let add = songs::add_song(&project, id);
        apply(&mut project, Some(add));
        let row = Row { instrument: 0, part: Some(0) };
        let name = SongEdit::Pattern("lead 1".into(), songs::PatternEdit::Rename("a_b".into()));
        let rename = songs::song_edit(&project, id, name).unwrap();
        apply(&mut project, rename);
        let add = song_menu(&project, id, row, None, true);
        assert_eq!(labels(&add), [vec!["New Pattern"], vec!["a__b"]]);
        assert_eq!(add[1][0].what, Do::Song(id, SongEdit::Play(row, "a_b".into())));
        let of_block = song_menu(&project, id, row, Some(0), true);
        assert_eq!(labels(&of_block), [["Play Again at the End", "Remove from Song"]]);
        assert!(on(&song_menu(&project, id, row, None, false)).is_empty());
        let library = library_menu(&project, None, AT, Some(library::Item::Sound(id)), true, false);
        assert_eq!(labels(&library)[0], ["Edit Song", "Listen", "Delete"]);
    }

    #[test]
    fn the_library_adds_and_changes_compositions_and_materials() {
        let mut project = sample::bounce();
        let material = MaterialId::from_raw(0x3a7);
        project.materials.insert(material, Material::new("Stone"));
        let menu = |row, ready| library_menu(&project, Some(STAGE), AT, row, ready, false);
        let blinker = menu(Some(library::Item::Composition(BLINKER)), true);
        let new = [
            "New Composition",
            "New Material",
            "New Sound Effect",
            "New Song",
            "New Scene",
            "New Input Action",
            "New Clock",
        ];
        assert_eq!(
            labels(&blinker),
            [vec!["Edit Composition", "Place on Stage", "Rename", "Delete"], new.to_vec()]
        );
        let on_blinker = [
            "Edit Composition",
            "Place on Stage",
            "Rename",
            new[0],
            new[1],
            new[2],
            new[3],
            new[4],
            new[5],
            new[6],
        ];
        assert_eq!(on(&blinker), on_blinker, "the eyes show it");
        let drawing =
            library_menu(&project, Some(STAGE), AT, Some(library::Item::Composition(BALL)), true, true);
        assert!(!on(&drawing).contains(&"Place on Stage"), "a path is being drawn");
        let in_ball =
            library_menu(&project, Some(BALL), AT, Some(library::Item::Composition(STAGE)), true, false);
        assert!(!on(&in_ball).contains(&"Place on Stage"), "it shows the ball");
        assert_eq!(
            on(&menu(Some(library::Item::Composition(STAGE)), true)),
            ["Rename", new[0], new[1], new[2], new[3], new[4], new[5], new[6]],
            "open already"
        );
        let unused = CompId::from_raw(0xc1);
        let mut with_unused = project.clone();
        let add = edit::add_composition(&project, unused, NodeId::from_raw(0xc10));
        add.apply(&mut with_unused).unwrap();
        let row = Some(library::Item::Composition(unused));
        assert!(on(&library_menu(&with_unused, None, AT, row.clone(), true, false)).contains(&"Delete"));
        assert_eq!(on(&library_menu(&with_unused, None, AT, row, false, false)), ["Edit Composition"]);
        assert_eq!(
            on(&menu(Some(library::Item::Material(material)), true)),
            ["Delete", new[0], new[1], new[2], new[3], new[4], new[5], new[6]]
        );
        assert_eq!(on(&menu(Some(library::Item::Material(material)), false)), [""; 0]);
        assert_eq!(labels(&menu(None, true)), [new]);
        let font = AssetId::from_raw(0xf0);
        let action = |name: &str| Some(library::Item::Action(name.into()));
        assert_eq!(on(&menu(action("gone"), true)), new);
        let sound = SoundId::from_raw(0x50);
        let mut with_sound = project.clone();
        let edit::Entry::Do(add) = crate::sounds::add_sound(&project, sound) else { panic!() };
        add.apply(&mut with_sound).unwrap();
        let menu_of = library_menu(&with_sound, None, AT, Some(library::Item::Sound(sound)), true, false);
        assert_eq!(on(&menu_of)[..2], ["Listen", "Delete"], "only code can use it");
        let scene = Some(library::Item::Scene(project.director.start));
        assert_eq!(labels(&menu(scene.clone(), true)), [vec!["Edit Scene", "Delete"], new.to_vec()]);
        assert_eq!(on(&menu(scene, true)), new, "it's the start scene, and open");
        let mut with_action = project.clone();
        with_action.actions.insert("jump".into(), vec![]);
        let menu_of = library_menu(&with_action, None, AT, action("jump"), true, false);
        assert_eq!(on(&menu_of), ["Delete", new[0], new[1], new[2], new[3], new[4], new[5], new[6]]);

        let row = Some(library::Item::Asset(font));
        assert_eq!(on(&menu(row.clone(), true)), new, "it's gone");
        let mut with_font = project.clone();
        let asset = backstage_core::Asset {
            name: "Display".into(),
            path: "assets/fonts/display.ttf".into(),
            kind: backstage_core::AssetKind::Font,
        };
        with_font.assets.insert(font, asset);
        assert_eq!(
            on(&library_menu(&with_font, None, AT, row, true, false)),
            ["Delete", new[0], new[1], new[2], new[3], new[4], new[5], new[6]]
        );
        // A code file is on disk, so it needs no stage.
        let file = code_files::CodeId::of("game.rs");
        assert_eq!(
            on(&menu(Some(library::Item::Code(file)), false)),
            ["Open in Code Editor", "Show in Folder"]
        );

        // Used by the ground, it can't go.
        let mut used = project.clone();
        let ground = used.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap();
        let NodeKind::Shape(shape) = &mut ground.kind else { panic!() };
        shape.paths[0].material = Some(material);
        let menu = library_menu(&used, None, AT, Some(library::Item::Material(material)), true, false);
        assert_eq!(on(&menu), new);
    }

    #[test]
    fn keys_offer_the_eases_they_dont_have() {
        use backstage_core::{Ease, Property};
        let mut project = sample::bounce();
        let anim = project.compositions.get_mut(&BALL).unwrap().animations.get_mut(&BALL_BOUNCE).unwrap();
        let track = anim.tracks.iter_mut().find(|t| t.property == Property::Y).unwrap();
        track.keys[0].ease = Ease::Hold;
        let first = edit::KeyAt::of(track, track.keys[0].at);
        let picked = PickedKeys::new(BALL_BOUNCE, [first].into());
        let menu = keys_menu(&project, BALL, &picked, true);
        assert_eq!(
            labels(&menu),
            [vec!["Hold", "Linear", "Ease In", "Ease Out", "Ease In and Out"], vec!["Delete Keys"]]
        );
        assert_eq!(on(&menu), ["Linear", "Ease In", "Ease Out", "Ease In and Out", "Delete Keys"]);
        assert_eq!(on(&keys_menu(&project, BALL, &picked, false)), [""; 0]);
    }
}

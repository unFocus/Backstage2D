//! `NAMES.md`, in the folder of a project with game code: every name its
//! code can use, for whoever writes it, a coding agent most of all (PB-15).
//! It's written on each save, from the project as saved.

use backstage_core::{
    Binding, CompId, Composition, LoopMode, NodeId, NodeKind, PointerButton, Project, StateId, TimeMode,
    Trigger,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;
use std::{fs, io};

pub const NAMES_FILE: &str = "NAMES.md";

/// The first line of a file that's ours to replace.
const GENERATED: &str = "<!-- Written by Backstage2D on each save: changes here are lost. -->";

/// Writes the names in `project` to its folder, `dir`. A file there that the
/// editor didn't write stays as it is, and so does one that's current. An
/// empty one is a write that was cut short.
pub fn write(dir: &Path, project: &Project) -> io::Result<()> {
    let path = dir.join(NAMES_FILE);
    let text = names(project);
    match fs::read_to_string(&path) {
        Ok(old) if old == text || old.lines().next().is_some_and(|line| line != GENERATED) => return Ok(()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        // Not text, so not ours.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(()),
        Err(e) => return Err(e),
    }
    let tmp = dir.join(format!(".{NAMES_FILE}.{}.tmp", std::process::id()));
    let written = fs::write(&tmp, text).and_then(|()| fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// `name` as the Rust string it's written as in code.
fn code(name: &str) -> String {
    let text = format!("{name:?}");
    // Markdown closes code at a run of as many backticks as opened it.
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat(longest + 1);
    format!("{ticks}{text}{ticks}")
}

fn names(project: &Project) -> String {
    let mut out = format!(
        "{GENERATED}\n\
         # Names in this project\n\n\
         What game code can use, as last saved. The stage is {} × {} pixels, and\n\
         `tick` runs {} times a second.\n",
        project.settings.stage_width, project.settings.stage_height, project.settings.tick_rate
    );
    scenes(&mut out, project);

    section(&mut out, "Actions", "`cx.held`, `cx.pressed`, `cx.released`");
    for (name, bindings) in &project.actions {
        let bindings: Vec<_> = bindings.iter().map(binding).collect();
        let _ = writeln!(out, "- {}: {}", code(name), list(&bindings));
    }
    none_if(&mut out, project.actions.is_empty());

    section(&mut out, "Clocks", "`cx.clock_dt`, `cx.pause_clock`, `cx.hit_stop`, …");
    let mut seen = Seen::default();
    for clock in project.clocks.values() {
        let under = clock.parent.and_then(|id| project.clocks.get(&id));
        let under = under.map_or(String::new(), |parent| format!(", under {}", code(&parent.name)));
        let twice = seen.again(&clock.name);
        let _ = writeln!(out, "- {}: rate {}{under}{twice}", code(&clock.name), clock.rate);
    }
    none_if(&mut out, project.clocks.is_empty());

    section(&mut out, "Sounds", "`cx.play_sound`, `cx.play_music`");
    let mut seen = Seen::default();
    for sound in project.sounds.values() {
        let loops = if sound.looping { ": loops as music" } else { "" };
        let _ = writeln!(out, "- {}{loops}{}", code(&sound.name), seen.again(&sound.name));
    }
    none_if(&mut out, project.sounds.is_empty());

    section(&mut out, "Compositions", "");
    out.push_str(
        "Instances are found from the scene's composition down, joining names with `/`:\n\
         `cx.find(\"hud/lives\")` is the instance \"lives\" in the composition that \"hud\"\n\
         is an instance of. One \"in step\" plays with what holds it, whatever code\n\
         plays on it; one in a group is positioned in that group.\n",
    );
    for composition in project.compositions.values() {
        self::composition(&mut out, project, composition);
    }
    out
}

fn section(out: &mut String, title: &str, used_by: &str) {
    let _ = write!(out, "\n## {title}\n\n");
    if !used_by.is_empty() {
        let _ = write!(out, "For {used_by}.\n\n");
    }
}

fn none_if(out: &mut String, empty: bool) {
    if empty {
        out.push_str("None.\n");
    }
}

fn list(items: &[String]) -> String {
    if items.is_empty() { "nothing".into() } else { items.join(", ") }
}

/// Names met so far, to flag one met again: code gets the first.
#[derive(Default)]
struct Seen<'a>(BTreeSet<&'a str>);

impl<'a> Seen<'a> {
    fn again(&mut self, name: &'a str) -> &'static str {
        if self.0.insert(name) { "" } else { " **(name used again: code gets the first)**" }
    }
}

fn binding(binding: &Binding) -> String {
    match binding {
        Binding::Key(key) => key.name().to_owned(),
        Binding::Pointer(PointerButton::Primary) => "primary pointer button".into(),
        Binding::Pointer(PointerButton::Secondary) => "secondary pointer button".into(),
        Binding::Pointer(PointerButton::Middle) => "middle pointer button".into(),
    }
}

fn scenes(out: &mut String, project: &Project) {
    let director = &project.director;
    let scene = |id: StateId| director.states.get(&id).map_or("?".into(), |scene| code(&scene.name));
    section(out, "Scenes", "`cx.scene`, `cx.go_to`");
    let mut seen = Seen::default();
    for (id, state) in &director.states {
        let start = if *id == director.start { "; the game starts here" } else { "" };
        let shows = composition_name(project, state.comp);
        let _ = writeln!(out, "- {}: shows {shows}{start}{}", code(&state.name), seen.again(&state.name));
    }
    if director.transitions.is_empty() {
        return;
    }
    out.push_str("\nWhat changes the scene without `cx.go_to`, the first that applies:\n\n");
    for transition in &director.transitions {
        let from = transition.from.map_or("any scene".into(), scene);
        let on = match &transition.on {
            Trigger::Action(action) => format!("the action {} is pressed", code(action)),
            Trigger::Event(event) => format!("code calls `cx.raise` with {}", code(event)),
            Trigger::After(time) => format!("{time} have passed there"),
        };
        let _ = writeln!(out, "- from {from} to {}: when {on}", scene(transition.to));
    }
}

fn composition_name(project: &Project, id: CompId) -> String {
    project.compositions.get(&id).map_or("a missing composition".into(), |comp| code(&comp.name))
}

fn format_tags_note(tags: &[String]) -> Option<String> {
    if tags.is_empty() {
        return None;
    }
    let formatted: Vec<_> = tags.iter().map(|tag| code(tag)).collect();
    Some(format!("tags: {}", formatted.join(", ")))
}

fn with_notes(name: String, note: Option<String>) -> String {
    match note {
        Some(note) => format!("{name} ({note})"),
        None => name,
    }
}

fn composition(out: &mut String, project: &Project, composition: &Composition) {
    let _ = write!(out, "\n### {}\n\n", code(&composition.name));
    let mut any = false;
    let mut seen = Seen::default();
    let animations = composition.animations.iter().map(|(id, animation)| {
        let default = if composition.default_animation == Some(*id) { ", the default" } else { "" };
        let loops = if animation.looping != LoopMode::Once { ", loops" } else { "" };
        let twice = seen.again(&animation.name);
        format!("{} ({}{loops}{default}){twice}", code(&animation.name), animation.duration)
    });
    let animations: Vec<_> = animations.collect();
    if !animations.is_empty() {
        any = true;
        let _ = writeln!(out, "- Animations, for `cx.play` and `cx.crossfade`: {}", list(&animations));
    }

    // In the order code looks: the first of a name is what it finds.
    let mut nodes = Vec::new();
    in_order(composition, composition.root, None, &mut nodes);
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut instances, mut texts, mut others) = (BTreeMap::<String, Vec<String>>::new(), vec![], vec![]);
    let mut unreachable = Vec::new();
    let mut tag_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for &(id, parent) in &nodes {
        let node = &composition.nodes[&id];
        for tag in &node.tags {
            *tag_counts.entry(tag.as_str()).or_default() += 1;
        }
        let uses = count.entry(&node.name).or_default();
        *uses += 1;
        if *uses > 1 {
            continue;
        }
        let name = code(&node.name);
        let tags_note = format_tags_note(&node.tags);
        match &node.kind {
            // `cx.find` takes a `/` for the end of a name.
            NodeKind::Instance(_) if node.name.contains('/') => unreachable.push(name),
            NodeKind::Instance(instance) => {
                let mut notes = Vec::new();
                if matches!(instance.time, TimeMode::Synced { .. }) {
                    notes.push("in step".to_owned());
                }
                if let Some(parent) = parent.filter(|parent| *parent != composition.root) {
                    notes.push(format!("in the group {}", code(&composition.nodes[&parent].name)));
                }
                if let Some(tags) = tags_note {
                    notes.push(tags);
                }
                let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
                let of = instances.entry(composition_name(project, instance.comp)).or_default();
                of.push(name + &notes);
            }
            NodeKind::Text(_) => texts.push(with_notes(name, tags_note)),
            _ if id == composition.root => {}
            _ => others.push(with_notes(name, tags_note)),
        }
    }
    for (of, names) in &instances {
        any = true;
        let _ = writeln!(out, "- Instances of {of}, for `cx.find`: {}", list(names));
    }
    if !texts.is_empty() {
        any = true;
        let _ = writeln!(out, "- Texts, for `cx.set_text`: {}", list(&texts));
    }
    if !others.is_empty() {
        any = true;
        let _ = writeln!(out, "- Art, groups, and lights, for `cx.set_node`: {}", list(&others));
    }
    if !tag_counts.is_empty() {
        any = true;
        let summary: Vec<_> =
            tag_counts.iter().map(|(tag, uses)| format!("{} ({uses})", code(tag))).collect();
        let _ = writeln!(out, "- Tags, for `cx.has_tag`: {}", list(&summary));
    }
    let twice: Vec<_> = count.iter().filter(|(_, uses)| **uses > 1).collect();
    if !twice.is_empty() {
        any = true;
        let twice: Vec<_> =
            twice.iter().map(|(name, uses)| format!("{} ({uses} times)", code(name))).collect();
        let _ = writeln!(
            out,
            "- **Names used more than once:** {}. Code finds only the first; rename the others in the \
             editor to reach them.",
            list(&twice)
        );
    }
    if !unreachable.is_empty() {
        any = true;
        let _ = writeln!(
            out,
            "- **Instances with a `/` in their names:** {}. `cx.find` can't reach them; rename them in the \
             editor.",
            list(&unreachable)
        );
    }
    none_if(out, !any);
}

/// The nodes under `id`, it first, each with its parent, in the order of
/// `Composition::node_named`.
fn in_order(
    composition: &Composition,
    id: NodeId,
    parent: Option<NodeId>,
    nodes: &mut Vec<(NodeId, Option<NodeId>)>,
) {
    let Some(node) = composition.nodes.get(&id) else { return };
    nodes.push((id, parent));
    for &child in &node.children {
        in_order(composition, child, Some(id), nodes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{ClockDef, ClockId, Node, sample};

    #[test]
    fn scenes_and_what_changes_them_are_listed() {
        let text = names(&sample::scenes());
        for line in [
            "- \"Title\": shows `\"Title\"`; the game starts here",
            "- from `\"Title\"` to `\"Play\"`: when the action `\"start\"` is pressed",
            "- Instances of `\"Ball\"`, for `cx.find`: `\"ball\"`",
        ] {
            let line = line.replace("- \"Title\"", "- `\"Title\"`");
            assert!(text.contains(&line), "no {line:?}:\n{text}");
        }
    }

    #[test]
    fn a_name_used_twice_is_flagged() {
        let mut project = sample::scenes();
        assert!(!names(&project).contains("more than once"), "{}", names(&project));
        let home = project.home();
        let title = project.compositions.get_mut(&home).unwrap();
        let ball = title.node_named("ball").unwrap();
        let eyes = title.node_named("eyes").unwrap();
        title.nodes.get_mut(&eyes).unwrap().name = "ball".into();
        // The list has the one that code finds.
        let found = title.node_named("ball").unwrap();
        let of = if found == ball { "Ball" } else { "Blinker" };
        for _ in 0..2 {
            project.clocks.insert(ClockId::new(), ClockDef::new("play"));
        }
        let text = names(&project);
        assert!(text.contains("- **Names used more than once:** `\"ball\"` (2 times)."), "{text}");
        assert!(text.contains(&format!("- Instances of `\"{of}\"`, for `cx.find`: `\"ball\"`")), "{text}");
        assert_eq!(text.matches("(name used again: code gets the first)").count(), 1, "{text}");
    }

    #[test]
    fn what_code_cant_do_with_an_instance_is_noted() {
        let mut project = sample::bounce();
        let home = project.home();
        let stage = project.compositions.get_mut(&home).unwrap();
        let (free, synced) =
            (stage.node_named("free ball").unwrap(), stage.node_named("synced ball").unwrap());
        let group = NodeId::new();
        stage.nodes.get_mut(&stage.root).unwrap().children.retain(|child| *child != free);
        stage.nodes.get_mut(&stage.root).unwrap().children.push(group);
        stage.nodes.insert(group, Node::new("balls", NodeKind::Group).with_children(vec![free]));
        let text = names(&project);
        let line = "for `cx.find`: `\"synced ball\"` (in step), `\"free ball\"` (in the group `\"balls\"`)\n";
        assert!(text.contains(line), "{text}");

        project.compositions.get_mut(&home).unwrap().nodes.get_mut(&synced).unwrap().name = "a/b".into();
        let text = names(&project);
        assert!(text.contains("names:** `\"a/b\"`. `cx.find` can't reach"), "{text}");
        assert!(text.contains("for `cx.find`: `\"free ball\"` (in"), "{text}");
    }

    #[test]
    fn names_are_quoted_as_in_code() {
        assert_eq!(code("free ball"), "`\"free ball\"`");
        assert_eq!(code("a\"b\n"), r#"`"a\"b\n"`"#);
        assert_eq!(code("a`b"), "``\"a`b\"``");
    }

    #[test]
    fn tags_are_noted_per_node_and_counted_per_composition() {
        let mut project = sample::bounce();
        assert!(!names(&project).contains("Tags, for `cx.has_tag`"));
        let home = project.home();
        let stage = project.compositions.get_mut(&home).unwrap();
        let synced = stage.node_named("synced ball").unwrap();
        let ground = stage.node_named("ground").unwrap();
        stage.nodes.get_mut(&synced).unwrap().tags = vec!["wide".into(), "multi".into()];
        stage.nodes.get_mut(&ground).unwrap().tags = vec!["wide".into()];
        // Even a node with a duplicate name contributes to the composition's tag count.
        let dup_id = NodeId::new();
        let mut dup = Node::new("ground", NodeKind::Group);
        dup.tags = vec!["wide".into()];
        stage.nodes.insert(dup_id, dup);
        stage.nodes.get_mut(&stage.root).unwrap().children.push(dup_id);

        let text = names(&project);
        assert!(text.contains("`\"synced ball\"` (in step, tags: `\"wide\"`, `\"multi\"`)"), "{text}");
        assert!(text.contains("`\"ground\"` (tags: `\"wide\"`)"), "{text}");
        assert!(text.contains("- Tags, for `cx.has_tag`: `\"multi\"` (1), `\"wide\"` (3)\n"), "{text}");
    }

    #[test]
    fn only_our_own_file_is_replaced() {
        let dir = std::env::temp_dir().join(format!("backstage-names-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(NAMES_FILE);
        let (one, two) = (sample::bounce(), sample::scenes());
        write(&dir, &one).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), names(&one));
        write(&dir, &two).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), names(&two));
        fs::write(&path, "").unwrap();
        write(&dir, &one).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), names(&one), "a write cut short is made good");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing else is left there");
        fs::write(&path, "# My own names\n").unwrap();
        write(&dir, &one).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "# My own names\n");
        fs::remove_dir_all(dir).unwrap();
    }
}

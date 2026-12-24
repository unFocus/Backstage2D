//! The keys that mean something else while a path is being drawn with the
//! Pen tool (DE-2). The stage has the path and says how far along it is
//! (`ToTools::Pen`); with none, every key does what it always does.

use backstage_protocol::{PenAction, PenState};

/// A key, or the menu item or button that does the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Delete,
    Undo,
    Redo,
}

/// What the path makes of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Act(PenAction),
    /// Nothing, and nothing else should happen either.
    Ignore,
}

/// What `key` does to the path, or `None` if none is being drawn.
pub fn answer(pen: PenState, key: Key) -> Option<Answer> {
    (pen.points > 0).then_some(match key {
        // Escape keeps the path: undo couldn't bring back one thrown away.
        Key::Enter | Key::Escape => Answer::Act(PenAction::Finish),
        // The path isn't in the document, so undoing there would change
        // something else, behind it.
        Key::Delete | Key::Undo => Answer::Act(PenAction::RemoveLast),
        Key::Redo => Answer::Ignore,
    })
}

/// Something that would drop the document, waiting for the path being drawn
/// to be finished: only then does the document say whether it's unsaved.
#[derive(Debug)]
pub struct Leaving<T>(Option<T>);

impl<T> Default for Leaving<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Leaving<T> {
    /// `then`, to go on with at once, or `None` if it waits for the path,
    /// which must then be finished.
    pub fn ask(&mut self, pen: PenState, then: T) -> Option<T> {
        if pen.points == 0 {
            return Some(then);
        }
        self.0 = Some(then);
        None
    }

    /// What was waiting, once there's no path: finished, and its entry
    /// committed (the stage says so in that order), or lost with the stage.
    pub fn ready(&mut self, pen: PenState) -> Option<T> {
        self.0.take_if(|_| pen.points == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_waits_for_the_path_to_be_finished() {
        let (none, some) = (PenState::default(), PenState { points: 2, drawable: true });
        let mut leaving = Leaving::default();
        assert_eq!(leaving.ask(none, "quit"), Some("quit"), "nothing to wait for");
        assert_eq!(leaving.ready(none), None);
        assert_eq!(leaving.ask(some, "close"), None);
        assert_eq!(leaving.ask(some, "quit"), None, "the last one asked for");
        assert_eq!(leaving.ready(some), None, "not yet");
        assert_eq!(leaving.ready(none), Some("quit"));
        assert_eq!(leaving.ready(none), None, "once");
    }

    #[test]
    fn keys_go_to_the_path_only_while_there_is_one() {
        let keys = [Key::Enter, Key::Escape, Key::Delete, Key::Undo, Key::Redo];
        assert_eq!(keys.map(|k| answer(PenState::default(), k)), [None; 5]);
        let act = |a| Some(Answer::Act(a));
        let (finish, back) = (act(PenAction::Finish), act(PenAction::RemoveLast));
        for (points, drawable) in [(1, false), (4, true)] {
            let answers = keys.map(|k| answer(PenState { points, drawable }, k));
            assert_eq!(answers, [finish, finish, back, back, Some(Answer::Ignore)]);
        }
    }
}

//! The graph model the director and (later) state machines share (ADR 0008):
//! states, a start state, and transitions fired by triggers. See ADR 0008's
//! "Scenes and the director (M6)" implementation note.

use crate::id::StateId;
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// States of type `S` and the transitions between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Graph<S> {
    pub start: StateId,
    pub states: BTreeMap<StateId, S>,
    /// In priority order: when several could fire, the first one does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

/// A way from one state to another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// The state it leaves; `None` leaves any state (except `to` itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<StateId>,
    pub to: StateId,
    pub on: Trigger,
}

/// What fires a transition. State machines will add their own conditions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Trigger {
    /// A project input action, pressed this tick.
    Action(String),
    /// A named event, raised during this tick.
    Event(String),
    /// This much time spent in the state.
    After(Time),
}

/// What happened during a tick, as transitions see it.
pub trait Fired {
    fn action_pressed(&self, action: &str) -> bool;
    fn event_raised(&self, event: &str) -> bool;
    /// Time spent in the current state, this tick included.
    fn in_state(&self) -> Time;
}

impl<S> Graph<S> {
    /// A graph of one state and no transitions.
    pub fn single(id: StateId, state: S) -> Self {
        Self { start: id, states: BTreeMap::from([(id, state)]), transitions: Vec::new() }
    }

    /// The state to move to from `current`, if a transition fires: the
    /// first in list order that leaves `current` (or any state) and whose
    /// trigger fired. At most one fires per tick.
    pub fn next(&self, current: StateId, fired: &impl Fired) -> Option<StateId> {
        self.transitions
            .iter()
            .filter(|t| t.from.map_or(t.to != current, |from| from == current))
            .find(|t| match &t.on {
                Trigger::Action(a) => fired.action_pressed(a),
                Trigger::Event(e) => fired.event_raised(e),
                Trigger::After(d) => fired.in_state() >= *d,
            })
            .map(|t| t.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: StateId = StateId::from_raw(1);
    const B: StateId = StateId::from_raw(2);
    const C: StateId = StateId::from_raw(3);

    #[derive(Default)]
    struct Tick {
        actions: Vec<&'static str>,
        events: Vec<&'static str>,
        in_state: Time,
    }

    impl Fired for Tick {
        fn action_pressed(&self, action: &str) -> bool {
            self.actions.contains(&action)
        }
        fn event_raised(&self, event: &str) -> bool {
            self.events.contains(&event)
        }
        fn in_state(&self) -> Time {
            self.in_state
        }
    }

    fn graph(transitions: Vec<Transition>) -> Graph<&'static str> {
        Graph { start: A, states: BTreeMap::from([(A, "a"), (B, "b"), (C, "c")]), transitions }
    }

    fn t(from: Option<StateId>, to: StateId, on: Trigger) -> Transition {
        Transition { from, to, on }
    }

    #[test]
    fn the_first_matching_transition_wins() {
        let g = graph(vec![
            t(Some(A), B, Trigger::Event("go".into())),
            t(Some(A), C, Trigger::Event("go".into())),
            t(Some(A), C, Trigger::Action("start".into())),
        ]);
        let tick = Tick { events: vec!["go"], actions: vec!["start"], ..Tick::default() };
        assert_eq!(g.next(A, &tick), Some(B), "in list order; only one fires");
        assert_eq!(g.next(A, &Tick { actions: vec!["start"], ..Tick::default() }), Some(C));
        assert_eq!(g.next(A, &Tick::default()), None);
        assert_eq!(g.next(B, &tick), None, "they leave A only");
    }

    #[test]
    fn any_state_transitions_leave_every_other_state() {
        let g = graph(vec![t(None, C, Trigger::Event("quit".into()))]);
        let quit = Tick { events: vec!["quit"], ..Tick::default() };
        assert_eq!((g.next(A, &quit), g.next(B, &quit)), (Some(C), Some(C)));
        assert_eq!(g.next(C, &quit), None, "not into itself");
    }

    #[test]
    fn after_fires_once_enough_time_has_passed() {
        let g = graph(vec![t(Some(A), B, Trigger::After(Time::from_secs(2)))]);
        let at = |secs| Tick { in_state: Time::from_secs(secs), ..Tick::default() };
        assert_eq!(g.next(A, &at(1)), None);
        assert_eq!(g.next(A, &at(2)), Some(B));
    }

    #[test]
    fn graphs_round_trip_through_ron() {
        let g = graph(vec![
            t(Some(A), B, Trigger::After(Time::from_ratio(1, 2))),
            t(None, A, Trigger::Action("menu".into())),
        ]);
        let text = ron::to_string(&g).unwrap();
        assert_eq!(ron::from_str::<Graph<&str>>(&text).unwrap(), g);
    }
}

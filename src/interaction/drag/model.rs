//! Deterministic gesture transitions. The browser consumes this generated table.
use serde::Serialize;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Pending,
    Dragging,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    Press,
    Pickup,
    Activate,
    Update,
    Release,
    Drop,
    Reject,
    Cancel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Click,
    Dropped,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Transition {
    pub phase: Phase,
    pub activate: bool,
    pub cleanup: bool,
    pub outcome: Option<Outcome>,
}
pub fn transition(phase: Phase, event: Event) -> Option<Transition> {
    use Event::*;
    use Phase::*;
    let (phase, activate, outcome) = match (phase, event) {
        (Idle, Press) => (Pending, false, None),
        (Idle, Pickup) => (Dragging, true, None),
        (Pending, Activate) => (Dragging, true, None),
        (Pending, Update) => (Pending, false, None),
        (Dragging, Update) => (Dragging, false, None),
        (Pending, Release) => (Idle, false, Some(Outcome::Click)),
        (Dragging, Drop) => (Idle, false, Some(Outcome::Dropped)),
        (Pending | Dragging, Cancel | Reject) => (Idle, false, Some(Outcome::Cancelled)),
        _ => return None,
    };
    Some(Transition {
        phase,
        activate,
        cleanup: outcome.is_some(),
        outcome,
    })
}
#[derive(Default)]
pub struct Session {
    pub generation: u64,
    phase: Option<Phase>,
}
impl Session {
    pub fn start(&mut self, keyboard: bool) -> Transition {
        self.generation += 1;
        let t = transition(
            Phase::Idle,
            if keyboard {
                Event::Pickup
            } else {
                Event::Press
            },
        )
        .unwrap();
        self.phase = Some(t.phase);
        t
    }
    pub fn apply(&mut self, generation: u64, event: Event) -> Option<Transition> {
        if generation != self.generation {
            return None;
        }
        let t = transition(self.phase.unwrap_or(Phase::Idle), event)?;
        self.phase = Some(t.phase);
        Some(t)
    }
}
pub(crate) fn emit() -> String {
    let mut table = serde_json::Map::new();
    for phase in [Phase::Idle, Phase::Pending, Phase::Dragging] {
        let mut row = serde_json::Map::new();
        for event in [
            Event::Press,
            Event::Pickup,
            Event::Activate,
            Event::Update,
            Event::Release,
            Event::Drop,
            Event::Reject,
            Event::Cancel,
        ] {
            if let Some(t) = transition(phase, event) {
                row.insert(
                    serde_json::to_value(event)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into(),
                    serde_json::to_value(t).unwrap(),
                );
            }
        }
        table.insert(
            serde_json::to_value(phase)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
            row.into(),
        );
    }
    format!(
        "const dragTransitions={};",
        serde_json::Value::Object(table)
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_and_stale_sessions() {
        let mut s = Session::default();
        s.start(false);
        let old = s.generation;
        assert_eq!(
            s.apply(old, Event::Release).unwrap().outcome,
            Some(Outcome::Click)
        );
        assert!(s.apply(old, Event::Drop).is_none());
        s.start(true);
        assert!(s.apply(old, Event::Cancel).is_none());
        assert_eq!(
            s.apply(s.generation, Event::Drop).unwrap().outcome,
            Some(Outcome::Dropped)
        );
        assert!(s.apply(s.generation, Event::Drop).is_none());
    }
    #[test]
    fn every_phase_event_is_total_and_terminal_effects_are_consistent() {
        for p in [Phase::Idle, Phase::Pending, Phase::Dragging] {
            for e in [
                Event::Press,
                Event::Pickup,
                Event::Activate,
                Event::Update,
                Event::Release,
                Event::Drop,
                Event::Reject,
                Event::Cancel,
            ] {
                if let Some(t) = transition(p, e) {
                    assert_eq!(t.cleanup, t.outcome.is_some());
                    if t.cleanup {
                        assert_eq!(t.phase, Phase::Idle);
                    }
                    if t.outcome == Some(Outcome::Dropped) {
                        assert_eq!(p, Phase::Dragging);
                        assert_eq!(e, Event::Drop);
                    }
                }
            }
        }
    }
}

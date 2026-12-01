//! Deterministic continuity decisions. Authentication and browser IO stay in the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum State {
    Active,
    Renewing,
    Paused,
    Retired,
}
#[derive(Clone, Copy, Debug)]
pub enum Event {
    CurrentAuth,
    StaleAuth,
    Retry,
    Renewed,
    Abandoned,
    Replaced,
}
pub fn transition(state: State, event: Event) -> State {
    use Event::*;
    use State::*;
    match (state, event) {
        (Retired, _) | (_, Replaced) => Retired,
        (Active, CurrentAuth) | (Paused, Retry) => Renewing,
        (Renewing, Renewed) => Active,
        (Renewing, Abandoned) => Paused,
        _ => state,
    }
}
pub(crate) fn emit() -> String {
    use Event::*;
    use State::*;
    let table: Vec<Vec<_>> = [Active, Renewing, Paused, Retired]
        .into_iter()
        .map(|state| {
            [CurrentAuth, StaleAuth, Retry, Renewed, Abandoned, Replaced]
                .into_iter()
                .map(|event| transition(state, event))
                .collect()
        })
        .collect();
    format!(
        "const sessionTable={};",
        serde_json::to_string(&table).unwrap()
    )
}
#[cfg(test)]
mod tests {
    use super::{Event::*, State::*, *};
    #[test]
    fn single_flight_and_explicit_retry() {
        assert_eq!(transition(Active, CurrentAuth), Renewing);
        assert_eq!(transition(Renewing, CurrentAuth), Renewing);
        assert_eq!(transition(Active, StaleAuth), Active);
        assert_eq!(transition(Renewing, Abandoned), Paused);
        assert_eq!(transition(Paused, CurrentAuth), Paused);
        assert_eq!(transition(Paused, Retry), Renewing);
        assert_eq!(transition(Renewing, Renewed), Active);
        for event in [CurrentAuth, StaleAuth, Retry, Renewed, Abandoned, Replaced] {
            assert_eq!(transition(Retired, event), Retired);
        }
    }
}

//! Pure resource transition contract, also used to generate the browser table.
use serde::Serialize;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Waiting,
    Loading,
    Streaming,
    Ready,
    Error,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    Disable,
    Block,
    Reject,
    Start,
    Item,
    Chunk,
    Complete,
    Fail,
    Cancel,
}
pub fn transition(phase: Phase, event: Event) -> Option<Phase> {
    use Event::*;
    match event {
        Disable => Some(Phase::Idle),
        Block => Some(Phase::Waiting),
        Reject => Some(Phase::Error),
        Start => Some(Phase::Loading),
        Cancel => Some(Phase::Cancelled),
        Item if phase == Phase::Loading => Some(Phase::Ready),
        Chunk if matches!(phase, Phase::Loading | Phase::Streaming) => Some(Phase::Streaming),
        Complete if matches!(phase, Phase::Loading | Phase::Streaming | Phase::Ready) => {
            Some(Phase::Ready)
        }
        Fail if matches!(phase, Phase::Loading | Phase::Streaming | Phase::Ready) => {
            Some(Phase::Error)
        }
        _ => None,
    }
}
pub(crate) fn emit() -> String {
    let phases = [
        Phase::Idle,
        Phase::Waiting,
        Phase::Loading,
        Phase::Streaming,
        Phase::Ready,
        Phase::Error,
        Phase::Cancelled,
    ];
    let events = [
        Event::Disable,
        Event::Block,
        Event::Reject,
        Event::Start,
        Event::Item,
        Event::Chunk,
        Event::Complete,
        Event::Fail,
        Event::Cancel,
    ];
    let mut table = serde_json::Map::new();
    for phase in phases {
        let mut row = serde_json::Map::new();
        for event in events {
            if let Some(next) = transition(phase, event) {
                row.insert(
                    serde_json::to_value(event)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into(),
                    serde_json::to_value(next).unwrap(),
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
        "const resourceTransitions={};\n{}",
        serde_json::Value::Object(table),
        SOURCE
    )
}
const SOURCE: &str = r#"
function resourceTransition(r,event,data=null,code=null){
 const status=resourceTransitions[r.status]?.[event];if(!status)fail('RESOURCE_TRANSITION');
 r.status=status;r.pending=status==='loading'||status==='streaming';
 if(event==='disable'||event==='block')r.data=null;
 if(event==='item'||event==='chunk')r.data=data;
 if(event==='start'||event==='disable'||event==='block'){r.error=null;r.failure=null;}
 if(event==='fail'||event==='reject'){r.failure={code};r.error=host.resourceFailure(code);}
}
"#;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_resources_reject_late_delivery() {
        for phase in [Phase::Idle, Phase::Waiting, Phase::Cancelled, Phase::Error] {
            assert_eq!(transition(phase, Event::Item), None);
            assert_eq!(transition(phase, Event::Chunk), None);
            assert_eq!(transition(phase, Event::Complete), None);
            assert_eq!(transition(phase, Event::Start), Some(Phase::Loading));
        }
    }
    #[test]
    fn query_and_stream_sequences_are_distinct() {
        assert_eq!(transition(Phase::Loading, Event::Item), Some(Phase::Ready));
        assert_eq!(transition(Phase::Ready, Event::Item), None);
        assert_eq!(
            transition(Phase::Streaming, Event::Chunk),
            Some(Phase::Streaming)
        );
        assert_eq!(
            transition(Phase::Streaming, Event::Complete),
            Some(Phase::Ready)
        );
    }
}

//! Pure countdown transitions and exact admission, followed by the emitted IO adapter.
use crate::{
    Diagnostic,
    ast::{Operation, OperationKind, Program, Type},
    providers::{Binding, Transport},
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Input {
    pub milliseconds: u32,
    pub token: String,
    pub paused: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct State {
    input: Input,
    remaining: f64,
    at: f64,
    fired: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Transition {
    pub state: State,
    pub expired: bool,
}

/// Pure reference model. `now` is monotonic milliseconds supplied by the host;
/// elapsed time is counted only while running. A changed token/duration resets.
pub fn transition(
    previous: Option<&State>,
    input: &Input,
    now: f64,
    tick: bool,
) -> Result<Transition, &'static str> {
    if input.milliseconds as usize > crate::limits::countdown_ms()
        || input.token.len() > crate::limits::text_bytes()
        || !now.is_finite()
        || now < 0.0
    {
        return Err("TIMER_RANGE");
    }
    let mut state = if let Some(old) = previous.filter(|old| {
        old.input.token == input.token && old.input.milliseconds == input.milliseconds
    }) {
        let remaining = if old.input.paused || old.fired {
            old.remaining
        } else {
            (old.remaining - (now - old.at).max(0.0)).max(0.0)
        };
        State {
            input: input.clone(),
            remaining,
            at: now,
            fired: old.fired,
        }
    } else {
        State {
            input: input.clone(),
            remaining: f64::from(input.milliseconds),
            at: now,
            fired: false,
        }
    };
    let expired = tick && !input.paused && !state.fired && state.remaining == 0.0;
    if expired {
        state.fired = true;
    }
    Ok(Transition { state, expired })
}

pub(crate) fn is_countdown(binding: &Binding, kind: OperationKind) -> bool {
    kind == OperationKind::View
        && binding.transport == Transport::Host
        && binding.adapter.as_deref() == Some("timer_countdown")
        && binding.path.is_empty()
        && binding.configuration.is_none()
}
pub(crate) fn admit(
    program: &Program,
    op: &Operation,
    binding: &Binding,
) -> Result<Binding, Diagnostic> {
    if !program.native_profile {
        return Err(Diagnostic::new(
            "UIX_PROFILE",
            "timer_countdown requires web-uix-1",
            0,
            0,
        ));
    }
    let fields = |ty: &Type| -> Option<BTreeMap<&str, &Type>> {
        let Type::Record(name) = ty else { return None };
        Some(
            program
                .records
                .iter()
                .find(|r| &r.name == name)?
                .fields
                .iter()
                .map(|f| (f.name.as_str(), &f.ty))
                .collect(),
        )
    };
    if !is_countdown(binding, op.kind)
        || fields(&op.input)
            != Some(BTreeMap::from([
                ("milliseconds", &Type::Number),
                ("token", &Type::Text),
                ("paused", &Type::Bool),
            ]))
        || fields(&op.output) != Some(BTreeMap::from([("token", &Type::Text)]))
    {
        return Err(Diagnostic::new(
            "HOST_SCHEMA",
            "timer_countdown requires view({milliseconds:number,token:text,paused:bool})->{token:text}, without configuration",
            0,
            0,
        ));
    }
    Ok(binding.clone())
}

pub(crate) const SOURCE: &str = r#"
function validateCountdown(input){if(!Number.isSafeInteger(input.milliseconds)||input.milliseconds<0||input.milliseconds>__IFC_LIMIT_countdown_ms__||typeof input.token!=='string'||new TextEncoder().encode(input.token).length>__IFC_LIMIT_text_bytes__)fail('TIMER_RANGE');}
function countdownTransition(previous,input,now,tick){
 validateCountdown(input);if(!Number.isFinite(now)||now<0)fail('TIMER_RANGE');
 let remaining=input.milliseconds,fired=false;
 if(previous&&previous.input.token===input.token&&previous.input.milliseconds===input.milliseconds){remaining=previous.input.paused||previous.fired?previous.remaining:Math.max(0,previous.remaining-Math.max(0,now-previous.at));fired=previous.fired;}
 const expired=tick&&!input.paused&&!fired&&remaining===0;
 return {state:{input:{...input},remaining,at:now,fired:fired||expired},expired};
}
hostAdapters.timer_countdown={
 backgroundEvents:true,
 validate:validateCountdown,
 create:(root,emit,{signal,onDispose})=>{
  let active=false,disposed=false,handle=null,revision=0,input=null,state=null,pending=false,inflight=null,wake=0;
  const cancel=()=>{revision++;clearTimeout(handle);handle=null;};
  const deliver=()=>{
   if(!pending||inflight||!active||disposed||signal.aborted||state.input.paused)return;
   const attempt={revision,wake};inflight=attempt;
   const current=()=>active&&!disposed&&!signal.aborted&&attempt.revision===revision&&(pending||attempt.admitted)&&!state.input.paused;
   Promise.resolve(emit({token:state.input.token},{current,admitted:()=>{if(current()){attempt.admitted=true;pending=false;}}})).finally(()=>{
    if(inflight!==attempt)return;inflight=null;
    // A commit or action settlement may have made a queued refusal retryable.
    // Refusal itself never schedules another attempt.
    if(pending&&wake!==attempt.wake)schedule();
   });
  };
  const schedule=()=>{
   clearTimeout(handle);handle=null;if(!active||disposed||signal.aborted||!state||state.input.paused||state.fired&&!pending||inflight)return;
   const ticket=revision;
   handle=setTimeout(()=>{if(ticket!==revision||!active||disposed||signal.aborted)return;handle=null;
    if(!pending){const result=countdownTransition(state,input,performance.now(),true);state=result.state;pending=result.expired;}
    if(pending)deliver();else schedule();
   },Math.ceil(state.remaining));
  };
  onDispose(()=>{disposed=true;active=false;cancel();});
  return {update(value){cancel();inflight=null;input=value;state=countdownTransition(active?state:null,input,performance.now(),false).state;if(!state.fired)pending=false;schedule();},activate(){if(disposed||active)return;active=true;if(state)state.at=performance.now();schedule();},retry(){wake++;if(pending)schedule();},dispose(){disposed=true;active=false;cancel();}};
 }
};
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_preserves_remaining_and_expiry_is_once_per_token() {
        let mut input = Input {
            milliseconds: 100,
            token: "a".into(),
            paused: false,
        };
        let start = transition(None, &input, 10.0, false).unwrap();
        input.paused = true;
        let paused = transition(Some(&start.state), &input, 45.0, false).unwrap();
        assert_eq!(paused.state.remaining, 65.0);
        let held = transition(Some(&paused.state), &input, 1000.0, true).unwrap();
        assert!(!held.expired);
        assert_eq!(held.state.remaining, 65.0);
        input.paused = false;
        let resumed = transition(Some(&held.state), &input, 2000.0, false).unwrap();
        let early = transition(Some(&resumed.state), &input, 2064.0, true).unwrap();
        assert!(!early.expired);
        let done = transition(Some(&early.state), &input, 2065.0, true).unwrap();
        assert!(done.expired);
        assert!(
            !transition(Some(&done.state), &input, 5000.0, true)
                .unwrap()
                .expired
        );
        input.token = "b".into();
        let reset = transition(Some(&done.state), &input, 5000.0, true).unwrap();
        assert!(!reset.expired);
        assert_eq!(reset.state.remaining, 100.0);
    }
    #[test]
    fn zero_duration_and_validation_are_explicit() {
        let mut input = Input {
            milliseconds: 0,
            token: "zero".into(),
            paused: true,
        };
        let paused = transition(None, &input, 0.0, true).unwrap();
        assert!(!paused.expired);
        input.paused = false;
        assert!(
            transition(Some(&paused.state), &input, 100.0, true)
                .unwrap()
                .expired
        );
        input.milliseconds = 86_400_001;
        assert_eq!(transition(None, &input, 0.0, false), Err("TIMER_RANGE"));
        input.milliseconds = 1;
        assert!(transition(None, &input, f64::NAN, false).is_err());
    }
    #[test]
    fn token_limit_counts_utf8_bytes() {
        for token in ["x".repeat(4096), "é".repeat(2048), "🦊".repeat(1024)] {
            let mut input = Input {
                milliseconds: 0,
                token,
                paused: false,
            };
            assert!(transition(None, &input, 0.0, true).unwrap().expired);
            input.token.push('x');
            assert_eq!(transition(None, &input, 0.0, true), Err("TIMER_RANGE"));
        }
    }
}

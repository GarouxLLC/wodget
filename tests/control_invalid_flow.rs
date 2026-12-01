//! Invalid raw drafts stay host-owned; their observable rejection still has
//! the input/control dependencies of native validation. Test evidence only.
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{check::Policy, parser, web::profile::Profile};
#[test]
fn invalid_control_event_tracks_input_and_current_model_dependencies() {
    for dynamic in [false, true] {
        let source = format!(
            r#"app "Invalid input flow" {{ layout workspace;
   data board {{message:text="";}} capability post writes board.message;
   actor main {{uses post;state draft:text="";state other:text="";
    action rejected(){{invoke post("rejected");}} action typed(e:InputEvent){{}}
    view {{<input input="other" bind:value={{other}}><textarea input="draft" {binding} on:input={{typed(event)}} on:valuerejected={{rejected()}}></textarea>}}
   }} }}"#,
            binding = if dynamic {
                "value={other}"
            } else {
                "bind:value={draft}"
            }
        );
        let p = parser::parse(&source).unwrap();
        let policy:Policy=serde_json::from_value(json!({"schema_version":3,"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"main":{"reads":[],"uses":["post"]}}})).unwrap();
        for site in ["draft", "other"] {
            let contract = flow_contract::contract(
                vec![
                    flow_contract::input("source", &format!("actor:main/{site}")),
                    flow_contract::argument("sink", "post", json!([])),
                ],
                &[("invalid", "source", "sink")],
            );
            if site == "draft" || dynamic {
                flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
            } else {
                flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
            }
        }
    }
}

#[test]
fn invalid_nested_binding_tracks_enclosing_sibling_but_not_unrelated_state() {
    for submit in [false, true] {
        for sibling in [false, true] {
            let source = format!(
                r#"app "Aggregate refusal flow" {{ layout workspace;
              record Draft {{ note:text; sibling:text; }}
              data board{{message:text="";}}capability post writes board.message;
              actor main{{uses post;
                state draft:Draft={{note:"",sibling:""}};state unrelated:text="";
                action hit(){{invoke post("observed");}}action noop(){{}}
                view{{
                  <input input="secret" bind:value={{{binding}}}>
                  <form on:submit={{{submit_action}()}}>
                    <textarea input="note" bind:value={{draft.note}} on:valuerejected={{{invalid_action}()}}></textarea>
                    <button type="submit">Send</button>
                  </form>
                }}
              }} }}"#,
                binding = if sibling {
                    "draft.sibling"
                } else {
                    "unrelated"
                },
                submit_action = if submit { "hit" } else { "noop" },
                invalid_action = if submit { "noop" } else { "hit" }
            );
            let p = parser::parse(&source).unwrap();
            let policy:Policy=serde_json::from_value(json!({"schema_version":3,"records":{"Draft":{"note":"text","sibling":"text"}},"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"main":{"reads":[],"uses":["post"]}}})).unwrap();
            let contract = flow_contract::contract(
                vec![
                    flow_contract::input("source", "actor:main/secret"),
                    flow_contract::argument("sink", "post", json!([])),
                ],
                &[("aggregate-refusal", "source", "sink")],
            );
            if sibling {
                flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
            } else {
                flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
            }
        }
    }
}

#[test]
fn payload_bearing_focus_and_blur_track_draft_validity_but_plain_gestures_do_not() {
    for gesture in ["focus", "blur"] {
        for reads_payload in [false, true] {
            let source = format!(
                r#"app "Draft-gated gesture flow" {{layout workspace;
                record Draft{{note:text;sibling:text;}}
                data board{{message:text="";}}capability post writes board.message;
                actor main{{uses post;
                  state draft:Draft={{note:"",sibling:""}};state unrelated:text="";
                  action saw(e:InputEvent){{invoke post("observed");}}
                  action plain(){{invoke post("observed");}}action ignore(){{}}
                  view{{
                    <input input="sibling" bind:value={{draft.sibling}}>
                    <input input="unrelated" bind:value={{unrelated}}>
                    <textarea input="note" bind:value={{draft.note}} on:valuerejected={{ignore()}} on:{gesture}={{{handler}}}></textarea>
                  }}
                }} }}"#,
                handler = if reads_payload {
                    "saw(event)"
                } else {
                    "plain()"
                }
            );
            let p = parser::parse(&source).unwrap();
            let policy:Policy=serde_json::from_value(json!({"schema_version":3,"records":{"Draft":{"note":"text","sibling":"text"}},"data":{"board":{"fields":{"message":"text"}}},"capabilities":{"post":{"store":"board","field":"message"}},"actors":{"main":{"reads":[],"uses":["post"]}}})).unwrap();
            for site in ["note", "sibling", "unrelated"] {
                let contract = flow_contract::contract(
                    vec![
                        flow_contract::input("source", &format!("actor:main/{site}")),
                        flow_contract::argument("sink", "post", json!([])),
                    ],
                    &[("draft-gated-gesture", "source", "sink")],
                );
                if reads_payload && site != "unrelated" {
                    flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
                } else {
                    flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
                }
            }
        }
    }
}

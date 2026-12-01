//! Compiler-side applicability controls. These do not prove graph lowering or JS.
use serde_json::json;
use wodget::{
    boundary::admission::Policy as Approval,
    check::Policy,
    parser,
    providers::neutral::admission::{self, Inputs},
    web::{self, profile::Profile},
};

#[test]
fn legacy_session_fetch_paths_cannot_receive_a_confined_embed_profile() {
    for (adapter, kind, output) in [
        ("session_info", "query", "Session"),
        ("session_end", "mutation", "Empty"),
    ] {
        for (mode, expected) in [("synthetic", "PN_TARGET"), ("unsupported", "HOST_SCHEMA")] {
            let source = format!(
                r#"app "Legacy exclusion" {{ layout workspace;
                record Empty {{}} record Session {{ available:bool; principal:text; name:text; }}
                capability legacy {kind}(Empty) -> {output};
                actor main {{ uses legacy; action go() {{ await settled result=legacy(Empty {{}}); }}
                view {{ <button on:click={{go()}}>Run</button> }} }}
            }}"#
            );
            let program = parser::parse(&source).unwrap();
            let policy: Policy = serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},
                "records":{"Empty":{},"Session":{"available":"bool","principal":"text","name":"text"}},
                "actors":{"main":{"reads":[],"uses":["legacy"]}},
                "operations":{"legacy":{"kind":kind,"input":{"record":"Empty"},"output":{"record":output},"binding":"legacy"}},
                "providers":{"legacy":{"transport":"host","adapter":adapter,"configuration":{"mode":mode}}}
            })).unwrap();
            let inputs =
                Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
            let approval: Approval =
                serde_json::from_value(json!({"schema_version":2,"actors":{},"bindings":{}}))
                    .unwrap();
            for profile in [Profile::Legacy, Profile::Uix1] {
                let error = match admission::check(&program, &policy, profile, &inputs, &approval) {
                    Ok(checked) => web::embed::emit(&checked)
                        .err()
                        .expect("legacy session path must be excluded before bundle emission"),
                    Err(error) => error,
                };
                assert_eq!(error.code, expected, "{adapter}/{mode}/{profile:?}");
            }
        }
    }
}

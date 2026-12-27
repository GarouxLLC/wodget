#[path = "support/uix_controls.rs"]
mod fixture;

#[test]
fn headless_modules_compile_without_capabilities_in_both_execution_modes() {
    for static_mode in [false, true] {
        let out = fixture::compile(fixture::SOURCE, static_mode).unwrap();
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["actors"][0]["uses"], serde_json::json!([]));
        assert!(out.files["features.json"].contains("UIX-02.refs"));
        assert!(out.files["features.json"].contains("UIX-05.outputs"));
    }
}

#[test]
fn library_outputs_and_slots_remain_checked_at_the_call_site() {
    let codes: Vec<_> = [
        fixture::SOURCE.replace("open_first(event)", "edit_first(event)"),
        fixture::SOURCE.replace("<fill name=\"content\">", "<fill name=\"missing\">"),
        fixture::SOURCE.replace("label=\"First name\"", "label={true}"),
        fixture::SOURCE.replace(
            "readonly={readonly}",
            "readonly={readonly} readonly={false}",
        ),
        fixture::SOURCE.replace(
            "label=\"First name\"",
            "label=\"First name\" type=\"password\"",
        ),
    ]
    .iter()
    .map(|source| {
        assert_ne!(source, fixture::SOURCE, "probe must modify source");
        fixture::compile(source, false).err().unwrap().code
    })
    .collect();
    assert_eq!(
        codes,
        [
            "COMPONENT",
            "UIX_SLOT",
            "COMPONENT",
            "COMPONENT",
            "COMPONENT"
        ]
    );
}

#[test]
fn form_field_compiles_with_state_dependent_value_and_availability() {
    let source = r#"app "Field controls" {
      import {FormField} from "../../libraries/ui/form-field.wodget";
      layout workspace;
      actor main {
        state value:text="Synthetic";
        state disabled:bool=false;
        state readonly:bool=false;
        view {<FormField value={value} label="Name" disabled={disabled} readonly={readonly}></FormField>}
      }
    }"#;
    for static_mode in [false, true] {
        fixture::compile(source, static_mode).unwrap();
    }
}

// The disclosure's change event reaches a listener that stores it in local
// state, under state-dependent visibility and availability. Local state has
// no flow-contract endpoint (F1, local-state hop), so only the compile is
// asserted; the test follows no value.
#[test]
fn a_disclosure_listener_compiles_under_state_dependent_visibility_and_availability() {
    let source = r#"app "Disclosure listener" {
      import {Disclosure} from "../../libraries/ui/disclosure.wodget";
      layout workspace;
      actor main {
        state visible:bool=true;
        state disabled:bool=false;
        state received:bool=false;
        action receive(next:bool){set received=next;}
        view {<Disclosure open={visible} disabled={disabled} label="Details" on:changed={receive(event)}>
          <fill name="content"><p>Content</p></fill>
        </Disclosure>}
      }
    }"#;
    for static_mode in [false, true] {
        fixture::compile(source, static_mode).unwrap();
    }
}

#[test]
fn library_formatting_is_idempotent_and_retains_module_contracts() {
    for source in [
        fixture::SOURCE,
        include_str!("../libraries/ui/disclosure.wodget"),
        include_str!("../libraries/ui/form-field.wodget"),
    ] {
        let formatted = wodget::language::formatter::format(source).unwrap();
        assert_eq!(
            formatted,
            wodget::language::formatter::format(&formatted).unwrap()
        );
    }
    let formatted = wodget::language::formatter::format(fixture::SOURCE).unwrap();
    fixture::compile(&formatted, false).unwrap();
}

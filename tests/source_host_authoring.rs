//! Source-owned closed host declarations pass the real provider admission path.
//! IFC-FLOW4: a declaration carries no label. The operator binding must still
//! equal it (N3), the adapter contracts stay (N7), a label clause or a
//! `disclosure` setting is `LABEL_REMOVED` (S18-S20, F20, F23-F26), and what a
//! host delivery may carry is a flow contract rule (F1). Test evidence only.
use serde_json::json;
use std::collections::BTreeMap;
use wodget::{
    Diagnostic,
    ast::Program,
    boundary::{admission as grants, relay},
    check::{self, ContractOptions},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    modules, parser,
    providers::{
        Transport,
        neutral::{admission, authoring},
    },
    web::{self, profile::Profile},
};

const SOURCE: &str = r#"app "Source host" {
 layout workspace;
 record Empty {} record RouteResult {route:option<Route>;}
 union Route {Home;}
 record GuardInput {dirty:bool;answer:number;allow:bool;} record GuardEvent {id:number;}
 record TimerInput {milliseconds:number;token:text;}
 record CountdownInput {milliseconds:number;token:text;paused:bool;} record Expired {token:text;}
 record Preference {value:option<text>;}
 capability observe stream(Empty)->RouteResult host history_watch configuration {routes:{Home:{path:"/"}},fallback:"Home"};
 capability go mutation(Route)->RouteResult host history_push configuration {routes:{Home:{path:"/"}},fallback:"Home"};
 capability replace mutation(Route)->RouteResult host history_replace configuration {routes:{Home:{path:"/"}},fallback:"Home"};
 capability guard view(GuardInput)->GuardEvent host navigation_guard;
 capability once view(TimerInput)->Empty host timer_once;
 capability countdown view(CountdownInput)->Expired host timer_countdown;
 capability read query(Empty)->Preference host preference_read configuration {namespace:"demo",key:"theme",session:"local",version:1,max_bytes:1024,scope:"application"};
 capability write mutation(text)->Preference host preference_write configuration {namespace:"demo",key:"theme",session:"local",version:1,max_bytes:1024,scope:"application"};
 actor writer {uses observe,go,replace,guard,once,countdown,write;view{<p>Writer</p>}}
 actor reader {uses read;resource saved:Preference=read(Empty{});view{<p>Reader</p>}}
}"#;

fn inputs() -> admission::Inputs {
    admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap()
}
fn prepare(source: &str) -> (Program, authoring::Prepared) {
    let program = parser::parse(source).unwrap();
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    (program, prepared)
}
fn compile(source: &str) -> Result<wodget::artifacts::Artifacts, Diagnostic> {
    let (program, prepared) = prepare(source);
    let inputs = inputs();
    let checked = admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )?;
    web::embed::emit(&checked)
}
/// The first diagnostic of the parse, derive, admit and emit path, with the
/// stage that raised it.
fn rejection(source: &str) -> (&'static str, Diagnostic) {
    let program = match parser::parse(source) {
        Ok(program) => program,
        Err(error) => return ("parse", error),
    };
    let prepared = match authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new()) {
        Ok(prepared) => prepared,
        Err(error) => return ("derive", error),
    };
    let inputs = inputs();
    let checked = match admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    ) {
        Ok(checked) => checked,
        Err(error) => return ("admit", error),
    };
    (
        "emit",
        web::embed::emit(&checked)
            .err()
            .expect("the program is rejected"),
    )
}

#[test]
fn all_eight_source_hosts_admit_without_external_selections() {
    let (program, prepared) = prepare(SOURCE);
    let formatted = wodget::language::formatter::format(SOURCE).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    let (_, formatted_policy) = prepare(&formatted);
    assert_eq!(
        serde_json::to_value(&prepared.policy).unwrap(),
        serde_json::to_value(&formatted_policy.policy).unwrap()
    );
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.bindings.is_empty());
    assert!(prepared.approval.actors.values().all(BTreeMap::is_empty));
    assert_eq!(prepared.policy.operations.len(), 8);
    assert!(
        prepared
            .policy
            .providers
            .values()
            .all(|b| b.transport == Transport::Host)
    );
    let inputs = inputs();
    let checked = admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    let out = web::embed::emit(&checked).unwrap();
    assert!(out.files.contains_key("routes.json"));
    let requirements: grants::Requirements =
        serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
    assert!(requirements.operations.is_empty());
    assert_eq!(requirements.relays.len(), 1);
    relay::compatible(&requirements.relays, &prepared.approval.relays).unwrap();
    assert_eq!(
        prepared.approval.relays[0].writers[0].endpoint.actor,
        "writer"
    );
    assert_eq!(
        prepared.approval.relays[0].readers[0].endpoint.actor,
        "reader"
    );
    assert!(!prepared.approval.relays[0].late_receipt);
}

#[test]
fn authored_host_cannot_be_reselected_as_a_pn_export() {
    let program = parser::parse(SOURCE).unwrap();
    let selections = BTreeMap::from([(
        "once".into(),
        grants::UseGrant {
            binding: "external".into(),
            export: "once".into(),
        },
    )]);
    let error = authoring::derive(&program, &selections, &BTreeMap::new())
        .err()
        .unwrap();
    assert_eq!(error.code, "PN_SOURCE_SELECTION");
}

/// N3, F20 (was
/// `explicit_policy_cannot_override_authored_host_labels_or_binding`). Only the
/// binding differs in each case. The label half went with the members: an
/// operation policy that still carries one is refused at the policy boundary.
#[test]
fn explicit_policy_cannot_override_the_authored_host_binding() {
    let (program, prepared) = prepare(SOURCE);
    for (member, value) in [
        ("adapter", json!("relative_clock")),
        ("configuration", json!({})),
        ("path", json!("/other")),
        ("transport", json!("json")),
    ] {
        let mut raw = serde_json::to_value(&prepared.policy).unwrap();
        raw["providers"]["once"][member] = value;
        let policy: check::Policy = serde_json::from_value(raw).unwrap();
        let error = check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap();
        assert_eq!(error.code, "HOST_AUTHORITY", "{member}: {error}");
    }
    for member in ["accepts", "returns"] {
        for label in ["public", "private"] {
            let mut raw = serde_json::to_value(&prepared.policy).unwrap();
            raw["operations"]["once"][member] = json!(label);
            let error = check::Policy::from_value(raw.clone()).err().unwrap();
            assert_eq!(error.code, "LABEL_REMOVED", "{member} {label}: {error}");
            let error = serde_json::from_value::<check::Policy>(raw)
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains("LABEL_REMOVED"), "{member} {label}: {error}");
        }
    }
}

#[test]
fn source_host_scope_and_literal_configuration_are_closed() {
    for adapter in [
        "session_info",
        "session_end",
        "clipboard_write",
        "canvas_points",
        "custom",
    ] {
        let error = parser::parse(&SOURCE.replace("host timer_once", &format!("host {adapter}")))
            .err()
            .unwrap();
        assert_eq!(error.code, "HOST_DECLARATION");
        assert!(error.message.contains("source-owned"));
    }
    for config in [
        "configuration {key:call()}",
        "configuration {key:variable}",
        "configuration {key:1,key:2}",
    ] {
        assert!(
            parser::parse(
                &SOURCE.replace("host timer_once;", &format!("host timer_once {config};"))
            )
            .is_err()
        );
    }
}

#[test]
fn crm_browser_service_names_are_source_owned_and_preserved() {
    for adapter in [
        "document_reader",
        "document_editor",
        "editor_command",
        "editor_state",
        "document_parse",
        "document_export",
        "scroll_to",
        "focus",
        "relative_clock",
        "shortcut",
        "visibility",
        "external_open",
    ] {
        let source = SOURCE.replace("host timer_once", &format!("host {adapter}"));
        let program = parser::parse(&source).unwrap();
        let declaration = program
            .operations
            .iter()
            .find(|operation| operation.name == "once")
            .unwrap()
            .host
            .as_ref()
            .unwrap();
        assert_eq!(declaration.adapter.name(), adapter);
        let formatted = wodget::language::formatter::format(&source).unwrap();
        assert!(formatted.contains(&format!("host {adapter}")));
    }
}

/// N7 (kept). The `accepts private` case on `external_open` (F24) is retired
/// here. The clause on that adapter is `LABEL_REMOVED` in
/// `a_label_clause_on_a_host_declaration_is_label_removed`; the contract
/// fixtures for F24 are
/// `browser_presentation::a_constant_native_link_compiles_and_a_typed_destination_violates_an_external_open_rule`
/// and
/// `flow_enforcement_services::contract_rules_replace_the_guard_navigation_and_preference_label_vetoes`.
#[test]
fn source_owned_crm_observers_focus_and_external_schema_use_existing_admission() {
    let source = r#"app "Local CRM services" {browser host contract trusted_document_observers;layout workspace;
      type FocusStatus=enum {values:["focused","not_mounted","not_focusable","blocked_by_modal"];};
      type ErrorCode=enum {values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
      type Retry=enum {values:["never","explicit","reconcile"];}; type Message=text {max_utf8_bytes:512;};
      record Problem {code:ErrorCode;retry:Retry;message:Message;}
      record FocusInput {target:element_ref<focusable>;prevent_scroll:bool;}
      union FocusReply {Ok(FocusStatus);Error(Problem);}
      record Empty {} record Enabled {enabled:bool;} record VisibleInput {enabled:bool;threshold:number;}
      record Visible {visible:bool;} record Interval {interval_ms:number;} record Tick {now:number;}
      capability focus_control mutation(FocusInput)->FocusReply host focus;
      capability keys view(Enabled)->Empty host shortcut configuration {key:"Escape"};
      capability visibility view(VisibleInput)->Visible host visibility;
      capability clock view(Interval)->Tick host relative_clock;
      capability external mutation(text)->Empty host external_open configuration {hosts:["example.test"]};
      actor main {uses focus_control,keys,visibility,clock,external;
        ref control:element_ref<focusable>;
        action focus(){let result=await focus_control(FocusInput{target:control,prevent_scroll:true});}
        action received(){}
        view {<button ref={control} on:click={focus()}>Focus</button>
          <host capability="keys" value={Enabled{enabled:true}} on:event={received()}></host>
          <host capability="visibility" value={VisibleInput{enabled:true,threshold:0}} on:event={received()}></host>
          <host capability="clock" value={Interval{interval_ms:1000}} on:event={received()}></host>}
      }
    }"#;
    compile(source).unwrap();
    for (before, after) in [
        (
            "configuration {key:\"Escape\"}",
            "configuration {key:\"a\"}",
        ),
        (
            "configuration {hosts:[\"example.test\"]}",
            "configuration {hosts:[]}",
        ),
        (
            "record Interval {interval_ms:number;}",
            "record Interval {interval_ms:text;}",
        ),
    ] {
        assert!(source.contains(before), "{before}");
        // The clock input is changed in the record and at its one use, so the
        // adapter contract is what rejects it, not the expression type.
        let changed = source.replace(before, after).replace(
            "Interval{interval_ms:1000}",
            "Interval{interval_ms:\"1000\"}",
        );
        let changed = if after.contains("interval_ms:text") {
            changed
        } else {
            source.replace(before, after)
        };
        let (stage, error) = rejection(&changed);
        assert_eq!(error.code, "HOST_SCHEMA", "{after} at {stage}: {error}");
    }
}

/// N7 (was `declarations_preserve_existing_host_signature_and_disclosure_checks`).
/// The signature and bounds checks stay. The three label cases (F23, F25, F26)
/// are in `a_label_clause_on_a_host_declaration_is_label_removed`.
#[test]
fn declarations_preserve_existing_host_signature_and_bounds_checks() {
    for (old, new) in [
        ("once view(TimerInput)", "once view(Empty)"),
        ("max_bytes:1024", "max_bytes:0"),
    ] {
        assert!(SOURCE.contains(old), "{old}");
        let (stage, error) = rejection(&SOURCE.replace(old, new));
        assert_eq!(error.code, "HOST_SCHEMA", "{new} at {stage}: {error}");
    }
}

/// F20, F23-F26 (new, from the label cases of the two tests above). A host
/// declaration has no `accepts` or `returns` clause: the source is refused at
/// parse, so nothing is derived from it.
#[test]
fn a_label_clause_on_a_host_declaration_is_label_removed() {
    for adapter in [
        "history_push",
        "navigation_guard",
        "preference_write",
        "timer_once",
    ] {
        for clause in [
            "accepts public returns public",
            "accepts private returns private",
            "accepts private returns public",
            "accepts private",
        ] {
            let host = format!("host {adapter}");
            assert_eq!(SOURCE.matches(&host).count(), 1, "{host}");
            let source = SOURCE.replace(&host, &format!("{host} {clause}"));
            let error = parser::parse(&source).expect_err("removed clause");
            assert_eq!(error.code, "LABEL_REMOVED", "{adapter} {clause}: {error}");
        }
    }
    // F24: `SOURCE` declares no `external_open` capability, so the adapter is
    // put in the place of another one. The clause is refused on it as well.
    for clause in ["accepts private", "accepts private returns public"] {
        let source = SOURCE.replace("host timer_once", &format!("host external_open {clause}"));
        assert_ne!(source, SOURCE);
        let error = parser::parse(&source).expect_err("removed clause");
        assert_eq!(
            error.code, "LABEL_REMOVED",
            "external_open {clause}: {error}"
        );
    }
}

/// S18-S20, F25, F32, N11 (was
/// `private_application_preferences_do_not_relabel_returns_or_readers`). A
/// `disclosure` setting in a source-owned configuration is `LABEL_REMOVED`,
/// for the adapters that had the member and for one that never did. The
/// derived clearance and relay classification assertions are retired: neither
/// member exists.
#[test]
fn a_disclosure_setting_in_a_source_configuration_is_label_removed() {
    for (setting, value) in [
        ("scope:\"application\"", "private_to_storage"),
        ("fallback:\"Home\"", "private_to_url"),
    ] {
        assert!(SOURCE.contains(setting), "{setting}");
        let source = SOURCE.replace(setting, &format!("{setting},disclosure:\"{value}\""));
        let (stage, error) = rejection(&source);
        assert_eq!(error.code, "LABEL_REMOVED", "{value} at {stage}: {error}");
    }
    for host in ["host navigation_guard", "host timer_once"] {
        let source = SOURCE.replace(
            &format!("{host};"),
            &format!("{host} configuration {{disclosure:\"private_to_url\"}};"),
        );
        assert_ne!(source, SOURCE, "{host}");
        let (stage, error) = rejection(&source);
        assert_eq!(error.code, "LABEL_REMOVED", "{host} at {stage}: {error}");
    }
    // S20: the guard admits no configuration at all.
    let (stage, error) = rejection(&SOURCE.replace(
        "host navigation_guard;",
        "host navigation_guard configuration {};",
    ));
    assert_eq!(error.code, "HOST_SCHEMA", "at {stage}: {error}");

    let (_, prepared) = prepare(SOURCE);
    for actor in ["writer", "reader"] {
        let entry = serde_json::to_value(&prepared.policy.actors[actor]).unwrap();
        let members: Vec<&str> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(members, ["reads", "uses"], "{actor}");
    }
    assert_eq!(prepared.approval.relays.len(), 1);
    let relay = serde_json::to_value(&prepared.approval.relays[0]).unwrap();
    assert!(relay.get("classification").is_none(), "{relay}");
    compile(SOURCE).unwrap();
}

#[test]
fn source_host_types_follow_import_aliases_and_generic_specialization() {
    let files = BTreeMap::from([
        ("model.ifc".into(), "module {export record Box<T:Wire>{value:option<T>;} export record Empty{}}".into()),
        ("app.ifc".into(), r#"app "Linked preference" {import {Box as Result, Empty as None} from "./model.ifc";layout workspace;
        capability read query(None)->Result<text> host preference_read configuration {namespace:"linked",key:"key",session:"local",version:1,max_bytes:1024,scope:"application"};
        actor main {uses read;resource saved:Result<text>=read(None{});view{<p>Linked</p>}}}"#.into()),
    ]);
    let linked = modules::link("app.ifc", &files).unwrap();
    let prepared = authoring::derive(&linked.program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    let inputs = inputs();
    admission::check(
        &linked.program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )
    .unwrap();
    assert_eq!(prepared.approval.relays.len(), 1);
}

#[test]
fn integral_literal_spellings_produce_the_same_host_settings() {
    let (_, integers) = prepare(SOURCE);
    let (_, decimals) =
        prepare(&SOURCE.replace("version:1,max_bytes:1024", "version:1.0,max_bytes:1024.0"));
    assert_eq!(
        integers.policy.providers["read"].configuration,
        decimals.policy.providers["read"].configuration
    );
    compile(&SOURCE.replace("version:1,max_bytes:1024", "version:1.0,max_bytes:1024.0")).unwrap();
}

#[test]
fn hostless_operations_keep_the_legacy_serialized_shape() {
    let source = SOURCE.replace("host timer_once", "");
    let program = parser::parse(&source).unwrap();
    let operation = program
        .operations
        .iter()
        .find(|operation| operation.name == "once")
        .unwrap();
    assert!(
        serde_json::to_value(operation)
            .unwrap()
            .get("host")
            .is_none()
    );
}

#[test]
fn malformed_shared_preference_names_its_source_declaration() {
    let source = SOURCE.replace("namespace:\"demo\",key:\"theme\"", "namespace:\"demo\"");
    let program = parser::parse(&source).unwrap();
    let error = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new())
        .err()
        .unwrap();
    let operation = program
        .operations
        .iter()
        .find(|operation| operation.name == "write")
        .unwrap();
    assert_eq!(error.code, "PN_SOURCE_POLICY");
    assert!(error.message.contains("'write'"), "{error}");
    assert_eq!(error.range, operation.span.range);
    assert_eq!(error.file, operation.span.file);
}

/// F1, host delivery (was
/// `private_host_input_is_checked_as_a_real_expression_flow`). The host input
/// is still followed as an expression: with no contract the program compiles
/// (it was `FLOW_DENIED`), and a rule from the typed token to the capability
/// argument is violated by value on the field the token reaches and on no
/// other. With the token field set to a constant, and the input still named
/// and bound, the rule passes on that field and on the whole argument.
#[test]
fn a_contract_rule_follows_the_host_input_expression() {
    let source = r#"app "Synthetic timer" {layout workspace;
        record Timer {milliseconds:number;token:text;} record Empty{}
        capability once view(Timer)->Empty host timer_once;
        actor main {uses once;state token:text="synthetic";
            action expired(e:Empty){}
            view{<input type="text" input="token_text" bind:value={token}>
                <host capability="once" value={Timer{milliseconds:1000,token:token}} on:event={expired(event)}></host>}}
    }"#;
    compile(source).expect("no contract: compiles");
    let run = |source: &str, path: serde_json::Value| {
        let (program, prepared) = prepare(source);
        let contract = Contract::from_boundary(Some(
            &json!({
                "schema_version":1,
                "nodes":[
                    {"id":"typed","kind":"source","endpoint":{"kind":"user_input","input":"actor:main/token_text","field_path":[]}},
                    {"id":"sink","kind":"sink","endpoint":{"kind":"capability_argument","capability":"once","field_path":path}}
                ],
                "edges":[{"id":"r1","from":"typed","to":"sink","label":"forbid"}]
            })
            .to_string(),
        ))
        .unwrap();
        match check::check_profile_with_contract(
            &program,
            &prepared.policy,
            Profile::Uix1,
            ContractOptions::new(&contract),
        ) {
            Ok(checked) => {
                let rule = &checked.flow_contract().rules[0];
                (rule.status, rule.dependency, None)
            }
            Err(failure) => {
                let report = failure.report.expect("the analysis ran");
                (
                    report.rules[0].status,
                    report.rules[0].dependency,
                    Some(failure.diagnostic.code),
                )
            }
        }
    };
    let violated = (
        RuleStatus::Violated,
        Some(DependencyKind::Value),
        Some("FLOW_CONTRACT_VIOLATION".to_string()),
    );
    let passed = (RuleStatus::Passed, None, None);
    assert_eq!(run(source, json!([])), violated);
    assert_eq!(run(source, json!(["token"])), violated);
    assert_eq!(run(source, json!(["milliseconds"])), passed);
    let constant = source.replace("token:token}", "token:\"synthetic\"}");
    assert_ne!(constant, source);
    assert!(constant.contains("bind:value={token}"));
    compile(&constant).expect("no contract: compiles");
    assert_eq!(run(&constant, json!([])), passed);
    assert_eq!(run(&constant, json!(["token"])), passed);
}

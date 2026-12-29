//! IFC-FLOW4: the document editor, navigation, and scroll services under
//! neutral mounted admission with the label system removed. The adapters admit
//! their ABI for every program, with or without the host contract declaration
//! (P20, F28-F30, N7). The label vetoes on navigation are contract rules where
//! an endpoint exists (F1, F22-F24) and retired by row otherwise (P1 inline
//! half, P8-P15, A2). Test evidence only.
use serde_json::{Value, json};
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    ast::Program,
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    parser,
    providers::{
        Transport,
        neutral::{admission, authoring, build::Plan, doc_markdown},
    },
    web::{embed, profile::Profile},
};

#[allow(dead_code)]
#[path = "support/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "support/uix_scroll.rs"]
mod scroll;
#[allow(dead_code)]
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;

const DECLARATION: &str = "browser host contract trusted_document_observers;";
const TEST_DOC_MARKDOWN_DIGEST: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";
const OLD_FILES: [&str; 4] = [
    "flow.json",
    "flow.svg",
    "flow-allowed.svg",
    "enforcement.json",
];

fn inputs() -> admission::Inputs {
    admission::Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap()
}

/// Neutral mounted `web-uix-1` admission and embedded emission.
fn compile(program: &Program, policy: &Policy) -> Result<Artifacts, Diagnostic> {
    let has_neutral = policy
        .providers
        .values()
        .any(|p| p.transport == Transport::Neutral);
    let checked = if has_neutral {
        let (inputs, approval) =
            doc_markdown::admission_for_policy(policy, TEST_DOC_MARKDOWN_DIGEST)
                .expect("build doc_markdown_v1 neutral admission");
        admission::check(program, policy, Profile::Uix1, &inputs, &approval)?
    } else {
        let approval =
            serde_json::from_str(r#"{"schema_version":2,"bindings":{},"actors":{}}"#).unwrap();
        admission::check(program, policy, Profile::Uix1, &inputs(), &approval)?
    };
    embed::emit(&checked)
}

/// The rejection code, or `ADMITTED` so a failed comparison names its case.
fn code(program: &Program, policy: &Policy) -> String {
    compile(program, policy).map_or_else(|error| error.code, |_| "ADMITTED".into())
}

fn once(source: &str, from: &str, to: &str) -> String {
    assert_eq!(source.matches(from).count(), 1, "{from}");
    source.replace(from, to)
}

fn undeclared(source: &str) -> String {
    once(source, DECLARATION, "")
}

fn editor_header() -> &'static str {
    include_str!("../examples/uix-document-editor.wodget")
        .split("  capability load")
        .next()
        .unwrap()
}

fn editor_source(editable: &str, navigation: Option<&str>) -> String {
    let header = editor_header();
    let navigation_source = match navigation {
        Some("external_open") => "record Empty {} capability go mutation(text)->Empty;",
        Some(_) => {
            "union Route {Home;} record Location {route:option<Route>;} capability go mutation(Route)->Location;"
        }
        None => "",
    };
    let link_view = match navigation {
        Some("external_open") => r#"{#if interactive}<a external:go={link}>Open</a>{/if}"#,
        Some(_) => r#"{#if interactive}<a route:go={Route::Home()}>Open</a>{/if}"#,
        None => "",
    };
    format!(
        r#"{header}
      browser host contract trusted_document_observers;
      capability editor view(EditorInput)->EditorEvent;
      {navigation_source}
      actor main {{ uses editor{};
        state current:DocDocument={{blocks:[],outline:[]}};
        state interactive:bool=true;
        state link:text="https://example.test/doc";
        action received(ev:EditorEvent){{}}
        view {{
          <host capability="editor" value={{EditorInput{{document:current,revision:1,editable:{editable},style:DocumentStyle{{root:"",paragraph:"",heading:"",list:"",table:"",cell:"",code:"",image:"",reference:"",selection:""}},command:null,command_seq:0}}}} on:event={{received(event)}}></host>
          {link_view}
        }}
      }}
    }}"#,
        if navigation.is_some() { ",go" } else { "" }
    )
}

/// The link made active by what the user types at the named site
/// `actor:main/gate_text`.
fn gated(navigation: Option<&str>) -> String {
    let src = typed(&editor_source("true", navigation));
    if navigation.is_some() {
        once(&src, "{#if interactive}", r#"{#if gate!=""}"#)
    } else {
        src
    }
}

/// `source` with the state `gate` and the text input that names the site
/// `actor:main/gate_text`. Whether anything reads `gate` is the caller's.
fn typed(source: &str) -> String {
    let source = once(
        source,
        "state interactive:bool=true;",
        r#"state interactive:bool=true;state gate:text="";"#,
    );
    once(
        &source,
        "view {\n          <host",
        "view {\n          <input type=\"text\" input=\"gate_text\" bind:value={gate}><host",
    )
}

fn operator(source: &str, navigation: Option<&str>) -> (Program, Policy) {
    let program = parser::parse(source).unwrap();
    let mut policy = uix_service_policy::schemas(&program);
    policy.actors.get_mut("main").unwrap().uses = program
        .actors
        .iter()
        .find(|actor| actor.name == "main")
        .unwrap()
        .uses
        .clone();
    for operation in &program.operations {
        let is_editor = operation.name == "editor";
        policy.operations.insert(
            operation.name.clone(),
            serde_json::from_value(json!({
                "kind":operation.kind,"input":operation.input,"output":operation.output,
                "binding":operation.name
            }))
            .unwrap(),
        );
        let configuration = match navigation {
            Some("external_open") if !is_editor => Some(json!({"hosts":["example.test"]})),
            Some(_) if !is_editor => {
                Some(json!({"routes":{"Home":{"path":"/"}},"fallback":"Home"}))
            }
            _ => None,
        };
        policy.providers.insert(
            operation.name.clone(),
            serde_json::from_value(json!({
                "transport":"host",
                "adapter":if is_editor {"document_editor"} else {navigation.unwrap()},
                "configuration":configuration
            }))
            .unwrap(),
        );
    }
    (program, policy)
}

fn editor_fixture(editable: &str, navigation: Option<&str>) -> (Program, Policy) {
    operator(&editor_source(editable, navigation), navigation)
}

/// One `forbid` rule from `actor:main/gate_text` to a sink.
fn forbid(sink: Value) -> Contract {
    forbid_from("actor:main/gate_text", sink)
}

/// One `forbid` rule from the named input site `site` to a sink.
fn forbid_from(site: &str, sink: Value) -> Contract {
    Contract::from_boundary(Some(
        &json!({
            "schema_version":1,
            "nodes":[
                {"id":"typed","kind":"source","endpoint":{"kind":"user_input","input":site,"field_path":[]}},
                {"id":"sink","kind":"sink","endpoint":sink}
            ],
            "edges":[{"id":"r1","from":"typed","to":"sink","label":"forbid"}]
        })
        .to_string(),
    ))
    .unwrap()
}

fn effect(name: &str) -> Value {
    json!({"kind":"host_effect","effect":name,"field_path":[]})
}

/// The argument of the navigation capability `go`.
fn go() -> Value {
    json!({"kind":"capability_argument","capability":"go","field_path":[]})
}

/// The dependency kind the report gives rule `r1`: `None` when it passed.
fn dependency(program: &Program, policy: &Policy, contract: &Contract) -> Option<DependencyKind> {
    match check::check_profile_with_contract(
        program,
        policy,
        Profile::Uix1,
        ContractOptions::new(contract),
    ) {
        Ok(checked) => checked.flow_contract().rules[0].dependency,
        Err(failure) => {
            let diagnostic = failure.diagnostic;
            failure
                .report
                .unwrap_or_else(|| panic!("not a contract failure: {diagnostic}"))
                .rules[0]
                .dependency
        }
    }
}

/// The status of rule `r1` and, when the compilation is refused, its code.
fn rule(program: &Program, policy: &Policy, contract: &Contract) -> (RuleStatus, Option<String>) {
    match check::check_profile_with_contract(
        program,
        policy,
        Profile::Uix1,
        ContractOptions::new(contract),
    ) {
        Ok(checked) => (checked.flow_contract().rules[0].status, None),
        Err(failure) => {
            let diagnostic = failure.diagnostic;
            (
                failure
                    .report
                    .unwrap_or_else(|| panic!("not a contract failure: {diagnostic}"))
                    .rules[0]
                    .status,
                Some(diagnostic.code),
            )
        }
    }
}

fn violated() -> (RuleStatus, Option<String>) {
    (RuleStatus::Violated, Some("FLOW_CONTRACT_VIOLATION".into()))
}

fn source_visibility_app(navigation: Option<&str>) -> String {
    let nav_decl = navigation.unwrap_or("");
    let uses = if navigation.is_some() {
        "seen,go"
    } else {
        "seen"
    };
    let link = if navigation.is_some() {
        r#"{#if interactive}<a route:go={Route::Home()}>Open</a>{/if}"#
    } else {
        ""
    };
    format!(
        r#"app "Source host view" {{
      layout workspace;
      browser host contract trusted_document_observers;
      record Watch {{ enabled: bool; threshold: number; }}
      record Visible {{ visible: bool; }}
      capability seen view(Watch) -> Visible host visibility;
      {nav_decl}
      actor main {{
        uses {uses};
        state interactive: bool = true;
        action received(ev: Visible) {{}}
        view {{
          <host capability="seen" value={{Watch {{ enabled: true, threshold: 0 }}}} on:event={{received(event)}}></host>
          {link}
        }}
      }}
    }}"#
    )
}

#[test]
fn retired_document_reader_host_adapter_is_rejected() {
    let source = once(
        &editor_source("true", None),
        "capability editor view(EditorInput)->EditorEvent;",
        "capability editor view(EditorInput)->EditorEvent host document_reader;",
    );
    assert!(parser::parse(&source).is_err());
}

/// Kept (was `source_owned_private_reader_uses_common_admission`).
#[test]
fn source_owned_host_view_uses_common_admission() {
    let program = parser::parse(&source_visibility_app(None)).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    let artifacts = compile(&program, &prepared.policy).unwrap();
    for file in OLD_FILES {
        assert!(!artifacts.files.contains_key(file), "{file}");
    }
}

/// P1 (inline half), P3, P15, P19, A2: image assets follow the build plan
/// delivery (`inline` vs `files`) with no retired flow graph artifacts.
#[test]
fn document_view_images_follow_the_build_plan_delivery() {
    let inputs = inputs();
    let source = once(
        &once(
            &source_visibility_app(None),
            "layout workspace;",
            "layout workspace;asset red:image from \"./red.png\";",
        ),
        "view {\n          <host",
        "view {\n          <img src={red} alt=\"Local\"><host",
    );
    let linked = assets::link(&source, "module {}").unwrap();
    let prepared =
        authoring::derive(&linked.program, &Default::default(), &Default::default()).unwrap();
    for (delivery, plan) in [
        (
            "inline",
            r#"{"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":"inline"}"#,
        ),
        (
            "files",
            r#"{"schema_version":2,"target":"embed_static","materials":{}}"#,
        ),
    ] {
        let plan = Plan::parse(plan).unwrap();
        let checked = plan
            .admit(
                &linked.program,
                &prepared.policy,
                Profile::Uix1,
                &inputs,
                &prepared.approval,
            )
            .unwrap_or_else(|error| panic!("{delivery}: {error}"));
        let artifacts = plan.emit(&checked, &Default::default()).unwrap();
        assert_eq!(
            artifacts.files["app.mjs"].contains("data:image/png;base64,"),
            delivery == "inline",
            "{delivery}"
        );
        let profile: Value =
            serde_json::from_str(&artifacts.files["presentation.profile.json"]).unwrap();
        assert_eq!(profile["asset_delivery"], delivery);
        for file in OLD_FILES {
            assert!(!artifacts.files.contains_key(file), "{delivery}: {file}");
        }
    }
}

/// N7, P20, F28: `document_editor` rejects unexpected configuration with
/// `HOST_SCHEMA` and admits with or without the host contract declaration.
#[test]
fn editor_keeps_its_closed_shape_with_or_without_the_declaration() {
    let (program, policy) = editor_fixture("true", None);
    assert_eq!(code(&program, &policy), "ADMITTED");
    for configuration in [json!({}), json!({"html":true})] {
        let (program, mut policy) = editor_fixture("true", None);
        policy.providers.get_mut("editor").unwrap().configuration = Some(configuration.clone());
        assert_eq!(
            code(&program, &policy),
            "PROVIDER_BINDING",
            "{configuration}"
        );
    }
    let (mut program, policy) = editor_fixture("true", None);
    program.host_contract = None;
    assert_eq!(code(&program, &policy), "ADMITTED");
}

/// S18, F23, A2, P8-P13: the source-owned `disclosure` setting is
/// `LABEL_REMOVED`; without it the route binding is admitted.
#[test]
fn navigation_disclosure_is_label_removed_and_the_route_veto_is_retired() {
    let routed = |configuration: &str| {
        let source = source_visibility_app(Some(&format!(
            "union Route {{Home;}} record Location {{route:option<Route>;}} capability go mutation(Route)->Location host history_push configuration {configuration};"
        )));
        let source = once(
            &source,
            "action received(ev: Visible) {}",
            "state candidate:text=\"Synthetic\";state enabled:bool=true;action received(ev: Visible) {}",
        );
        let source = once(
            &source,
            "view {\n          <host",
            "view {\n          <p>{candidate}</p>{#if enabled}<host",
        );
        let source = once(&source, "{/if}", "{/if}{/if}");
        once(
            &source,
            "actor main",
            "actor modal {state open:bool=true;view{<dialog open={open} aria-label=\"Synthetic modal\">Synthetic modal</dialog>}} actor main",
        )
    };
    let removed =
        routed(r#"{routes:{Home:{path:"/"}},fallback:"Home",disclosure:"private_to_url"}"#);
    let error = parser::parse(&removed)
        .and_then(|program| {
            let prepared = authoring::derive(&program, &Default::default(), &Default::default())?;
            compile(&program, &prepared.policy)
        })
        .err()
        .expect("removed disclosure setting");
    assert_eq!(error.code, "LABEL_REMOVED", "{error}");

    let program = parser::parse(&routed(r#"{routes:{Home:{path:"/"}},fallback:"Home"}"#)).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let artifacts = compile(&program, &prepared.policy).unwrap();
    for file in OLD_FILES {
        assert!(!artifacts.files.contains_key(file), "{file}");
    }
}

/// F1, F22-F23: flow-contract control dependencies from a link's gate, its
/// enclosing `{#if}` scope, and another actor's modal `<dialog>` into
/// `route_publish` and `go`.
#[test]
fn a_view_gate_its_scope_and_another_actors_dialog_control_its_navigation() {
    let program_of = |edit: Option<(&str, &str)>| {
        let source = editor_source("true", Some("history_push"));
        let source = once(
            &source,
            "action received(ev:EditorEvent){}",
            "state candidate:text=\"Synthetic\";state enabled:bool=true;action received(ev:EditorEvent){}",
        );
        let source = once(
            &source,
            "view {\n          <host",
            "view {\n          <input type=\"checkbox\" input=\"interactive_box\" bind:checked={interactive}><input type=\"checkbox\" input=\"enabled_box\" bind:checked={enabled}><input type=\"text\" input=\"candidate_text\" bind:value={candidate}><p>{candidate}</p>{#if enabled}<host",
        );
        let source = once(&source, "{/if}", "{/if}{/if}");
        let source = once(
            &source,
            "actor main",
            "actor modal {state open:bool=true;view{<input type=\"checkbox\" input=\"open_box\" bind:checked={open}><dialog open={open} aria-label=\"Synthetic modal\">Synthetic modal</dialog>}} actor main",
        );
        let source = match edit {
            Some((from, to)) => once(&source, from, to),
            None => source,
        };
        let (program, mut policy) = operator(&undeclared(&source), Some("history_push"));
        policy.actors.insert(
            "modal".into(),
            serde_json::from_value(json!({"reads":[],"uses":[]})).unwrap(),
        );
        check::check_profile(&program, &policy, Profile::Uix1)
            .unwrap_or_else(|error| panic!("{edit:?}: no contract: {error}"));
        (program, policy)
    };
    let (program, policy) = program_of(None);
    for (site, expected) in [
        ("actor:main/interactive_box", Some(DependencyKind::Control)),
        ("actor:main/enabled_box", Some(DependencyKind::Control)),
        ("actor:modal/open_box", Some(DependencyKind::Control)),
        ("actor:main/candidate_text", None),
    ] {
        for sink in [effect("route_publish"), go()] {
            let contract = forbid_from(site, sink.clone());
            assert_eq!(
                rule(&program, &policy, &contract),
                if expected.is_some() {
                    violated()
                } else {
                    (RuleStatus::Passed, None)
                },
                "{site}: {sink}"
            );
            assert_eq!(
                dependency(&program, &policy, &contract),
                expected,
                "{site}: {sink}"
            );
        }
    }
    for (site, from, to) in [
        (
            "actor:main/interactive_box",
            "{#if interactive}",
            "{#if true}",
        ),
        ("actor:main/enabled_box", "{#if enabled}", "{#if true}"),
        ("actor:modal/open_box", "open={open}", "open={true}"),
    ] {
        let (program, policy) = program_of(Some((from, to)));
        for sink in [effect("route_publish"), go()] {
            assert_eq!(
                rule(&program, &policy, &forbid_from(site, sink.clone())),
                (RuleStatus::Passed, None),
                "{site}: {sink}"
            );
        }
    }
}

/// Kept (was `private_reader_admits_local_presentation_without_navigation`).
#[test]
fn editor_admits_local_presentation_without_navigation() {
    let (program, policy) = editor_fixture("true", None);
    assert!(compile(&program, &policy).is_ok());
}

/// F1, F22-F24: flow-contract rules track gated navigation for `history_push`,
/// `history_replace`, and `external_open`, and pass when ungated or ungranted.
#[test]
fn contract_rules_replace_the_navigation_veto() {
    for (navigation, host_effect) in [
        ("history_push", "route_publish"),
        ("history_replace", "route_publish"),
        ("external_open", "external_open"),
    ] {
        for editable in ["true", "interactive"] {
            let (program, policy) = editor_fixture(editable, Some(navigation));
            assert_eq!(
                code(&program, &policy),
                "ADMITTED",
                "{navigation}/{editable}"
            );
        }
        let (program, policy) = operator(&undeclared(&gated(Some(navigation))), Some(navigation));
        check::check_profile(&program, &policy, Profile::Uix1)
            .unwrap_or_else(|error| panic!("{navigation}: no contract: {error}"));
        assert_eq!(
            rule(&program, &policy, &forbid(effect(host_effect))),
            violated(),
            "{navigation}: {host_effect}"
        );
        assert_eq!(
            rule(&program, &policy, &forbid(go())),
            violated(),
            "{navigation}: capability_argument"
        );
        for sink in [effect(host_effect), go()] {
            assert_eq!(
                dependency(&program, &policy, &forbid(sink.clone())),
                Some(DependencyKind::Control),
                "{navigation}: {sink}"
            );
        }
        for editable in ["true", "interactive"] {
            let unread = typed(&editor_source(editable, Some(navigation)));
            let (program, policy) = operator(&undeclared(&unread), Some(navigation));
            for sink in [effect(host_effect), go()] {
                assert_eq!(
                    rule(&program, &policy, &forbid(sink.clone())),
                    (RuleStatus::Passed, None),
                    "{navigation}/{editable}: {sink}"
                );
            }
        }
    }
    let (program, policy) = operator(&undeclared(&gated(None)), None);
    for host_effect in ["route_publish", "external_open"] {
        assert_eq!(
            rule(&program, &policy, &forbid(effect(host_effect))),
            (RuleStatus::Passed, None),
            "{host_effect}"
        );
    }
}

/// Kept (was `noninteractive_private_reader_does_not_dispatch_granted_public_navigation`).
#[test]
fn noninteractive_editor_compiles_beside_granted_navigation() {
    let (program, policy) = editor_fixture("false", Some("external_open"));
    compile(&program, &policy).unwrap();
}

/// S18: operator `disclosure` setting on navigation bindings is `LABEL_REMOVED`.
#[test]
fn an_operator_disclosure_setting_on_navigation_is_label_removed() {
    for navigation in ["history_push", "history_replace"] {
        let (program, mut policy) = editor_fixture("true", Some(navigation));
        assert_eq!(code(&program, &policy), "ADMITTED", "{navigation}");
        policy
            .providers
            .get_mut("go")
            .unwrap()
            .configuration
            .as_mut()
            .unwrap()["disclosure"] = json!("private_to_url");
        assert_eq!(code(&program, &policy), "LABEL_REMOVED", "{navigation}");
    }
}

/// P20, F29 (was
/// `private_editor_services_preserve_local_state_and_reference_contracts`).
/// The editor services are admitted with and without the declaration.
#[test]
fn editor_services_preserve_local_state_and_reference_contracts() {
    let example = include_str!("../examples/uix-document-editor.wodget");
    for source in [
        example.to_owned(),
        once(
            example,
            "layout workspace;",
            &format!("{DECLARATION}layout workspace;"),
        ),
    ] {
        let mut program = parser::parse(&source).unwrap();
        let mut policy: Policy =
            serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json"))
                .unwrap();
        program.operations.retain(|op| op.name != "load");
        for actor in &mut program.actors {
            actor.uses.retain(|name| name != "load");
            actor
                .resources
                .retain(|resource| resource.operation != "load");
        }
        policy.operations.remove("load");
        policy.providers.remove("load");
        for actor in policy.actors.values_mut() {
            actor.uses.retain(|name| name != "load");
        }
        assert_eq!(
            code(&program, &policy),
            "ADMITTED",
            "declared: {}",
            program.host_contract.is_some()
        );
    }
}

/// P20, F30 (was
/// `private_scroll_admits_owned_geometry_without_changing_its_schema`).
#[test]
fn scroll_admits_owned_geometry_with_or_without_the_declaration() {
    for source in [
        scroll::SOURCE.to_owned(),
        once(
            scroll::SOURCE,
            "layout workspace;",
            &format!("{DECLARATION}layout workspace;"),
        ),
    ] {
        let program = parser::parse(&source).unwrap();
        let policy = scroll::policy(&program);
        assert_eq!(
            code(&program, &policy),
            "ADMITTED",
            "declared: {}",
            program.host_contract.is_some()
        );
    }
}

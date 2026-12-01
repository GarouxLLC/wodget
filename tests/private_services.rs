//! IFC-FLOW4: the document reader, editor and scroll services under neutral
//! mounted admission with the label system removed. The adapters admit their
//! ABI for every program, with or without the host contract declaration (P20,
//! F28-F30, N7). The label vetoes on what a reader may reach are contract
//! rules where an endpoint exists (F1 reader delivery, F22-F24) and retired by
//! row otherwise (P1 inline half, P8-P15, A2). Test evidence only.
use serde_json::{Value, json};
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    ast::Program,
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, vocabulary::DependencyKind},
    parser,
    providers::neutral::{admission, authoring, build::Plan},
    web::{embed, profile::Profile},
};

#[allow(dead_code)]
#[path = "support/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "support/uix_scroll.rs"]
mod scroll;
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;

const DECLARATION: &str = "browser host contract trusted_document_observers;";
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
    let approval =
        serde_json::from_str(r#"{"schema_version":2,"bindings":{},"actors":{}}"#).unwrap();
    let checked = admission::check(program, policy, Profile::Uix1, &inputs(), &approval)?;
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

fn reader_source(interactive: &str, navigation: Option<&str>) -> String {
    let header = include_str!("../examples/uix-document-reader.wodget")
        .split("  capability reader")
        .next()
        .unwrap();
    let navigation_source = match navigation {
        Some("external_open") => "record Empty {} capability go mutation(text)->Empty;",
        Some(_) => {
            "union Route {Home;} record Location {route:option<Route>;} capability go mutation(Route)->Location;"
        }
        None => "",
    };
    let source = format!(
        r#"{header}
      browser host contract trusted_document_observers;
      capability reader view(ReaderInput)->ReaderEvent;
      {navigation_source}
      actor main {{ uses reader{};
        state documents:list<document>=[];
        state interactive:bool=true;
        action received(){{}}
        view {{ {{#each documents as doc key "one"}}
          <host capability="reader" value={{ReaderInput{{document:doc,images:[],references:[],interactive:{interactive},style:DocumentStyle{{root:"",paragraph:"",heading:"",list:"",table:"",cell:"",code:"",image:"",reference:"",selection:""}}}}}} on:event={{received()}}></host>
        {{/each}} }}
      }}
    }}"#,
        if navigation.is_some() { ",go" } else { "" }
    );
    source
}

/// The reader made interactive by what the user types at the named site
/// `actor:main/gate_text`.
fn gated(navigation: Option<&str>) -> String {
    typed(&reader_source(r#"gate!="""#, navigation))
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
        "view { {#each",
        r#"view { <input type="text" input="gate_text" bind:value={gate}>{#each"#,
    )
}

fn operator(source: &str, navigation: Option<&str>) -> (Program, Policy) {
    let program = parser::parse(source).unwrap();
    let mut policy = uix_service_policy::schemas(&program);
    policy.actors.get_mut("main").unwrap().uses = program.actors[0].uses.clone();
    for operation in &program.operations {
        let reader = operation.name == "reader";
        policy.operations.insert(
            operation.name.clone(),
            serde_json::from_value(json!({
                "kind":operation.kind,"input":operation.input,"output":operation.output,
                "binding":operation.name
            }))
            .unwrap(),
        );
        let configuration = match navigation {
            Some("external_open") if !reader => Some(json!({"hosts":["example.test"]})),
            Some(_) if !reader => Some(json!({"routes":{"Home":{"path":"/"}},"fallback":"Home"})),
            _ => None,
        };
        policy.providers.insert(operation.name.clone(), serde_json::from_value(json!({
            "transport":"host","adapter":if reader {"document_reader"} else {navigation.unwrap()},"configuration":configuration
        })).unwrap());
    }
    (program, policy)
}

fn reader(interactive: &str, navigation: Option<&str>) -> (Program, Policy) {
    operator(&reader_source(interactive, navigation), navigation)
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
/// A contract is checked without the declaration: only neutral admission
/// admits the declaration, and that path takes no contract.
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

fn source_reader() -> String {
    once(
        &reader_source("true", None),
        "capability reader view(ReaderInput)->ReaderEvent;",
        "capability reader view(ReaderInput)->ReaderEvent host document_reader;",
    )
}

/// Kept (was `source_owned_private_reader_uses_common_admission`).
#[test]
fn source_owned_reader_uses_common_admission() {
    let program = parser::parse(&source_reader()).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    let artifacts = compile(&program, &prepared.policy).unwrap();
    for file in OLD_FILES {
        assert!(!artifacts.files.contains_key(file), "{file}");
    }
}

/// P1 (inline half), P3, P15, P19, A2 (was
/// `reader_image_effects_distinguish_inline_files_empty_tables_and_image_inventory`).
/// Both deliveries are admitted with the declaration; the `UIX_PRESENTATION`
/// delivery check and the `bundle-asset-request` flow graph nodes are retired.
/// This shows admission and the emitted artifacts under each delivery. It
/// checks no contract and does not show that the contract analysis reads the
/// delivery: a build plan takes no contract, and `check_profile_with_contract`
/// analyses with file delivery whatever a plan would select.
#[test]
fn reader_images_follow_the_build_plan_delivery() {
    let inputs = inputs();
    let source = once(
        &once(
            &source_reader(),
            "layout workspace;",
            "layout workspace;asset red:image from \"./red.png\";",
        ),
        "images:[]",
        "images:[DocumentImage{key:\"local\",image:red}]",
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

/// N7, P20, F28 (was
/// `private_reader_still_checks_local_sink_labels_and_closed_shape`). The
/// `FLOW_DENIED` case (a reader whose input label exceeded the presentation)
/// is retired; the closed shape stays and the reader no longer needs the
/// declaration.
#[test]
fn reader_keeps_its_closed_shape_with_or_without_the_declaration() {
    let (program, policy) = reader("true", None);
    assert_eq!(code(&program, &policy), "ADMITTED");
    for configuration in [json!({}), json!({"html":true})] {
        let (program, mut policy) = reader("true", None);
        policy.providers.get_mut("reader").unwrap().configuration = Some(configuration.clone());
        assert_eq!(code(&program, &policy), "HOST_SCHEMA", "{configuration}");
    }
    let (mut program, policy) = reader("true", None);
    program.host_contract = None;
    assert_eq!(code(&program, &policy), "ADMITTED");
}

/// S18, F23, A2, P8-P13 (was
/// `reader_navigation_retains_scope_candidate_and_cross_actor_presentation_controls`).
/// The source-owned `disclosure` setting is `LABEL_REMOVED`; without it the
/// route binding is admitted (the "public sink" veto is retired). The flow
/// graph control edges are retired with `flow.json`.
#[test]
fn reader_navigation_disclosure_is_label_removed_and_the_route_veto_is_retired() {
    let routed = |configuration: &str| {
        let source = reader_source("interactive", Some("history_push"));
        let source = once(
            &source,
            "capability reader view(ReaderInput)->ReaderEvent;",
            "capability reader view(ReaderInput)->ReaderEvent host document_reader;",
        );
        let source = once(
            &source,
            "capability go mutation(Route)->Location;",
            &format!(
                "capability go mutation(Route)->Location host history_push configuration {configuration};"
            ),
        );
        let source = once(
            &source,
            "action received(){}",
            "state candidate:text=\"Synthetic\";state enabled:bool=true;action received(){}",
        );
        let source = once(
            &source,
            "view { {#each",
            "view {<p>{candidate}</p>{#if enabled}{#each",
        );
        let source = once(&source, "{/each}", "{/each}{/if}");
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

/// F1 (reader delivery, E5), F22-F23: the contract successor of the flow graph
/// assertions of
/// `reader_navigation_retains_scope_candidate_and_cross_actor_presentation_controls`.
/// That test required a control edge into `go` from the reader's `interactive`
/// state, from the state of the `{#if}` that scopes the reader, from a text
/// state rendered beside it and from another actor's dialog state. Each is a
/// named input site here. The program is the operator form without the host
/// contract declaration, because a contract is checked only on that path.
///
/// Where the two analyses differ: the text rendered beside the reader
/// (`candidate`) had a control edge in the flow graph and is reported `Passed`
/// here, for both sinks. Of the other three, the reader's own `interactive`
/// member is reported as a value dependency (the flow graph edge was a control
/// edge), and the scope and the other actor's dialog as control dependencies.
/// The `Passed` result for `candidate` records the report; it does not say
/// that the text has no flow to the reader's navigation.
#[test]
fn a_reader_gate_its_scope_and_another_actors_dialog_control_its_navigation() {
    let program_of = |edit: Option<(&str, &str)>| {
        let source = reader_source("interactive", Some("history_push"));
        let source = once(
            &source,
            "action received(){}",
            "state candidate:text=\"Synthetic\";state enabled:bool=true;action received(){}",
        );
        let source = once(
            &source,
            "view { {#each",
            "view {<input type=\"checkbox\" input=\"interactive_box\" bind:checked={interactive}><input type=\"checkbox\" input=\"enabled_box\" bind:checked={enabled}><input type=\"text\" input=\"candidate_text\" bind:value={candidate}><p>{candidate}</p>{#if enabled}{#each",
        );
        let source = once(&source, "{/each}", "{/each}{/if}");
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
        // `operator` grants the first actor's uses to `main`; here `modal` is
        // declared first.
        policy.actors.get_mut("main").unwrap().uses = program
            .actors
            .iter()
            .find(|actor| actor.name == "main")
            .unwrap()
            .uses
            .clone();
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
        ("actor:main/interactive_box", Some(DependencyKind::Value)),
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
    // Counter-cases: each input stays named and bound, and the one use that
    // carried it to the reader is replaced by a constant.
    for (site, from, to) in [
        (
            "actor:main/interactive_box",
            "interactive:interactive",
            "interactive:true",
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
fn reader_admits_local_presentation_without_navigation() {
    let (program, policy) = reader("true", None);
    assert!(compile(&program, &policy).is_ok());
}

/// F1 (reader delivery, E5), F22-F24 (was
/// `private_reader_hidden_navigation_requires_independent_private_authority`).
/// An interactive reader beside a granted navigation capability compiles under
/// the declaration. What reaches the navigation is a contract rule on
/// `route_publish` or `external_open`, and on the link capability.
#[test]
fn contract_rules_replace_the_reader_navigation_veto() {
    for (navigation, host_effect) in [
        ("history_push", "route_publish"),
        ("history_replace", "route_publish"),
        ("external_open", "external_open"),
    ] {
        for interactive in ["true", "interactive"] {
            let (program, policy) = reader(interactive, Some(navigation));
            assert_eq!(
                code(&program, &policy),
                "ADMITTED",
                "{navigation}/{interactive}"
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
                Some(DependencyKind::Value),
                "{navigation}: {sink}"
            );
        }
        // Counter-case: the same navigation capability is granted and the same
        // input is named and bound, and the reader does not read it.
        for interactive in ["true", "interactive"] {
            let unread = typed(&reader_source(interactive, Some(navigation)));
            let (program, policy) = operator(&undeclared(&unread), Some(navigation));
            for sink in [effect(host_effect), go()] {
                assert_eq!(
                    rule(&program, &policy, &forbid(sink.clone())),
                    (RuleStatus::Passed, None),
                    "{navigation}/{interactive}: {sink}"
                );
            }
        }
    }
    // A reader with no navigation capability beside it reaches neither effect.
    let (program, policy) = operator(&undeclared(&gated(None)), None);
    for host_effect in ["route_publish", "external_open"] {
        assert_eq!(
            rule(&program, &policy, &forbid(effect(host_effect))),
            (RuleStatus::Passed, None),
            "{host_effect}"
        );
    }
}

/// Kept (was
/// `noninteractive_private_reader_does_not_dispatch_granted_public_navigation`).
#[test]
fn noninteractive_reader_compiles_beside_granted_navigation() {
    let (program, policy) = reader("false", Some("external_open"));
    compile(&program, &policy).unwrap();
}

/// F1 (reader delivery, E5), F24. Where the two analyses differ. The label
/// check admitted a reader whose `interactive` member is the literal `false`
/// beside a granted navigation capability, on the ground that such a reader
/// dispatches no link. The contract analysis does not read `interactive`: what
/// is typed into any member of the reader's input is reported as reaching the
/// navigation, for `false` exactly as for `true`. This pins what it reports. A
/// rule therefore rejects a non-interactive reader the label check admitted;
/// it admits nothing the label check rejected.
#[test]
fn the_contract_analysis_does_not_read_the_interactive_member_of_a_reader() {
    for (navigation, host_effect) in [
        ("history_push", "route_publish"),
        ("history_replace", "route_publish"),
        ("external_open", "external_open"),
    ] {
        for interactive in ["false", "true"] {
            let unread = typed(&reader_source(interactive, Some(navigation)));
            // What is typed is the reader's root style and nothing else.
            let styled = once(&unread, r#"root:"""#, "root:gate");
            let (program, policy) = operator(&undeclared(&styled), Some(navigation));
            check::check_profile(&program, &policy, Profile::Uix1)
                .unwrap_or_else(|error| panic!("{navigation}/{interactive}: {error}"));
            for sink in [effect(host_effect), go()] {
                assert_eq!(
                    rule(&program, &policy, &forbid(sink.clone())),
                    violated(),
                    "{navigation}/{interactive}: {sink}"
                );
                assert_eq!(
                    dependency(&program, &policy, &forbid(sink.clone())),
                    Some(DependencyKind::Value),
                    "{navigation}/{interactive}: {sink}"
                );
            }
            // Counter-case: the input is named and bound and the reader does
            // not read it.
            let (program, policy) = operator(&undeclared(&unread), Some(navigation));
            for sink in [effect(host_effect), go()] {
                assert_eq!(
                    rule(&program, &policy, &forbid(sink.clone())),
                    (RuleStatus::Passed, None),
                    "{navigation}/{interactive}: {sink}"
                );
            }
        }
    }
}

/// S18 (was `private_reader_navigation_uses_existing_explicit_url_disclosure`).
/// The operator's `disclosure` setting no longer exists; the flow graph edge
/// it produced is retired with `flow.json` (A2).
#[test]
fn an_operator_disclosure_setting_on_reader_navigation_is_label_removed() {
    for navigation in ["history_push", "history_replace"] {
        let (program, mut policy) = reader("true", Some(navigation));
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

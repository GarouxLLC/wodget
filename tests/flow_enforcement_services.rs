//! IFC-FLOW4: the closed browser service contracts with the label system
//! removed. Each adapter keeps its ABI, configuration and grant checks (N7,
//! S18-S20, A9); each label veto that had a selectable endpoint is a flow
//! contract fixture (F22-F26); the rest are retired by row (F8, F28-F30, F35,
//! P20). Test evidence only.
use serde_json::{Value, json};
use wodget::{
    Diagnostic,
    ast::Program,
    check::{self, ContractOptions, Policy},
    flow_contract::{Contract, RuleStatus, analysis::Report, vocabulary::DependencyKind},
    parser,
    web::{self, profile::Profile},
};

#[allow(dead_code)]
#[path = "support/uix_activation.rs"]
mod activation;
#[allow(dead_code)]
#[path = "support/uix_scroll.rs"]
mod scroll;
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;

fn compile(program: &Program, policy: &Policy) -> Result<(), Diagnostic> {
    check::check_profile(program, policy, Profile::Uix1).map(|_| ())
}

/// The rejection code, or `ADMITTED` so a failed comparison names its case.
fn code(program: &Program, policy: &Policy) -> String {
    compile(program, policy).map_or_else(|error| error.code, |()| "ADMITTED".into())
}

fn copy(policy: &Policy) -> Policy {
    serde_json::from_value(serde_json::to_value(policy).unwrap()).unwrap()
}

fn service(source: &str, name: &str, adapter: &str, configuration: Value) -> (Program, Policy) {
    let mut program = parser::parse(source).unwrap();
    program.components.clear();
    program.styles.clear();
    program
        .operations
        .retain(|operation| operation.name == name);
    program.actors = parser::parse(&format!(
        "app \"Service\" {{layout workspace; actor main {{uses {name}; view{{<p>Local fixture</p>}}}}}}"
    ))
    .unwrap()
    .actors;
    let mut policy = uix_service_policy::schemas(&program);
    policy.actors.get_mut("main").unwrap().uses = vec![name.into()];
    let operation = &program.operations[0];
    policy.operations.insert(
        name.into(),
        serde_json::from_value(json!({
            "kind":operation.kind,"input":operation.input,"output":operation.output,
            "binding":name
        }))
        .unwrap(),
    );
    policy.providers.insert(
        name.into(),
        serde_json::from_value(json!({
            "transport":"host","adapter":adapter,"configuration":configuration
        }))
        .unwrap(),
    );
    (program, policy)
}

const DECLARATIONS: &str = r#"record Empty {} record Saved {value:option<text>;}
          record Guard {dirty:bool;answer:number;allow:bool;} record GuardEvent {id:number;}
          union Route {Home;} record Location {route:option<Route>;}"#;

fn declared(operation: &str) -> String {
    format!(
        "app \"Services\" {{layout workspace;\n          {DECLARATIONS}\n          {operation} actor main {{uses op;view{{<p>Fixture</p>}}}}\n        }}"
    )
}

fn preference() -> Value {
    json!({"namespace":"synthetic","key":"theme","session":"local","version":1,"max_bytes":1024})
}

fn routes() -> Value {
    json!({"routes":{"Home":{"path":"/"}}})
}

/// The seven services whose admission the label system used to veto.
fn services() -> [(&'static str, &'static str, Value); 7] {
    [
        (
            "capability op mutation(text)->Empty;",
            "external_open",
            json!({"hosts":["example.invalid"]}),
        ),
        (
            "capability op mutation(text)->Saved;",
            "preference_write",
            preference(),
        ),
        (
            "capability op query(Empty)->Saved;",
            "preference_read",
            preference(),
        ),
        (
            "capability op view(Guard)->GuardEvent;",
            "navigation_guard",
            Value::Null,
        ),
        (
            "capability op mutation(Route)->Location;",
            "history_push",
            routes(),
        ),
        (
            "capability op mutation(Route)->Location;",
            "history_replace",
            routes(),
        ),
        (
            "capability op stream(Empty)->Location;",
            "history_watch",
            routes(),
        ),
    ]
}

/// F22-F26 label triggers retired (was
/// `private_browser_services_bypass_only_their_label_restrictions`): every
/// service is admitted on its ABI alone, and the actor grant and the host
/// binding path are still checked.
#[test]
fn browser_services_are_admitted_on_their_abi_and_keep_grant_and_path_checks() {
    for (operation, adapter, configuration) in services() {
        let (program, policy) = service(&declared(operation), "op", adapter, configuration);
        compile(&program, &policy).unwrap_or_else(|error| panic!("{adapter}: {error}"));

        let mut denied = copy(&policy);
        denied.actors.get_mut("main").unwrap().uses.clear();
        assert_eq!(code(&program, &denied), "CAP_DENIED", "grant {adapter}");
        let mut malformed = copy(&policy);
        malformed.providers.get_mut("op").unwrap().path = "/not-a-host-path".into();
        assert_eq!(
            code(&program, &malformed),
            "PROVIDER_BINDING",
            "path {adapter}"
        );
    }
}

/// S18, S19, S20: a `disclosure` member in any host adapter configuration is
/// `LABEL_REMOVED`, including on an adapter that never had the member, and
/// `navigation_guard` admits no configuration at all.
#[test]
fn a_disclosure_setting_is_label_removed_and_the_guard_admits_no_configuration() {
    for (operation, adapter, configuration) in services() {
        for disclosure in [
            "public_only",
            "private_to_url",
            "private_to_storage",
            "other",
        ] {
            let mut configuration = match &configuration {
                Value::Null => json!({}),
                other => other.clone(),
            };
            configuration["disclosure"] = json!(disclosure);
            let (program, policy) = service(&declared(operation), "op", adapter, configuration);
            let error = compile(&program, &policy).unwrap_err();
            assert_eq!(error.code, "LABEL_REMOVED", "{adapter} {disclosure}");
            assert!(error.message.contains("migrate-labels"), "{error}");
        }
    }
    // `external_open` and `preference_read` never had the member; neither did
    // the adapters below, which admit no configuration. An adapter whose
    // input carries an actor-local value is not reached with a configuration
    // (see `ABI_CASES`), so it is not listed here.
    for (source, name, adapter) in [
        (activation::SOURCE, "copy", "clipboard_write"),
        (activation::SOURCE, "print", "print_page"),
        (
            include_str!("../examples/uix-document-reader.wodget"),
            "reader",
            "document_reader",
        ),
    ] {
        let (program, policy) = service(
            source,
            name,
            adapter,
            json!({"disclosure":"private_to_url"}),
        );
        assert_eq!(code(&program, &policy), "LABEL_REMOVED", "{adapter}");
    }
    let guard = "capability op view(Guard)->GuardEvent;";
    for configuration in [
        json!({}),
        json!({"hosts":["example.invalid"]}),
        json!({"routes":{"Home":{"path":"/"}}}),
        json!("private_to_url"),
    ] {
        let (program, policy) = service(
            &declared(guard),
            "op",
            "navigation_guard",
            configuration.clone(),
        );
        assert_eq!(code(&program, &policy), "HOST_SCHEMA", "{configuration}");
    }
}

/// N7 (was `disabled_external_navigation_keeps_host_and_link_admission`).
#[test]
fn external_navigation_keeps_host_list_and_input_admission() {
    let source = r#"app "External" {layout workspace;record Empty {} capability open mutation(text)->Empty;
      actor main {uses open;state url:text="https://example.invalid/local";
        view{<a external:open={url}>Local synthetic link</a>}}
    }"#;
    let (mut program, mut policy) = service(
        source,
        "open",
        "external_open",
        json!({"hosts":["example.invalid"]}),
    );
    program.actors = parser::parse(source).unwrap().actors;
    compile(&program, &policy).unwrap();
    let hosts = |count: usize| {
        Value::Array(
            (0..count)
                .map(|index| json!(format!("host{index}.example.invalid")))
                .collect(),
        )
    };
    policy.providers.get_mut("open").unwrap().configuration = Some(json!({"hosts":hosts(32)}));
    compile(&program, &policy).expect("32 exact hosts are admitted");
    for hosts in [
        json!([]),
        hosts(33),
        json!(["https://example.invalid"]),
        json!(["*.example.invalid"]),
    ] {
        policy.providers.get_mut("open").unwrap().configuration = Some(json!({"hosts":hosts}));
        assert_eq!(code(&program, &policy), "HOST_SCHEMA", "{hosts}");
    }
    policy.providers.get_mut("open").unwrap().configuration = None;
    assert_eq!(code(&program, &policy), "HOST_SCHEMA", "no configuration");
    // The input must be text whatever reaches it.
    let (mut program, mut policy) = service(
        source,
        "open",
        "external_open",
        json!({"hosts":["example.invalid"]}),
    );
    program.operations[0].input = wodget::ast::Type::Number;
    policy.operations.get_mut("open").unwrap().input = wodget::ast::Type::Number;
    assert_eq!(code(&program, &policy), "HOST_SCHEMA", "non-text input");
}

/// N7 and A9 (was `disabled_preferences_and_routes_keep_configuration_validation`).
#[test]
fn preferences_and_routes_keep_configuration_validation() {
    let cases = [
        (
            "capability op mutation(text)->Saved;",
            "preference_write",
            json!({"namespace":"local","key":"theme","session":"local","version":1,"max_bytes":0}),
            "HOST_SCHEMA",
        ),
        (
            "capability op mutation(text)->Saved;",
            "preference_write",
            json!({"namespace":"local","key":"","session":"local","version":1,"max_bytes":1024}),
            "HOST_SCHEMA",
        ),
        (
            "capability op mutation(number)->Saved;",
            "preference_write",
            json!({"namespace":"local","key":"theme","session":"local","version":1,"max_bytes":1024}),
            "HOST_SCHEMA",
        ),
        (
            "capability op mutation(Route)->Location;",
            "history_push",
            json!({"routes":{"Home":{"path":"https://example.invalid"}}}),
            "ROUTE_SCHEMA",
        ),
        (
            "capability op mutation(Route)->Location;",
            "history_replace",
            json!({"routes":{"Home":{"path":"/enforcement.json"}}}),
            "ROUTE_SCHEMA",
        ),
    ];
    for (declaration, adapter, configuration, expected) in cases {
        let (program, policy) =
            service(&declared(declaration), "op", adapter, configuration.clone());
        assert_eq!(
            code(&program, &policy),
            expected,
            "{adapter} {configuration}"
        );
    }
    // The label-era artifact names stay reserved, and the evidence file that
    // replaced them is reserved too.
    for reserved in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
        "flow-contract.evidence.json",
    ] {
        for adapter in ["history_push", "history_replace"] {
            let (program, policy) = service(
                &declared("capability op mutation(Route)->Location;"),
                "op",
                adapter,
                json!({"routes":{"Home":{"path":format!("/{reserved}")}}}),
            );
            assert_eq!(
                code(&program, &policy),
                "ROUTE_SCHEMA",
                "{adapter} {reserved}"
            );
        }
    }
    let (program, policy) = service(
        &declared("capability op mutation(Route)->Location;"),
        "op",
        "history_push",
        json!({"routes":{"Home":{"path":"/flow-contract"}}}),
    );
    compile(&program, &policy).expect("an unreserved first segment is admitted");
}

/// One synthetic program in which the text typed at `note_text` reaches a
/// navigation guard, an external link, a route link and a preference write,
/// and the text typed at `other_text` reaches none of them.
const REACHES: &str = r#"app "Reaches" {layout workspace;
  record Empty {} record Saved {value:option<text>;}
  record Guard {dirty:bool;answer:number;allow:bool;} record GuardEvent {id:number;}
  record Id {id:text;} union Route {Home;Item(Id);} record Location {route:option<Route>;}
  capability guard view(Guard)->GuardEvent;
  capability open mutation(text)->Empty;
  capability go mutation(Route)->Location;
  capability remember mutation(text)->Saved;
  actor main {uses guard,open,go,remember;
    state note:text="";state other:text="";state seen:number=0;
    action blocked(e:GuardEvent){set seen=e.id;}
    action store(){await remember(note);}
    view{
      <input type="text" input="note_text" bind:value={note}>
      <input type="text" input="other_text" bind:value={other}>
      <host capability="guard" value={Guard{dirty:note!="",answer:0,allow:false}} on:event={blocked(event)}></host>
      <a external:open={note}>Open</a>
      <a route:go={Route::Item(Id{id:note})}>Go</a>
      <button on:click={store()}>Store</button>
      <p>{other}</p><p>{seen}</p>
    }
  }
}"#;

fn reaches() -> (Program, Policy) {
    reaches_from(REACHES)
}

fn reaches_from(source: &str) -> (Program, Policy) {
    let program = parser::parse(source).unwrap();
    let mut policy = uix_service_policy::schemas(&program);
    policy.actors.get_mut("main").unwrap().uses = program
        .operations
        .iter()
        .map(|operation| operation.name.clone())
        .collect();
    for operation in &program.operations {
        policy.operations.insert(
            operation.name.clone(),
            serde_json::from_value(json!({
                "kind":operation.kind,"input":operation.input,"output":operation.output,
                "binding":operation.name
            }))
            .unwrap(),
        );
        let binding = match operation.name.as_str() {
            "guard" => json!({"transport":"host","adapter":"navigation_guard"}),
            "open" => {
                json!({"transport":"host","adapter":"external_open","configuration":{"hosts":["example.invalid"]}})
            }
            "go" => {
                json!({"transport":"host","adapter":"history_push","configuration":{"routes":{"Home":{"path":"/"},"Item":{"path":"/items/:id"}}}})
            }
            _ => {
                json!({"transport":"host","adapter":"preference_write","configuration":preference()})
            }
        };
        policy.providers.insert(
            operation.name.clone(),
            serde_json::from_value(binding).unwrap(),
        );
    }
    (program, policy)
}

/// F22-F26 `removed-becomes-fixture` (was
/// `disabled_allows_private_guard_with_public_navigation_without_relabeling`):
/// the program the label system rejected for mixing a guard with navigation
/// compiles, and a contract states each rule the label used to imply. Each
/// sink is reached from the note by value; the other input reaches none. The
/// counter-cases replace the note's use at a sink by a constant, with both
/// inputs still named and bound. The guard decides whether a navigation is
/// published, and each navigation is also reported as reached by control
/// through the other navigation's destination: a constant link or route
/// destination leaves the note reaching that navigation by control, and both
/// navigation rules pass only when the guard and both destinations are
/// constant. This pins what the analysis reports.
#[test]
fn contract_rules_replace_the_guard_navigation_and_preference_label_vetoes() {
    let (program, policy) = reaches();
    compile(&program, &policy).expect("no contract: the services compile together");
    let sinks = [
        // F26: no host effect exists for a navigation guard (E13).
        (
            "guard",
            json!({"kind":"capability_argument","capability":"guard","field_path":[]}),
        ),
        // F22, F24.
        (
            "external",
            json!({"kind":"host_effect","effect":"external_open","field_path":[]}),
        ),
        // F22, F23.
        (
            "route",
            json!({"kind":"host_effect","effect":"route_publish","field_path":[]}),
        ),
        // F25.
        (
            "stored",
            json!({"kind":"host_effect","effect":"preference_store","field_path":[]}),
        ),
    ];
    let mut nodes = vec![
        json!({"id":"note","kind":"source","endpoint":{"kind":"user_input","input":"actor:main/note_text","field_path":[]}}),
        json!({"id":"other","kind":"source","endpoint":{"kind":"user_input","input":"actor:main/other_text","field_path":[]}}),
    ];
    let mut edges = Vec::new();
    for (id, endpoint) in &sinks {
        nodes.push(json!({"id":id,"kind":"sink","endpoint":endpoint}));
        for source in ["note", "other"] {
            edges.push(
                json!({"id":format!("{source}_{id}"),"from":source,"to":id,"label":"forbid"}),
            );
        }
    }
    let contract = Contract::from_boundary(Some(
        &json!({"schema_version":1,"nodes":nodes,"edges":edges}).to_string(),
    ))
    .unwrap_or_else(|error| panic!("{error:?}"));
    let run = |program: &Program, policy: &Policy| match check::check_profile_with_contract(
        program,
        policy,
        Profile::Uix1,
        ContractOptions::new(&contract),
    ) {
        Ok(checked) => (checked.flow_contract().clone(), None),
        Err(failure) => (
            *failure
                .report
                .expect("a contract failure carries its report"),
            Some(failure.diagnostic.code),
        ),
    };
    let rule = |report: &Report, rule: String| {
        let item = report
            .rules
            .iter()
            .find(|item| item.id == rule)
            .unwrap_or_else(|| panic!("no rule {rule}"));
        (item.status, item.dependency)
    };
    let violated = (RuleStatus::Violated, Some(DependencyKind::Value));
    let passed = (RuleStatus::Passed, None);
    let (report, code) = run(&program, &policy);
    assert_eq!(code.as_deref(), Some("FLOW_CONTRACT_VIOLATION"));
    for (id, _) in &sinks {
        assert_eq!(rule(&report, format!("note_{id}")), violated, "{id}");
        assert_eq!(rule(&report, format!("other_{id}")), passed, "{id}");
    }
    assert!(
        report
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == "FLOW_CONTRACT_VIOLATION"),
        "{:?}",
        report.diagnostics
    );
    // Counter-cases. Each row lists the uses of the note replaced by a
    // constant and the dependency then reported for the guard, external,
    // route and stored rules, in that order (`None` is `Passed`).
    const GUARD: (&str, &str) = ("dirty:note!=\"\"", "dirty:false");
    const EXTERNAL: (&str, &str) = (
        "external:open={note}",
        "external:open={\"https://example.invalid/\"}",
    );
    const ROUTE: (&str, &str) = ("Id{id:note}", "Id{id:\"synthetic\"}");
    const STORED: (&str, &str) = ("remember(note)", "remember(\"synthetic\")");
    let value = Some(DependencyKind::Value);
    let control = Some(DependencyKind::Control);
    for (edits, expected) in [
        (vec![GUARD], [None, value, value, value]),
        (vec![EXTERNAL], [value, control, value, value]),
        (vec![ROUTE], [value, value, control, value]),
        (vec![STORED], [value, value, value, None]),
        (vec![GUARD, EXTERNAL], [None, control, value, value]),
        (vec![GUARD, ROUTE], [None, value, control, value]),
        (vec![EXTERNAL, ROUTE], [value, control, control, value]),
        (vec![GUARD, EXTERNAL, ROUTE], [None, None, None, value]),
        (
            vec![GUARD, EXTERNAL, ROUTE, STORED],
            [None, None, None, None],
        ),
    ] {
        let mut source = REACHES.to_string();
        for (from, to) in &edits {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source = source.replace(from, to);
        }
        let (program, policy) = reaches_from(&source);
        compile(&program, &policy).unwrap_or_else(|error| panic!("{edits:?}: {error}"));
        let (report, _) = run(&program, &policy);
        for ((id, _), dependency) in sinks.iter().zip(expected) {
            let status = if dependency.is_some() {
                RuleStatus::Violated
            } else {
                RuleStatus::Passed
            };
            assert_eq!(
                rule(&report, format!("note_{id}")),
                (status, dependency),
                "{edits:?}: {id}"
            );
            assert_eq!(
                rule(&report, format!("other_{id}")),
                passed,
                "{edits:?}: {id}"
            );
        }
    }
}

/// Source, operation, adapter, and the code a binding that carries any
/// configuration is rejected with. A registered actor-local or editor input
/// port exists only for a binding without configuration, so type admission
/// rejects the configured editor and scroll bindings before the adapter's own
/// no-configuration check (`HOST_SCHEMA`) is reached.
const ABI_CASES: [(&str, &str, &str, &str); 7] = [
    (
        include_str!("../examples/uix-document-reader.wodget"),
        "reader",
        "document_reader",
        "HOST_SCHEMA",
    ),
    (
        include_str!("../examples/uix-document-editor.wodget"),
        "editor",
        "document_editor",
        "DOCUMENT_LOCAL_ONLY",
    ),
    (
        include_str!("../examples/uix-document-editor.wodget"),
        "command",
        "editor_command",
        "REFERENCE_LOCAL_ONLY",
    ),
    (
        include_str!("../examples/uix-document-editor.wodget"),
        "editor_state",
        "editor_state",
        "REFERENCE_LOCAL_ONLY",
    ),
    (
        scroll::SOURCE,
        "scroll",
        "scroll_to",
        "REFERENCE_LOCAL_ONLY",
    ),
    (activation::SOURCE, "copy", "clipboard_write", "HOST_SCHEMA"),
    (activation::SOURCE, "print", "print_page", "HOST_SCHEMA"),
];

/// N7, P20, F27-F30 (was `disabled_reader_editor_scroll_and_activation_keep_exact_abis`):
/// the adapters admit their ABI for every program, with no host contract
/// declaration, and another input shape is `HOST_SCHEMA` in every row. A
/// binding that carries configuration is rejected in every row, but only the
/// three `HOST_SCHEMA` rows (reader, clipboard, print) reach the adapter's own
/// no-configuration check. In the editor, command, editor-state and scroll
/// rows type admission rejects it first (`DOCUMENT_LOCAL_ONLY`,
/// `REFERENCE_LOCAL_ONLY`), so those four rows do not exercise the adapter's
/// check.
#[test]
fn reader_editor_scroll_and_activation_keep_exact_abis_without_a_host_contract() {
    for (source, name, adapter, configured_code) in ABI_CASES {
        let (program, policy) = service(source, name, adapter, Value::Null);
        assert!(program.host_contract.is_none(), "{adapter}");
        compile(&program, &policy).unwrap_or_else(|error| panic!("{adapter}: {error}"));
        let mut malformed = program.clone();
        malformed.operations[0].input = wodget::ast::Type::Bool;
        let mut changed = copy(&policy);
        changed.operations.get_mut(name).unwrap().input = wodget::ast::Type::Bool;
        assert_eq!(code(&malformed, &changed), "HOST_SCHEMA", "input {adapter}");
        for configuration in [json!({}), json!({"html":true})] {
            let mut configured = copy(&policy);
            configured.providers.get_mut(name).unwrap().configuration = Some(configuration);
            assert_eq!(
                code(&program, &configured),
                configured_code,
                "configuration {adapter}"
            );
        }
    }
}

/// F8 retired (was `disabled_radio_keeps_key_types_and_preserves_private_labels`):
/// an option read from any state may select a group. The key type check is
/// kept.
#[test]
fn radio_keeps_key_types_and_emits_no_label_or_flow_graph() {
    let source = r#"app "Radio" {layout workspace; actor main {
      state selection:option<text>=null;state secret:text="synthetic";
      view{<input type="radio" group="local" option={secret} bind:selected={selection}>}
    }}"#;
    let program = parser::parse(source).unwrap();
    let policy = uix_service_policy::schemas(&program);
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let out = web::emit(&checked);
    assert!(!out.files["ast.json"].contains("private"));
    assert!(!out.files["ast.json"].contains("\"label\""));
    for old in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!out.files.contains_key(old), "{old}");
    }
    // Enum keys are valid radio options, but cannot select an option<text> group.
    // A numeric option would instead fail the earlier attribute-type boundary.
    let wrong_type = parser::parse(
        &source
            .replace(
                "layout workspace;",
                "layout workspace;type Key=enum {values:[\"synthetic\"];};",
            )
            .replace("option={secret}", "option={Key::literal(\"synthetic\")}"),
    )
    .unwrap();
    assert_eq!(code(&wrong_type, &policy), "UIX_SELECTION");
}

/// F35 (was `disabled_does_not_suggest_private_password_labels_provide_enforcement`):
/// the warning described a classification that no longer exists.
#[test]
fn a_password_input_raises_no_password_public_warning() {
    let program = parser::parse(r#"app "Password" {layout workspace;actor main {state password:text="";view{<input type="password" bind:value={password}>}}}"#).unwrap();
    let policy = uix_service_policy::schemas(&program);
    let checked = check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    assert!(
        checked
            .warnings
            .iter()
            .all(|warning| warning.code != "UIX_PASSWORD_PUBLIC"),
        "{:?}",
        checked.warnings
    );
}

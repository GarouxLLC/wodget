//! IFC-FLOW2 and IFC-FLOW3 (LAB-041, LAB-042): a flow contract checked against a synthetic notes
//! program. Test evidence only: nothing here is a proof, and `checked` says
//! the contract's rules were checked, not that the program is safe.
use serde_json::{Value, json};
use wodget::{
    ast,
    check::{self, ContractFailure, ContractOptions, Policy},
    flow_contract::{
        Contract, ContractStatus, RuleStatus, UnresolvedReason,
        analysis::{Limits, Report},
        vocabulary::DependencyKind,
    },
    parser,
    web::profile::Profile,
};

#[cfg(feature = "release-evidence")]
#[path = "support/flow_evidence.rs"]
mod evidence;

#[path = "support/assets.rs"]
#[allow(dead_code)]
mod assets;

/// The notes program of `fixtures/flow-contract/resolution-cases.json`.
///
/// Stated differences: `note_editor` is a host view bound to the
/// `visibility` adapter, not `document_editor` (the cases that name it depend
/// only on its operation kind); that host view carries a second named site,
/// `actor:Editor/note_timer`; and the `style` input is bound and not named.
const NOTES: &str = r#"app "Notes" {layout workspace;
 type ClipboardText=text{max_utf8_bytes:400000;};
 type CopyStatus=enum{values:["copied"];};
 type ErrorCode=enum{values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
 type Retry=enum{values:["never","explicit","reconcile"];};
 type Message=text{max_utf8_bytes:512;};
 record Problem{code:ErrorCode;retry:Retry;message:Message;}
 record CopyInput{text:ClipboardText;}
 union CopyReply{Ok(CopyStatus);Error(Problem);}
 record Empty{}
 record Opened{}
 record Contact{email:text;}
 record Customer{name:text;notes:text;contact:option<Contact>;tags:list<text>;}
 record Prompt{text:text;style:text;}
 record Ticket{body:text;}
 record Reason{reason:text;}
 record Watch{enabled:bool;threshold:number;}
 record Visible{visible:bool;}
 data drafts{body:text="";}
 /*TOP*/
 capability read_customer query(Empty)->Customer;
 capability summarize mutation(Prompt)->text;
 capability ticket_feed stream(Empty)->Ticket;
 capability archive mutation(Reason)->text;
 capability open_help mutation(text)->Opened;
 capability copy_text mutation(CopyInput)->CopyReply;
 capability note_editor view(Watch)->Visible;
 capability save_draft writes drafts.body;
 actor Editor{reads drafts;uses read_customer,summarize,ticket_feed,open_help,copy_text,note_editor,save_draft;
  state note:text="";
  state style:text="plain";
  state summary:text="";
  state kept:text="";
  state clip:ClipboardText="Synthetic";
  state copied:text="";
  state ticks:number=0;
  resource customer:Customer=read_customer(Empty{});
  resource feed:Ticket=ticket_feed(Empty{});
  derive blank:Customer=Customer{name:"",notes:"",contact:null,tags:[]};
  action summarise(){let reply=await summarize(Prompt{text:note,style:style});set summary=reply;}
  action keep(){set kept=value_or(customer.data,blank).notes;}
  action save(){invoke save_draft(kept);}
  action help(){await open_help("https://example.test/help");}
  action done(result:outcome<CopyReply>){match(result){Returned(reply)=>{set copied="done";}Failed(error)=>{set copied="failed";}Unknown(error)=>{set copied="unknown";}Cancelled=>{set copied="cancelled";}}}
  action tick(e:Visible){set ticks=ticks+1;}
  /*ACTIONS*/
  view{
   <textarea input="note_body" bind:value={note}></textarea>
   <input type="text" bind:value={style}>
   <button on:click={summarise()}>Summarise</button>
   <button on:click={keep()}>Keep</button>
   <button on:click={save()}>Save</button>
   <button on:click={help()}>Help</button>
   <button activate:click={copy_text(CopyInput{text:clip})} on:activation={done(event)}>Copy</button>
   <host capability="note_editor" input="note_timer" value={Watch{enabled:true,threshold:0}} on:event={tick(event)}></host>
   <p>{summary}</p><p>{value_or(feed.data,Ticket{body:""}).body}</p>
   /*VIEW*/
  }
 }
 actor Reviewer{state comment:text="";view{<input type="text" bind:value={comment}><p>{comment}</p>}}
}"#;

fn policy(program: &ast::Program) -> Policy {
    let mut policy: Policy = serde_json::from_value(json!({
        "schema_version":3,
        "data":{"drafts":{"fields":{"body":"text"}}},
        "capabilities":{"save_draft":{"store":"drafts","field":"body"}},
        "actors":{}
    }))
    .unwrap();
    policy.scalars = program.scalars.clone();
    policy.records = program
        .records
        .iter()
        .map(|record| {
            (
                record.name.clone(),
                record
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    policy.unions = program
        .unions
        .iter()
        .map(|union| (union.name.clone(), union.variants.iter().cloned().collect()))
        .collect();
    for data in &program.data {
        policy
            .data
            .entry(data.name.clone())
            .or_insert_with(|| check::DataPolicy {
                fields: data
                    .fields
                    .iter()
                    .map(|field| (field.name.clone(), field.ty.clone()))
                    .collect(),
            });
    }
    for capability in &program.capabilities {
        policy
            .capabilities
            .entry(capability.name.clone())
            .or_insert_with(|| check::CapPolicy {
                store: capability.store.clone(),
                field: capability.field.clone(),
            });
    }
    for actor in &program.actors {
        policy.actors.insert(
            actor.name.clone(),
            serde_json::from_value(json!({"reads":actor.reads,"uses":actor.uses})).unwrap(),
        );
    }
    for operation in &program.operations {
        let name = operation.name.clone();
        policy.operations.insert(
            name.clone(),
            check::OperationPolicy {
                invalidates: operation.invalidates.clone(),
                kind: operation.kind,
                input: operation.input.clone(),
                output: operation.output.clone(),
                binding: name.clone(),
            },
        );
        let binding = match name.as_str() {
            "open_help" => {
                json!({"transport":"host","adapter":"external_open","configuration":{"hosts":["example.test"]}})
            }
            "copy_text" => json!({"transport":"host","adapter":"clipboard_write"}),
            "note_editor" => json!({"transport":"host","adapter":"visibility"}),
            "ticket_feed" | "search_feed" => {
                json!({"transport":"ndjson","path":format!("/demo-api/{name}")})
            }
            "pref_put" => preference("preference_write", "theme", None),
            "pref_get" => preference("preference_read", "theme", None),
            "pref_other" => preference("preference_read", "other", None),
            "shared_put" => preference("preference_write", "shared", Some("application")),
            "shared_get" => preference("preference_read", "shared", Some("application")),
            "rec_put" => preference("preference_write", "rec", None),
            "rec_get" => preference("preference_read", "rec", None),
            "route_go" => route("history_push"),
            "route_watch" => route("history_watch"),
            "leave_guard" => json!({"transport":"host","adapter":"navigation_guard"}),
            "hot_a" | "hot_b" => {
                json!({"transport":"host","adapter":"shortcut","configuration":{"key":"k","ctrl":true}})
            }
            "focus_input" => json!({"transport":"host","adapter":"focus"}),
            "scroll_view" => json!({"transport":"host","adapter":"scroll_to"}),
            other => json!({"transport":"json","path":format!("/demo-api/{other}")}),
        };
        policy
            .providers
            .insert(name, serde_json::from_value(binding).unwrap());
    }
    policy
}

fn preference(adapter: &str, key: &str, scope: Option<&str>) -> Value {
    let mut configuration =
        json!({"namespace":"synthetic","key":key,"session":"local","version":1,"max_bytes":1024});
    if let Some(scope) = scope {
        configuration["scope"] = json!(scope);
    }
    json!({"transport":"host","adapter":adapter,"configuration":configuration})
}

fn route(adapter: &str) -> Value {
    json!({"transport":"host","adapter":adapter,"configuration":{"routes":{"Home":{"path":"/"},"Item":{"path":"/items/:id"}}}})
}

fn input(id: &str, site: &str) -> Value {
    json!({"id":id,"kind":"source","endpoint":{"kind":"user_input","input":site,"field_path":[]}})
}
fn result(id: &str, capability: &str, port: Option<&str>, path: Value) -> Value {
    let mut endpoint =
        json!({"kind":"capability_result","capability":capability,"field_path":path});
    if let Some(port) = port {
        endpoint["port"] = json!(port);
    }
    json!({"id":id,"kind":"source","endpoint":endpoint})
}
fn argument(id: &str, capability: &str, path: Value) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"capability_argument","capability":capability,"field_path":path}})
}
fn effect(id: &str, effect: &str) -> Value {
    json!({"id":id,"kind":"sink","endpoint":{"kind":"host_effect","effect":effect,"field_path":[]}})
}
fn contract(nodes: Vec<Value>, edges: &[(&str, &str, &str)]) -> String {
    json!({
        "schema_version":1,
        "nodes":nodes,
        "edges":edges.iter().map(|(id,from,to)| json!({"id":id,"from":from,"to":to,"label":"forbid"})).collect::<Vec<_>>()
    })
    .to_string()
}

fn run_with(source: &str, contract: &str, limits: Limits) -> Result<Report, ContractFailure> {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    let policy = policy(&program);
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        ContractOptions {
            contract: &contract,
            limits,
        },
    )
    .map(|checked| checked.flow_contract().clone())
}

fn run(source: &str, contract: &str) -> Result<Report, ContractFailure> {
    run_with(source, contract, Limits::default())
}

fn notes(top: &str, actions: &str, view: &str) -> String {
    NOTES
        .replace("/*TOP*/", top)
        .replace("/*ACTIONS*/", actions)
        .replace("/*VIEW*/", view)
}

/// The report of a compilation that failed on a contract rule.
fn failed(source: &str, contract: &str) -> Report {
    let failure = run(source, contract).expect_err("the contract fails");
    *failure
        .report
        .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic))
}

fn status(report: &Report, rule: &str) -> RuleStatus {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .status
}

/// A compilation's contract report, whether or not a rule failed it.
fn report(source: &str, contract: &str) -> Report {
    match run(source, contract) {
        Ok(report) => report,
        Err(failure) => *failure
            .report
            .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic)),
    }
}

fn dependency(report: &Report, rule: &str) -> Option<DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}

fn codes(report: &Report) -> Vec<&str> {
    report
        .diagnostics
        .iter()
        .map(|item| item.code.as_str())
        .collect()
}

fn note() -> Value {
    input("note", "actor:Editor/note_body")
}
fn draft() -> Value {
    argument("draft", "save_draft", json!([]))
}
fn base() -> String {
    notes("", "", "")
}

#[test]
fn a_typed_value_reaching_one_argument_field_violates_only_that_field() {
    let report = failed(
        &base(),
        &contract(
            vec![
                note(),
                argument("p_text", "summarize", json!(["text"])),
                argument("p_style", "summarize", json!(["style"])),
                argument("p_all", "summarize", json!([])),
                draft(),
                effect("open", "external_open"),
            ],
            &[
                ("r1", "note", "p_text"),
                ("r2", "note", "p_style"),
                ("r3", "note", "p_all"),
                ("r4", "note", "draft"),
                ("r5", "note", "open"),
            ],
        ),
    );
    assert_eq!(report.status, None, "a failed compilation has no status");
    assert_eq!(status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    assert_eq!(dependency(&report, "r2"), None);
    assert_eq!(status(&report, "r3"), RuleStatus::Violated);
    assert_eq!(status(&report, "r4"), RuleStatus::Passed);
    assert_eq!(status(&report, "r5"), RuleStatus::Passed);
    assert_eq!(
        codes(&report),
        ["FLOW_CONTRACT_VIOLATION", "FLOW_CONTRACT_VIOLATION"]
    );
    let first = &report.diagnostics[0];
    assert!(first.message.contains("rule r1"), "{first}");
    assert!(first.message.contains("summarize"), "{first}");
    assert!(first.line > 1, "the violation is located at its sink");
    assert!(first.related.len() >= 2, "a witness path is reported");
    assert!(report.diagnostics[1].message.contains("rule r3"));
}

#[test]
fn no_contract_diagnostic_repeats_a_program_value() {
    let source = notes(
        "",
        r#"action open(){await open_help(note);}"#,
        r#"<button on:click={open()}>Open</button>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                input("title", "actor:Editor/title"),
                effect("open", "external_open"),
                argument("p_text", "summarize", json!(["text"])),
            ],
            &[
                ("r1", "note", "open"),
                ("r2", "note", "p_text"),
                ("r3", "title", "open"),
            ],
        ),
    );
    assert_eq!(report.diagnostics.len(), 3);
    for diagnostic in &report.diagnostics {
        let mut text = diagnostic.message.clone();
        for related in &diagnostic.related {
            text.push_str(&related.message);
        }
        for value in ["Synthetic", "plain", "example.test", "https:"] {
            assert!(!text.contains(value), "{text}");
        }
    }
}

#[test]
fn a_result_field_kept_in_state_is_followed_and_its_sibling_fields_are_not() {
    let nodes = || {
        vec![
            result("notes", "read_customer", None, json!(["notes"])),
            result("name", "read_customer", None, json!(["name"])),
            result(
                "tags",
                "read_customer",
                None,
                json!(["tags", {"each":true}]),
            ),
            result(
                "email",
                "read_customer",
                None,
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            result("whole", "read_customer", None, json!([])),
            result("fault", "read_customer", Some("error"), json!([])),
            draft(),
        ]
    };
    // `keep` stores `value_or(customer.data, blank).notes`; `save` writes it.
    let violated = failed(
        &base(),
        &contract(
            nodes(),
            &[("r1", "notes", "draft"), ("r2", "whole", "draft")],
        ),
    );
    assert_eq!(status(&violated, "r1"), RuleStatus::Violated);
    assert_eq!(dependency(&violated, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&violated, "r2"), RuleStatus::Violated);
    assert_eq!(
        violated.diagnostics[0].related.len(),
        3,
        "resource, state, write"
    );
    let independent = run(
        &base(),
        &contract(
            nodes(),
            &[
                ("r1", "name", "draft"),
                ("r2", "tags", "draft"),
                ("r3", "email", "draft"),
                ("r4", "fault", "draft"),
            ],
        ),
    )
    .expect("sibling fields of one record are independent");
    assert_eq!(independent.status, Some(ContractStatus::Checked));
    assert!(
        independent
            .rules
            .iter()
            .all(|rule| rule.status == RuleStatus::Passed)
    );
    assert!(independent.diagnostics.is_empty());
}

#[test]
fn a_branch_on_a_selected_value_is_a_control_dependency() {
    let source = notes(
        "",
        r#"action maybe(){if (note=="x"){invoke save_draft("fixed");}}"#,
        r#"<button on:click={maybe()}>Maybe</button>"#,
    );
    let report = failed(
        &source,
        &contract(vec![note(), draft()], &[("r1", "note", "draft")]),
    );
    assert_eq!(status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert!(report.diagnostics[0].message.contains("control dependency"));
}

#[test]
fn a_derived_value_carries_its_inputs() {
    let source = notes(
        "",
        r#"derive shout:text=note+"!";action loud(){invoke save_draft(shout);}"#,
        r#"<button on:click={loud()}>Loud</button>"#,
    );
    let report = failed(
        &source,
        &contract(vec![note(), draft()], &[("r1", "note", "draft")]),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

#[test]
fn a_host_view_site_covers_the_payload_its_view_delivers() {
    let timer = || input("timer", "actor:Editor/note_timer");
    let rules = [("r1", "timer", "draft")];
    let unused = run(&base(), &contract(vec![timer(), draft()], &rules)).unwrap();
    assert_eq!(status(&unused, "r1"), RuleStatus::Passed);
    let tick = "set ticks=ticks+1;";
    assert!(base().contains(tick));
    let branch = base().replace(tick, r#"if (e.visible){invoke save_draft("seen");}"#);
    let report = failed(&branch, &contract(vec![timer(), draft()], &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    let stored = base().replace(tick, "set kept=text(e.visible);");
    let report = failed(&stored, &contract(vec![timer(), draft()], &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

/// A site covers values, not the gesture: the handler of a pointer, key or
/// focus event that ignores its payload carries nothing from the site. This
/// is a stated limit. Other events are covered by
/// `what_an_element_holds_decides_whether_its_events_occur`.
#[test]
fn a_site_whose_handler_ignores_its_payload_carries_nothing() {
    let source = notes(
        "",
        "",
        r#"<button input="go" on:click={save()}>Go</button>"#,
    );
    let report = run(
        &source,
        &contract(
            vec![input("go", "actor:Editor/go"), draft()],
            &[("r1", "go", "draft")],
        ),
    )
    .unwrap();
    assert_eq!(status(&report, "r1"), RuleStatus::Passed);
    assert!(report.nodes.iter().all(|node| node.used));
}

const FIELD: &str = r#"component NoteField{prop value:text;event typed:text;view{<input type="text" input="body" value={value} on:input={typed(event.value)}>}}"#;

#[test]
fn a_component_site_is_followed_through_its_event_into_the_actor() {
    let source = notes(
        FIELD,
        r#"action take(value:text){invoke save_draft(value);}"#,
        r#"<NoteField value={kept} on:typed={take(event)}></NoteField>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                input("body", "component:NoteField/body"),
                input("as_actor", "actor:NoteField/body"),
                draft(),
                argument("p_text", "summarize", json!(["text"])),
            ],
            &[
                ("r1", "body", "draft"),
                ("r2", "body", "p_text"),
                ("r3", "as_actor", "draft"),
            ],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    // The owner kind is part of the name: an actor is never chosen for a
    // component of the same name.
    assert_eq!(status(&report, "r3"), RuleStatus::Unresolved);
}

#[test]
fn a_site_in_a_generic_component_is_followed() {
    let source = notes(
        r#"component Field<T:Value>{prop value:T;prop shown:text;event typed:text;view{<input type="text" input="body" value={shown} on:input={typed(event.value)}>}}"#,
        r#"action take(value:text){invoke save_draft(value);}"#,
        r#"<Field types={number} value={ticks} shown={kept} on:typed={take(event)}></Field>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![input("body", "component:Field/body"), draft()],
            &[("r1", "body", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

#[test]
fn a_site_in_a_component_the_program_never_shows_has_no_occurrence() {
    let report = run(
        &notes(FIELD, "", ""),
        &contract(
            vec![input("body", "component:NoteField/body"), draft()],
            &[("r1", "body", "draft")],
        ),
    )
    .unwrap();
    assert_eq!(status(&report, "r1"), RuleStatus::Passed);
    let node = report.nodes.iter().find(|node| node.id == "body").unwrap();
    assert_eq!((node.unresolved, node.used), (None, false));
}

#[test]
fn host_effects_are_reached_through_the_capabilities_bound_to_them() {
    let source = notes(
        "",
        r#"action open(){await open_help(note);}"#,
        r#"<button on:click={open()}>Open</button><input type="text" input="clip_text" bind:value={clip}>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                input("clip", "actor:Editor/clip_text"),
                effect("open", "external_open"),
                effect("clipboard", "clipboard_write"),
                argument("help", "open_help", json!([])),
                argument("copy", "copy_text", json!(["text"])),
            ],
            &[
                ("r1", "note", "open"),
                ("r2", "note", "help"),
                ("r3", "note", "clipboard"),
                ("r4", "clip", "clipboard"),
                ("r5", "clip", "copy"),
                ("r6", "clip", "open"),
            ],
        ),
    );
    for (rule, expected) in [
        ("r1", RuleStatus::Violated),
        ("r2", RuleStatus::Violated),
        ("r3", RuleStatus::Passed),
        ("r4", RuleStatus::Violated),
        ("r5", RuleStatus::Violated),
        ("r6", RuleStatus::Passed),
    ] {
        assert_eq!(status(&report, rule), expected, "{rule}");
    }
}

#[test]
fn a_stream_item_field_is_followed_and_its_other_ports_are_separate() {
    let source = notes(
        "",
        r#"action stash(){set kept=value_or(feed.data,Ticket{body:""}).body;}"#,
        r#"<button on:click={stash()}>Stash</button>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                result("item", "ticket_feed", Some("item"), json!(["body"])),
                result("fault", "ticket_feed", Some("error"), json!([])),
                result("end", "ticket_feed", Some("terminal"), json!([])),
                draft(),
            ],
            &[
                ("r1", "item", "draft"),
                ("r2", "fault", "draft"),
                ("r3", "end", "draft"),
            ],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    assert_eq!(status(&report, "r3"), RuleStatus::Passed);
}

#[test]
fn every_unresolved_node_is_reported_once_with_the_rules_that_use_it() {
    let report = failed(
        &base(),
        &contract(
            vec![
                input("title", "actor:Editor/title"),
                argument("typo", "summarise", json!(["text"])),
                argument("p_text", "summarize", json!(["text"])),
                note(),
            ],
            &[
                ("u3", "title", "typo"),
                ("u1", "title", "p_text"),
                ("u2", "note", "typo"),
                ("v1", "note", "p_text"),
            ],
        ),
    );
    assert_eq!(report.status, None);
    for rule in ["u1", "u2", "u3"] {
        assert_eq!(status(&report, rule), RuleStatus::Unresolved);
    }
    // A broken rule does not hide a violated one.
    assert_eq!(status(&report, "v1"), RuleStatus::Violated);
    let messages: Vec<_> = report
        .diagnostics
        .iter()
        .map(|item| (item.code.as_str(), item.message.as_str()))
        .collect();
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert_eq!(messages[0].0, "FLOW_CONTRACT_UNRESOLVED");
    assert!(
        messages[0].1.contains("node title") && messages[0].1.contains("u1, u3"),
        "{messages:?}"
    );
    assert_eq!(messages[1].0, "FLOW_CONTRACT_UNRESOLVED");
    assert!(
        messages[1].1.contains("node typo") && messages[1].1.contains("u2, u3"),
        "{messages:?}"
    );
    assert_eq!(messages[2].0, "FLOW_CONTRACT_VIOLATION");
    let unresolved = |id: &str| {
        report
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap()
            .unresolved
    };
    assert_eq!(unresolved("title"), Some(UnresolvedReason::UnknownInput));
    assert_eq!(
        unresolved("typo"),
        Some(UnresolvedReason::UnknownCapability)
    );
    assert_eq!(unresolved("note"), None);
}

/// Each IFC-FLOW2 case frozen in `resolution-cases.json`, run against the
/// notes program and compared with the frozen expectation.
#[test]
fn frozen_resolution_cases_hold() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../fixtures/flow-contract/resolution-cases.json"
    ))
    .unwrap();
    let sink = || argument("p_style", "summarize", json!(["style"]));
    let customer = |path: Value| result("n", "read_customer", None, path);
    // The node under test is `n`; `true` when it is the rule's source.
    let subject = |id: &str| -> Option<(String, Value, bool)> {
        Some(match id {
            "resolve.unknown_input" => (base(), input("n", "actor:Editor/title"), true),
            "resolve.unnamed_input_not_selectable" => {
                (base(), input("n", "actor:Reviewer/comment"), true)
            }
            "resolve.unknown_capability" => {
                (base(), argument("n", "summarise", json!(["text"])), false)
            }
            "resolve.renamed_capability" => (
                base().replace("read_customer", "load_customer"),
                customer(json!(["notes"])),
                true,
            ),
            "resolve.result_on_stream" => {
                (base(), result("n", "ticket_feed", None, json!([])), true)
            }
            "resolve.item_on_query" => (
                base(),
                result("n", "read_customer", Some("item"), json!([])),
                true,
            ),
            "resolve.result_on_store_write" => {
                (base(), result("n", "save_draft", None, json!([])), true)
            }
            "resolve.error_on_view" => (
                base(),
                result("n", "note_editor", Some("error"), json!([])),
                true,
            ),
            "resolve.unknown_field" => (base(), customer(json!(["phone"])), true),
            "resolve.not_a_list" => (base(), customer(json!(["notes", {"each":true}])), true),
            "resolve.unknown_variant" => (
                base(),
                customer(json!(["contact", {"variant":"none"}])),
                true,
            ),
            "resolve.path_not_traversable" => (base(), customer(json!(["name", "first"])), true),
            "resolve.each_over_list" => (base(), customer(json!(["tags", {"each":true}])), true),
            "resolve.unused_capability" => {
                (base(), argument("n", "archive", json!(["reason"])), false)
            }
            "resolve.unused_host_effect" => (base(), effect("n", "route_publish"), false),
            _ => return None,
        })
    };
    let mut seen = 0;
    for case in fixture["cases"].as_array().unwrap() {
        if case["stage"] != "IFC-FLOW2" {
            continue;
        }
        seen += 1;
        let id = case["id"].as_str().unwrap();
        let expect = &case["expect"];
        let report = match id {
            "status.nodes_without_edges" => run(
                &base(),
                &contract(vec![note(), argument("typo", "summarise", json!([]))], &[]),
            )
            .unwrap(),
            "status.omitted_contract" => {
                let program = parser::parse(&base()).unwrap();
                let policy = policy(&program);
                assert!(Contract::from_boundary(None).unwrap().edges().is_empty());
                check::check_profile(&program, &policy, Profile::Uix1)
                    .unwrap()
                    .flow_contract()
                    .clone()
            }
            _ => {
                let (source, node, is_source) =
                    subject(id).unwrap_or_else(|| panic!("no test for frozen case {id}"));
                let (nodes, edge) = if is_source {
                    (vec![node, sink()], ("rule", "n", "p_style"))
                } else {
                    (vec![node, note()], ("rule", "note", "n"))
                };
                report(&source, &contract(nodes, &[edge]))
            }
        };
        assert_eq!(
            report.status.map(ContractStatus::name),
            expect.get("contract_status").and_then(Value::as_str),
            "{id}"
        );
        if id.starts_with("status.") {
            assert!(report.rules.is_empty(), "{id}");
            assert!(report.diagnostics.is_empty(), "{id}");
            continue;
        }
        let node = report.nodes.iter().find(|node| node.id == "n").unwrap();
        assert_eq!(
            status(&report, "rule").name(),
            expect["rule_status"].as_str().unwrap(),
            "{id}"
        );
        assert_eq!(
            node.unresolved.map(UnresolvedReason::name),
            expect.get("reason").and_then(Value::as_str),
            "{id}"
        );
        if let Some(used) = expect.get("used") {
            assert_eq!(Some(node.used), used.as_bool(), "{id}");
        }
        match expect.get("code").and_then(Value::as_str) {
            Some(code) => assert_eq!(codes(&report), [code], "{id}"),
            None => assert!(report.diagnostics.is_empty(), "{id}"),
        }
    }
    assert_eq!(seen, 17, "every frozen IFC-FLOW2 case is run");
}

#[test]
fn the_result_is_a_function_of_the_program_and_each_rule() {
    let nodes = || {
        vec![
            note(),
            result("notes", "read_customer", None, json!(["notes"])),
            draft(),
            argument("p_text", "summarize", json!(["text"])),
            argument("typo", "summarise", json!([])),
        ]
    };
    let all = [
        ("b", "note", "p_text"),
        ("a", "notes", "draft"),
        ("c", "note", "draft"),
        ("d", "notes", "typo"),
    ];
    let whole = report(&base(), &contract(nodes(), &all));
    assert_eq!(
        whole,
        report(&base(), &contract(nodes(), &all)),
        "deterministic"
    );
    // Diagnostics are ordered by rule ID, not by the order rules are written.
    let rules: Vec<_> = whole
        .diagnostics
        .iter()
        .map(|item| {
            ["rule a ", "rule b ", "used by d"]
                .into_iter()
                .find(|rule| item.message.contains(rule))
                .unwrap_or("?")
        })
        .collect();
    assert_eq!(
        rules,
        ["rule a ", "rule b ", "used by d"],
        "{:?}",
        whole.diagnostics
    );
    // Locality: a rule checked alone has the status it has among the others.
    for rule in all {
        let alone = report(&base(), &contract(nodes(), &[rule]));
        assert_eq!(status(&alone, rule.0), status(&whole, rule.0), "{}", rule.0);
        assert_eq!(dependency(&alone, rule.0), dependency(&whole, rule.0));
    }
}

#[test]
fn exhaustion_is_incomplete_and_reports_no_partial_result() {
    let text = contract(vec![note(), draft()], &[("r1", "note", "draft")]);
    let reaches = contract(
        vec![note(), argument("p_text", "summarize", json!(["text"]))],
        &[("r1", "note", "p_text")],
    );
    let one_edge = Limits {
        graph_edges: 1,
        ..Limits::default()
    };
    let one_step = Limits {
        solve_steps: 1,
        ..Limits::default()
    };
    for (text, limits) in [(&text, one_edge), (&reaches, one_step)] {
        let failure = run_with(&base(), text, limits).err().unwrap();
        assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
        assert!(failure.report.is_none(), "no rule status is reported");
        assert!(failure.diagnostic.message.contains("no result is reported"));
    }
    // The first rule passes under the default limits and the second is
    // violated, so neither result above is a truncated pass or a lost
    // violation.
    let passed = run(&base(), &text).unwrap();
    assert_eq!(passed.status, Some(ContractStatus::Checked));
    assert_eq!(
        status(&failed(&base(), &reaches), "r1"),
        RuleStatus::Violated
    );
    // The first rule needs no propagation at all: nothing the note reaches
    // can reach the draft, so no edge out of it is followed and a budget of
    // one step is enough. That is a complete answer, not a truncated one.
    assert_eq!(passed.work.applications, 0);
    assert_eq!(
        run_with(&base(), &text, one_step).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

#[test]
fn other_checks_fail_for_their_own_reason_before_the_contract_is_read() {
    let text = contract(
        vec![note(), argument("p_text", "summarize", json!(["text"]))],
        &[("r1", "note", "p_text")],
    );
    for (source, code) in [
        (
            base().replace("note_editor,save_draft;", "note_editor;"),
            "CAP_DENIED",
        ),
        (notes("", "action bad(){set ticks=note;}", ""), "TYPE"),
        (
            base().replace("actor Reviewer", "actor Editor"),
            "DUPLICATE",
        ),
        (
            notes(
                "component Spare{view{<p>x</p>}} component Spare{view{<p>y</p>}}",
                "",
                "",
            ),
            "COMPONENT",
        ),
    ] {
        let program = parser::parse(&source).unwrap();
        let policy = policy(&program);
        let without = check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap();
        assert_eq!(without.code, code);
        let with = run(&source, &text).err().unwrap();
        assert_eq!(
            with.diagnostic, without,
            "the violated rule is not reported instead"
        );
        assert!(with.report.is_none());
    }
}

#[test]
fn input_site_names_are_validated_in_every_compilation() {
    for (top, view, message) in [
        (
            "",
            r#"<input type="text" input={style} bind:value={style}>"#,
            "static literal",
        ),
        (
            "",
            r#"<input type="text" input="Bad" bind:value={style}>"#,
            "lowercase letter",
        ),
        (
            "",
            r#"<input type="text" input="note_body" bind:value={style}>"#,
            "unique within",
        ),
        (
            "",
            r#"<p input="para">x</p>"#,
            "native control with a binding",
        ),
        (
            "component Spare{view{<p>x</p>}}",
            r#"<Spare input="x"></Spare>"#,
            "native control with a binding",
        ),
        (
            "",
            r#"<input type="text" input="one" input="two" bind:value={style}>"#,
            "at most one input site",
        ),
        (
            r#"component Spare{view{<slot input="x"></slot>}}"#,
            r#"<Spare></Spare>"#,
            "native control with a binding",
        ),
    ] {
        let source = notes(top, "", view);
        let program = parser::parse(&source).unwrap();
        let policy = policy(&program);
        // No contract is supplied: the name is checked regardless.
        let error = check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap();
        assert_eq!(error.code, "INPUT_SITE", "{error}");
        assert!(error.message.contains(message), "{error}");
        assert!(error.line > 1, "the error is located at the attribute");
    }
}

#[test]
fn naming_a_site_changes_nothing_that_is_emitted() {
    let named = base();
    let mut unnamed = named.clone();
    for attribute in [r#"input="note_body""#, r#"input="note_timer""#] {
        assert!(unnamed.contains(attribute));
        // Same length, so that every source position is unchanged.
        unnamed = unnamed.replace(attribute, &" ".repeat(attribute.len()));
    }
    let emit = |source: &str| {
        let program = parser::parse(source).unwrap();
        let policy = policy(&program);
        let sources = std::collections::BTreeMap::from([("app.ifc".to_owned(), source.to_owned())]);
        let files = wodget::modules::link("app.ifc", &sources)
            .unwrap()
            .compile_profile(&policy, false, Profile::Uix1)
            .unwrap_or_else(|error| panic!("{error}"))
            .files;
        // The two sources differ as text, so the recorded hash of the source
        // text differs. Nothing else may.
        let ast: Value = serde_json::from_str(&files["ast.json"]).unwrap();
        let hash = ast["sources"]["0"]["sha256"].as_str().unwrap().to_owned();
        assert_eq!(hash.len(), 64);
        files
            .into_iter()
            .map(|(name, content)| (name, content.replace(&hash, "SOURCE_TEXT_HASH")))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let (named, unnamed) = (emit(&named), emit(&unnamed));
    assert!(!named.is_empty());
    assert_eq!(
        named.keys().collect::<Vec<_>>(),
        unnamed.keys().collect::<Vec<_>>()
    );
    for (name, content) in &named {
        assert!(!content.contains("note_body"), "{name} holds a site name");
        assert!(!content.contains("note_timer"), "{name} holds a site name");
        assert!(content == &unnamed[name], "{name} differs");
    }
}

#[test]
fn the_cli_checks_a_contract_and_reads_one_only_for_check() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!(
        "ifc-flow-contract-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let source = base();
    let program = parser::parse(&source).unwrap();
    fs::write(root.join("app.ifc"), &source).unwrap();
    fs::write(
        root.join("policy.json"),
        serde_json::to_vec(&policy(&program)).unwrap(),
    )
    .unwrap();
    let nodes = || {
        vec![
            note(),
            argument("p_text", "summarize", json!(["text"])),
            draft(),
        ]
    };
    fs::write(
        root.join("pass.json"),
        contract(nodes(), &[("r1", "note", "draft")]),
    )
    .unwrap();
    fs::write(
        root.join("fail.json"),
        contract(nodes(), &[("r1", "note", "p_text")]),
    )
    .unwrap();
    fs::write(
        root.join("bad.json"),
        contract(nodes(), &[("r1", "note", "draft")]).replacen('{', r#"{"extra":1,"#, 1),
    )
    .unwrap();
    let invoke = |flags: &[String], command: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .arg("--target-profile=web-uix-1")
            .args(flags)
            .arg(command)
            .arg(root.join("app.ifc"))
            .arg(root.join("policy.json"))
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let flag = |name: &str| format!("--flow-contract={}", root.join(name).display());
    let (ok, out, err) = invoke(&[flag("pass.json")], "check");
    assert!(ok, "{err}");
    assert!(out.contains("; flow contract "), "{out}");
    assert!(out.contains(": checked (1 rules)"), "{out}");
    assert!(
        out.lines()
            .any(|line| line.starts_with("Admitted program; flow contract ")
                && line.ends_with(": checked (1 rules).")),
        "{out}"
    );
    let (ok, out, err) = invoke(&[flag("fail.json")], "check");
    assert!(!ok && !out.contains("Admitted"), "{out}");
    assert!(err.contains("FLOW_CONTRACT_VIOLATION"), "{err}");
    assert!(err.contains("rule r1: violated"), "{err}");
    let (ok, out, err) = invoke(&[flag("bad.json")], "check");
    assert!(!ok && !out.contains("Admitted"), "{out}");
    assert!(err.contains("FLOW_CONTRACT_"), "{err}");
    let (ok, out, err) = invoke(&[flag("pass.json"), flag("pass.json")], "check");
    assert!(!ok && !out.contains("Admitted"), "{out}");
    assert!(err.contains("at most once"), "{err}");
    // No other command accepts a contract and then leaves it unchecked.
    let (ok, _, err) = invoke(&[flag("pass.json")], "ir");
    assert!(!ok);
    assert!(err.contains("applies only to check"), "{err}");
    // M5, M7: without a contract the status line names the empty contract and
    // says that no rule was checked.
    let (ok, out, err) = invoke(&[], "check");
    assert!(ok, "{err}");
    assert!(out.contains(": not_requested (0 rules)"), "{out}");
    assert!(out.contains("No flow rule was checked"), "{out}");
    assert!(!out.contains("flow enforcement"), "{out}");
    fs::remove_dir_all(&root).unwrap();
}

const TAKE: &str = r#"action take(value:text){invoke save_draft(value);}"#;

#[test]
fn a_list_element_is_followed_through_a_view_loop_and_its_sibling_field_is_not() {
    let source = notes(
        "",
        TAKE,
        r#"{#each value_or(customer.data,blank).tags as tag key tag}<button on:click={take(tag)}>{tag}</button>{/each}"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                result(
                    "tags",
                    "read_customer",
                    None,
                    json!(["tags", {"each":true}]),
                ),
                result("name", "read_customer", None, json!(["name"])),
                draft(),
            ],
            &[("r1", "tags", "draft"), ("r2", "name", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
}

#[test]
fn an_awaited_result_is_a_value_and_its_error_decides_what_follows() {
    let source = notes(
        "",
        r#"action ask(){let reply=await summarize(Prompt{text:"a",style:"b"});set kept=reply;}"#,
        r#"<button on:click={ask()}>Ask</button>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                result("reply", "summarize", None, json!([])),
                result("fault", "summarize", Some("error"), json!([])),
                draft(),
            ],
            &[("r1", "reply", "draft"), ("r2", "fault", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    // Whether the statement after the await runs depends on the failure.
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));
}

#[test]
fn a_value_passed_through_a_slot_is_followed() {
    let source = notes(
        r#"component Show<T:Value>{prop value:T;slot item(value:T);view{<slot name="item" value={value}></slot>}}"#,
        TAKE,
        r#"<Show types={text} value={note}><fill name="item" let:value="v"><button on:click={take(v)}>{v}</button></fill></Show>"#,
    );
    let report = failed(
        &source,
        &contract(vec![note(), draft()], &[("r1", "note", "draft")]),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

/// A control that is shown only for some values of a selected source runs its
/// handler under that source's control.
#[test]
fn a_conditionally_shown_control_depends_on_its_condition() {
    let source = notes(
        "",
        "",
        r#"{#if note=="x"}<button on:click={save()}>Save it</button>{/if}"#,
    );
    let report = failed(
        &source,
        &contract(vec![note(), draft()], &[("r1", "note", "draft")]),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
}

#[test]
fn deciding_a_cancellation_or_a_refresh_reaches_the_request_and_its_arrivals() {
    for statement in ["cancel customer;", "refresh customer;"] {
        let source = notes(
            "",
            &format!(r#"action again(){{if (note=="x"){{{statement}}}}}"#),
            r#"<button on:click={again()}>Again</button>"#,
        );
        let report = failed(
            &source,
            &contract(
                vec![
                    note(),
                    draft(),
                    argument("query", "read_customer", json!([])),
                ],
                &[("r1", "note", "draft"), ("r2", "note", "query")],
            ),
        );
        // `keep` and `save` carry the customer arrival into the draft.
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{statement}"
        );
        assert_eq!(
            dependency(&report, "r2"),
            Some(DependencyKind::Control),
            "{statement}"
        );
    }
}

#[test]
fn a_site_in_slot_content_or_a_loop_belongs_to_the_actor_that_wrote_it() {
    let field =
        r#"<input type="text" input="typed_here" value={kept} on:input={take(event.value)}>"#;
    let text = contract(
        vec![input("site", "actor:Editor/typed_here"), draft()],
        &[("r1", "site", "draft")],
    );
    let rendered = notes(
        r#"component Frame{slot body();view{<slot name="body"></slot>}}"#,
        TAKE,
        &format!(r#"<Frame><fill name="body">{field}</fill></Frame>"#),
    );
    assert_eq!(
        dependency(&failed(&rendered, &text), "r1"),
        Some(DependencyKind::Value)
    );
    let looped = notes(
        "",
        TAKE,
        &format!("{{#each value_or(customer.data,blank).tags as tag key tag}}{field}{{/each}}"),
    );
    assert_eq!(
        dependency(&failed(&looped, &text), "r1"),
        Some(DependencyKind::Value)
    );
}

/// A named site the analysis cannot find in a view the program shows fails the
/// rule as unsupported. Here the component never renders the slot; the rule is
/// not passed on that ground. This is a stated precision limit.
#[test]
fn a_site_the_walk_does_not_find_is_unsupported_and_never_passed() {
    let source = notes(
        r#"component Frame{slot body();view{<p>none</p>}}"#,
        TAKE,
        r#"<Frame><fill name="body"><input type="text" input="typed_here" value={kept} on:input={take(event.value)}></fill></Frame>"#,
    );
    let text = contract(
        vec![
            input("site", "actor:Editor/typed_here"),
            note(),
            draft(),
            argument("p_text", "summarize", json!(["text"])),
        ],
        &[("r1", "site", "draft"), ("r2", "note", "draft")],
    );
    let failure = run(&source, &text).expect_err("the compilation fails");
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_UNSUPPORTED");
    let report = *failure.report.unwrap();
    assert_eq!(report.status, None);
    assert_eq!(status(&report, "r1"), RuleStatus::Unsupported);
    assert_eq!(dependency(&report, "r1"), None);
    // Locality: the other rule keeps its own result.
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    assert_eq!(codes(&report), ["FLOW_CONTRACT_UNSUPPORTED"]);
    let diagnostic = &report.diagnostics[0];
    assert!(diagnostic.message.contains("rule r1"), "{diagnostic}");
    assert!(diagnostic.line > 1, "located at the site");
}

#[test]
fn a_site_reachable_only_through_an_unshown_component_has_no_occurrence() {
    let outer = r#"component Outer{event typed:text;view{<NoteField value="" on:typed={typed(event)}></NoteField>}}"#;
    let report = run(
        &notes(&format!("{FIELD} {outer}"), "", ""),
        &contract(
            vec![input("body", "component:NoteField/body"), draft()],
            &[("r1", "body", "draft")],
        ),
    )
    .unwrap();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    let node = report.nodes.iter().find(|node| node.id == "body").unwrap();
    assert_eq!((node.unresolved, node.used), (None, false));
}

const CLERK: &str = r#" actor Clerk{reads drafts;uses archive;
  state why:text="";
  action file(){await archive(Reason{reason:why});}
  action post(){await archive(Reason{reason:drafts.body});}
  view{<input type="text" input="why" bind:value={why}><button on:click={file()}>File</button><button on:click={post()}>Post</button>}}
 actor Reviewer{"#;

fn with_clerk(source: &str) -> String {
    assert!(source.contains(" actor Reviewer{"));
    source.replace(" actor Reviewer{", CLERK)
}

/// What one actor writes to a shared store is what another actor reads from
/// it, with the field kept.
#[test]
fn a_store_write_is_followed_into_the_actor_that_reads_the_store() {
    let report = failed(
        &with_clerk(&base()),
        &contract(
            vec![
                result("notes", "read_customer", None, json!(["notes"])),
                result("name", "read_customer", None, json!(["name"])),
                argument("reason", "archive", json!(["reason"])),
            ],
            &[("r1", "notes", "reason"), ("r2", "name", "reason")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
}

/// A mutation declared to invalidate a query decides, by how it completes,
/// whether every actor holding that query requests it again.
#[test]
fn a_declared_invalidation_is_a_control_dependency_of_the_query_request() {
    let nodes = || {
        vec![
            result("filed", "archive", None, json!([])),
            input("why", "actor:Clerk/why"),
            argument("query", "read_customer", json!([])),
        ]
    };
    let rules = [("r1", "filed", "query"), ("r2", "why", "query")];
    let plain = with_clerk(&base());
    let report = run(&plain, &contract(nodes(), &rules)).unwrap();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    let declared = "capability archive mutation(Reason)->text;";
    assert!(plain.contains(declared));
    let invalidating = plain.replace(
        declared,
        "capability archive mutation(Reason)->text invalidates read_customer;",
    );
    let report = failed(&invalidating, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));
}

const LOG: &str = "capability log mutation(Message)->text;";
const MATCHED: &str =
    r#"match(reply){Ok(s)=>{set copied="done";}Error(p)=>{await log(p.message);}}"#;

fn outcome_contract() -> String {
    contract(
        vec![
            result(
                "message",
                "copy_text",
                None,
                json!([{"variant":"Error"},"message"]),
            ),
            result(
                "code",
                "copy_text",
                None,
                json!([{"variant":"Error"},"code"]),
            ),
            result("whole", "copy_text", None, json!([])),
            result("fault", "copy_text", Some("error"), json!([])),
            argument("log", "log", json!([])),
        ],
        &[
            ("r1", "message", "log"),
            ("r2", "code", "log"),
            ("r3", "whole", "log"),
            ("r4", "fault", "log"),
        ],
    )
}

fn assert_outcome(source: &str) {
    let report = failed(source, &outcome_contract());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    assert_eq!(dependency(&report, "r3"), Some(DependencyKind::Value));
    // Which arm runs is decided by every arrival of the call.
    assert_eq!(dependency(&report, "r4"), Some(DependencyKind::Control));
}

/// The handler of an activation receives the settled call as `outcome<T>`:
/// the result is under `Returned`, with its fields kept.
#[test]
fn an_activation_handler_receives_the_call_as_an_outcome() {
    let arm = r#"Returned(reply)=>{set copied="done";}"#;
    let source = notes(LOG, "", "");
    assert!(source.contains(arm));
    let source = source
        .replace(arm, &format!("Returned(reply)=>{{{MATCHED}}}"))
        .replace("uses read_customer,", "uses log,read_customer,");
    assert_outcome(&source);
}

#[test]
fn a_settled_await_yields_the_call_as_an_outcome() {
    let action = format!(
        r#"action direct(){{await settled r=copy_text(CopyInput{{text:clip}});match(r){{Returned(reply)=>{{{MATCHED}}}Failed(error)=>{{set copied="failed";}}Unknown(error)=>{{set copied="unknown";}}Cancelled=>{{set copied="cancelled";}}}}}}"#
    );
    let source = notes(
        LOG,
        &action,
        r#"<button on:click={direct()}>Direct</button>"#,
    )
    .replace("uses read_customer,", "uses log,read_customer,");
    assert_outcome(&source);
}

/// What one iteration awaits decides whether the next iteration runs, and so
/// reaches a statement written before the await.
#[test]
fn what_an_iteration_awaits_decides_the_next_iteration() {
    let nodes = || {
        vec![
            result("reply", "summarize", None, json!([])),
            result("fault", "summarize", Some("error"), json!([])),
            draft(),
        ]
    };
    let rules = [("r1", "reply", "draft"), ("r2", "fault", "draft")];
    let view = r#"<button on:click={each_tag()}>Each</button>"#;
    let straight = notes(
        "",
        r#"action each_tag(){invoke save_draft("x");let r=await summarize(Prompt{text:"a",style:"b"});}"#,
        view,
    );
    let report = run(&straight, &contract(nodes(), &rules)).unwrap();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    let looped = notes(
        "",
        r#"action each_tag(){for t in value_or(customer.data,blank).tags limit 5{invoke save_draft("x");let r=await summarize(Prompt{text:"a",style:"b"});}}"#,
        view,
    );
    let report = failed(&looped, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));
}

/// A bound control can hold only what it offers, and changes only while its
/// attributes let it: both are dependencies of the bound state.
#[test]
fn a_bound_control_carries_what_it_offers_and_what_enables_it() {
    let nodes = || {
        vec![
            result(
                "tags",
                "read_customer",
                None,
                json!(["tags", {"each":true}]),
            ),
            result("name", "read_customer", None, json!(["name"])),
            draft(),
        ]
    };
    let rules = [("r1", "tags", "draft"), ("r2", "name", "draft")];
    let offered = notes(
        "",
        "",
        "<select bind:value={kept}>{#each value_or(customer.data,blank).tags as t key t}<option value={t}>{t}</option>{/each}</select>",
    );
    let report = failed(&offered, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    let enabled = notes(
        "",
        "",
        r#"<input type="text" bind:value={kept} disabled={value_or(customer.data,blank).name=="x"}>"#,
    );
    let report = failed(&enabled, &contract(nodes(), &rules));
    assert_eq!(status(&report, "r1"), RuleStatus::Passed);
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));
}

/// A generic component is identified by its declaration: instantiating one
/// generic component does not make another one shown.
#[test]
fn a_generic_component_no_actor_instantiates_has_no_occurrence() {
    let generic = |name: &str| {
        format!(
            r#"component {name}<T:Value>{{prop value:T;prop shown:text;event typed:text;view{{<input type="text" input="body" value={{shown}} on:input={{typed(event.value)}}>}}}}"#
        )
    };
    let source = notes(
        &format!("{} {}", generic("Field"), generic("Spare")),
        TAKE,
        r#"<Field types={number} value={ticks} shown={kept} on:typed={take(event)}></Field>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                input("body", "component:Field/body"),
                input("spare", "component:Spare/body"),
                draft(),
            ],
            &[("r1", "body", "draft"), ("r2", "spare", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    let used = |id: &str| {
        let node = report.nodes.iter().find(|node| node.id == id).unwrap();
        (node.unresolved, node.used)
    };
    assert_eq!(used("body"), (None, true));
    assert_eq!(used("spare"), (None, false));
}

/// The error and terminal ports of a stream reach what reads the resource's
/// status, and do not reach its data.
#[test]
fn a_stream_error_and_terminal_arrival_reach_the_resource_status() {
    let nodes = || {
        vec![
            result("fault", "ticket_feed", Some("error"), json!([])),
            result("end", "ticket_feed", Some("terminal"), json!([])),
            result("item", "ticket_feed", Some("item"), json!(["body"])),
            draft(),
        ]
    };
    let rules = [
        ("r1", "fault", "draft"),
        ("r2", "end", "draft"),
        ("r3", "item", "draft"),
    ];
    let branch = notes(
        "",
        r#"action flag(){if(has_value(feed.error)){invoke save_draft("x");}}"#,
        r#"<button on:click={flag()}>Flag</button>"#,
    );
    let report = failed(&branch, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));
    let stored = notes(
        "",
        r#"action flag(){invoke save_draft(value_or(feed.error,"none"));}"#,
        r#"<button on:click={flag()}>Flag</button>"#,
    );
    let report = failed(&stored, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

/// Spec section 8: a present contract with no rule is the omitted contract.
#[test]
fn an_explicit_empty_contract_is_the_omitted_contract() {
    let program = parser::parse(&base()).unwrap();
    let policy = policy(&program);
    let omitted = check::check_profile(&program, &policy, Profile::Uix1)
        .unwrap_or_else(|error| panic!("{error}"))
        .flow_contract()
        .clone();
    assert_eq!(omitted.status, Some(ContractStatus::NotRequested));
    for text in [
        contract(vec![], &[]),
        // Nodes and no rule: nothing is resolved, even a name with a typo.
        contract(vec![argument("typo", "summarise", json!([]))], &[]),
    ] {
        assert_eq!(run(&base(), &text).unwrap(), omitted, "{text}");
    }
}

/// A typed drop calls the interaction's action with the `drag:value` of the
/// source that was dragged and of the target it was dropped on, and with
/// `insert` placement the `drag:key` of the element it was dropped before.
/// Whether it is delivered depends on the acceptance expression and on every
/// `drag:` attribute of the elements in a role. Each case below moves the
/// note into one of those positions; the control case holds constants.
#[test]
fn a_drop_carries_what_the_elements_in_its_roles_were_given() {
    struct Case {
        accept: &'static str,
        saved: &'static str,
        target: &'static str,
        source: &'static str,
    }
    let fixed = Case {
        accept: "item!=destination",
        saved: "item",
        target: r#"drag:key={"target"} drag:value={"target"}"#,
        source: r#"drag:key={"source"} drag:value={"source"}"#,
    };
    let program = |case: &Case| {
        notes(
            "",
            &format!(
                "interaction transfer{{source text;target text;placement container;keyboard linear-horizontal;accept(item,destination)={};drop moved;}}action moved(item:text,destination:text){{invoke save_draft({});}}",
                case.accept, case.saved
            ),
            &format!(
                r#"<div drag:surface={{transfer}}><section drag:target={{transfer}} {} drag:label={{"Target"}}><button drag:source={{transfer}} {} drag:label={{"Source"}}>Move</button></section></div>"#,
                case.target, case.source
            ),
        )
    };
    let text = contract(
        vec![
            note(),
            draft(),
            argument("p_style", "summarize", json!(["style"])),
        ],
        &[("r1", "note", "draft"), ("r2", "note", "p_style")],
    );

    // Nothing a role is given comes from the note: the rule passes, and no
    // value is left untraced.
    let report = report(&program(&fixed), &text);
    assert_eq!(report.status, Some(ContractStatus::Checked));
    assert_eq!(report.work.propagations, 1, "{:?}", report.work);

    let cases = [
        (
            "the dragged value",
            Case {
                source: r#"drag:key={"source"} drag:value={note}"#,
                ..fixed
            },
            DependencyKind::Value,
        ),
        (
            "the value of the target",
            Case {
                saved: "destination",
                target: r#"drag:key={"target"} drag:value={note}"#,
                ..fixed
            },
            DependencyKind::Value,
        ),
        // A drop is delivered only for the pair the user chose, so the
        // other value decides that the action ran.
        (
            "the value of the target, to an action that saves the other",
            Case {
                target: r#"drag:key={"target"} drag:value={note}"#,
                ..fixed
            },
            DependencyKind::Control,
        ),
        (
            "the key of a source",
            Case {
                source: r#"drag:key={note} drag:value={"source"}"#,
                ..fixed
            },
            DependencyKind::Control,
        ),
        (
            "whether a target is disabled",
            Case {
                target: r#"drag:key={"target"} drag:value={"target"} drag:disabled={note==""}"#,
                ..fixed
            },
            DependencyKind::Control,
        ),
        (
            "the order of a target",
            Case {
                target: r#"drag:key={"target"} drag:value={"target"} drag:order={if note=="" then 1 else 2}"#,
                ..fixed
            },
            DependencyKind::Control,
        ),
        (
            "the acceptance expression",
            Case {
                accept: "item!=destination&&note==\"\"",
                ..fixed
            },
            DependencyKind::Control,
        ),
    ];
    for (name, case, kind) in &cases {
        let report = failed(&program(case), &text);
        assert_eq!(dependency(&report, "r1"), Some(*kind), "{name}");
        assert_eq!(status(&report, "r2"), RuleStatus::Passed, "{name}");
        assert_eq!(codes(&report), ["FLOW_CONTRACT_VIOLATION"], "{name}");
    }

    // A role under a condition holds its role only when the condition does.
    let shown = notes(
        "",
        r#"interaction transfer{source text;target text;placement container;keyboard linear-horizontal;accept(item,destination)=item!=destination;drop moved;}action moved(item:text,destination:text){invoke save_draft(item);}"#,
        r#"<div drag:surface={transfer}><section drag:target={transfer} drag:key={"target"} drag:value={"target"} drag:label={"Target"}>{#if note==""}<button drag:source={transfer} drag:key={"source"} drag:value={"source"} drag:label={"Source"}>Move</button>{/if}</section></div>"#,
    );
    let report = failed(&shown, &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // With `insert` placement the action is also told which element the
    // drop came before, by that element's key.
    let insert = |key: &str| {
        notes(
            "",
            r#"interaction order{source text;target text;placement insert;keyboard linear-vertical;accept(item,destination)=item!=destination;drop placed;}action placed(item:text,destination:text,place:InsertPlacement){invoke save_draft(value_or(place.before,""));}"#,
            &format!(
                r#"<div drag:surface={{order}}><section drag:target={{order}} drag:key={{"target"}} drag:value={{"target"}} drag:label={{"Target"}}><button drag:source={{order}} drag:key={{{key}}} drag:value={{"source"}} drag:label={{"Source"}}>Move</button></section></div>"#
            ),
        )
    };
    let report = failed(&insert("note"), &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    let report = self::report(&insert(r#""source""#), &text);
    assert_eq!(report.status, Some(ContractStatus::Checked));
}

/// The handler of an event inside a component instance is given the path of
/// that instance, which is made of the keys of the rows around it. The walk
/// binds it, so a component's handler leaves no value untraced, and a row
/// key is a control dependency of what the handler does.
#[test]
fn a_handler_in_a_component_instance_is_given_the_keys_of_its_rows() {
    let source = notes(
        "component Pick{prop label:text;state chosen:text=\"\";event picked:text;action choose(){set chosen=label;emit picked(chosen);}view{<button on:click={choose()}>{label}</button>}}",
        TAKE,
        r#"{#each value_or(customer.data,blank).tags as tag key tag}<Pick label="fixed" on:picked={take(event)}></Pick>{/each}"#,
    );
    let text = contract(
        vec![
            result(
                "tags",
                "read_customer",
                None,
                json!(["tags", {"each":true}]),
            ),
            result("name", "read_customer", None, json!(["name"])),
            draft(),
        ],
        &[("r1", "tags", "draft"), ("r2", "name", "draft")],
    );
    let report = failed(&source, &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    // One propagation for each source and none for an untraced value.
    assert_eq!(report.work.propagations, 2, "{:?}", report.work);
}

/// A gating attribute decides whether the element's handler runs.
#[test]
fn a_gating_attribute_is_a_control_dependency_of_the_interactions_it_gates() {
    let nodes = || {
        vec![
            result("name", "read_customer", None, json!(["name"])),
            result(
                "tags",
                "read_customer",
                None,
                json!(["tags", {"each":true}]),
            ),
            draft(),
        ]
    };
    let rules = [("r1", "name", "draft"), ("r2", "tags", "draft")];
    let gated = notes(
        "",
        TAKE,
        r#"<button disabled={value_or(customer.data,blank).name=="x"} on:click={take("x")}>Take</button>"#,
    );
    let report = failed(&gated, &contract(nodes(), &rules));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    // A presentational attribute decides nothing.
    let titled = notes(
        "",
        TAKE,
        r#"<button title={value_or(customer.data,blank).name} on:click={take("x")}>Take</button>"#,
    );
    let report = run(&titled, &contract(nodes(), &rules)).unwrap();
    assert_eq!(report.status, Some(ContractStatus::Checked));
}

/// `input` stays an ordinary property on an instance of a component that
/// declares a property of that name: it is not read as a site there.
#[test]
fn a_component_property_named_input_is_not_a_site() {
    let source = notes(
        "component Echo{prop input:text;view{<p>{input}</p>}}",
        "",
        r#"<Echo input="Not A Site"></Echo>"#,
    );
    let program = parser::parse(&source).unwrap();
    let policy = policy(&program);
    check::check_profile(&program, &policy, Profile::Uix1)
        .unwrap_or_else(|error| panic!("{error}"));
}

const PING: &str = "capability ping mutation(Empty)->text;";

fn with_uses(source: &str, names: &str) -> String {
    assert!(source.contains("uses read_customer,"));
    source.replace(
        "uses read_customer,",
        &format!("uses {names},read_customer,"),
    )
}

fn note_to_draft() -> String {
    contract(vec![note(), draft()], &[("r1", "note", "draft")])
}

/// A row's key is its identity: a changed key replaces the row, so the key
/// decides what an action the row owns goes on to do. `{#outlet}` is a keyed
/// block over one value.
#[test]
fn the_key_of_a_keyed_block_decides_what_its_rows_do() {
    let slow = r#"action slow(){let r=await ping(Empty{});invoke save_draft("fixed");}"#;
    for view in [
        r#"{#each ["a","b"] as row key note+row}<button on:click={slow()}>go</button>{/each}"#,
        r#"{#outlet note as page key page}<section><button on:click={slow()}>go</button></section>{/outlet}"#,
    ] {
        let source = with_uses(&notes(PING, slow, view), "ping");
        let report = failed(&source, &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{view}"
        );
    }
    let fixed = with_uses(
        &notes(
            PING,
            slow,
            r#"{#each ["a","b"] as row key row}<button on:click={slow()}>go</button>{/each}"#,
        ),
        "ping",
    );
    assert_eq!(
        run(&fixed, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// After an await the runtime stops a run when a field the action captured
/// was written meanwhile, so what is written to such a field, and what
/// decides the write, decide what follows the await.
#[test]
fn a_write_to_a_captured_field_decides_what_follows_an_await() {
    for action in [
        r#"action go(){set copied=note;let reply=await ping(Empty{});invoke save_draft("fixed");}"#,
        r#"action go(){if(note=="x"){set copied="k";}let reply=await ping(Empty{});invoke save_draft("fixed");}"#,
    ] {
        let source = with_uses(
            &notes(PING, action, r#"<button on:click={go()}>Go</button>"#),
            "ping",
        );
        let report = failed(&source, &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{action}"
        );
    }
}

/// A write to one field of a captured record is a write to the captured
/// field: an assignment through a path, and a control bound to a path.
#[test]
fn a_write_through_a_path_to_a_captured_field_decides_what_follows_an_await() {
    let top = "capability ping mutation(Empty)->text;";
    let state = r#"state form:Prompt={text:"",style:""};"#;
    let go = r#"action go(){set copied=form.style;let reply=await ping(Empty{});invoke save_draft("fixed");}"#;
    let assigned = with_uses(
        &notes(
            top,
            &format!(r#"{state}{go}action mark(){{if(note=="x"){{set form.text="k";}}}}"#),
            r#"<button on:click={go()}>Go</button><button on:click={mark()}>Mark</button>"#,
        ),
        "ping",
    );
    let report = failed(&assigned, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    let bound = with_uses(
        &notes(
            top,
            &format!("{state}{go}"),
            r#"<button on:click={go()}>Go</button><input input="form_text" bind:value={form.text}>"#,
        ),
        "ping",
    );
    let report = failed(
        &bound,
        &contract(
            vec![input("typed", "actor:Editor/form_text"), draft()],
            &[("r1", "typed", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
}

/// Whether a run is waiting is decided by what led it to its await, and it
/// is read through `pending` and decides whether a later dispatch starts.
/// What follows an await depends on the awaited call. A call made before an
/// await does not depend on that await's result: how long the wait lasts is
/// timing, which the analysis does not follow (analysis document, limits).
#[test]
fn what_leads_to_an_await_is_followed_and_how_long_it_lasts_is_not() {
    let view = r#"<button on:click={go()}>g</button><button on:click={sv()}>s</button>"#;
    let pending = with_uses(
        &notes(
            PING,
            r#"action go(){if(note=="x"){let r=await ping(Empty{});}}action sv(){if(go.pending){invoke save_draft("fixed");}}"#,
            view,
        ),
        "ping",
    );
    let report = failed(&pending, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // The same action dispatched again while it waits: what led the first
    // run to its await decides whether the second run's call is made.
    let again = with_uses(
        &notes(
            PING,
            r#"action go(){invoke save_draft("fixed");if(note=="x"){let r=await ping(Empty{});}}action sv(){}"#,
            view,
        ),
        "ping",
    );
    let report = failed(&again, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    let reply = || vec![result("reply", "summarize", None, json!([])), draft()];
    let after = notes(
        "",
        r#"action go(){let reply=await summarize(Prompt{text:"a",style:"b"});invoke save_draft("fixed");}action sv(){}"#,
        view,
    );
    let report = failed(&after, &contract(reply(), &[("r1", "reply", "draft")]));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // The stated limit: the call precedes the only await.
    let before = notes(
        "",
        r#"action go(){invoke save_draft("fixed");let reply=await summarize(Prompt{text:"a",style:"b"});}action sv(){}"#,
        view,
    );
    assert_eq!(
        run(&before, &contract(reply(), &[("r1", "reply", "draft")]))
            .unwrap()
            .status,
        Some(ContractStatus::Checked)
    );
}

/// A violation whose sink is reached through an edge the compiler generated
/// is still reported at a source position of its witness.
#[test]
fn a_violation_through_a_generated_edge_is_reported_at_a_source_position() {
    let source = notes("", "", r#"<a external:open_help={note}>L</a>"#);
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                argument("help", "open_help", json!([])),
                effect("open", "external_open"),
            ],
            &[("r1", "note", "help"), ("r2", "note", "open")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Value));
    assert_eq!(report.diagnostics.len(), 2);
    for diagnostic in &report.diagnostics {
        assert!(diagnostic.line > 1, "{diagnostic}");
        assert!(diagnostic.range.is_some(), "{diagnostic}");
    }
}

/// A radio writes the value of its `option` into the bound state.
#[test]
fn a_radio_selection_carries_its_option_value() {
    let source = notes(
        "",
        r#"state pick:option<text>=null;action send(){invoke save_draft(value_or(pick,""));}"#,
        r#"<input type="radio" group="g" option={note} bind:selected={pick}><input type="radio" group="g" option={"fixed"} bind:selected={pick}><button on:click={send()}>Send</button>"#,
    );
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
}

/// A submission is validated before its handler runs, so what the form's
/// controls hold decides whether `submit` or `invalid` runs, whether or not
/// the handler reads its payload. Validation also moves focus and thereby
/// controls a later keyboard-generated click, even on another button.
#[test]
fn form_validation_decides_which_handler_runs() {
    let text = contract(
        vec![input("body", "actor:Editor/form_body"), draft()],
        &[("r1", "body", "draft")],
    );
    let form = |handlers: &str, button: &str| {
        notes(
            "",
            r#"state body:text="";action store(){invoke save_draft("fixed");}action noop(){}"#,
            &format!(
                r#"<form {handlers}><textarea input="form_body" required="true" bind:value={{body}}></textarea>{button}<button type="submit">Send</button></form>"#
            ),
        )
    };
    for handlers in [
        "on:submit={store()}",
        "on:submit={noop()} on:invalid={store()}",
    ] {
        let report = failed(&form(handlers, ""), &text);
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{handlers}"
        );
    }
    let other = form(
        "on:submit={noop()}",
        r#"<button type="button" on:click={store()}>Other</button>"#,
    );
    assert_eq!(
        dependency(&failed(&other, &text), "r1"),
        Some(DependencyKind::Control)
    );
    // Outside a form there is no validation-driven focus effect.
    assert_eq!(
        run(
            &other
                .replace("<form on:submit={noop()}>", "<div>")
                .replace("</form>", "</div>")
                .replace("type=\"submit\"", "type=\"button\""),
            &text
        )
        .unwrap()
        .status,
        Some(ContractStatus::Checked)
    );
}

const SAVED: &str = "record Saved{value:option<text>;}capability pref_put mutation(text)->Saved;capability pref_get query(Empty)->Saved;capability pref_other query(Empty)->Saved;capability shared_put mutation(text)->Saved;capability shared_get query(Empty)->Saved;";

/// What one capability stores as a preference is what a capability reading
/// the same storage identity returns. A different key is different storage.
#[test]
fn a_stored_preference_is_followed_into_the_capability_that_reads_it() {
    let source = with_uses(
        &notes(
            SAVED,
            r#"resource mine:Saved=pref_get(Empty{});resource other:Saved=pref_other(Empty{});
            action remember(){await pref_put(note);}
            action recall(){invoke save_draft(value_or(value_or(mine.data,Saved{value:null}).value,""));}
            action recall_other(){await archive(Reason{reason:value_or(value_or(other.data,Saved{value:null}).value,"")});}
            action present(){if(has_value(value_or(mine.data,Saved{value:null}).value)){await open_help("https://example.test/help");}}"#,
            r#"<button on:click={remember()}>a</button><button on:click={recall()}>b</button><button on:click={recall_other()}>c</button><button on:click={present()}>d</button>"#,
        ),
        "pref_put,pref_get,pref_other,archive",
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                draft(),
                argument("archive", "archive", json!([])),
                argument("help", "open_help", json!([])),
                result("stored", "pref_get", None, json!(["value"])),
            ],
            &[
                ("r1", "note", "draft"),
                ("r2", "note", "archive"),
                ("r3", "note", "help"),
                ("r4", "stored", "draft"),
            ],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    // Whether anything is stored decides what `has_value` returns.
    assert_eq!(dependency(&report, "r3"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r4"), Some(DependencyKind::Value));
}

/// An actor-scoped preference belongs to the actor that wrote it; an
/// application-scoped one is read by every actor.
#[test]
fn a_preference_scope_decides_which_actors_read_a_write() {
    let source = with_uses(
        &notes(
            SAVED,
            r#"action remember(){await pref_put(note);}action share(){await shared_put(note);}"#,
            r#"<button on:click={remember()}>a</button><button on:click={share()}>b</button>"#,
        ),
        "pref_put,shared_put",
    )
    .replace(
        " actor Reviewer{",
        r#" actor Reviewer{uses pref_get,shared_get,archive,open_help;
  resource mine:Saved=pref_get(Empty{});resource ours:Saved=shared_get(Empty{});
  action own(){await archive(Reason{reason:value_or(value_or(mine.data,Saved{value:null}).value,"")});}
  action all(){await open_help(value_or(value_or(ours.data,Saved{value:null}).value,""));}
  "#,
    )
    .replace(
        "<p>{comment}</p>",
        r#"<p>{comment}</p><button on:click={own()}>o</button><button on:click={all()}>a</button>"#,
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                argument("archive", "archive", json!([])),
                argument("help", "open_help", json!([])),
            ],
            &[("r1", "note", "archive"), ("r2", "note", "help")],
        ),
    );
    assert_eq!(status(&report, "r1"), RuleStatus::Passed);
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Value));
}

/// A published route is the page location, which a history watch reports.
#[test]
fn a_published_route_is_followed_into_a_history_watch() {
    let source = with_uses(
        &notes(
            r#"record Id{id:text;}union Route{Home;Item(Id);}record Location{route:option<Route>;}
            capability route_go mutation(Route)->Location;capability route_watch stream(Empty)->Location;
            fn title(route:Route)->text=match(route){Home=>"home";Item(i)=>i.id;};"#,
            r#"resource spot:Location=route_watch(Empty{});
            derive current:Route=value_or(value_or(spot.data,Location{route:null}).route,Route::Home());
            action go_item(){await route_go(Route::Item(Id{id:note}));}
            action log_route(){invoke save_draft(title(current));}"#,
            r#"<button on:click={go_item()}>a</button><button on:click={log_route()}>b</button>"#,
        ),
        "route_go,route_watch",
    );
    let report = failed(
        &source,
        &contract(
            vec![note(), draft(), effect("route", "route_publish")],
            &[("r1", "note", "draft"), ("r2", "note", "route")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Value));
}

/// A navigation guard is asked before the page publishes a route or opens an
/// external address, and navigation goes on only if every guard that reports
/// unsaved work allows it. What a guard view is given therefore decides
/// whether those effects occur, in every actor of the page.
#[test]
fn what_a_navigation_guard_is_given_decides_whether_the_page_navigates() {
    let program = |dirty: &str, allow: &str| {
        with_uses(
            &notes(
                r#"record Id{id:text;}union Route{Home;Item(Id);}record Location{route:option<Route>;}
                record GuardInput{dirty:bool;answer:number;allow:bool;}record GuardEvent{id:number;}
                capability route_go mutation(Route)->Location;capability route_watch stream(Empty)->Location;
                capability leave_guard view(GuardInput)->GuardEvent;
                fn title(route:Route)->text=match(route){Home=>"home";Item(i)=>i.id;};"#,
                r#"resource spot:Location=route_watch(Empty{});
                derive current:Route=value_or(value_or(spot.data,Location{route:null}).route,Route::Home());
                state asked:number=0;
                action go_home(){await route_go(Route::Home());}
                action log_route(){invoke save_draft(title(current));}
                action ask(e:GuardEvent){set asked=e.id;}"#,
                &format!(
                    r#"<button on:click={{go_home()}}>a</button><button on:click={{log_route()}}>b</button>
                    <host capability="leave_guard" value={{GuardInput{{dirty:{dirty},answer:asked,allow:{allow}}}}} on:event={{ask(event)}}></host>"#
                ),
            ),
            "route_go,route_watch,leave_guard",
        )
    };
    let text = contract(
        vec![
            note(),
            draft(),
            effect("route", "route_publish"),
            effect("open", "external_open"),
            argument("p_style", "summarize", json!(["style"])),
        ],
        &[
            ("r_route", "note", "route"),
            ("r_open", "note", "open"),
            ("r_draft", "note", "draft"),
            ("r_style", "note", "p_style"),
        ],
    );
    let fixed = report(&program("true", "false"), &text);
    assert_eq!(fixed.status, Some(ContractStatus::Checked), "{fixed:?}");
    for (name, source) in [
        ("dirty", program(r#"note!="""#, "false")),
        ("allow", program("true", r#"note=="""#)),
    ] {
        let report = failed(&source, &text);
        for rule in ["r_route", "r_open", "r_draft"] {
            assert_eq!(
                dependency(&report, rule),
                Some(DependencyKind::Control),
                "{name} {rule}"
            );
        }
        assert_eq!(status(&report, "r_style"), RuleStatus::Passed, "{name}");
    }
}

/// The guards of a page are one set: a guard one actor shows is asked about a
/// navigation another actor makes, and reports only when one is asked for.
#[test]
fn a_guard_and_a_navigation_in_different_actors_decide_each_other() {
    const KEEPER: &str = r#" actor Keeper{uses leave_guard,archive;
      state why:text="";state asked:number=0;
      action ask(e:GuardEvent){set asked=e.id;await archive(Reason{reason:"asked"});}
      view{<input type="text" input="why" bind:value={why}>
       <host capability="leave_guard" value={GuardInput{dirty:/*DIRTY*/,answer:asked,allow:true}} on:event={ask(event)}></host>}}
     actor Reviewer{"#;
    let program = |dirty: &str, to: &str| {
        let source = with_uses(
            &notes(
                r#"record Id{id:text;}union Route{Home;Item(Id);}record Location{route:option<Route>;}
                record GuardInput{dirty:bool;answer:number;allow:bool;}record GuardEvent{id:number;}
                capability route_go mutation(Route)->Location;
                capability leave_guard view(GuardInput)->GuardEvent;"#,
                &format!(r#"action go(){{await route_go({to});invoke save_draft("went");}}"#),
                r#"<button on:click={go()}>Go</button>"#,
            ),
            "route_go",
        );
        assert!(source.contains(" actor Reviewer{"));
        source.replace(" actor Reviewer{", &KEEPER.replace("/*DIRTY*/", dirty))
    };
    let text = contract(
        vec![
            note(),
            input("why", "actor:Keeper/why"),
            draft(),
            effect("route", "route_publish"),
            effect("open", "external_open"),
            argument("filed", "archive", json!(["reason"])),
            argument("g_dirty", "leave_guard", json!(["dirty"])),
            argument("g_allow", "leave_guard", json!(["allow"])),
        ],
        &[
            ("why_route", "why", "route"),
            ("why_open", "why", "open"),
            ("why_draft", "why", "draft"),
            ("why_filed", "why", "filed"),
            ("why_dirty", "why", "g_dirty"),
            ("why_allow", "why", "g_allow"),
            ("note_route", "note", "route"),
            ("note_filed", "note", "filed"),
        ],
    );
    let all = |report: &Report| -> Vec<(String, RuleStatus, Option<DependencyKind>)> {
        report
            .rules
            .iter()
            .map(|rule| (rule.id.clone(), rule.status, rule.dependency))
            .collect()
    };
    let expect = |rows: &[(&str, Option<DependencyKind>)]| -> Vec<_> {
        rows.iter()
            .map(|(id, dependency)| {
                let status = match dependency {
                    Some(_) => RuleStatus::Violated,
                    None => RuleStatus::Passed,
                };
                ((*id).to_owned(), status, *dependency)
            })
            .collect::<Vec<_>>()
    };
    let control = Some(DependencyKind::Control);
    let value = Some(DependencyKind::Value);

    // What the other actor's guard is given decides this actor's navigation
    // and how its call completes, and whether the guard itself reports.
    let guarded = failed(&program(r#"why!="""#, "Route::Home()"), &text);
    assert_eq!(
        all(&guarded),
        expect(&[
            ("note_filed", None),
            ("note_route", None),
            ("why_allow", None),
            ("why_dirty", value),
            ("why_draft", control),
            ("why_filed", control),
            ("why_open", control),
            ("why_route", control),
        ])
    );
    // The route one actor asks for decides whether the other's guard
    // reports, and so whether its handler runs.
    let asked = failed(&program("true", "Route::Item(Id{id:note})"), &text);
    assert_eq!(
        all(&asked),
        expect(&[
            ("note_filed", control),
            ("note_route", value),
            ("why_allow", None),
            ("why_dirty", None),
            ("why_draft", None),
            ("why_filed", None),
            ("why_open", None),
            ("why_route", None),
        ])
    );
}

/// What a command puts into an editor comes back in what the editor reports.
/// The program is the repository's document editor example with one site
/// named in its toolbar.
#[test]
fn an_editor_command_is_followed_into_what_the_editor_reports() {
    let source = include_str!("../examples/uix-document-editor.wodget");
    let unnamed = r#"<input class="link-address" value={link_address}"#;
    assert_eq!(source.matches(unnamed).count(), 1);
    let source = source.replace(
        unnamed,
        r#"<input input="link_address" class="link-address" value={link_address}"#,
    );
    let program = parser::parse(&source).unwrap_or_else(|error| panic!("{error}"));
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    let text = contract(
        vec![
            input("link", "component:Toolbar/link_address"),
            argument("command", "command", json!(["command"])),
            argument("exported", "export_doc", json!(["document"])),
            result("state", "editor_state", None, json!([])),
            effect("assets", "asset_request"),
        ],
        &[
            ("r1", "link", "command"),
            ("r2", "link", "exported"),
            ("r3", "state", "exported"),
            ("r4", "link", "assets"),
        ],
    );
    let contract = Contract::from_boundary(Some(&text)).unwrap_or_else(|error| panic!("{error:?}"));
    let failure = check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        },
    )
    .map(|_| ())
    .expect_err("the contract fails");
    let report = *failure
        .report
        .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    // The address reaches the export only through the editor: the command
    // carries it in, and the editor's change event carries the document out.
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r3"), RuleStatus::Violated);
    // An editor requests the images of the document it holds. A command can
    // insert an image, so what a command carries chooses a request whether
    // or not a handler reads the changed document. The lowering does not
    // tell an image command from any other.
    assert_eq!(dependency(&report, "r4"), Some(DependencyKind::Value));
}

/// The document editor example with a second editor view in the same actor,
/// on the same capability, under its own reference. It is given a document
/// nothing writes, and its event handler makes one fixed request.
fn two_editors() -> String {
    let source = include_str!("../examples/uix-document-editor.wodget");
    let mut source = source.to_owned();
    let mut swap = |from: &str, to: &str| {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        source = source.replace(from, to);
    };
    swap(
        r#"<input class="link-address" value={link_address}"#,
        r#"<input input="link_address" class="link-address" value={link_address}"#,
    );
    swap(
        "ref edit: element_ref<editor>;",
        "ref edit: element_ref<editor>;\n    ref side: element_ref<editor>;",
    );
    swap(
        "    action changed(output: EditorOutput) lifetime actor {",
        "    action side_changed(output: EditorOutput) lifetime actor {\n      await settled again = open_link(\"https://example.test/side\");\n    }\n    action changed(output: EditorOutput) lifetime actor {",
    );
    swap(
        r#"            ref={edit}
"#,
        r#"            ref={edit}
            input="main_body"
"#,
    );
    swap(
        r#"        <p class="status" role="status">{message}</p>"#,
        r#"        {#each empty as blank key "side"}
          <host
            capability="editor"
            ref={side}
            input="side_body"
            class="editor-surface"
            aria-label="Side notes"
            value={EditorInput { session_id: Id::literal("side-draft"), revision: U64::literal("0"), ack_sequence: null, ack_incarnation: null, document: blank, editable: true, reset_epoch: U64::literal("0"), images: [], references: [], style: DocumentStyle { root: "doc-root", paragraph: "doc-paragraph", heading: "doc-heading", list: "doc-list", table: "doc-table", cell: "doc-cell", code: "doc-code", image: "doc-image", reference: "doc-reference", selection: "" } }}
            on:event={side_changed(event)}
          ></host>
        {/each}
        <p class="status" role="status">{message}</p>"#,
    );
    source
}

fn editor_report(source: &str, contract: &str) -> Report {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    match check::check_profile_with_contract(
        &program,
        &policy,
        Profile::Uix1,
        ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        },
    ) {
        Ok(checked) => checked.flow_contract().clone(),
        Err(failure) => *failure
            .report
            .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic)),
    }
}

/// IFC-FLOW3. Two editor views of one actor are told apart when each carries
/// a reference the actor declares: a command reaches the editor its `target`
/// names, and what is typed into one editor is held by that editor only.
/// What decides the mount of either editor is in what both report (the
/// page's attachment count), so the told-apart editors no longer make a
/// rule pass; they keep a command's value out of the other editor, which the
/// dependency kinds below show. The control cases aim the same commands at
/// the other editor, and name the target through a value the walk does not
/// resolve.
#[test]
fn a_command_reaches_the_editor_it_names_and_no_other() {
    let text = contract(
        vec![
            input("link", "component:Toolbar/link_address"),
            input("main", "actor:main/main_body"),
            input("side", "actor:main/side_body"),
            argument("command", "command", json!(["command"])),
            argument("exported", "export_doc", json!(["document"])),
            argument("again", "open_link", json!([])),
            effect("assets", "asset_request"),
        ],
        &[
            ("link_command", "link", "command"),
            ("link_exported", "link", "exported"),
            ("link_again", "link", "again"),
            ("main_exported", "main", "exported"),
            ("main_again", "main", "again"),
            ("side_exported", "side", "exported"),
            ("side_again", "side", "again"),
            ("side_assets", "side", "assets"),
        ],
    );
    let base = two_editors();
    let report = editor_report(&base, &text);
    // The first editor is as it was with one editor in the actor.
    assert_eq!(
        dependency(&report, "link_command"),
        Some(DependencyKind::Value)
    );
    assert_eq!(
        dependency(&report, "link_exported"),
        Some(DependencyKind::Value)
    );
    assert_eq!(
        dependency(&report, "main_exported"),
        Some(DependencyKind::Value)
    );
    // Its commands and its text are not in what the second editor holds.
    // Before the coverage reviews of 2026-11-14 these two rules passed.
    // They are violated by control now through the page's count of editor
    // attachments (`Place::Attachments`): the first editor is mounted while
    // `current` holds a document, its own events write `current`, and the
    // number the page gives the second editor when it is mounted, which its
    // events carry, depends on how often the first was mounted.
    assert_eq!(
        dependency(&report, "link_again"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "main_again"),
        Some(DependencyKind::Control)
    );
    // The second editor's text decides whether its handler runs, and it is
    // in a document whose images are requested. It is not in what the first
    // editor reports; since 2026-11-14 it decides, through the page's
    // document retention ledger (`Place::Documents`), how the export call
    // that carries the first editor's document ends.
    assert_eq!(
        dependency(&report, "side_again"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "side_assets"),
        Some(DependencyKind::Value)
    );
    assert_eq!(
        dependency(&report, "side_exported"),
        Some(DependencyKind::Control)
    );

    // The same commands aimed at the second editor.
    assert_eq!(base.matches("target: edit,").count(), 3);
    let aimed = base.replace("target: edit,", "target: side,");
    let report = editor_report(&aimed, &text);
    assert_eq!(
        dependency(&report, "link_again"),
        Some(DependencyKind::Control)
    );
    // The address is no longer in the document the first editor reports,
    // which is the one exported. It still decides whether the export runs:
    // `save` asks for the state of the editor the commands went to.
    assert_eq!(
        dependency(&report, "link_exported"),
        Some(DependencyKind::Control)
    );

    // A target chosen between the two reaches both.
    let either = base.replace(
        "target: edit,",
        r#"target: if link_address == "" then edit else side,"#,
    );
    let report = editor_report(&either, &text);
    assert_eq!(
        dependency(&report, "link_again"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "link_exported"),
        Some(DependencyKind::Value)
    );
    // A target named through a derived value is not resolved, so the
    // commands are taken to reach every editor of the actor.
    let derived = base
        .replace(
            "ref side: element_ref<editor>;",
            "ref side: element_ref<editor>;
    derive pick: element_ref<editor> = edit;",
        )
        .replace("target: edit,", "target: pick,");
    let report = editor_report(&derived, &text);
    assert_eq!(
        dependency(&report, "link_again"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "link_exported"),
        Some(DependencyKind::Value)
    );
    // An editor view mounted under a derived reference could be the one a
    // declared reference names, so the actor's editors share one place.
    let mounted = base
        .replace(
            "ref side: element_ref<editor>;",
            "ref side: element_ref<editor>;
    derive pick: element_ref<editor> = side;",
        )
        .replace("ref={side}", "ref={pick}")
        .replace("target: edit,", "target: side,");
    let report = editor_report(&mounted, &text);
    assert_eq!(
        dependency(&report, "link_again"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "side_exported"),
        Some(DependencyKind::Value)
    );
}

const ROUTES: &str = r#"record Id{id:text;}union Route{Home;Item(Id);}record Location{route:option<Route>;}
            capability route_go mutation(Route)->Location;capability route_watch stream(Empty)->Location;
            fn title(route:Route)->text=match(route){Home=>"home";Item(i)=>i.id;};"#;

/// IFC-FLOW3. `preference_store` and `route_publish` as selected sinks: a
/// preference write, and a native `route:` link, which is also a request to
/// its capability and is read back by a history watch. A second site that
/// feeds neither is the control case.
#[test]
fn a_preference_write_and_a_native_route_link_reach_their_effects() {
    let source = with_uses(
        &notes(
            &format!("{SAVED}{ROUTES}"),
            r#"resource spot:Location=route_watch(Empty{});
            derive current:Route=value_or(value_or(spot.data,Location{route:null}).route,Route::Home());
            action remember(){await pref_put(note);}
            action log_route(){invoke save_draft(title(current));}"#,
            r#"<button on:click={remember()}>a</button><a route:route_go={Route::Item(Id{id:note})}>Go</a>
            <button on:click={log_route()}>b</button><input type="text" input="clip_text" bind:value={clip}>"#,
        ),
        "pref_put,route_go,route_watch",
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                input("clip", "actor:Editor/clip_text"),
                draft(),
                effect("stored", "preference_store"),
                effect("route", "route_publish"),
                argument("go", "route_go", json!([])),
                argument("put", "pref_put", json!([])),
            ],
            &[
                ("r1", "note", "stored"),
                ("r2", "note", "put"),
                ("r3", "note", "route"),
                ("r4", "note", "go"),
                ("r5", "note", "draft"),
                ("r6", "clip", "stored"),
                ("r7", "clip", "route"),
                ("r8", "clip", "draft"),
            ],
        ),
    );
    for rule in ["r1", "r2", "r3", "r4", "r5"] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Value),
            "{rule}"
        );
    }
    for rule in ["r6", "r7", "r8"] {
        assert_eq!(status(&report, rule), RuleStatus::Passed, "{rule}");
    }
    // Without the link nothing publishes a route, and the draft holds only
    // what the watch reports.
    let unlinked = source.replace(
        "<a route:route_go={Route::Item(Id{id:note})}>Go</a>",
        r#"<a route:route_go={Route::Home()}>Go</a>"#,
    );
    assert_ne!(unlinked, source);
    let report = failed(
        &unlinked,
        &contract(
            vec![
                note(),
                draft(),
                effect("stored", "preference_store"),
                effect("route", "route_publish"),
            ],
            &[
                ("r1", "note", "stored"),
                ("r3", "note", "route"),
                ("r5", "note", "draft"),
            ],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r3"), RuleStatus::Passed);
    assert_eq!(status(&report, "r5"), RuleStatus::Passed);
}

/// IFC-FLOW3, spec section 8, ports and streams. `search_feed` is a stream
/// whose request carries the note. Each of its ports is found by a rule that
/// names it, and by a rule that names only what reaches its request. A port
/// of another call, and a port this call's sink does not read, pass.
///
/// Stated difference: the language has no terminal handler, so the terminal
/// arrival is read through the resource's error status, which it decides.
#[test]
fn each_port_of_a_call_is_found_by_name_and_through_its_request() {
    let source = with_uses(
        &notes(
            "capability search_feed stream(Reason)->Ticket;",
            r#"resource found:Ticket=search_feed(Reason{reason:note});
            action forward(){await archive(Reason{reason:value_or(found.data,Ticket{body:""}).body});}
            action flag(){if(has_value(found.error)){invoke save_draft("fixed");}}
            action halt(){if(has_value(found.error)){cancel customer;}}"#,
            r#"<button on:click={forward()}>a</button><button on:click={flag()}>b</button><button on:click={halt()}>c</button>"#,
        ),
        "search_feed,archive",
    );
    let report = failed(
        &source,
        &contract(
            vec![
                note(),
                result("item", "search_feed", Some("item"), json!(["body"])),
                result("fault", "search_feed", Some("error"), json!([])),
                result("end", "search_feed", Some("terminal"), json!([])),
                result("ticket", "ticket_feed", Some("item"), json!(["body"])),
                result("ticket_fault", "ticket_feed", Some("error"), json!([])),
                result("customer", "read_customer", None, json!(["name"])),
                draft(),
                argument("archive", "archive", json!(["reason"])),
                argument("query", "read_customer", json!([])),
                argument("search", "search_feed", json!(["reason"])),
            ],
            &[
                // By the port's name.
                ("p1", "item", "archive"),
                ("p2", "fault", "draft"),
                ("p3", "end", "draft"),
                ("p4", "fault", "query"),
                // Through the request, with no rule naming a port.
                ("q0", "note", "search"),
                ("q1", "note", "archive"),
                ("q2", "note", "draft"),
                ("q3", "note", "query"),
                // A port that the sink's path does not read.
                ("s1", "fault", "archive"),
                ("s2", "end", "archive"),
                ("s3", "ticket", "archive"),
                ("s4", "ticket_fault", "draft"),
                ("s5", "customer", "archive"),
            ],
        ),
    );
    assert_eq!(dependency(&report, "p1"), Some(DependencyKind::Value));
    assert_eq!(dependency(&report, "p2"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "p3"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "p4"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "q0"), Some(DependencyKind::Value));
    assert_eq!(dependency(&report, "q1"), Some(DependencyKind::Value));
    assert_eq!(dependency(&report, "q2"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "q3"), Some(DependencyKind::Control));
    for rule in ["s1", "s2", "s3", "s4", "s5"] {
        assert_eq!(status(&report, rule), RuleStatus::Passed, "{rule}");
    }
}

/// The repository's document reader example, with one site named on its
/// source text and an `external_open` capability granted to `actor`.
fn reader_with_navigation(actor: &str) -> (String, Policy) {
    let mut source = include_str!("../examples/uix-document-reader.wodget").to_owned();
    let mut swap = |from: &str, to: &str| {
        assert_eq!(source.matches(from).count(), 1, "{from}");
        source = source.replace(from, to);
    };
    swap(
        "  capability reader view(ReaderInput) -> ReaderEvent;",
        "  capability reader view(ReaderInput) -> ReaderEvent;\n  record Opened {}\n  capability open_link mutation(text) -> Opened;",
    );
    swap(
        r#"<textarea class="source" bind:value={source}>"#,
        r#"<textarea input="source_text" class="source" bind:value={source}>"#,
    );
    if actor == "main" {
        swap("    reader;\n", "    reader,\n    open_link;\n");
    } else {
        swap(
            "  actor main {",
            "  actor other {\n    uses open_link;\n    action go() {\n      await open_link(\"https://example.test/\");\n    }\n    view {\n      <button on:click={go()}>Go</button>\n    }\n  }\n  actor main {",
        );
    }
    let mut policy: Value =
        serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap();
    policy["records"]["Opened"] = json!({});
    policy["operations"]["open_link"] = json!({"kind":"mutation","output":{"record":"Opened"},"binding":"open_link","input":"text"});
    policy["providers"]["open_link"] = json!({"transport":"host","adapter":"external_open","configuration":{"hosts":["example.test"]}});
    if actor == "main" {
        policy["actors"]["main"]["uses"]
            .as_array_mut()
            .unwrap()
            .push(json!("open_link"));
    } else {
        policy["actors"][actor] = json!({"reads":[],"uses":["open_link"]});
    }
    (source, serde_json::from_value(policy).unwrap())
}

fn checked_report(source: &str, policy: &Policy, contract: &str) -> Report {
    let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
    let contract =
        Contract::from_boundary(Some(contract)).unwrap_or_else(|error| panic!("{error:?}"));
    match check::check_profile_with_contract(
        &program,
        policy,
        Profile::Uix1,
        ContractOptions {
            contract: &contract,
            limits: Limits::default(),
        },
    ) {
        Ok(checked) => checked.flow_contract().clone(),
        Err(failure) => *failure
            .report
            .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic)),
    }
}

/// IFC-FLOW3. A document view that follows links delivers them to the
/// navigation capabilities of its own actor, and one that shows images
/// requests them. The control case grants the navigation capability to
/// another actor.
#[test]
fn a_document_a_reader_shows_reaches_navigation_and_image_requests() {
    let text = contract(
        vec![
            input("typed", "actor:main/source_text"),
            result("loaded", "load", None, json!(["document"])),
            argument("opened", "open_link", json!([])),
            argument("format", "export_doc", json!(["format"])),
            argument("large", "load", json!(["large"])),
            effect("external", "external_open"),
            effect("assets", "asset_request"),
        ],
        &[
            ("typed_opened", "typed", "opened"),
            ("typed_external", "typed", "external"),
            ("typed_assets", "typed", "assets"),
            ("typed_format", "typed", "format"),
            ("typed_large", "typed", "large"),
            ("loaded_opened", "loaded", "opened"),
            ("loaded_assets", "loaded", "assets"),
        ],
    );
    let (source, policy) = reader_with_navigation("main");
    let report = checked_report(&source, &policy, &text);
    for rule in [
        "typed_opened",
        "typed_external",
        "typed_assets",
        "loaded_opened",
        "loaded_assets",
    ] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Value),
            "{rule}"
        );
    }
    // The typed text is parsed into the document shown, and whether there
    // is a document decides whether an export runs. It decides nothing
    // about the load.
    assert_eq!(
        dependency(&report, "typed_format"),
        Some(DependencyKind::Control)
    );
    assert_eq!(status(&report, "typed_large"), RuleStatus::Passed);

    let (source, policy) = reader_with_navigation("other");
    let report = checked_report(&source, &policy, &text);
    assert_eq!(status(&report, "typed_opened"), RuleStatus::Passed);
    assert_eq!(status(&report, "typed_external"), RuleStatus::Passed);
    assert_eq!(status(&report, "loaded_opened"), RuleStatus::Passed);
    assert_eq!(
        dependency(&report, "typed_assets"),
        Some(DependencyKind::Value)
    );
}

/// IFC-FLOW3. An asset-typed attribute value is a request for that asset,
/// so what chooses the asset reaches `asset_request`. A site that only
/// chooses text is the control case.
#[test]
fn what_chooses_an_asset_reaches_the_request_for_it() {
    let app = r#"app "Pictures"{layout workspace;
      asset red:image from "./red.png";
      asset blue:image from "./blue.png";
      actor main{state pick:text="";state caption:text="";
        view{<input type="text" input="pick" bind:value={pick}><input type="text" input="caption" bind:value={caption}>
          <img src={if pick=="" then red else blue} alt="Chosen"><p>{caption}</p>}
      }}"#;
    let linked = wodget::modules::link(
        "app.ifc",
        &std::collections::BTreeMap::from([("app.ifc".to_owned(), app.to_owned())]),
    )
    .unwrap_or_else(|error| panic!("{error}"))
    .with_asset_snapshots(&std::collections::BTreeMap::from([
        ("red.png".to_owned(), assets::png([255, 0, 0])),
        ("blue.png".to_owned(), assets::png([0, 0, 255])),
    ]))
    .unwrap_or_else(|error| panic!("{error}"));
    let policy: Policy = serde_json::from_value(json!({
        "schema_version":3,"data":{},"capabilities":{},
        "actors":{"main":{"reads":[],"uses":[]}}
    }))
    .unwrap();
    let text = contract(
        vec![
            input("pick", "actor:main/pick"),
            input("caption", "actor:main/caption"),
            effect("assets", "asset_request"),
        ],
        &[("r1", "pick", "assets"), ("r2", "caption", "assets")],
    );
    let contract = Contract::from_boundary(Some(&text)).unwrap();
    let failure = linked
        .check_profile_with_contract(
            &policy,
            Profile::Uix1,
            ContractOptions {
                contract: &contract,
                limits: Limits::default(),
            },
        )
        .err()
        .expect("the contract fails");
    let report = failure
        .report
        .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
}

/// The walk is bounded as well as the graph it retains: an awaiting loop body
/// is walked twice, so nesting such loops multiplies the walk without adding
/// edges. Exhaustion stops the walk and reports no partial result. The loops
/// stay inside the action iteration and effect bounds, which are checked
/// first and for their own reason.
#[test]
fn a_walk_that_outgrows_its_budget_is_incomplete() {
    let deep = |depth: usize| {
        let mut body = r#"await summarize(Prompt{text:"a",style:"b"});"#.repeat(64);
        for level in 0..depth {
            body = format!("for t{level} in value_or(customer.data,blank).tags limit 1{{{body}}}");
        }
        notes(
            "",
            &format!("action deep(){{{body}}}"),
            r#"<button on:click={deep()}>Deep</button>"#,
        )
    };
    assert_eq!(
        run(&deep(2), &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
    let failure = run(&deep(15), &note_to_draft()).err().unwrap();
    assert_eq!(failure.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
    assert!(failure.report.is_none(), "no rule status is reported");
}

const STORE_FIXED: &str = r#"action store(){invoke save_draft("fixed");}action idle(){}"#;

/// Whether an event occurs can depend on what the element holds and offers:
/// a `change` is reported only when the selection or text differs. So the
/// handler depends on it whether or not it reads its payload. Pointer, key
/// and focus events are taken to occur whatever the element holds.
#[test]
fn what_an_element_holds_decides_whether_its_events_occur() {
    let shown = |event: &str| {
        notes(
            "",
            STORE_FIXED,
            &format!(r#"<input type="text" value={{note}} on:{event}={{store()}}>"#),
        )
    };
    for event in ["change", "input"] {
        let report = failed(&shown(event), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{event}"
        );
    }
    // A text control needs a typed binding or an editing handler; `idle`
    // is that handler and reaches nothing.
    for event in ["click", "keydown", "focus", "blur"] {
        let gesture = format!("input={{idle()}} on:{event}");
        assert_eq!(
            run(&shown(&gesture), &note_to_draft()).unwrap().status,
            Some(ContractStatus::Checked),
            "{event}"
        );
    }
    // The case of the review: one radio offers a selected value, and whether
    // choosing the other reports a change depends on which is selected.
    let radios = notes(
        "",
        &format!("state pick:option<text>=null;{STORE_FIXED}"),
        r#"<input type="radio" group="g" option={note} bind:selected={pick}><input type="radio" group="g" option={"fixed"} bind:selected={pick} on:change={store()}>"#,
    );
    let report = failed(&radios, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // A named site: what is typed decides whether an editing event is
    // reported, and does not decide whether a click is.
    let quiet = |event: &str| {
        notes(
            "",
            STORE_FIXED,
            &format!(
                r#"<input type="text" input="quiet" value={{copied}} on:{event}={{store()}}>"#
            ),
        )
    };
    let text = contract(
        vec![input("quiet", "actor:Editor/quiet"), draft()],
        &[("r1", "quiet", "draft")],
    );
    let report = failed(&quiet("change"), &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(
        run(&quiet("input={idle()} on:click"), &text)
            .unwrap()
            .status,
        Some(ContractStatus::Checked)
    );
}

/// Whether a host view reports is decided by what it was given, whether or
/// not the handler reads what is reported.
#[test]
fn what_a_host_view_is_given_decides_whether_it_reports() {
    let given = r#"value={Watch{enabled:true,threshold:0}} on:event={tick(event)}"#;
    assert!(base().contains(given));
    let source = notes("", STORE_FIXED, "").replace(
        given,
        r#"value={Watch{enabled:note=="on",threshold:0}} on:event={store()}"#,
    );
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // The view's own named site, with the base program's constant argument.
    let source =
        notes("", STORE_FIXED, "").replace(given, &given.replace("tick(event)", "store()"));
    let report = failed(
        &source,
        &contract(
            vec![input("timer", "actor:Editor/note_timer"), draft()],
            &[("r1", "timer", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
}

const KEPT: &str = "record Pref{id:text;notes:text;}record SavedPref{value:option<Pref>;}capability rec_put mutation(Pref)->SavedPref;capability rec_get query(Empty)->SavedPref;";

/// A preference write is rejected, before storage changes, when its
/// serialized value is over the binding's size bound. So every field of the
/// written value decides whether a later read returns this write or the one
/// before it, and with it the fields the read does return. A field that is
/// read back is still a value; its sibling is a control dependency only.
#[test]
fn every_field_of_a_preference_write_decides_what_a_later_read_returns() {
    let blank = r#"Pref{id:"",notes:""}"#;
    let read = format!("value_or(value_or(mine.data,SavedPref{{value:null}}).value,{blank})");
    let source = with_uses(
        &notes(
            KEPT,
            &format!(
                r#"resource mine:SavedPref=rec_get(Empty{{}});
            action remember(){{await rec_put(Pref{{id:"new",notes:note}});}}
            action recall_id(){{invoke save_draft({read}.id);}}
            action recall_notes(){{await archive(Reason{{reason:{read}.notes}});}}"#
            ),
            r#"<button on:click={remember()}>a</button><button on:click={recall_id()}>b</button><button on:click={recall_notes()}>c</button>"#,
        ),
        "rec_put,rec_get,archive",
    );
    let report = failed(
        &source,
        &contract(
            vec![note(), draft(), argument("archive", "archive", json!([]))],
            &[("r1", "note", "draft"), ("r2", "note", "archive")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Value));
}

/// The passes that follow the walk are charged to the same budget. Whatever
/// the budget, the result is the unbounded report or no report at all: every
/// edge budget from one upwards is tried until the report has been produced
/// at sixteen budgets in a row, so the budgets at which the walk completes
/// and a later pass does not are all among them.
#[test]
fn a_budget_decides_whether_there_is_a_report_and_never_what_it_says() {
    let source = with_uses(
        &notes(
            SAVED,
            r#"resource mine:Saved=pref_get(Empty{});resource ours:Saved=shared_get(Empty{});
            action remember(){await pref_put(note);await shared_put(note);}
            action recall(){invoke save_draft(value_or(value_or(mine.data,Saved{value:null}).value,""));}
            action all(){await open_help(value_or(value_or(ours.data,Saved{value:null}).value,""));}"#,
            r#"<button on:click={remember()}>a</button><button on:click={recall()}>b</button><button on:click={all()}>c</button>"#,
        ),
        "pref_put,pref_get,shared_put,shared_get",
    );
    let text = contract(
        vec![
            note(),
            draft(),
            argument("help", "open_help", json!([])),
            effect("stored", "preference_store"),
        ],
        &[
            ("r1", "note", "draft"),
            ("r2", "note", "help"),
            ("r3", "note", "stored"),
        ],
    );
    let whole = failed(&source, &text);
    assert_eq!(dependency(&whole, "r1"), Some(DependencyKind::Value));
    assert_eq!(dependency(&whole, "r2"), Some(DependencyKind::Value));
    assert_eq!(dependency(&whole, "r3"), Some(DependencyKind::Value));
    let (mut incomplete, mut produced, mut budget) = (0, 0, 0);
    while produced < 16 {
        budget += 1;
        assert!(budget < 20_000, "no report within the tried budgets");
        let limits = Limits {
            graph_edges: budget,
            ..Limits::default()
        };
        let failure = run_with(&source, &text, limits)
            .err()
            .unwrap_or_else(|| panic!("a rule is violated at budget {budget}"));
        match failure.report {
            Some(report) => {
                assert_eq!(*report, whole, "budget {budget}");
                produced += 1;
            }
            None => {
                assert_eq!(
                    failure.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE",
                    "budget {budget}"
                );
                assert_eq!(produced, 0, "a larger budget lost the report: {budget}");
                incomplete += 1;
            }
        }
    }
    assert!(incomplete > 0);
    eprintln!("first report at an edge budget of {}", incomplete + 1);
}

/// The runtime keeps what a handler's arguments held when the event was
/// delivered, and stops the run after an await, or does not start it from
/// the queue, when one of them has since changed. So an argument decides
/// what an awaiting action does even when the action never reads it.
#[test]
fn what_a_handler_held_decides_whether_an_awaiting_action_goes_on() {
    let view = r#"<button on:click={go(note)}>Go</button>"#;
    let awaiting = with_uses(
        &notes(
            PING,
            r#"action go(unused:text){let reply=await ping(Empty{});invoke save_draft("fixed");}"#,
            view,
        ),
        "ping",
    );
    let report = failed(&awaiting, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // Before the await too: a queued run is not started.
    let before = with_uses(
        &notes(
            PING,
            r#"action go(unused:text){invoke save_draft("fixed");let reply=await ping(Empty{});}"#,
            view,
        ),
        "ping",
    );
    let report = failed(&before, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // An action that never awaits runs to its end once it has started.
    let direct = notes(
        "",
        r#"action go(unused:text){invoke save_draft("fixed");}"#,
        view,
    );
    assert_eq!(
        run(&direct, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// An observation is delivered when what its arguments evaluate to differs
/// from what was last delivered. So an argument decides whether the handler
/// runs even when the action never reads it.
#[test]
fn what_an_observation_is_given_decides_whether_it_is_delivered() {
    let source = notes(
        "",
        r#"action seen(unused:text){invoke save_draft("fixed");}"#,
        r#"<p on:observe={seen(note)}>Seen</p>"#,
    );
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    let fixed = notes(
        "",
        r#"action seen(unused:text){invoke save_draft("fixed");}"#,
        r#"<p on:observe={seen("k")}>Seen</p>"#,
    );
    assert_eq!(
        run(&fixed, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// An event policy decides whether the browser goes on with an event and
/// whether the event reaches the elements around it. So what a policy reads
/// decides the handlers of its own element and of every element it is
/// inside, for any event: a prevented key press is also a click or a
/// submission that does not happen.
#[test]
fn what_an_event_policy_reads_decides_the_handlers_around_it() {
    let inside = |outer: &str, policy: &str| {
        notes(
            "",
            STORE_FIXED,
            &format!(
                r#"<div on:{outer}={{store()}}><button on:keydown={{idle()}} event:keydown={{{policy}}}>k</button></div>"#
            ),
        )
    };
    for (outer, policy) in [
        ("keydown", r#"prevent:false,stop:note=="x""#),
        ("click", r#"prevent:note=="x",stop:false"#),
    ] {
        let report = failed(&inside(outer, policy), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{outer}"
        );
    }
    // A policy that reads nothing selected decides nothing selected.
    for policy in [
        "prevent:false,stop:false",
        r#"prevent:false,stop:event.key=="a""#,
    ] {
        assert_eq!(
            run(&inside("keydown", policy), &note_to_draft())
                .unwrap()
                .status,
            Some(ContractStatus::Checked),
            "{policy}"
        );
    }
    // A policy that reads the event of a named site: the key pressed is
    // what the site reports. Without that read the same view passes.
    let named = |stop: &str| {
        notes(
            "",
            &format!(r#"state typed:text="";{STORE_FIXED}"#),
            &format!(
                r#"<div on:keydown={{store()}}><input type="text" input="quiet" bind:value={{typed}} on:textkeydown={{idle()}} event:textkeydown={{prevent:false,stop:{stop}}}></div>"#
            ),
        )
    };
    let text = contract(
        vec![input("quiet", "actor:Editor/quiet"), draft()],
        &[("r1", "quiet", "draft")],
    );
    let report = failed(&named(r#"event.key.key=="a""#), &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(
        run(&named("false"), &text).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

fn tags_and_name_to_draft() -> String {
    contract(
        vec![
            result("tags", "read_customer", None, json!(["tags"])),
            result("name", "read_customer", None, json!(["name"])),
            draft(),
        ],
        &[("r1", "tags", "draft"), ("r2", "name", "draft")],
    )
}

/// A policy stops or prevents an event only while the element that declares
/// it is there to receive it. So the conditions, collections and gating
/// attributes between an enclosing element and that element decide the
/// enclosing element's handlers, even when the policy itself is constant.
#[test]
fn what_shows_an_element_decides_whether_its_event_policy_applies() {
    let around = |inner: &str| {
        notes(
            "",
            STORE_FIXED,
            &format!(r#"<div on:keydown={{store()}}>{inner}</div>"#),
        )
    };
    let stops = r#"<button on:keydown={idle()} event:keydown={prevent:false,stop:true}>k</button>"#;
    let plain = r#"<button on:keydown={idle()}>j</button>"#;
    for inner in [
        format!(r#"{{#if note=="x"}}{stops}{{:else}}{plain}{{/if}}"#),
        format!(r#"{{#if note=="x"}}{stops}{{/if}}"#),
        format!(r#"{{#if note=="x"}}{plain}{{:else}}<p>{stops}</p>{{/if}}"#),
        format!(r#"<span hidden={{note=="x"}}>{stops}</span>"#),
    ] {
        let report = failed(&around(&inner), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{inner}"
        );
    }
    // One stopping element per row: how many rows there are decides, and a
    // field the rows are not made from does not.
    let rows = around(&format!(
        "{{#each value_or(customer.data,blank).tags as tag key tag}}{stops}{{/each}}"
    ));
    let report = failed(&rows, &tags_and_name_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
}

/// A loop over more items than its declared limit stops the run before the
/// first iteration. So how many items the collection has decides the
/// statements after the loop as well as those inside it.
#[test]
fn how_many_items_a_loop_is_given_decides_what_follows_it() {
    let source = notes(
        "",
        r#"action count(){for t in value_or(customer.data,blank).tags limit 2{set ticks=ticks+1;}invoke save_draft("fixed");}"#,
        r#"<button on:click={count()}>c</button>"#,
    );
    let report = failed(&source, &tags_and_name_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
}

/// An output is delivered after the run that emitted it, and only if that
/// run succeeded. So what can stop the run after the `emit` decides the
/// handler the output is bound to.
#[test]
fn what_stops_a_run_decides_whether_its_outputs_are_delivered() {
    let source = notes(
        r#"component Counter{prop v:list<text>;event done:text;state n:number=0;action go(){emit done("x");for t in v limit 2{set n=n+1;}}view{<button on:click={go()}>Go</button>}}"#,
        r#"action fin(v:text){invoke save_draft("fixed");}"#,
        r#"<Counter v={value_or(customer.data,blank).tags} on:done={fin(event)}></Counter>"#,
    );
    let report = failed(&source, &tags_and_name_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(status(&report, "r2"), RuleStatus::Passed);
    // With nothing after the `emit`, the collection decides nothing.
    let source = source.replace("for t in v limit 2{set n=n+1;}", "");
    assert_eq!(
        run(&source, &tags_and_name_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

// ---------------------------------------------------------------------------
// IFC-FLOW3 (LAB-042)
// ---------------------------------------------------------------------------

/// The diagnostics of one rule, as text.
fn about(report: &Report, rule: &str) -> Vec<String> {
    let name = format!("rule {rule}");
    report
        .diagnostics
        .iter()
        .filter(|item| item.message.contains(&name))
        .map(|item| format!("{item:?}"))
        .collect()
}

fn rule_of(report: &Report, rule: &str) -> String {
    let rule = report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"));
    format!("{rule:?}")
}

fn notes_field() -> Value {
    result("notes", "read_customer", None, json!(["notes"]))
}

const BRIEF: &str = r#"action brief(){let reply=await summarize(Prompt{text:value_or(customer.data,blank).notes,style:"plain"});set summary=reply;}"#;
const BRIEF_BUTTON: &str = r#"<button on:click={brief()}>Brief</button>"#;

/// The one operation a source program was found to give the analysis that
/// it cannot follow (limit 6 of `docs/flow-contract-analysis.md`): a
/// component that is handed slot content and never renders it. The content
/// holds a named input site, and whether its element exists is not something
/// the walk can say. No source program was found whose lowering leaves a
/// value untraced (limit 7); the unit tests of `flow_contract::analysis`
/// decide rules on hand-built graphs that hold such a value.
fn unshown_site() -> String {
    notes(
        r#"component Frame{slot body();view{<p>none</p>}}"#,
        TAKE,
        r#"<Frame><fill name="body"><input type="text" input="typed_here" value={kept} on:input={take(event.value)}></fill></Frame>"#,
    )
}

/// Each IFC-FLOW3 case frozen in `resolution-cases.json`, run and compared
/// with the frozen expectation. The programs are variations of the notes
/// program above and differ from the frozen descriptions where a comment
/// says so. Test evidence for these programs only.
#[test]
fn frozen_flow_cases_hold() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../fixtures/flow-contract/resolution-cases.json"
    ))
    .unwrap();
    let to_text = || argument("p_text", "summarize", json!(["text"]));
    let value_violation = || {
        (
            notes("", BRIEF, BRIEF_BUTTON),
            contract(
                vec![notes_field(), to_text()],
                &[("rule", "notes", "p_text")],
            ),
        )
    };
    let subject = |id: &str| -> Option<(String, String)> {
        Some(match id {
            "flow.value_violation" => value_violation(),
            "flow.whole_value_includes_descendants" => (
                value_violation().0,
                contract(
                    vec![
                        result("all", "read_customer", None, json!([])),
                        argument("p_all", "summarize", json!([])),
                    ],
                    &[("rule", "all", "p_all")],
                ),
            ),
            "flow.sibling_field_passes" => (
                notes("", &BRIEF.replace(".notes", ".name"), BRIEF_BUTTON),
                value_violation().1,
            ),
            "flow.control_violation" => (
                notes(
                    "",
                    r#"action maybe(){if(value_or(customer.data,blank).notes!=""){await summarize(Prompt{text:"fixed",style:"plain"});}}"#,
                    r#"<button on:click={maybe()}>Maybe</button>"#,
                ),
                value_violation().1,
            ),
            // The clipboard adapter takes its own text type, which no
            // expression converts to. So the site is a second one,
            // `actor:Editor/clip_text`, bound to state of that type, and the
            // store is a second one of that type, `clips.body`. The
            // Reviewer copies through an activation, as the adapter
            // requires.
            "flow.store_relay_is_followed" => (
                with_uses(
                    &notes(
                        r#"data clips{body:ClipboardText="";}capability save_clip writes clips.body;"#,
                        r#"action stash(){invoke save_clip(clip);}"#,
                        r#"<input type="text" input="clip_text" bind:value={clip}><button on:click={stash()}>Stash</button>"#,
                    ),
                    "save_clip",
                )
                .replace(
                    " actor Reviewer{",
                    r#" actor Reviewer{reads clips;uses copy_text;
  state copied:text="";
  action done(result:outcome<CopyReply>){set copied="done";}
  "#,
                )
                .replace(
                    "<p>{comment}</p>",
                    r#"<p>{comment}</p><button activate:click={copy_text(CopyInput{text:clips.body})} on:activation={done(event)}>Copy</button>"#,
                ),
                contract(
                    vec![
                        input("clip", "actor:Editor/clip_text"),
                        effect("clipboard", "clipboard_write"),
                    ],
                    &[("rule", "clip", "clipboard")],
                ),
            ),
            // `summarise` of the notes program passes the note as
            // `summarize.text` and keeps the reply in `summary`.
            "flow.request_reaches_arrivals" => (
                notes(
                    "",
                    r#"action explain(){await open_help(summary);}"#,
                    r#"<button on:click={explain()}>Explain</button>"#,
                ),
                contract(
                    vec![note(), effect("open", "external_open")],
                    &[("rule", "note", "open")],
                ),
            ),
            // The language has no terminal handler. The draft is written by
            // an action that branches on whether the feed has ended in an
            // error, which a cancellation decides with every other arrival
            // of the call.
            "flow.cancellation_is_control" => (
                notes(
                    "",
                    r#"action halt(){if(note==""){cancel feed;}}action ended(){if(has_value(feed.error)){invoke save_draft("ended");}}"#,
                    r#"<button on:click={halt()}>Halt</button><button on:click={ended()}>Ended</button>"#,
                ),
                contract(vec![note(), draft()], &[("rule", "note", "draft")]),
            ),
            "flow.rendering_is_not_a_sink" => (
                base()
                    .replace(
                        " actor Reviewer{",
                        r#" actor Reviewer{uses read_customer;
  resource seen:Customer=read_customer(Empty{});
  "#,
                    )
                    .replace(
                        "<p>{comment}</p>",
                        r#"<p>{comment}</p><p>{value_or(seen.data,Customer{name:"",notes:"",contact:null,tags:[]}).notes}</p>"#,
                    ),
                contract(
                    vec![notes_field(), effect("clipboard", "clipboard_write")],
                    &[("rule", "notes", "clipboard")],
                ),
            ),
            // Differs from the frozen description: the operation that
            // cannot be followed is a component that never renders the slot
            // content holding the rule's source (`unshown_site`), not an
            // operation between two endpoints the analysis did resolve. No
            // source program was found that puts one there.
            "footprint.relevant_opaque_operation" => (
                unshown_site(),
                contract(
                    vec![input("site", "actor:Editor/typed_here"), draft()],
                    &[("rule", "site", "draft")],
                ),
            ),
            "footprint.unrelated_opaque_operation" => (
                unshown_site(),
                contract(vec![note(), draft()], &[("rule", "note", "draft")]),
            ),
            // The clipboard adapter takes its own text type, so here
            // `summarize` returns that type. The reply is kept in `clip`,
            // which the notes program copies.
            "footprint.opaque_default_is_conservative" => (
                notes(
                    "",
                    r#"action restyle(){let reply=await summarize(Prompt{text:"fixed",style:value_or(customer.data,blank).notes});set clip=reply;}"#,
                    r#"<button on:click={restyle()}>Restyle</button>"#,
                )
                .replace(
                    "capability summarize mutation(Prompt)->text;",
                    "capability summarize mutation(Prompt)->ClipboardText;",
                )
                .replace("state summary:text", "state summary:ClipboardText"),
                contract(
                    vec![notes_field(), effect("clipboard", "clipboard_write")],
                    &[("rule", "notes", "clipboard")],
                ),
            ),
            _ => return None,
        })
    };
    let mut seen = 0;
    for case in fixture["cases"].as_array().unwrap() {
        if case["stage"] != "IFC-FLOW3" {
            continue;
        }
        seen += 1;
        let id = case["id"].as_str().unwrap();
        let expect = &case["expect"];
        let code = expect.get("code").and_then(Value::as_str);
        match id {
            "exhaustion.is_incomplete" => {
                let (source, text) = value_violation();
                let limits = Limits {
                    graph_edges: 1,
                    ..Limits::default()
                };
                let failure = run_with(&source, &text, limits).err().unwrap();
                assert_eq!(Some(failure.diagnostic.code.as_str()), code, "{id}");
                assert!(failure.report.is_none(), "{id}");
                continue;
            }
            "locality.unrelated_rule_does_not_change_outcome" => {
                let (source, alone) = value_violation();
                let alone = failed(&source, &alone);
                let among = failed(
                    &source,
                    &contract(
                        vec![
                            notes_field(),
                            to_text(),
                            result("name", "read_customer", None, json!(["name"])),
                            draft(),
                        ],
                        &[("other", "name", "draft"), ("rule", "notes", "p_text")],
                    ),
                );
                assert_eq!(status(&among, "other"), RuleStatus::Passed, "{id}");
                assert_eq!(rule_of(&alone, "rule"), rule_of(&among, "rule"), "{id}");
                assert_eq!(about(&alone, "rule"), about(&among, "rule"), "{id}");
                assert_eq!(about(&among, "rule").len(), 1, "{id}");
                assert_eq!(codes(&among), [code.unwrap()], "{id}");
                assert_eq!(
                    status(&among, "rule").name(),
                    expect["rule_status"].as_str().unwrap(),
                    "{id}"
                );
                continue;
            }
            "locality.duplicate_rules_report_separately" => {
                let (source, _) = value_violation();
                let report = failed(
                    &source,
                    &contract(
                        vec![notes_field(), to_text()],
                        &[("first", "notes", "p_text"), ("second", "notes", "p_text")],
                    ),
                );
                assert_eq!(codes(&report), [code.unwrap(); 2], "{id}");
                for rule in ["first", "second"] {
                    assert_eq!(
                        status(&report, rule).name(),
                        expect["rule_status"].as_str().unwrap(),
                        "{id}"
                    );
                    assert_eq!(
                        dependency(&report, rule).map(DependencyKind::name),
                        expect.get("dependency").and_then(Value::as_str),
                        "{id}"
                    );
                    assert_eq!(about(&report, rule).len(), 1, "{id}");
                }
                continue;
            }
            _ => {}
        }
        let (source, text) = subject(id).unwrap_or_else(|| panic!("no test for frozen case {id}"));
        let report = report(&source, &text);
        assert_eq!(
            status(&report, "rule").name(),
            expect["rule_status"].as_str().unwrap(),
            "{id}"
        );
        assert_eq!(
            dependency(&report, "rule").map(DependencyKind::name),
            expect.get("dependency").and_then(Value::as_str),
            "{id}"
        );
        assert_eq!(
            report.status.map(ContractStatus::name),
            expect.get("contract_status").and_then(Value::as_str),
            "{id}"
        );
        match code {
            Some(code) => assert_eq!(codes(&report), [code], "{id}"),
            None => assert!(report.diagnostics.is_empty(), "{id}"),
        }
    }
    assert_eq!(seen, 14, "every frozen IFC-FLOW3 case is run");
}

/// A rule is decided alike whether it stands alone or among other rules:
/// the same status, dependency kind and diagnostic, byte for byte. The
/// other rules change what is propagated together and from which sinks the
/// graph is cut, and none of that reaches a result.
#[test]
fn a_rule_is_decided_alike_alone_and_among_others() {
    let source = with_clerk(&notes(
        "",
        &format!(
            r#"{BRIEF}action open(){{await open_help(note);}}action maybe(){{if(note=="x"){{invoke save_draft("fixed");}}}}"#
        ),
        &format!(
            r#"{BRIEF_BUTTON}<button on:click={{open()}}>Open</button><button on:click={{maybe()}}>Maybe</button>"#
        ),
    ));
    let nodes = || {
        vec![
            note(),
            input("why", "actor:Clerk/why"),
            notes_field(),
            result("all", "read_customer", None, json!([])),
            result("name", "read_customer", None, json!(["name"])),
            draft(),
            argument("p_text", "summarize", json!(["text"])),
            argument("p_style", "summarize", json!(["style"])),
            argument("archive", "archive", json!(["reason"])),
            effect("open", "external_open"),
            effect("clipboard", "clipboard_write"),
        ]
    };
    let rules = [
        ("r01", "note", "p_text"),
        ("r02", "note", "p_style"),
        ("r03", "note", "draft"),
        ("r04", "note", "open"),
        ("r05", "note", "clipboard"),
        ("r06", "notes", "p_text"),
        ("r07", "notes", "draft"),
        ("r08", "notes", "archive"),
        ("r09", "all", "draft"),
        ("r10", "name", "draft"),
        ("r11", "why", "archive"),
        ("r12", "why", "draft"),
        ("r13", "name", "p_text"),
    ];
    let among = report(&source, &contract(nodes(), &rules));
    let mut statuses = std::collections::BTreeSet::new();
    for rule in rules {
        let alone = report(&source, &contract(nodes(), &[rule]));
        assert_eq!(rule_of(&alone, rule.0), rule_of(&among, rule.0));
        assert_eq!(about(&alone, rule.0), about(&among, rule.0), "{}", rule.0);
        assert_eq!(alone.diagnostics.len(), about(&alone, rule.0).len());
        statuses.insert((status(&alone, rule.0).name(), dependency(&alone, rule.0)));
    }
    // The set is not all one answer.
    assert_eq!(
        statuses.into_iter().collect::<Vec<_>>(),
        [
            ("passed", None),
            ("violated", Some(DependencyKind::Value)),
            ("violated", Some(DependencyKind::Control)),
        ]
    );
    // The rule order of the contract does not reach a result either.
    let mut reversed = rules;
    reversed.reverse();
    let other = report(&source, &contract(nodes(), &reversed));
    for rule in rules {
        assert_eq!(rule_of(&other, rule.0), rule_of(&among, rule.0));
        assert_eq!(about(&other, rule.0), about(&among, rule.0));
    }
    assert_eq!(other.diagnostics, among.diagnostics);
}

/// What `Report::work` counts. Rules whose sources resolve to the same
/// places share one propagation, and a propagation is confined to the nodes
/// that reach the sinks it was run for.
#[test]
fn rules_from_one_source_share_a_propagation_confined_to_their_sinks() {
    let source = notes("", BRIEF, BRIEF_BUTTON);
    let work = |nodes: Vec<Value>, rules: &[(&str, &str, &str)]| {
        report(&source, &contract(nodes, rules)).work
    };
    let narrow = work(
        vec![note(), argument("p_style", "summarize", json!(["style"]))],
        &[("r1", "note", "p_style")],
    );
    assert_eq!(narrow.propagations, 1);
    assert!(narrow.graph_nodes > 0 && narrow.graph_edges > 0);
    assert!(
        narrow.slice_nodes < narrow.graph_nodes,
        "{narrow:?}: a sink few nodes reach is not the whole graph"
    );
    assert!(narrow.visited_nodes <= narrow.slice_nodes, "{narrow:?}");

    // Two rules from one node, and two nodes that select one site: one
    // propagation each time.
    let shared = work(
        vec![
            note(),
            input("again", "actor:Editor/note_body"),
            argument("p_style", "summarize", json!(["style"])),
            argument("p_text", "summarize", json!(["text"])),
            draft(),
        ],
        &[
            ("r1", "note", "p_style"),
            ("r2", "note", "p_text"),
            ("r3", "again", "draft"),
        ],
    );
    assert_eq!(shared.propagations, 1);
    assert!(shared.slice_nodes >= narrow.slice_nodes);

    // Two sources are two propagations, each over its own sinks.
    let two = work(
        vec![
            note(),
            notes_field(),
            argument("p_style", "summarize", json!(["style"])),
            draft(),
        ],
        &[("r1", "note", "p_style"), ("r2", "notes", "draft")],
    );
    assert_eq!(two.propagations, 2);
    assert_eq!(
        (two.graph_nodes, two.graph_edges),
        (narrow.graph_nodes, narrow.graph_edges)
    );

    // A contract whose only rule is unresolved propagates nothing.
    let none = work(
        vec![input("gone", "actor:Editor/title"), draft()],
        &[("r1", "gone", "draft")],
    );
    assert_eq!(none.propagations, 0);
}

// ---------------------------------------------------------------------------
// Dependencies the first review of IFC-FLOW3 found unfollowed, and those
// found beside them while they were closed.
// ---------------------------------------------------------------------------

const ITEMS: &str =
    r#"state items:list<text>=[];state seen:number=0;action fill(){set items=split(note,",");}"#;
const LOOKUP: &str = "capability lookup query(Reason)->text;";
const DETAIL: &str =
    r#"resource detail:text=lookup(Reason{reason:value_or(customer.data,blank).name});"#;

fn error_port(id: &str, capability: &str) -> Value {
    result(id, capability, Some("error"), json!([]))
}

/// An action that fails holds an error and one that runs is pending, and a
/// run fails when a loop is given more items than its limit. So what decides
/// whether a statement of the body fails decides the action's status,
/// whichever statement it is.
#[test]
fn what_stops_a_run_decides_the_status_of_its_action() {
    for read in ["has_value(walk.error)", "walk.pending"] {
        let source = notes(
            "",
            &format!(
                r#"{ITEMS}action walk(){{for t in items limit 2{{set seen=seen+1;}}}}action flag(){{if({read}){{invoke save_draft("fixed");}}}}"#
            ),
            r#"<button on:click={fill()}>f</button><button on:click={walk()}>w</button><button on:click={flag()}>g</button>"#,
        );
        let report = failed(&source, &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{read}"
        );
    }
    // An action with nothing that can stop it takes nothing from the note.
    let source = notes(
        "",
        &format!(
            r#"{ITEMS}action walk(){{set seen=seen+1;}}action flag(){{if(has_value(walk.error)){{invoke save_draft("fixed");}}}}"#
        ),
        r#"<button on:click={fill()}>f</button><button on:click={walk()}>w</button><button on:click={flag()}>g</button>"#,
    );
    assert_eq!(
        run(&source, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// A resource whose argument reads another resource is requested only while
/// that one is ready, so how the parent's request ends decides the child's
/// request, the child's data and the child's status.
#[test]
fn how_a_parent_resource_ends_decides_whether_its_child_is_requested() {
    let source = with_uses(
        &notes(
            LOOKUP,
            &format!(
                r#"{DETAIL}action flag(){{if(detail.pending){{invoke save_draft("fixed");}}}}action look(){{if(has_value(detail.data)){{await archive(Reason{{reason:"fixed"}});}}}}"#
            ),
            r#"<button on:click={flag()}>g</button><button on:click={look()}>l</button>"#,
        ),
        "lookup,archive",
    );
    let report = failed(
        &source,
        &contract(
            vec![
                error_port("fault", "read_customer"),
                result("notes", "read_customer", None, json!(["notes"])),
                argument("look", "lookup", json!(["reason"])),
                argument("arch", "archive", json!([])),
                draft(),
            ],
            &[
                ("r1", "fault", "look"),
                ("r2", "fault", "draft"),
                ("r3", "fault", "arch"),
                ("r4", "notes", "look"),
            ],
        ),
    );
    for rule in ["r1", "r2", "r3"] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Control),
            "{rule}"
        );
    }
    // The child's argument reads `name`; `notes` decides nothing of it.
    assert_eq!(status(&report, "r4"), RuleStatus::Passed);

    // A stream parent: its error and its end decide the child as well.
    let source = with_uses(
        &notes(
            LOOKUP,
            r#"resource detail:text=lookup(Reason{reason:value_or(feed.data,Ticket{body:""}).body});"#,
            "",
        ),
        "lookup",
    );
    let report = failed(
        &source,
        &contract(
            vec![
                error_port("fault", "ticket_feed"),
                result("end", "ticket_feed", Some("terminal"), json!([])),
                argument("look", "lookup", json!(["reason"])),
            ],
            &[("r1", "fault", "look"), ("r2", "end", "look")],
        ),
    );
    for rule in ["r1", "r2"] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Control),
            "{rule}"
        );
    }
}

/// A resource whose `ready` handler fails is failed, and its children wait
/// until the handler has finished. So what stops the handler decides the
/// resource's status and the requests of the resources that read it.
#[test]
fn a_ready_handler_that_fails_decides_the_resource_and_its_children() {
    let source = with_uses(
        &notes(
            LOOKUP,
            &format!(
                r#"{ITEMS}{DETAIL}action loaded(c:Customer){{for t in items limit 2{{set seen=seen+1;}}}}action flag(){{if(has_value(customer.error)){{invoke save_draft("fixed");}}}}"#
            ),
            r#"<button on:click={fill()}>f</button><button on:click={flag()}>g</button>"#,
        ),
        "lookup",
    )
    .replace(
        "resource customer:Customer=read_customer(Empty{});",
        "resource customer:Customer=read_customer(Empty{}) ready loaded;",
    );
    assert!(source.contains("ready loaded;"));
    let report = failed(
        &source,
        &contract(
            vec![note(), draft(), argument("look", "lookup", json!([]))],
            &[("r1", "note", "draft"), ("r2", "note", "look")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));

    // A handler nothing can stop takes nothing from the note.
    let plain = source.replace(
        "for t in items limit 2{set seen=seen+1;}",
        "set seen=seen+1;",
    );
    assert_ne!(plain, source);
    assert_eq!(
        run(
            &plain,
            &contract(
                vec![note(), draft(), argument("look", "lookup", json!([]))],
                &[("r1", "note", "draft"), ("r2", "note", "look")],
            ),
        )
        .unwrap()
        .status,
        Some(ContractStatus::Checked)
    );
}

const PAGES: &str = r#"record Row{id:text;label:text;}record Page{items:list<Row>;next_cursor:option<text>;has_more:bool;}record PageQuery{cursor:option<text>;search:text;}capability list_rows query(PageQuery)->Page;capability list_other query(PageQuery)->Page;querydef Pages(input:PageQuery)->Page{requires read:query(PageQuery)->Page;request read(input);}"#;
const CURSOR: &str = "cursor{input:cursor;items:items;key:id;next:next_cursor;more:has_more;max_pages:10;max_items:1000;max_bytes:1000000;}";

fn page_field(id: &str, name: &str) -> Value {
    result(id, "list_rows", None, json!([name]))
}

fn pages_contract() -> String {
    contract(
        vec![
            page_field("next", "next_cursor"),
            page_field("more", "has_more"),
            page_field("items", "items"),
            error_port("fault", "list_rows"),
            note(),
            argument("cur", "list_rows", json!(["cursor"])),
            argument("search", "list_rows", json!(["search"])),
            argument("all", "list_rows", json!([])),
        ],
        &[
            ("next_cur", "next", "cur"),
            ("next_search", "next", "search"),
            ("more_all", "more", "all"),
            ("items_all", "items", "all"),
            ("fault_all", "fault", "all"),
            ("note_all", "note", "all"),
        ],
    )
}

/// `append` asks for the next page: the request carries the `next` field of
/// the page before it, and it is not made when that page was the last, when
/// a declared limit was reached or when the resource failed. So the result
/// of a cursor query reaches the argument of the same query.
#[test]
fn appending_to_a_cursor_sends_what_the_page_before_returned() {
    let source = |body: &str| {
        with_uses(
            &notes(
                PAGES,
                &format!(
                    r#"resource rows:Page=use Pages(PageQuery{{cursor:null,search:"fixed"}}){{bind read=list_rows;{CURSOR}}};action more(){{{body}}}"#
                ),
                r#"<button on:click={more()}>m</button>"#,
            ),
            "list_rows",
        )
    };
    let report = failed(&source("append rows;"), &pages_contract());
    assert_eq!(dependency(&report, "next_cur"), Some(DependencyKind::Value));
    for rule in ["next_search", "more_all", "items_all", "fault_all"] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Control),
            "{rule}"
        );
    }
    assert_eq!(status(&report, "note_all"), RuleStatus::Passed);

    // What decides the `append` decides the request.
    let report = failed(&source(r#"if(note=="x"){append rows;}"#), &pages_contract());
    assert_eq!(
        dependency(&report, "note_all"),
        Some(DependencyKind::Control)
    );

    // A cursor nothing appends to requests its first page only.
    assert_eq!(
        run(&source("set ticks=ticks+1;"), &pages_contract())
            .unwrap()
            .status,
        Some(ContractStatus::Checked)
    );
}

/// A cursor's declared limits and its `more` field decide what the resource
/// reports, whether or not anything is appended.
#[test]
fn what_a_cursor_page_holds_decides_the_status_of_its_resource() {
    let source = with_uses(
        &notes(
            PAGES,
            &format!(
                r#"resource rows:Page=use Pages(PageQuery{{cursor:null,search:"fixed"}}){{bind read=list_rows;{CURSOR}}};action flag(){{if(has_value(rows.error)){{invoke save_draft("fixed");}}}}"#
            ),
            r#"<button on:click={flag()}>g</button>"#,
        ),
        "list_rows",
    );
    let report = failed(
        &source,
        &contract(
            vec![page_field("items", "items"), draft()],
            &[("r1", "items", "draft")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
}

/// The cached resources of an actor share one byte ceiling, and a cached
/// result answers a later request for the same input. So what one cached
/// resource asks for and receives decides what another reports.
#[test]
fn cached_resources_of_an_actor_decide_each_other() {
    let source = |cache: &str| {
        with_uses(
            &notes(
                PAGES,
                &format!(
                    r#"resource rows:Page=use Pages(PageQuery{{cursor:null,search:note}}){{bind read=list_rows;{cache}}};resource other:Page=use Pages(PageQuery{{cursor:null,search:"fixed"}}){{bind read=list_other;{cache}}};action flag(){{if(has_value(other.error)){{invoke save_draft("fixed");}}}}"#
                ),
                r#"<button on:click={flag()}>g</button>"#,
            ),
            "list_rows,list_other",
        )
    };
    let rules = contract(
        vec![
            note(),
            page_field("items", "items"),
            draft(),
            argument("other", "list_other", json!([])),
        ],
        &[
            ("r1", "note", "draft"),
            ("r2", "items", "draft"),
            ("r3", "note", "other"),
        ],
    );
    let report = failed(
        &source("cache{entries:4;max_bytes:131072;stale_ms:15000;}"),
        &rules,
    );
    for rule in ["r1", "r2", "r3"] {
        assert_eq!(
            dependency(&report, rule),
            Some(DependencyKind::Control),
            "{rule}"
        );
    }
    // Without a cache the two resources share nothing.
    assert_eq!(
        run(&source(""), &rules).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

const FIXED: &str = r#"action fixed(){invoke save_draft("fixed");}"#;
const FIXED_BUTTON: &str = r#"<button on:click={fixed()}>S</button>"#;
const NOTE_DIALOG: &str =
    r#"<dialog aria-label="Synthetic" open={note=="x"}><p>Synthetic</p></dialog>"#;

/// Every `<dialog>` is shown modal: while one is open, nothing outside it
/// can be interacted with, in any actor of the page. So what opens a dialog
/// decides the events of every element.
#[test]
fn an_open_dialog_decides_the_events_outside_it() {
    let source = notes("", FIXED, &format!("{NOTE_DIALOG}{FIXED_BUTTON}"));
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // The handler in another actor.
    let source = notes("", "", NOTE_DIALOG).replace(
        r#"actor Reviewer{state comment:text="";view{"#,
        &format!(
            r#"actor Reviewer{{uses save_draft;state comment:text="";{FIXED}view{{{FIXED_BUTTON}"#
        ),
    );
    assert!(source.contains("actor Reviewer{uses save_draft;"));
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // A dialog the note does not open decides nothing with it.
    let source = notes(
        "",
        FIXED,
        &format!(
            r#"<dialog aria-label="Synthetic" open={{style=="x"}}><p>Synthetic</p></dialog>{FIXED_BUTTON}"#
        ),
    );
    assert_eq!(
        run(&source, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// A host adapter asks whether a modal dialog covers the view or element it
/// acts on: an editor command is refused, a shortcut is not reported. So
/// what opens a dialog decides what a host view reports and how a call to a
/// host adapter ends.
///
/// The second case does not tell the adapter's reply from the press that
/// began the call, which the dialog decides as well. The third does: a
/// preference read at mount begins with no event, and its result depends on
/// the dialog only because the lowering gives the dialog place to every
/// host adapter, those that never ask about a dialog included (limit 33).
#[test]
fn an_open_dialog_decides_what_host_adapters_report() {
    const STYLE_DIALOG: &str =
        r#"<dialog aria-label="Synthetic" open={style=="x"}><p>Synthetic</p></dialog>"#;
    // `tick` runs when the `note_editor` host view reports.
    let source = notes("", "", NOTE_DIALOG).replace(
        "action tick(e:Visible){set ticks=ticks+1;}",
        r#"action tick(e:Visible){invoke save_draft("fixed");}"#,
    );
    assert!(source.contains(r#"action tick(e:Visible){invoke save_draft("fixed");}"#));
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // A dialog the note does not open decides nothing with it.
    let plain = source.replace(NOTE_DIALOG, STYLE_DIALOG);
    assert_ne!(plain, source);
    assert_eq!(
        run(&plain, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );

    // `done` receives how the clipboard call ended.
    let source = notes("", "", NOTE_DIALOG).replace(
        r#"Failed(error)=>{set copied="failed";}"#,
        r#"Failed(error)=>{invoke save_draft("fixed");}"#,
    );
    assert!(source.contains(r#"Failed(error)=>{invoke save_draft("fixed");}"#));
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    let plain = source.replace(NOTE_DIALOG, STYLE_DIALOG);
    assert_ne!(plain, source);
    assert_eq!(
        run(&plain, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );

    // A preference read at mount, and a resource that asks with what it
    // returned: no event lies between the dialog and the request.
    let source = |dialog: &str| {
        with_uses(
            &notes(
                &format!("{SAVED}{LOOKUP}"),
                r#"resource mine:Saved=pref_get(Empty{});resource detail:text=lookup(Reason{reason:value_or(value_or(mine.data,Saved{value:null}).value,"")});"#,
                dialog,
            ),
            "pref_get,lookup",
        )
    };
    let rules = contract(
        vec![note(), argument("look", "lookup", json!([]))],
        &[("r1", "note", "look")],
    );
    let report = failed(&source(NOTE_DIALOG), &rules);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(
        run(&source(STYLE_DIALOG), &rules).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// A popup is shown only while its anchor is, and only the popup shown last
/// is asked to close. So what shows the anchor, or another popup, decides
/// the events of a popup.
#[test]
fn what_shows_an_anchor_decides_the_events_of_its_popup() {
    let source = notes(
        "",
        r#"state shown:bool=true;action fixed(){invoke save_draft("fixed");}"#,
        r#"{#if note=="x"}<button id="opener">o</button>{/if}<div popover={shown} anchor="opener" on:cancel={fixed()}><p>Synthetic</p></div>"#,
    );
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // An anchor the note does not show decides nothing with it.
    let plain = source.replace(r#"{#if note=="x"}"#, r#"{#if style=="x"}"#);
    assert_ne!(plain, source);
    assert_eq!(
        run(&plain, &note_to_draft()).unwrap().status,
        Some(ContractStatus::Checked)
    );

    // Another popup, which the note shows.
    let source = |other: &str| {
        notes(
            "",
            r#"state shown:bool=true;action fixed(){invoke save_draft("fixed");}"#,
            &format!(
                r#"<button id="one">o</button><button id="two">o</button><div popover={{{other}}} anchor="one"><p>Synthetic</p></div><div popover={{shown}} anchor="two" on:cancel={{fixed()}}><p>Synthetic</p></div>"#
            ),
        )
    };
    let report = failed(&source(r#"note=="x""#), &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(
        run(&source(r#"style=="x""#), &note_to_draft())
            .unwrap()
            .status,
        Some(ContractStatus::Checked)
    );
}

/// A view-owned behavior lives while its container is shown: its resources
/// are requested, its actions run and its state is kept only then. The
/// compiler writes that condition into each of them, and the lowering
/// follows what it wrote. Only a resource request is asserted here.
#[test]
fn what_shows_a_behavior_scope_decides_the_requests_of_its_behavior() {
    let source = with_uses(
        &notes(
            &format!(
                r#"{LOOKUP}behavior Finder(){{requires read:query(Reason)->text;resource found:text=read(Reason{{reason:"fixed"}});output answer:text=value_or(found.data,"");}}"#
            ),
            r#"use side=Finder() lifetime view {bind read=lookup;output answer=side_answer;}"#,
            r#"{#if note=="x"}<section behavior-scope="side"><p>{side_answer}</p></section>{/if}"#,
        ),
        "lookup",
    );
    let report = failed(
        &source,
        &contract(
            vec![note(), argument("look", "lookup", json!([]))],
            &[("r1", "note", "look")],
        ),
    );
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    // A container the note does not show decides nothing with it.
    let plain = source.replace(r#"{#if note=="x"}"#, r#"{#if style=="x"}"#);
    assert_ne!(plain, source);
    assert_eq!(
        run(
            &plain,
            &contract(
                vec![note(), argument("look", "lookup", json!([]))],
                &[("r1", "note", "look")],
            ),
        )
        .unwrap()
        .status,
        Some(ContractStatus::Checked)
    );
}

/// A command on one member of a resource family fails the run when the
/// family holds no member under the key it names, so the key decides every
/// statement after the command.
#[test]
fn a_keyed_command_that_names_no_member_stops_the_run() {
    let source = |key: &str| {
        with_uses(
            &notes(
                PAGES,
                &format!(
                    r#"state stages:list<text>=["a","b"];resource family board:Page=use Pages(map(stages,stage=>PageQuery{{cursor:null,search:stage}})){{bind read=list_rows;family{{key:search;max_instances:6;}}{CURSOR}}};action more(){{append board({key});invoke save_draft("fixed");}}"#
                ),
                r#"<button on:click={more()}>m</button>"#,
            ),
            "list_rows",
        )
    };
    let rules = contract(vec![note(), draft()], &[("r1", "note", "draft")]);
    let report = failed(&source("note"), &rules);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // A key the note does not decide leaves the write undecided by it.
    assert_eq!(
        run(&source(r#""a""#), &rules).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

/// An editor refuses a command while a modal dialog covers it. A command is
/// sent only from a run an event or an interaction began (a `ready` handler
/// may not send one), and a dialog decides those events, so what opens a
/// dialog decides what a command leaves in the editor and with it the images
/// the editor requests. The program is the repository's document editor
/// example with a dialog added, and without the handlers through which the
/// editor's own reports or a reload reach what it is given.
#[test]
fn an_open_dialog_decides_what_a_command_leaves_in_an_editor() {
    let variant = |open: &str| {
        let mut source = include_str!("../examples/uix-document-editor.wodget").to_owned();
        let mut swap = |from: &str, to: &str| {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source = source.replace(from, to);
        };
        swap(
            "    state link_address: text = \"https://example.test/notes\";\n",
            "    state link_address: text = \"https://example.test/notes\";\n    state cover: text = \"\";\n",
        );
        swap(
            "    action changed(output: EditorOutput) lifetime actor {",
            "    action seen(output: EditorOutput) lifetime actor {\n      set message = \"Seen\";\n    }\n    action changed(output: EditorOutput) lifetime actor {",
        );
        swap("on:event={changed(event)}", "on:event={seen(event)}");
        swap(
            r#"<button class="tool reload" on:click={reload()}>Reload saved document</button>"#,
            "",
        );
        swap(
            "<h1>Project notebook</h1>",
            &format!(
                r#"<h1>Project notebook</h1><input input="cover" aria-label="Cover" bind:value={{cover}}><dialog aria-label="Synthetic" open={{{open}}}><p>Synthetic</p></dialog>"#
            ),
        );
        source
    };
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    let text = contract(
        vec![
            input("cover", "actor:main/cover"),
            effect("assets", "asset_request"),
        ],
        &[("r1", "cover", "assets")],
    );
    let check = |source: &str| {
        let program = parser::parse(source).unwrap_or_else(|error| panic!("{error}"));
        let contract =
            Contract::from_boundary(Some(&text)).unwrap_or_else(|error| panic!("{error:?}"));
        check::check_profile_with_contract(
            &program,
            &policy,
            Profile::Uix1,
            ContractOptions {
                contract: &contract,
                limits: Limits::default(),
            },
        )
        .map(|checked| checked.flow_contract().clone())
    };
    let failure = check(&variant(r#"cover=="x""#)).expect_err("the contract fails");
    let report = *failure
        .report
        .unwrap_or_else(|| panic!("not a contract failure: {}", failure.diagnostic));
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));

    // A dialog the site does not open decides nothing with it.
    let passed =
        check(&variant("loading")).unwrap_or_else(|failure| panic!("{}", failure.diagnostic));
    assert_eq!(passed.status, Some(ContractStatus::Checked));
}

/// A reader follows a link only when the person can reach it: not while a
/// modal dialog that does not hold the reader is open. So what opens a
/// dialog decides the navigation a link of the document asks for.
#[test]
fn an_open_dialog_decides_the_links_a_reader_follows() {
    let variant = |open: &str| {
        let (mut source, policy) = reader_with_navigation("main");
        let mut swap = |from: &str, to: &str| {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source = source.replace(from, to);
        };
        swap(
            "    state loading: bool = true;\n",
            "    state loading: bool = true;\n    state cover: text = \"\";\n",
        );
        // Without the controls through which an interaction reaches what the
        // reader is given, so the document comes from the loaded resource
        // alone.
        swap(
            r#"<textarea input="source_text" class="source" bind:value={source}>"#,
            r#"<textarea class="source" bind:value={message}>"#,
        );
        for button in [
            r#"<button class="parse" on:click={parse_source()}>Parse stored source</button>"#,
            r#"<button class="export" on:click={export_source()}>Export snapshot</button>"#,
            r#"<button class="large" on:click={load_large()}>Load large fixture</button>"#,
            r#"<button class="clear" on:click={clear()}>Clear actor values</button>"#,
            r#"<button class="remove" on:click={remove_snapshot()}>Remove snapshot component</button>"#,
        ] {
            swap(button, "");
        }
        // And without the write through which a parsed document, which a
        // host adapter returns, reaches the reader.
        swap(
            "set current = parsed.document;",
            "set copied = parsed.document;",
        );
        swap(
            "<h1>Document reader showcase</h1>",
            &format!(
                r#"<h1>Document reader showcase</h1><input input="cover" aria-label="Cover" bind:value={{cover}}><dialog aria-label="Synthetic" open={{{open}}}><p>Synthetic</p></dialog>"#
            ),
        );
        (source, policy)
    };
    let text = contract(
        vec![
            input("cover", "actor:main/cover"),
            argument("opened", "open_link", json!([])),
            effect("external", "external_open"),
        ],
        &[("r1", "cover", "opened"), ("r2", "cover", "external")],
    );
    let (source, policy) = variant(r#"cover=="x""#);
    let report = checked_report(&source, &policy, &text);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
    assert_eq!(dependency(&report, "r2"), Some(DependencyKind::Control));

    // A dialog the site does not open decides nothing with it.
    let (source, policy) = variant("loading");
    let report = checked_report(&source, &policy, &text);
    assert_eq!(report.status, Some(ContractStatus::Checked));
}

// ---------------------------------------------------------------------------
// Dependencies the second review of IFC-FLOW3 found unfollowed.
// ---------------------------------------------------------------------------

/// The first page of a cursor query is asked for with no cursor. A request
/// whose cursor field is not null is refused whole, so what that field
/// holds decides every other field of the request.
#[test]
fn a_cursor_field_that_is_not_null_refuses_the_whole_request() {
    let source = |cursor: &str| {
        with_uses(
            &notes(
                PAGES,
                &format!(
                    r#"state tok:option<text>=null;action settok(){{if(note=="x"){{set tok="c";}}}}resource rows:Page=use Pages(PageQuery{{cursor:{cursor},search:style}}){{bind read=list_rows;{CURSOR}}};"#
                ),
                r#"<button on:click={settok()}>t</button>"#,
            ),
            "list_rows",
        )
    };
    let rules = contract(
        vec![
            note(),
            argument("cur", "list_rows", json!(["cursor"])),
            argument("search", "list_rows", json!(["search"])),
        ],
        &[
            ("note_cur", "note", "cur"),
            ("note_search", "note", "search"),
        ],
    );
    let report = failed(&source("tok"), &rules);
    assert_eq!(
        dependency(&report, "note_cur"),
        Some(DependencyKind::Control)
    );
    assert_eq!(
        dependency(&report, "note_search"),
        Some(DependencyKind::Control)
    );

    // A cursor field the note does not decide.
    assert_eq!(
        run(&source("null"), &rules).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

const HOT: &str = "record Hot{enabled:bool;}record Pressed{}capability hot_a view(Hot)->Pressed;capability hot_b view(Hot)->Pressed;";
const HOT_ACTIONS: &str = r#"action nothing(e:Pressed){set ticks=ticks;}action go(e:Pressed){invoke save_draft("fixed");}action noop(){set ticks=ticks;}"#;
const HOT_GO: &str =
    r#"<host capability="hot_b" value={Hot{enabled:true}} on:event={go(event)}></host>"#;

fn hot_a(enabled: &str) -> String {
    format!(
        r#"<host capability="hot_a" value={{Hot{{enabled:{enabled}}}}} on:event={{nothing(event)}}></host>"#
    )
}

/// A shortcut view that reports a key press prevents it, and a shortcut
/// view does not report a press that was prevented. So what one shortcut
/// view of the page is given decides whether another reports, in either
/// order and across actors.
#[test]
fn what_a_shortcut_view_is_given_decides_whether_another_reports() {
    let source = |view: &str| with_uses(&notes(HOT, HOT_ACTIONS, view), "hot_a,hot_b");
    let decided = hot_a(r#"note=="x""#);
    for view in [format!("{decided}{HOT_GO}"), format!("{HOT_GO}{decided}")] {
        let report = failed(&source(&view), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{view}"
        );
    }
    // A view the note does not decide.
    let plain = hot_a(r#"style=="x""#);
    assert_eq!(
        run(&source(&format!("{plain}{HOT_GO}")), &note_to_draft())
            .unwrap()
            .status,
        Some(ContractStatus::Checked)
    );

    // The view that reports is in another actor.
    let source = with_uses(&notes(HOT, HOT_ACTIONS, &decided), "hot_a").replace(
        r#"actor Reviewer{state comment:text="";view{"#,
        &format!(
            r#"actor Reviewer{{uses save_draft,hot_b;state comment:text="";action go(e:Pressed){{invoke save_draft("fixed");}}view{{{HOT_GO}"#
        ),
    );
    assert!(source.contains("actor Reviewer{uses save_draft,hot_b;"));
    let report = failed(&source, &note_to_draft());
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Control));
}

/// An element whose event policy prevents or stops a key press keeps a
/// shortcut view from reporting it, wherever the element is. So what the
/// policy reads, and what shows its element, decides whether a shortcut
/// view reports.
#[test]
fn an_event_policy_decides_whether_a_shortcut_view_reports() {
    let source = |element: &str| {
        with_uses(
            &notes(HOT, HOT_ACTIONS, &format!("{element}{HOT_GO}")),
            "hot_b",
        )
    };
    for element in [
        r#"<button on:keydown={noop()} event:keydown={prevent:note=="x",stop:false}>p</button>"#,
        r#"<button on:keydown={noop()} event:keydown={prevent:false,stop:note=="x"}>p</button>"#,
        r#"{#if note=="x"}<button on:keydown={noop()} event:keydown={prevent:true,stop:false}>p</button>{/if}"#,
    ] {
        let report = failed(&source(element), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{element}"
        );
    }
    // A policy the note does not decide.
    assert_eq!(
        run(
            &source(
                r#"<button on:keydown={noop()} event:keydown={prevent:style=="x",stop:false}>p</button>"#
            ),
            &note_to_draft()
        )
        .unwrap()
        .status,
        Some(ContractStatus::Checked)
    );
}

const FOCUS: &str = r#"type FocusStatus=enum{values:["focused","not_mounted","not_focusable","blocked_by_modal"];};record FocusInput{target:element_ref<focusable>;prevent_scroll:bool;}union FocusReply{Ok(FocusStatus);Error(Problem);}capability focus_input mutation(FocusInput)->FocusReply;"#;
const FOCUS_ACTIONS: &str = r#"ref field:element_ref<text_input>;action go(){let r=await focus_input(FocusInput{target:field,prevent_scroll:true});match(r){Ok(s)=>{if(text(s)=="focused"){invoke save_draft("fixed");}}Error(e)=>{}}}"#;

/// The focus adapter replies by whether the element its target names is
/// mounted, shown and enabled. So what mounts and what gates an element
/// that carries a reference decides how a focus call ends.
#[test]
fn what_mounts_a_referenced_element_decides_how_a_focus_call_ends() {
    let source = |view: &str| {
        with_uses(
            &notes(
                FOCUS,
                FOCUS_ACTIONS,
                &format!(r#"{view}<button on:click={{go()}}>g</button>"#),
            ),
            "focus_input",
        )
    };
    for view in [
        r#"{#if note=="x"}<input type="text" bind:value={summary} ref={field}>{/if}"#,
        r#"<input type="text" bind:value={summary} ref={field} disabled={note=="x"}>"#,
        r#"<section hidden={note=="x"}><input type="text" bind:value={summary} ref={field}></section>"#,
    ] {
        let report = failed(&source(view), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{view}"
        );
    }
    // An element the note neither mounts nor gates.
    for view in [
        r#"<input type="text" bind:value={summary} ref={field}>"#,
        r#"{#if style=="x"}<input type="text" bind:value={summary} ref={field}>{/if}"#,
    ] {
        assert_eq!(
            run(&source(view), &note_to_draft()).unwrap().status,
            Some(ContractStatus::Checked),
            "{view}"
        );
    }
}

const SCROLL: &str = r#"type ScrollBlock=enum{values:["start","center","end","nearest"];};type ScrollBehavior=enum{values:["instant","smooth"];};type ScrollStatus=enum{values:["applied","not_mounted"];};record ScrollInput{target:element_ref<element>;block:ScrollBlock;behavior:ScrollBehavior;}union ScrollReply{Ok(ScrollStatus);Error(Problem);}capability scroll_view mutation(ScrollInput)->ScrollReply;"#;
const SCROLL_ACTIONS: &str = r#"ref box:element_ref<scroll_container>;ref spot:element_ref<element>;action go(){let r=await scroll_view(ScrollInput{target:spot,block:ScrollBlock::literal("start"),behavior:ScrollBehavior::literal("instant")});match(r){Ok(s)=>{if(text(s)=="applied"){invoke save_draft("fixed");}}Error(e)=>{}}}"#;

/// The scroll adapter replies by whether its target and the scroller around
/// it are mounted and shown.
#[test]
fn what_mounts_a_scroll_target_decides_how_a_scroll_call_ends() {
    let source = |view: &str| {
        with_uses(
            &notes(
                SCROLL,
                SCROLL_ACTIONS,
                &format!(r#"{view}<button on:click={{go()}}>g</button>"#),
            ),
            "scroll_view",
        )
    };
    for view in [
        r#"<div ref={box} scroll-root="true">{#if note=="x"}<div ref={spot}>s</div>{/if}</div>"#,
        r#"<div ref={box} scroll-root="true" hidden={note=="x"}><div ref={spot}>s</div></div>"#,
    ] {
        let report = failed(&source(view), &note_to_draft());
        assert_eq!(
            dependency(&report, "r1"),
            Some(DependencyKind::Control),
            "{view}"
        );
    }
    assert_eq!(
        run(
            &source(r#"<div ref={box} scroll-root="true"><div ref={spot}>s</div></div>"#),
            &note_to_draft()
        )
        .unwrap()
        .status,
        Some(ContractStatus::Checked)
    );
}

#[test]
fn nested_list_option_and_shared_schema_paths_resolve_and_check_end_to_end() {
    let top = r#"
record LeafItem {
  secret: text;
  public: text;
}
record NestedLayer {
  items: list<option<LeafItem>>;
  fallback: LeafItem;
}
record MatrixEnvelope {
  layers: list<list<NestedLayer>>;
  primary: option<NestedLayer>;
}
capability load_matrix query(Empty) -> MatrixEnvelope;
capability send_matrix mutation(MatrixEnvelope) -> text;
"#;
    let actions = r#"
resource mat: MatrixEnvelope = load_matrix(Empty{});
derive blank_leaf: LeafItem = LeafItem { secret: "", public: "" };
derive blank_layer: NestedLayer = NestedLayer { items: [], fallback: blank_leaf };
derive blank_mat: MatrixEnvelope = MatrixEnvelope { layers: [], primary: null };
action relay_matrix() {
  let _r = await send_matrix(value_or(mat.data, blank_mat));
}
"#;
    let view = r#"<button on:click={relay_matrix()}>Relay</button>"#;
    let source = with_uses(&notes(top, actions, view), "load_matrix,send_matrix");

    // Deeply nested List<List<Record<List<Option<Record>>>>> paths (reusing deduplicated
    // List/Option TypeTable nodes) resolve cleanly over the shared TypeTable, preserving
    // field-level separation and exact UnresolvedReason on invalid fields.
    let report = failed(
        &source,
        &contract(
            vec![
                result(
                    "deep_secret",
                    "load_matrix",
                    None,
                    json!(["layers", {"each":true}, {"each":true}, "items", {"each":true}, {"variant":"some"}, "secret"]),
                ),
                result(
                    "deep_public",
                    "load_matrix",
                    None,
                    json!(["layers", {"each":true}, {"each":true}, "items", {"each":true}, {"variant":"some"}, "public"]),
                ),
                argument(
                    "send_deep_secret",
                    "send_matrix",
                    json!(["layers", {"each":true}, {"each":true}, "items", {"each":true}, {"variant":"some"}, "secret"]),
                ),
                argument(
                    "send_deep_public",
                    "send_matrix",
                    json!(["layers", {"each":true}, {"each":true}, "items", {"each":true}, {"variant":"some"}, "public"]),
                ),
                result(
                    "bad_nested_field",
                    "load_matrix",
                    None,
                    json!(["primary", {"variant":"some"}, "items", {"each":true}, {"variant":"some"}, "nonexistent"]),
                ),
                draft(),
            ],
            &[
                ("r_leak", "deep_secret", "send_deep_secret"),
                ("r_disjoint", "deep_secret", "send_deep_public"),
                ("r_public_ok", "deep_public", "send_deep_secret"),
                ("r_bad", "bad_nested_field", "draft"),
            ],
        ),
    );
    assert_eq!(status(&report, "r_leak"), RuleStatus::Violated);
    assert_eq!(dependency(&report, "r_leak"), Some(DependencyKind::Value));
    assert_eq!(status(&report, "r_disjoint"), RuleStatus::Passed);
    assert_eq!(status(&report, "r_public_ok"), RuleStatus::Passed);
    assert_eq!(status(&report, "r_bad"), RuleStatus::Unresolved);
    let bad_node = report
        .nodes
        .iter()
        .find(|n| n.id == "bad_nested_field")
        .expect("bad_nested_field node");
    assert_eq!(bad_node.unresolved, Some(UnresolvedReason::UnknownField));
    assert!(!bad_node.used);
}

#[test]
fn rejected_unseen_and_unsupported_endpoint_distinctions_are_preserved() {
    // 0. Contract parser rejects non-empty field_path on `error` port (fields: false).
    assert!(
        Contract::from_boundary(Some(&contract(
            vec![
                result(
                    "err_field",
                    "read_customer",
                    Some("error"),
                    json!(["notes"])
                ),
                draft(),
            ],
            &[("r_err_field", "err_field", "draft")],
        )))
        .is_err()
    );

    // 1. Rejected: `item` port on query -> Unresolved / PortNotOnOperationKind.
    // 2. Rejected: unknown field on unused capability -> Unresolved / UnknownField (still validated!).
    // 3. Unseen (valid unused capability & unused host effect) -> Resolved with used=false, rule Passed.
    // 4. Unseen (uninstantiated component input site) -> Resolved with used=false, rule Passed.
    let source = notes(FIELD, "", "");
    let report = failed(
        &source,
        &contract(
            vec![
                result("item_on_query", "read_customer", Some("item"), json!([])),
                argument("unused_bad", "archive", json!(["nonexistent"])),
                argument("unused_valid", "archive", json!(["reason"])),
                effect("unused_effect", "route_publish"),
                input("unshown_comp", "component:NoteField/body"),
                note(),
                draft(),
            ],
            &[
                ("r_bad_port", "item_on_query", "draft"),
                ("r_unused_bad", "note", "unused_bad"),
                ("r_unused_valid", "note", "unused_valid"),
                ("r_unused_effect", "note", "unused_effect"),
                ("r_unshown_comp", "unshown_comp", "draft"),
            ],
        ),
    );
    assert_eq!(status(&report, "r_bad_port"), RuleStatus::Unresolved);
    assert_eq!(status(&report, "r_unused_bad"), RuleStatus::Unresolved);
    assert_eq!(status(&report, "r_unused_valid"), RuleStatus::Passed);
    assert_eq!(status(&report, "r_unused_effect"), RuleStatus::Passed);
    assert_eq!(status(&report, "r_unshown_comp"), RuleStatus::Passed);

    let node = |id: &str| report.nodes.iter().find(|n| n.id == id).unwrap();
    assert_eq!(
        node("item_on_query").unresolved,
        Some(UnresolvedReason::PortNotOnOperationKind)
    );
    assert_eq!(
        node("unused_bad").unresolved,
        Some(UnresolvedReason::UnknownField)
    );
    assert_eq!(
        (node("unused_valid").unresolved, node("unused_valid").used),
        (None, false)
    );
    assert_eq!(
        (node("unused_effect").unresolved, node("unused_effect").used),
        (None, false)
    );
    assert_eq!(
        (node("unshown_comp").unresolved, node("unshown_comp").used),
        (None, false)
    );
}

#[test]
fn cached_and_cap_bypassed_end_to_end_analysis_produce_identical_reports() {
    let source = r#"app "CacheParityE2E" {layout workspace;
 record Contact{email:text;}
 union Status{Active(text);Idle;}
 record Customer{name:text;notes:text;contact:option<Contact>;tags:list<text>;status:Status;}
 record Empty{}
 record Opened{}
 data drafts{body:text="";}
 capability load_a query(Empty)->Customer;
 capability load_b query(Empty)->Customer;
 capability save_a mutation(Customer)->Status;
 capability unused_op mutation(Customer)->Customer;
 capability open_help mutation(text)->Opened;
 capability save_draft writes drafts.body;
 actor Alpha{reads drafts;uses load_a,load_b,save_a,open_help,save_draft;
  state note:text="";
  resource ra:Customer=load_a(Empty{});
  resource rb:Customer=load_b(Empty{});
  derive blank:Customer=Customer{name:"",notes:"",contact:null,tags:[],status:Status::Idle()};
  action push(){let _s=await save_a(value_or(ra.data,blank));invoke save_draft(value_or(rb.data,blank).notes);}
  action help(){await open_help(note);}
  view{
   <input input="alpha_note" bind:value={note}>
   <button on:click={push()}>Push</button>
   <button on:click={help()}>Help</button>
  }
 }
 actor Beta{reads drafts;uses load_a,save_a,open_help;
  state other:text="";
  resource ra:Customer=load_a(Empty{});
  derive blank:Customer=Customer{name:"",notes:"",contact:null,tags:[],status:Status::Idle()};
  action push(){let _s=await save_a(value_or(ra.data,blank));}
  view{
   <input input="beta_note" bind:value={other}>
   <button on:click={push()}>Push</button>
  }
 }
}"#;
    let program = parser::parse(source).expect("parse program");
    let pol = policy(&program);
    let contract_json = contract(
        vec![
            input("alpha_in", "actor:Alpha/alpha_note"),
            input("alpha_in_dup", "actor:Alpha/alpha_note"),
            input("bad_in", "actor:Alpha/missing_input"),
            result(
                "ra_email",
                "load_a",
                None,
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            result(
                "ra_email_dup",
                "load_a",
                None,
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            result(
                "rb_email",
                "load_b",
                None,
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            result("rb_notes", "load_b", None, json!(["notes"])),
            result("ra_tags", "load_a", None, json!(["tags", {"each":true}])),
            result(
                "unused_valid_src",
                "unused_op",
                None,
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            result("unused_bad_src", "unused_op", None, json!(["nonexistent"])),
            result("ra_bad_field", "load_a", None, json!(["missing_field"])),
            result(
                "ra_bad_variant",
                "load_a",
                None,
                json!(["contact", {"variant":"none"}]),
            ),
            result(
                "ra_not_list",
                "load_a",
                None,
                json!(["notes", {"each":true}]),
            ),
            result("ra_not_trav", "load_a", None, json!(["name", "sub"])),
            argument(
                "save_email",
                "save_a",
                json!(["contact", {"variant":"some"}, "email"]),
            ),
            argument(
                "save_active",
                "save_a",
                json!(["status", {"variant":"Active"}]),
            ),
            argument("unused_valid_sink", "unused_op", json!(["notes"])),
            argument(
                "unused_bad_sink",
                "unused_op",
                json!(["notes", {"each":true}]),
            ),
            draft(),
            effect("open", "external_open"),
            effect("open_dup", "external_open"),
            effect("unused_eff", "route_publish"),
        ],
        &[
            ("r_leak_email", "ra_email", "save_email"),
            ("r_leak_email_dup", "ra_email_dup", "save_email"),
            ("r_disjoint_email", "rb_email", "save_email"),
            ("r_leak_notes_draft", "rb_notes", "draft"),
            ("r_tags_active_ok", "ra_tags", "save_active"),
            ("r_open_leak", "alpha_in", "open"),
            ("r_open_leak_dup", "alpha_in_dup", "open_dup"),
            ("r_unused_ok", "unused_valid_src", "unused_valid_sink"),
            ("r_unused_eff_ok", "alpha_in", "unused_eff"),
            ("r_bad_in", "bad_in", "draft"),
            ("r_unused_bad_src", "unused_bad_src", "draft"),
            ("r_unused_bad_sink", "alpha_in", "unused_bad_sink"),
            ("r_bad_field", "ra_bad_field", "draft"),
            ("r_bad_variant", "ra_bad_variant", "draft"),
            ("r_not_list", "ra_not_list", "draft"),
            ("r_not_trav", "ra_not_trav", "draft"),
        ],
    );
    let parsed_contract =
        Contract::from_boundary(Some(&contract_json)).expect("parse boundary contract");

    let run_with_cache_cap = |cap: Option<u64>| -> Report {
        let exec = || {
            let err = check::check_profile_with_contract(
                &program,
                &pol,
                Profile::Uix1,
                ContractOptions {
                    contract: &parsed_contract,
                    limits: Limits::default(),
                },
            )
            .map(|checked| checked.flow_contract().clone())
            .expect_err("contract contains expected violations and unresolved nodes");
            *err.report.expect("contract report")
        };
        match cap {
            Some(value) => {
                let mut lim = wodget::limits::CompilerLimits::default();
                lim.set("flow_contract_nodes", value)
                    .expect("set flow_contract_nodes");
                lim.run(exec)
            }
            None => exec(),
        }
    };

    let full_cache = run_with_cache_cap(None);
    let cap_one = run_with_cache_cap(Some(1));
    let cap_two = run_with_cache_cap(Some(2));

    for (label, other) in [("cap=1", &cap_one), ("cap=2", &cap_two)] {
        assert_eq!(full_cache.status, other.status, "status mismatch ({label})");
        assert_eq!(full_cache.nodes, other.nodes, "nodes mismatch ({label})");
        assert_eq!(full_cache.rules, other.rules, "rules mismatch ({label})");
        assert_eq!(
            full_cache.diagnostics, other.diagnostics,
            "diagnostics mismatch ({label})"
        );
    }

    assert_eq!(status(&full_cache, "r_leak_email"), RuleStatus::Violated);
    assert_eq!(
        status(&full_cache, "r_leak_email_dup"),
        RuleStatus::Violated
    );
    assert_eq!(status(&full_cache, "r_disjoint_email"), RuleStatus::Passed);
    assert_eq!(
        status(&full_cache, "r_leak_notes_draft"),
        RuleStatus::Violated
    );
    assert_eq!(status(&full_cache, "r_tags_active_ok"), RuleStatus::Passed);
    assert_eq!(status(&full_cache, "r_open_leak"), RuleStatus::Violated);
    assert_eq!(status(&full_cache, "r_open_leak_dup"), RuleStatus::Violated);
    assert_eq!(status(&full_cache, "r_unused_ok"), RuleStatus::Passed);
    assert_eq!(status(&full_cache, "r_unused_eff_ok"), RuleStatus::Passed);
    for bad in [
        "r_bad_in",
        "r_unused_bad_src",
        "r_unused_bad_sink",
        "r_bad_field",
        "r_bad_variant",
        "r_not_list",
        "r_not_trav",
    ] {
        assert_eq!(status(&full_cache, bad), RuleStatus::Unresolved, "{bad}");
    }
}

#[test]
fn allow_only_enforces_closed_outward_sink_universe_new_caps_empty_allow_and_fields() {
    fn v2_contract(
        nodes: Vec<Value>,
        edges: &[(&str, &str, &str)],
        restrictions: &[(&str, &str, &[&str])],
    ) -> String {
        let edges: Vec<Value> = edges
            .iter()
            .map(|(id, from, to)| json!({"id": id, "from": from, "to": to, "label": "forbid"}))
            .collect();
        let restrictions: Vec<Value> = restrictions
            .iter()
            .map(|(id, from, allow)| json!({"id": id, "from": from, "allow": allow, "label": "allow_only"}))
            .collect();
        json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": edges,
            "restrictions": restrictions
        })
        .to_string()
    }

    // 1. Field-level allow_only on submit_claim.request.ssn + NoOutwardEffect focus adapter +
    //    newly added audit_log capability & store_write lobby_post.
    let policy: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {
            "lobby": {"fields": {"msg": "text"}}
        },
        "capabilities": {
            "post_lobby": {"store": "lobby", "field": "msg"}
        },
        "records": {
            "ClaimMeta": {"tag": "text", "region": "text"},
            "ClaimInput": {"ssn": "text", "notes": "text", "meta": {"record": "ClaimMeta"}},
            "Empty": {},
            "FocusStatus": {"ok": "bool"},
            "FocusInput": {"target": {"elementref": "focusable"}, "prevent_scroll": "bool"}
        },
        "scalars": {
            "FocusStatusEnum": {"kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"]},
            "FocusError": {"kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]},
            "FocusRetry": {"kind": "enum", "values": ["never", "explicit", "reconcile"]},
            "FocusMessage": {"kind": "text", "max_utf8_bytes": 512}
        },
        "unions": {
            "FocusReply": {"Ok": {"record": "FocusStatusEnum"}, "Error": {"record": "FocusProblem"}}
        },
        "actors": {
            "Intake": {"reads": [], "uses": ["submit_claim", "audit_log", "post_lobby", "open_ext", "focus_el"]}
        },
        "operations": {
            "submit_claim": {"kind": "mutation", "input": {"record": "ClaimInput"}, "output": {"record": "Empty"}, "binding": "submit_claim"},
            "audit_log": {"kind": "mutation", "input": "text", "output": {"record": "Empty"}, "binding": "audit_log"},
            "open_ext": {"kind": "mutation", "input": "text", "output": {"record": "Empty"}, "binding": "open_ext"},
            "focus_el": {"kind": "mutation", "input": {"record": "FocusInput"}, "output": {"record": "FocusReply"}, "binding": "focus_el"}
        },
        "providers": {
            "submit_claim": {"transport": "json", "path": "/api/claim"},
            "audit_log": {"transport": "json", "path": "/api/audit"},
            "open_ext": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["example.test"]}},
            "focus_el": {"transport": "host", "adapter": "focus"}
        }
    }))
    .unwrap();
    // Fix FocusProblem record into policy cleanly.
    let mut policy_json = serde_json::to_value(&policy).unwrap();
    policy_json["records"]["FocusProblem"] = json!({
        "code": {"record": "FocusError"},
        "retry": {"record": "FocusRetry"},
        "message": {"record": "FocusMessage"}
    });
    let policy: Policy = serde_json::from_value(policy_json).unwrap();

    let make_program = |actions: &str| {
        let src = format!(
            r#"app "AllowOnlySuite" {{
                layout workspace;
                record ClaimMeta {{ tag: text; region: text; }}
                record ClaimInput {{ ssn: text; notes: text; meta: ClaimMeta; }}
                record Empty {{}}
                type FocusStatusEnum = enum {{ values: ["focused", "not_mounted", "not_focusable", "blocked_by_modal"]; }};
                type FocusError = enum {{ values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]; }};
                type FocusRetry = enum {{ values: ["never", "explicit", "reconcile"]; }};
                type FocusMessage = text {{ max_utf8_bytes: 512; }};
                record FocusProblem {{ code: FocusError; retry: FocusRetry; message: FocusMessage; }}
                record FocusInput {{ target: element_ref<focusable>; prevent_scroll: bool; }}
                union FocusReply {{ Ok(FocusStatusEnum); Error(FocusProblem); }}
                data lobby {{ msg: text = ""; }}
                capability post_lobby writes lobby.msg;
                capability submit_claim mutation(ClaimInput) -> Empty;
                capability audit_log mutation(text) -> Empty;
                capability open_ext mutation(text) -> Empty;
                capability focus_el mutation(FocusInput) -> FocusReply;
                actor Intake {{
                    uses submit_claim, audit_log, post_lobby, open_ext, focus_el;
                    ref box: element_ref<focusable>;
                    state ssn: text = "";
                    state public_note: text = "";
                    action focus_box() {{
                        let _f = await focus_el(FocusInput {{ target: box, prevent_scroll: true }});
                    }}
                    {actions}
                    view {{
                        <input ref={{box}} type="text" input="ssn" bind:value={{ssn}}>
                        <input type="text" input="note" bind:value={{public_note}}>
                        <p>{{ssn}}</p>
                        <button on:click={{run()}}>Run</button>
                        <button on:click={{focus_box()}}>Focus</button>
                    }}
                }}
            }}"#
        );
        parser::parse(&src).unwrap()
    };

    let ssn_node = json!({"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/ssn", "field_path": []}});
    let note_node = json!({"id": "note", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/note", "field_path": []}});
    let claim_ssn_sink = argument("claim_ssn", "submit_claim", json!(["ssn"]));
    let claim_meta_tag_sink = argument("claim_tag", "submit_claim", json!(["meta", "tag"]));
    let audit_sink = argument("audit", "audit_log", json!([]));

    let field_contract = Contract::from_boundary(Some(&v2_contract(
        vec![ssn_node.clone(), claim_ssn_sink.clone()],
        &[],
        &[("ssn_field_only", "ssn", &["claim_ssn"])],
    )))
    .unwrap();

    // Passing: ssn goes ONLY to submit_claim.ssn (and renders in <p>{ssn}</p>, and NoOutwardEffect focus_el is called).
    // Independent actions exercise post_lobby and audit_log with constant payloads.
    let pass_prog = make_program(
        r#"action run() {
            let _r = await submit_claim(ClaimInput { ssn: ssn, notes: "fixed", meta: ClaimMeta { tag: "t", region: "us" } });
        }
        action log_const() {
            invoke post_lobby("ok");
            let _a = await audit_log("ok");
        }"#,
    );
    let checked = check::check_profile_with_contract(
        &pass_prog,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&field_contract),
    )
    .expect("ssn flowing only to allowed field submit_claim.ssn must pass");
    assert_eq!(
        checked.flow_contract().status,
        Some(ContractStatus::Checked)
    );
    assert_eq!(
        status(checked.flow_contract(), "ssn_field_only"),
        RuleStatus::Passed
    );

    // Failing (field sibling): ssn flows into submit_claim.notes instead of submit_claim.ssn!
    let sibling_leak = make_program(
        r#"action run() {
            let _r = await submit_claim(ClaimInput { ssn: "fixed", notes: ssn, meta: ClaimMeta { tag: "t", region: "us" } });
        }"#,
    );
    let err = check::check_profile_with_contract(
        &sibling_leak,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&field_contract),
    )
    .err()
    .expect("ssn reaching disallowed sibling field submit_claim.notes must fail");
    let rep = err.report.unwrap();
    assert_eq!(status(&rep, "ssn_field_only"), RuleStatus::Violated);
    assert_eq!(rep.rules[0].dependency, Some(DependencyKind::Value));
    assert!(
        rep.diagnostics[0].message.contains("submit_claim")
            && rep.diagnostics[0].message.contains("notes"),
        "{}",
        rep.diagnostics[0].message
    );

    // Failing (control dependency on submit_claim): ssn gates calling submit_claim!
    let ctrl_claim_leak = make_program(
        r#"action run() {
            if (ssn == "999") {
                let _r = await submit_claim(ClaimInput { ssn: "fixed", notes: "fixed", meta: ClaimMeta { tag: "t", region: "us" } });
            }
        }"#,
    );
    let err = check::check_profile_with_contract(
        &ctrl_claim_leak,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&field_contract),
    )
    .err()
    .expect("control dependency from ssn gating submit_claim must fail field-only allow");
    let rep = err.report.unwrap();
    assert_eq!(status(&rep, "ssn_field_only"), RuleStatus::Violated);
    assert_eq!(rep.rules[0].dependency, Some(DependencyKind::Control));

    // Failing (new/other capability value dependency): ssn reaches audit_log (not in allow list).
    let audit_val_leak = make_program(
        r#"action run() {
            let _a = await audit_log(ssn);
        }"#,
    );
    let err = check::check_profile_with_contract(
        &audit_val_leak,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&field_contract),
    )
    .err()
    .expect("ssn reaching disallowed capability audit_log must fail");
    let rep = err.report.unwrap();
    assert_eq!(status(&rep, "ssn_field_only"), RuleStatus::Violated);
    assert_eq!(rep.rules[0].dependency, Some(DependencyKind::Value));

    // Failing (new/other store_write control dependency): ssn gates post_lobby!
    let store_ctrl_leak = make_program(
        r#"action run() {
            if (ssn == "000") {
                invoke post_lobby("flagged");
            }
        }"#,
    );
    let err = check::check_profile_with_contract(
        &store_ctrl_leak,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&field_contract),
    )
    .err()
    .expect("control dependency from ssn to store_write post_lobby must fail");
    let rep = err.report.unwrap();
    assert_eq!(status(&rep, "ssn_field_only"), RuleStatus::Violated);
    assert_eq!(rep.rules[0].dependency, Some(DependencyKind::Control));

    // Nested field-level complement: allow submit_claim.meta.tag, forbid submit_claim.meta.region.
    let nested_contract = Contract::from_boundary(Some(&v2_contract(
        vec![ssn_node.clone(), claim_meta_tag_sink],
        &[],
        &[("ssn_nested_tag", "ssn", &["claim_tag"])],
    )))
    .unwrap();
    let nested_ok = make_program(
        r#"action run() {
            let _r = await submit_claim(ClaimInput { ssn: "fixed", notes: "fixed", meta: ClaimMeta { tag: ssn, region: "us" } });
        }"#,
    );
    assert!(
        check::check_profile_with_contract(
            &nested_ok,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&nested_contract),
        )
        .is_ok()
    );
    let nested_bad = make_program(
        r#"action run() {
            let _r = await submit_claim(ClaimInput { ssn: "fixed", notes: "fixed", meta: ClaimMeta { tag: "t", region: ssn } });
        }"#,
    );
    let err = check::check_profile_with_contract(
        &nested_bad,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&nested_contract),
    )
    .err()
    .expect("ssn reaching sibling nested field meta.region must fail");
    assert_eq!(
        status(err.report.as_deref().unwrap(), "ssn_nested_tag"),
        RuleStatus::Violated
    );

    // 2. Empty allow list (`allow: []`): blocks ALL outward sinks (capabilities, store_write,
    //    clipboard_write host adapter) while allowing local state, rendering, and focus_el.
    let empty_allow_contract = Contract::from_boundary(Some(&v2_contract(
        vec![ssn_node.clone()],
        &[],
        &[("ssn_no_egress", "ssn", &[])],
    )))
    .unwrap();
    let local_only_prog = make_program(
        r#"action run() {
            let _f = await focus_el(FocusInput { target: box, prevent_scroll: true });
            let _a = await audit_log("constant");
            invoke post_lobby("constant");
        }"#,
    );
    assert!(
        check::check_profile_with_contract(
            &local_only_prog,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&empty_allow_contract),
        )
        .is_ok(),
        "allow: [] must permit local rendering and NoOutwardEffect focus_el"
    );
    let ext_leak = make_program(
        r#"action run() {
            let _c = await open_ext(ssn);
        }"#,
    );
    let err = check::check_profile_with_contract(
        &ext_leak,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&empty_allow_contract),
    )
    .err()
    .expect("allow: [] must block outward external_open host adapter");
    assert_eq!(
        status(err.report.as_deref().unwrap(), "ssn_no_egress"),
        RuleStatus::Violated
    );

    // Allowing host_effect external_open permits open_ext while still blocking audit_log.
    let ext_allow_contract = Contract::from_boundary(Some(&v2_contract(
        vec![ssn_node.clone(), effect("ext_eff", "external_open")],
        &[],
        &[("ssn_only_ext", "ssn", &["ext_eff"])],
    )))
    .unwrap();
    assert!(
        check::check_profile_with_contract(
            &ext_leak,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&ext_allow_contract),
        )
        .is_ok(),
        "allow: [host_effect external_open] must permit open_ext"
    );
    assert!(
        check::check_profile_with_contract(
            &audit_val_leak,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&ext_allow_contract),
        )
        .is_err(),
        "allow: [host_effect external_open] must still block audit_log"
    );

    // 3. Composing forbid + allow_only in the same v2 contract.
    let composed_contract = Contract::from_boundary(Some(&v2_contract(
        vec![
            ssn_node.clone(),
            note_node,
            claim_ssn_sink.clone(),
            audit_sink,
        ],
        &[("no_note_audit", "note", "audit")],
        &[("ssn_only_claim", "ssn", &["claim_ssn"])],
    )))
    .unwrap();
    let note_leaks_audit = make_program(
        r#"action run() {
            let _a = await audit_log(public_note);
        }
        action submit_ssn() {
            let _r = await submit_claim(ClaimInput { ssn: ssn, notes: "ok", meta: ClaimMeta { tag: "t", region: "us" } });
        }"#,
    );
    let err = check::check_profile_with_contract(
        &note_leaks_audit,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&composed_contract),
    )
    .err()
    .expect("forbid edge in composed v2 contract must still catch note -> audit_log");
    let rep = err.report.unwrap();
    assert_eq!(status(&rep, "ssn_only_claim"), RuleStatus::Passed);
    assert_eq!(status(&rep, "no_note_audit"), RuleStatus::Violated);

    // 4. Unresolved endpoints in allow_only fail closed as `unresolved`.
    let unresolved_contract = Contract::from_boundary(Some(&v2_contract(
        vec![
            ssn_node,
            json!({"id": "bad_src", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/nope", "field_path": []}}),
            argument("bad_cap", "nonexistent_cap", json!([])),
            argument("bad_field", "submit_claim", json!(["no_such_field"])),
        ],
        &[],
        &[
            ("r_bad_src", "bad_src", &[]),
            ("r_bad_cap", "ssn", &["bad_cap"]),
            ("r_bad_field", "ssn", &["bad_field"]),
        ],
    )))
    .unwrap();
    let err = check::check_profile_with_contract(
        &local_only_prog,
        &policy,
        Profile::Uix1,
        ContractOptions::new(&unresolved_contract),
    )
    .err()
    .expect("unresolved source or allowed sink must fail closed");
    let rep = err.report.unwrap();
    for id in ["r_bad_src", "r_bad_cap", "r_bad_field"] {
        assert_eq!(status(&rep, id), RuleStatus::Unresolved, "{id}");
    }
    assert!(
        rep.diagnostics
            .iter()
            .all(|d| d.code == "FLOW_CONTRACT_UNRESOLVED")
    );
}

#[test]
fn cli_require_flow_contract_rejects_missing_or_empty_and_admits_v2_allow_only() {
    use std::fs;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "wodget-require-flow-contract-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let src_path = root.join("app.wodget");
    let pol_path = root.join("policy.json");
    let empty_path = root.join("empty.contract.json");
    let pass_path = root.join("allow-only-pass.contract.json");
    let fail_path = root.join("allow-only-fail.contract.json");
    let dist_compile = root.join("dist-compile");
    let dist_wasm = root.join("dist-wasm");
    let dist_embed = root.join("dist-embed");

    fs::write(
        &src_path,
        r#"app "RequireFC" {
            layout workspace;
            data vault { ssn: text = ""; }
            data lobby { msg: text = ""; }
            capability store_ssn writes vault.ssn;
            capability post_lobby writes lobby.msg;
            actor intake {
                uses store_ssn, post_lobby;
                state ssn: text = "";
                action save() { invoke store_ssn(ssn); }
                action announce() { invoke post_lobby("ready"); }
                view {
                    <input type="text" input="ssn" bind:value={ssn}>
                    <button on:click={save()}>Save</button>
                    <button on:click={announce()}>Announce</button>
                }
            }
        }"#,
    )
    .unwrap();
    fs::write(
        &pol_path,
        r#"{
            "schema_version": 3,
            "data": {
                "vault": {"fields": {"ssn": "text"}},
                "lobby": {"fields": {"msg": "text"}}
            },
            "capabilities": {
                "store_ssn": {"store": "vault", "field": "ssn"},
                "post_lobby": {"store": "lobby", "field": "msg"}
            },
            "actors": {"intake": {"reads": [], "uses": ["store_ssn", "post_lobby"]}}
        }"#,
    )
    .unwrap();
    fs::write(
        &empty_path,
        r#"{"schema_version":2,"nodes":[],"edges":[],"restrictions":[]}"#,
    )
    .unwrap();
    fs::write(
        &pass_path,
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
                {"id": "vault", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_confined", "from": "ssn", "allow": ["vault"], "label": "allow_only"}
            ]
        }"#,
    )
    .unwrap();
    fs::write(
        &fail_path,
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_blocked", "from": "ssn", "allow": [], "label": "allow_only"}
            ]
        }"#,
    )
    .unwrap();

    let run_cli = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(args)
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let src = src_path.to_str().unwrap();
    let pol = pol_path.to_str().unwrap();
    let empty_flag = format!("--flow-contract={}", empty_path.display());
    let pass_flag = format!("--flow-contract={}", pass_path.display());
    let fail_flag = format!("--flow-contract={}", fail_path.display());
    let out_c = dist_compile.to_str().unwrap();
    let out_w = dist_wasm.to_str().unwrap();
    let out_e = dist_embed.to_str().unwrap();

    // Missing contract must fail with FLOW_CONTRACT_REQUIRED on check, compile, compile-wasm, compile-wasm-embed.
    let missing_cases: [&[&str]; 4] = [
        &["--require-flow-contract", "check", src, pol],
        &["--require-flow-contract", "compile", src, pol, out_c],
        &["--require-flow-contract", "compile-wasm", src, pol, out_w],
        &[
            "--require-flow-contract",
            "compile-wasm-embed",
            src,
            pol,
            out_e,
        ],
    ];
    for args in missing_cases {
        let (ok, _, err) = run_cli(args);
        assert!(!ok, "expected failure for {args:?}");
        assert!(err.contains("FLOW_CONTRACT_REQUIRED"), "{args:?}: {err}");
    }

    // Empty 0-rule contract must also fail with FLOW_CONTRACT_REQUIRED.
    let (ok, _, err) = run_cli(&["--require-flow-contract", &empty_flag, "check", src, pol]);
    assert!(!ok);
    assert!(err.contains("FLOW_CONTRACT_REQUIRED"), "{err}");

    // Valid passing v2 allow_only contract succeeds across check, compile, compile-wasm, compile-wasm-embed.
    let valid_cases: [&[&str]; 4] = [
        &["--require-flow-contract", &pass_flag, "check", src, pol],
        &[
            "--require-flow-contract",
            &pass_flag,
            "compile",
            src,
            pol,
            out_c,
        ],
        &[
            "--require-flow-contract",
            &pass_flag,
            "compile-wasm",
            src,
            pol,
            out_w,
        ],
        &[
            "--require-flow-contract",
            &pass_flag,
            "compile-wasm-embed",
            src,
            pol,
            out_e,
        ],
    ];
    for args in valid_cases {
        let (ok, out, err) = run_cli(args);
        assert!(ok, "{args:?} failed:\nstdout: {out}\nstderr: {err}");
        assert!(out.contains("checked (1 rules)"), "{args:?}: {out}");
    }

    // Violating v2 allow_only contract fails closed with FLOW_CONTRACT_VIOLATION.
    let (ok, _, err) = run_cli(&[
        "--require-flow-contract",
        &fail_flag,
        "compile-wasm",
        src,
        pol,
        out_w,
    ]);
    assert!(!ok);
    assert!(err.contains("FLOW_CONTRACT_VIOLATION"), "{err}");

    // Unsupported command rejects --require-flow-contract.
    let (ok, _, err) = run_cli(&["--require-flow-contract", "ir", src, pol]);
    assert!(!ok);
    assert!(
        err.contains("--require-flow-contract applies only to"),
        "{err}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn allow_only_selectable_host_adapter_allows_named_cap_and_forbids_siblings_and_direct_dom() {
    let ext_policy: Policy = serde_json::from_str(
        r#"{
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "records": {
                "Opened": {}
            },
            "operations": {
                "open_ext": {
                    "kind": "mutation",
                    "input": "text",
                    "output": {"record": "Opened"},
                    "binding": "open_ext"
                },
                "open_other": {
                    "kind": "mutation",
                    "input": "text",
                    "output": {"record": "Opened"},
                    "binding": "open_other"
                }
            },
            "providers": {
                "open_ext": {
                    "transport": "host",
                    "adapter": "external_open",
                    "configuration": {"hosts": ["allowed.test"]}
                },
                "open_other": {
                    "transport": "host",
                    "adapter": "external_open",
                    "configuration": {"hosts": ["other.test"]}
                }
            },
            "actors": {
                "Portal": {"reads": [], "uses": ["open_ext", "open_other"]}
            }
        }"#,
    )
    .unwrap();

    let allow_ext_only = Contract::from_boundary(Some(
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/ssn", "field_path": []}},
                {"id": "open_ext_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_ext", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_only_open_ext", "from": "ssn", "allow": ["open_ext_sink"], "label": "allow_only"}
            ]
        }"#,
    ))
    .unwrap();

    // (a) Passes when `ssn` flows only to the explicitly allowed `open_ext` capability.
    let pass_src = r#"app "ExtAllowPass" {
        layout workspace;
        record Opened {}
        capability open_ext mutation(text) -> Opened;
        capability open_other mutation(text) -> Opened;
        actor Portal {
            uses open_ext, open_other;
            state ssn: text = "";
            action go_allowed() { let _r = await open_ext(ssn); }
            action go_other() { let _r = await open_other("https://other.test/static"); }
            view {
                <input type="text" input="ssn" bind:value={ssn}>
                <button on:click={go_allowed()}>Allowed</button>
                <button on:click={go_other()}>Other</button>
            }
        }
    }"#;
    let pass_prog = parser::parse(pass_src).unwrap();
    let checked = check::check_profile_with_contract(
        &pass_prog,
        &ext_policy,
        Profile::Uix1,
        ContractOptions::new(&allow_ext_only),
    )
    .expect("allowing selectable external_open capability must pass when only that cap is reached");
    let report = checked.flow_contract();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    assert_eq!(status(report, "ssn_only_open_ext"), RuleStatus::Passed);

    // (b) Fails when `ssn` flows to a sibling `external_open` capability (`open_other`).
    let sibling_src = r#"app "ExtAllowSiblingFail" {
        layout workspace;
        record Opened {}
        capability open_ext mutation(text) -> Opened;
        capability open_other mutation(text) -> Opened;
        actor Portal {
            uses open_ext, open_other;
            state ssn: text = "";
            action go_allowed() { let _r = await open_ext(ssn); }
            action go_other() { let _r = await open_other(ssn); }
            view {
                <input type="text" input="ssn" bind:value={ssn}>
                <button on:click={go_allowed()}>Allowed</button>
                <button on:click={go_other()}>Other</button>
            }
        }
    }"#;
    let sibling_prog = parser::parse(sibling_src).unwrap();
    let failure = check::check_profile_with_contract(
        &sibling_prog,
        &ext_policy,
        Profile::Uix1,
        ContractOptions::new(&allow_ext_only),
    )
    .err()
    .expect("sibling external_open capability must still be rejected");
    let report = failure.report.as_ref().unwrap();
    assert_eq!(status(report, "ssn_only_open_ext"), RuleStatus::Violated);
    assert!(
        failure.diagnostic.message.contains("open_other"),
        "expected sibling capability in diagnostic, got: {}",
        failure.diagnostic.message
    );

    // (c) Fails when `ssn` flows to a direct DOM external link (`<a external:...={ssn}>`),
    // ensuring direct DOM host effects cannot bypass capability-scoped `allow_only`.
    let dom_src = r#"app "ExtAllowDomFail" {
        layout workspace;
        record Opened {}
        capability open_ext mutation(text) -> Opened;
        capability open_other mutation(text) -> Opened;
        actor Portal {
            uses open_ext, open_other;
            state ssn: text = "";
            action go_allowed() { let _r = await open_ext(ssn); }
            view {
                <input type="text" input="ssn" bind:value={ssn}>
                <a external:open_ext={ssn}>Direct Link</a>
                <button on:click={go_allowed()}>Allowed</button>
            }
        }
    }"#;
    let dom_prog = parser::parse(dom_src).unwrap();
    let failure = check::check_profile_with_contract(
        &dom_prog,
        &ext_policy,
        Profile::Uix1,
        ContractOptions::new(&allow_ext_only),
    )
    .err()
    .expect("direct DOM external link must fail closed under capability-scoped allow_only");
    let report = failure.report.as_ref().unwrap();
    assert_eq!(status(report, "ssn_only_open_ext"), RuleStatus::Violated);
    assert!(
        failure.diagnostic.message.contains("external_open"),
        "expected host_effect external_open in diagnostic, got: {}",
        failure.diagnostic.message
    );

    // (d) Monotonicity: allow: [host_effect(external_open), open_ext] must be at least
    // as permissive as allow: [host_effect(external_open)] (never forbids sibling open_other).
    let allow_effect_and_cap = Contract::from_boundary(Some(
        r#"{
            "schema_version": 2,
            "nodes": [
                {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/ssn", "field_path": []}},
                {"id": "open_ext_sink", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_ext", "field_path": []}},
                {"id": "ext_effect", "kind": "sink", "endpoint": {"kind": "host_effect", "effect": "external_open", "field_path": []}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "ssn_ext_monotonic", "from": "ssn", "allow": ["ext_effect", "open_ext_sink"], "label": "allow_only"}
            ]
        }"#,
    ))
    .unwrap();
    assert!(
        check::check_profile_with_contract(
            &sibling_prog,
            &ext_policy,
            Profile::Uix1,
            ContractOptions::new(&allow_effect_and_cap),
        )
        .is_ok(),
        "adding open_ext to allow: [host_effect(external_open)] must remain monotonic and permit open_other"
    );
    assert!(
        check::check_profile_with_contract(
            &dom_prog,
            &ext_policy,
            Profile::Uix1,
            ContractOptions::new(&allow_effect_and_cap),
        )
        .is_ok(),
        "allow: [host_effect(external_open), open_ext] must permit direct DOM external link"
    );
}

#[test]
fn allow_only_occurrence_control_separation_structural_guards_and_grouped_sources() {
    let pol: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Empty": {},
            "Claim": {
                "ssn": "text",
                "notes": "text",
                "opt_ssn": {"option": "text"},
                "tags": {"list": "text"},
                "choice": {"record": "Choice"}
            }
        },
        "unions": {
            "Choice": {
                "Left": "text",
                "Right": "text"
            }
        },
        "actors": {
            "Intake": {"reads": [], "uses": ["submit_claim", "ping"]}
        },
        "operations": {
            "submit_claim": {"kind": "mutation", "input": {"record": "Claim"}, "output": {"record": "Empty"}, "binding": "submit_claim"},
            "ping": {"kind": "mutation", "input": {"record": "Empty"}, "output": {"record": "Empty"}, "binding": "ping"}
        },
        "providers": {
            "submit_claim": {"transport": "json", "path": "/api/claim"},
            "ping": {"transport": "json", "path": "/api/ping"}
        }
    }))
    .unwrap();

    let make_prog = |action_body: &str| {
        let src = format!(
            r#"app "OccControl" {{
                layout workspace;
                record Empty {{}}
                union Choice {{ Left(text); Right(text); }}
                record Claim {{ ssn: text; notes: text; opt_ssn: option<text>; tags: list<text>; choice: Choice; }}
                capability submit_claim mutation(Claim) -> Empty;
                capability ping mutation(Empty) -> Empty;
                actor Intake {{
                    uses submit_claim, ping;
                    state ssn: text = "";
                    state pub_note: text = "";
                    action run() {{
                        {action_body}
                    }}
                    view {{
                        <input type="text" input="ssn" bind:value={{ssn}}>
                        <input type="text" input="pub_note" bind:value={{pub_note}}>
                        <button on:click={{run()}}>Run</button>
                    }}
                }}
            }}"#
        );
        parser::parse(&src).unwrap()
    };

    let nodes = json!([
        {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/ssn", "field_path": []}},
        {"id": "pub_note", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Intake/pub_note", "field_path": []}},
        {"id": "claim_ssn", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["ssn"]}},
        {"id": "claim_notes", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["notes"]}},
        {"id": "claim_opt_some", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["opt_ssn", {"variant": "some"}]}},
        {"id": "claim_tags_each", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["tags", {"each": true}]}},
        {"id": "claim_left", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["choice", {"variant": "Left"}]}},
        {"id": "claim_right", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["choice", {"variant": "Right"}]}},
        {"id": "claim_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "submit_claim"}},
        {"id": "ping_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "ping"}},
        {"id": "ping_whole", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "ping", "field_path": []}}
    ]);

    let make_contract = |allow: Value| {
        Contract::from_boundary(Some(
            &json!({
                "schema_version": 2,
                "nodes": nodes,
                "edges": [],
                "restrictions": [
                    {"id": "r1", "from": "ssn", "allow": allow, "label": "allow_only"}
                ]
            })
            .to_string(),
        ))
        .unwrap()
    };

    // 1. Unconditional invocation with conditional computation of an ALLOWED field MUST PASS.
    let cond_payload_prog = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: if ssn == "1" then "high" else "low", notes: "fixed", opt_ssn: null, tags: [], choice: Choice::Left("c") });"#,
    );
    assert!(
        check::check_profile_with_contract(
            &cond_payload_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_ssn"]))),
        )
        .is_ok(),
        "conditional computation of an allowed field under unconditional invocation must pass"
    );

    // 2. Conditional invocation with CONSTANT payload MUST FAIL even if EVERY payload field
    //    is individually allowed, because occurrence is not authorized.
    let cond_invoke_prog = make_prog(
        r#"if (ssn == "1") {
               let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: null, tags: [], choice: Choice::Left("c") });
           }"#,
    );
    let all_fields_no_occ = make_contract(json!([
        "claim_ssn",
        "claim_notes",
        "claim_opt_some",
        "claim_tags_each",
        "claim_left",
        "claim_right"
    ]));
    let err = check::check_profile_with_contract(
        &cond_invoke_prog,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&all_fields_no_occ),
    )
    .err()
    .expect("allowing all fields must NOT authorize conditional invocation occurrence");
    assert!(
        err.diagnostic
            .message
            .contains("capability_occurrence submit_claim"),
        "expected capability_occurrence violation, got: {}",
        err.diagnostic.message
    );

    // 3. Explicitly adding `capability_occurrence` authorizes the conditional constant-payload invocation,
    //    while STILL rejecting any disallowed payload field!
    assert!(
        check::check_profile_with_contract(
            &cond_invoke_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_occ"]))),
        )
        .is_ok(),
        "allow: [claim_occ] must permit conditional constant-payload invocation"
    );
    let cond_and_payload_leak = make_prog(
        r#"if (ssn == "1") {
               let _r = await submit_claim(Claim { ssn: "c", notes: ssn, opt_ssn: null, tags: [], choice: Choice::Left("c") });
           }"#,
    );
    assert!(
        check::check_profile_with_contract(
            &cond_and_payload_leak,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_occ", "claim_ssn"]))),
        )
        .is_err(),
        "allow: [claim_occ, claim_ssn] must still forbid leaking ssn into notes"
    );

    // 4. Empty-argument capability (`ping(Empty {})`): forbidden by allow: [], permitted by ping_occ or ping_whole.
    let empty_arg_prog = make_prog(r#"if (ssn == "1") { let _p = await ping(Empty {}); }"#);
    assert!(
        check::check_profile_with_contract(
            &empty_arg_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!([]))),
        )
        .is_err(),
        "empty-argument conditional invocation must fail under allow: []"
    );
    assert!(
        check::check_profile_with_contract(
            &empty_arg_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["ping_occ"]))),
        )
        .is_ok(),
        "ping_occ must permit conditional empty-argument invocation"
    );
    assert!(
        check::check_profile_with_contract(
            &empty_arg_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["ping_whole"]))),
        )
        .is_ok(),
        "whole-capability ping must permit conditional empty-argument invocation"
    );

    // 5. Structural leaks under option, union, and list MUST fail closed when only inner
    //    payloads/variants/elements are allowed:
    // (5a) Option presence leak (`if ssn == "1" then "c" else null`):
    let opt_presence_prog = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: if ssn == "1" then "c" else null, tags: [], choice: Choice::Left("c") });"#,
    );
    assert!(
        check::check_profile_with_contract(
            &opt_presence_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_opt_some"]))),
        )
        .is_err(),
        "allowing opt_ssn.some must NOT authorize option presence leak"
    );

    // (5b) Union discriminant leak (`if ssn == "1" then Left("c") else Right("c")`),
    //      even when BOTH Left and Right payloads are allowed!
    let union_tag_prog = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: null, tags: [], choice: if ssn == "1" then Choice::Left("c") else Choice::Right("c") });"#,
    );
    assert!(
        check::check_profile_with_contract(
            &union_tag_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_left", "claim_right"]))),
        )
        .is_err(),
        "allowing every union variant payload must NOT authorize union discriminant leak"
    );
    // Unconditional variant payload flow MUST pass:
    let union_payload_ok = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: null, tags: [], choice: Choice::Left(ssn) });"#,
    );
    let union_payload_res = check::check_profile_with_contract(
        &union_payload_ok,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&make_contract(json!(["claim_left"]))),
    );
    assert!(
        union_payload_res.is_ok(),
        "unconditional Choice::Left(ssn) must pass under allow: [claim_left], got: {:?}",
        union_payload_res.err().map(|e| e.diagnostic)
    );

    // (5c) List cardinality leak (`if ssn == "1" then ["c"] else []`):
    let list_len_prog = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: null, tags: if ssn == "1" then ["c"] else [], choice: Choice::Left("c") });"#,
    );
    assert!(
        check::check_profile_with_contract(
            &list_len_prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_tags_each"]))),
        )
        .is_err(),
        "allowing tags.each must NOT authorize list cardinality leak"
    );
    // Fixed-length list with secret element MUST pass under allow: [claim_tags_each]:
    let list_elem_ok = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: "c", notes: "c", opt_ssn: null, tags: [ssn], choice: Choice::Left("c") });"#,
    );
    assert!(
        check::check_profile_with_contract(
            &list_elem_ok,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&make_contract(json!(["claim_tags_each"]))),
        )
        .is_ok(),
        "fixed-length [ssn] must pass under allow: [claim_tags_each]"
    );

    // 6. Grouped `from` + named `allow_lists` / `allow_ref`: evaluates each source independently
    //    without merging provenance, identifying the exact failing source!
    let grouped_contract = Contract::from_boundary(Some(
        &json!({
            "schema_version": 2,
            "nodes": nodes,
            "allow_lists": [
                {"id": "claim_ssn_only", "allow": ["claim_ssn"]}
            ],
            "edges": [],
            "restrictions": [
                {"id": "pii_group", "from": ["ssn", "pub_note"], "allow_ref": "claim_ssn_only", "label": "allow_only"}
            ]
        })
        .to_string(),
    ))
    .unwrap();
    let grouped_prog = make_prog(
        r#"let _r = await submit_claim(Claim { ssn: ssn, notes: pub_note, opt_ssn: null, tags: [], choice: Choice::Left("c") });"#,
    );
    let err = check::check_profile_with_contract(
        &grouped_prog,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&grouped_contract),
    )
    .err()
    .expect("pub_note leaking to notes must fail while ssn to ssn passes independently");
    let report = err.report.as_ref().unwrap();
    assert_eq!(report.rules.len(), 2);
    let pub_rule = report.rules.iter().find(|r| r.from == "pub_note").unwrap();
    let ssn_rule = report.rules.iter().find(|r| r.from == "ssn").unwrap();
    assert_eq!(pub_rule.id, "pii_group");
    assert_eq!(pub_rule.status, RuleStatus::Violated);
    assert_eq!(ssn_rule.id, "pii_group");
    assert_eq!(ssn_rule.status, RuleStatus::Passed);
    assert!(
        err.diagnostic.message.contains("pub_note"),
        "diagnostic must identify failing source pub_note: {}",
        err.diagnostic.message
    );
}

#[test]
fn allow_only_exhaustive_monotonicity_permutation_parity_and_budget_exhaustion() {
    let pol: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {
            "vault": {"fields": {"v": "text"}}
        },
        "capabilities": {
            "save_vault": {"store": "vault", "field": "v"}
        },
        "records": {
            "Empty": {},
            "Opened": {},
            "Claim": {"ssn": "text", "notes": "text"}
        },
        "actors": {
            "Portal": {"reads": [], "uses": ["open_ext", "open_other", "submit_claim", "save_vault"]}
        },
        "operations": {
            "open_ext": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_ext"},
            "open_other": {"kind": "mutation", "input": "text", "output": {"record": "Opened"}, "binding": "open_other"},
            "submit_claim": {"kind": "mutation", "input": {"record": "Claim"}, "output": {"record": "Empty"}, "binding": "submit_claim"}
        },
        "providers": {
            "open_ext": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["a.test"]}},
            "open_other": {"transport": "host", "adapter": "external_open", "configuration": {"hosts": ["b.test"]}},
            "submit_claim": {"transport": "json", "path": "/api/claim"}
        }
    }))
    .unwrap();

    // 5 distinct probe programs covering each axis of the 5-sink universe:
    let make_prog = |body: &str, extra_view: &str| {
        parser::parse(&format!(
            r#"app "Mono" {{
                layout workspace;
                record Empty {{}}
                record Opened {{}}
                record Claim {{ ssn: text; notes: text; }}
                data vault {{ v: text = ""; }}
                capability save_vault writes vault.v;
                capability open_ext mutation(text) -> Opened;
                capability open_other mutation(text) -> Opened;
                capability submit_claim mutation(Claim) -> Empty;
                actor Portal {{
                    uses open_ext, open_other, submit_claim, save_vault;
                    state ssn: text = "";
                    action run() {{ {body} }}
                    view {{
                        <input type="text" input="ssn" bind:value={{ssn}}>
                        {extra_view}
                        <button on:click={{run()}}>Run</button>
                    }}
                }}
            }}"#
        ))
        .unwrap()
    };
    let progs = [
        make_prog(r#"let _r = await open_ext(ssn);"#, ""),
        make_prog(r#"let _r = await open_other(ssn);"#, ""),
        make_prog("", r#"<a external:open_ext={ssn}>Link</a>"#),
        make_prog(
            r#"let _r = await submit_claim(Claim { ssn: ssn, notes: "c" });"#,
            "",
        ),
        make_prog(
            r#"if (ssn == "1") { let _r = await submit_claim(Claim { ssn: "c", notes: "c" }); }"#,
            "",
        ),
    ];

    let sink_ids = ["s_ext", "s_other", "s_eff", "s_ssn", "s_occ"];
    let nodes = json!([
        {"id": "src", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:Portal/ssn", "field_path": []}},
        {"id": "s_ext", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_ext", "field_path": []}},
        {"id": "s_ext_alias", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_ext", "field_path": []}},
        {"id": "s_other", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "open_other", "field_path": []}},
        {"id": "s_eff", "kind": "sink", "endpoint": {"kind": "host_effect", "effect": "external_open", "field_path": []}},
        {"id": "s_ssn", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": ["ssn"]}},
        {"id": "s_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "submit_claim"}},
        {"id": "s_claim_all", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "submit_claim", "field_path": []}}
    ]);

    // Exhaustively evaluate all 2^5 = 32 subsets over all 5 programs and assert
    // monotonicity: for every A ⊆ B, Permitted(A) ⊆ Permitted(B).
    let mut outcomes = [[false; 5]; 32];
    for (mask, outcome_row) in outcomes.iter_mut().enumerate() {
        let allow: Vec<&str> = (0..5)
            .filter(|b| (mask & (1 << b)) != 0)
            .map(|b| sink_ids[b])
            .collect();
        let c = Contract::from_boundary(Some(
            &json!({
                "schema_version": 2,
                "nodes": nodes,
                "edges": [],
                "restrictions": [{"id": "r", "from": "src", "allow": allow, "label": "allow_only"}]
            })
            .to_string(),
        ))
        .unwrap();
        for (slot, prog) in outcome_row.iter_mut().zip(&progs) {
            *slot = check::check_profile_with_contract(
                prog,
                &pol,
                Profile::Uix1,
                ContractOptions::new(&c),
            )
            .is_ok();
        }
    }
    for (a, row_a) in outcomes.iter().enumerate() {
        for (b, row_b) in outcomes.iter().enumerate() {
            if (a & b) == a {
                for (p_idx, (&perm_a, &perm_b)) in row_a.iter().zip(row_b).enumerate() {
                    assert!(
                        !perm_a || perm_b,
                        "monotonicity violated: mask {a:#07b} permitted prog {p_idx}, but superset {b:#07b} rejected it"
                    );
                }
            }
        }
    }

    // Permutation, alias, and subsumption parity: [s_eff, s_ext_alias, s_claim_all, s_ssn, s_occ]
    // must behave identically to [s_claim_all, s_eff] (and deduplicate into one canonical plan).
    let c_min = Contract::from_boundary(Some(
        &json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": [],
            "restrictions": [{"id": "r", "from": "src", "allow": ["s_claim_all", "s_eff"], "label": "allow_only"}]
        })
        .to_string(),
    ))
    .unwrap();
    let c_redundant = Contract::from_boundary(Some(
        &json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": [],
            "restrictions": [
                {"id": "r1", "from": "src", "allow": ["s_occ", "s_ssn", "s_ext_alias", "s_eff", "s_claim_all"], "label": "allow_only"},
                {"id": "r2", "from": "src", "allow": ["s_eff", "s_claim_all"], "label": "allow_only"}
            ]
        })
        .to_string(),
    ))
    .unwrap();
    for prog in &progs {
        let r_min = check::check_profile_with_contract(
            prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&c_min),
        );
        let r_red = check::check_profile_with_contract(
            prog,
            &pol,
            Profile::Uix1,
            ContractOptions::new(&c_redundant),
        );
        assert_eq!(r_min.is_ok(), r_red.is_ok());
    }

    // Tight solve_steps budget must fail closed with FLOW_CONTRACT_INCOMPLETE during expansion.
    let tight = ContractOptions {
        contract: &c_min,
        limits: Limits {
            graph_edges: 4096,
            solve_steps: 2,
        },
    };
    let err = check::check_profile_with_contract(&progs[0], &pol, Profile::Uix1, tight)
        .err()
        .expect("tiny expansion budget must fail closed");
    assert_eq!(err.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
}

#[test]
fn list_cardinality_256th_and_257th_boundary_and_depth_limit() {
    // 257 list fields on one capability input record.
    let field_count = 257usize;
    let mut rec_decl_fields = String::new();
    let mut policy_rec_fields = serde_json::Map::new();
    let mut lit_const_fields = Vec::with_capacity(field_count);
    for i in 1..=field_count {
        let fname = format!("l{i:03}");
        rec_decl_fields.push_str(&format!("{fname}: list<text>; "));
        policy_rec_fields.insert(fname.clone(), json!({"list": "text"}));
        lit_const_fields.push(format!("{fname}: []"));
    }
    let policy_json = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Empty": {},
            "ManyLists": policy_rec_fields
        },
        "operations": {
            "send_many": {
                "kind": "mutation",
                "input": {"record": "ManyLists"},
                "output": {"record": "Empty"},
                "binding": "send_many"
            }
        },
        "providers": {
            "send_many": {"transport": "json", "path": "/api/many"}
        },
        "actors": {
            "A": {"reads": [], "uses": ["send_many"]}
        }
    });
    let pol: Policy = serde_json::from_value(policy_json).unwrap();

    let build_src = |target_idx: usize, expr: &str| -> String {
        let mut fields = lit_const_fields.clone();
        fields[target_idx - 1] = format!("l{target_idx:03}: {expr}");
        format!(
            r#"app "ManyListsApp" {{
                layout workspace;
                record Empty {{}}
                record ManyLists {{ {rec_decl_fields} }}
                capability send_many mutation(ManyLists) -> Empty;
                actor A {{
                    uses send_many;
                    state secret: text = "";
                    action go() {{
                        let _r = await send_many(ManyLists {{ {} }});
                    }}
                    view {{
                        <input type="text" input="secret" bind:value={{secret}}>
                        <button on:click={{go()}}>Go</button>
                    }}
                }}
            }}"#,
            fields.join(", ")
        )
    };

    let build_contract = |indices: &[usize]| -> Contract {
        let mut nodes = vec![
            json!({"id": "secret", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}}),
            json!({"id": "occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "send_many", "field_path": []}}),
        ];
        let mut allow = vec!["occ".to_owned()];
        for &i in indices {
            let sid = format!("s{i:03}");
            let fname = format!("l{i:03}");
            nodes.push(json!({
                "id": sid,
                "kind": "sink",
                "endpoint": {
                    "kind": "capability_argument",
                    "capability": "send_many",
                    "field_path": [fname, {"each": true}]
                }
            }));
            allow.push(sid);
        }
        let raw = json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": [],
            "restrictions": [
                {"id": "confine", "from": "secret", "allow": allow, "label": "allow_only"}
            ]
        })
        .to_string();
        Contract::from_boundary(Some(&raw)).unwrap()
    };

    // 1a. Allowing `.each` on the 257th list field must NOT silently allow a secret
    // to control list emptiness (derived directly from selected paths -> 1 required path).
    let c_257_only = build_contract(&[257]);
    let prog_257_empty =
        parser::parse(&build_src(257, r#"if secret != "" then ["ok"] else []"#)).unwrap();
    let err_257 = check::check_profile_with_contract(
        &prog_257_empty,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&c_257_only),
    )
    .err()
    .expect("secret controlling 257th list emptiness must be caught");
    assert_eq!(err_257.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    let rep_257 = err_257.report.expect("violation report");
    assert_eq!(rep_257.rules[0].status, RuleStatus::Violated);
    assert_eq!(rep_257.rules[0].dependency, Some(DependencyKind::Control));

    let prog_257_elem = parser::parse(&build_src(257, "[secret]")).unwrap();
    let ok_257 = check::check_profile_with_contract(
        &prog_257_elem,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&c_257_only),
    )
    .expect("secret flowing only into allowed 257th list element must pass");
    assert_eq!(ok_257.flow_contract().status, Some(ContractStatus::Checked));

    // 1b. Exact 256-path boundary: selecting `.each` on l001..l256 succeeds and
    // protects the 256th list's cardinality.
    let idx_256: Vec<usize> = (1..=256).collect();
    let c_256 = build_contract(&idx_256);
    let prog_256_empty =
        parser::parse(&build_src(256, r#"if secret != "" then ["ok"] else []"#)).unwrap();
    let err_256 = check::check_profile_with_contract(
        &prog_256_empty,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&c_256),
    )
    .err()
    .expect("secret controlling 256th list emptiness must be caught");
    assert_eq!(err_256.diagnostic.code, "FLOW_CONTRACT_VIOLATION");
    assert_eq!(
        err_256.report.expect("report").rules[0].dependency,
        Some(DependencyKind::Control)
    );

    let prog_256_elem = parser::parse(&build_src(256, "[secret]")).unwrap();
    let ok_256 = check::check_profile_with_contract(
        &prog_256_elem,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&c_256),
    )
    .expect("secret flowing only into allowed 256th list element must pass");
    assert_eq!(ok_256.flow_contract().status, Some(ContractStatus::Checked));

    // 1c. 257th required list path (selecting `.each` on l001..l257) exceeds the
    // 256-path projection cap and MUST fail closed with FLOW_CONTRACT_INCOMPLETE.
    let idx_257: Vec<usize> = (1..=257).collect();
    let c_257_all = build_contract(&idx_257);
    let err_cap = check::check_profile_with_contract(
        &prog_257_empty,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&c_257_all),
    )
    .err()
    .expect("257 required list projections must fail closed");
    assert_eq!(err_cap.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
    assert!(err_cap.report.is_none());

    // 1d. Depth boundary: list at depth 11 (exact max) protects cardinality; list
    // at depth 12 (> 11) MUST fail closed with FLOW_CONTRACT_INCOMPLETE.
    let build_deep = |depth: usize, leaf_expr: &str| -> (ast::Program, Policy, Contract) {
        let mut recs_src = String::from("record Empty {}\n");
        let mut recs_pol = serde_json::Map::new();
        recs_pol.insert("Empty".into(), json!({}));
        for d in 0..depth {
            let name = format!("D{d}");
            if d + 1 == depth {
                recs_src.push_str(&format!("record {name} {{ items: list<text>; }}\n"));
                recs_pol.insert(name, json!({"items": {"list": "text"}}));
            } else {
                let next = format!("D{}", d + 1);
                recs_src.push_str(&format!("record {name} {{ f: {next}; }}\n"));
                recs_pol.insert(name, json!({"f": {"record": next}}));
            }
        }
        let mut expr = format!("D{} {{ items: {leaf_expr} }}", depth - 1);
        for d in (0..depth - 1).rev() {
            expr = format!("D{d} {{ f: {expr} }}");
        }
        let src = format!(
            r#"app "DeepList" {{
                layout workspace;
                {recs_src}
                capability send_deep mutation(D0) -> Empty;
                actor A {{
                    uses send_deep;
                    state secret: text = "";
                    action go() {{ let _r = await send_deep({expr}); }}
                    view {{
                        <input type="text" input="secret" bind:value={{secret}}>
                        <button on:click={{go()}}>Go</button>
                    }}
                }}
            }}"#
        );
        let pol: Policy = serde_json::from_value(json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "records": recs_pol,
            "operations": {
                "send_deep": {
                    "kind": "mutation",
                    "input": {"record": "D0"},
                    "output": {"record": "Empty"},
                    "binding": "send_deep"
                }
            },
            "providers": {
                "send_deep": {"transport": "json", "path": "/api/deep"}
            },
            "actors": {
                "A": {"reads": [], "uses": ["send_deep"]}
            }
        }))
        .unwrap();
        let mut field_path: Vec<serde_json::Value> = (0..depth - 1).map(|_| json!("f")).collect();
        field_path.push(json!("items"));
        field_path.push(json!({"each": true}));
        let raw = json!({
            "schema_version": 2,
            "nodes": [
                {"id": "secret", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}},
                {"id": "occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "send_deep", "field_path": []}},
                {"id": "deep_each", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "send_deep", "field_path": field_path}}
            ],
            "edges": [],
            "restrictions": [
                {"id": "confine_deep", "from": "secret", "allow": ["occ", "deep_each"], "label": "allow_only"}
            ]
        })
        .to_string();
        (
            parser::parse(&src).unwrap(),
            pol,
            Contract::from_boundary(Some(&raw)).unwrap(),
        )
    };

    // Depth 11 list prefix (`f` x 10 + `items` = length 11 <= 11): protected.
    let (p11, pol11, c11) = build_deep(11, r#"if secret != "" then ["ok"] else []"#);
    let err11 =
        check::check_profile_with_contract(&p11, &pol11, Profile::Uix1, ContractOptions::new(&c11))
            .err()
            .expect("depth-11 list cardinality leak must be caught");
    assert_eq!(err11.diagnostic.code, "FLOW_CONTRACT_VIOLATION");

    // Depth 12 list prefix (`f` x 11 + `items` = length 12 > 11): fails closed.
    let (p12, pol12, c12) = build_deep(12, r#"if secret != "" then ["ok"] else []"#);
    let err12 =
        check::check_profile_with_contract(&p12, &pol12, Profile::Uix1, ContractOptions::new(&c12))
            .err()
            .expect("depth-12 list projection must fail closed with FLOW_CONTRACT_INCOMPLETE");
    assert_eq!(err12.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
    assert!(err12.report.is_none());
}

#[test]
fn shared_resource_cache_routes_through_occurrence_for_allow_only_and_forbid() {
    let source = |cache: &str| {
        with_uses(
            &notes(
                PAGES,
                &format!(
                    r#"resource rows:Page=use Pages(PageQuery{{cursor:null,search:"fixed"}}){{bind read=list_rows;{cache}}};resource other:Page=use Pages(PageQuery{{cursor:null,search:"fixed"}}){{bind read=list_other;{cache}}};"#
                ),
                r#"<p>{if has_value(other.data) then "ok" else "wait"}</p>"#,
            ),
            "list_rows,list_other",
        )
    };
    let cached_src = source("cache{entries:4;max_bytes:131072;stale_ms:15000;}");
    let uncached_src = source("");

    // (a) Partial `allow_only` permitting B's (`list_other`) payload fields
    // without `capability_occurrence(list_other)` MUST catch the shared cache dependency.
    let allow_payload_no_occ = json!({
        "schema_version": 2,
        "nodes": [
            page_field("items", "items"),
            argument("rows_whole", "list_rows", json!([])),
            argument("other_cursor", "list_other", json!(["cursor"])),
            argument("other_search", "list_other", json!(["search"]))
        ],
        "edges": [],
        "restrictions": [
            {
                "id": "cache_no_occ",
                "from": "items",
                "allow": ["rows_whole", "other_cursor", "other_search"],
                "label": "allow_only"
            }
        ]
    })
    .to_string();
    let rep_a = failed(&cached_src, &allow_payload_no_occ);
    assert_eq!(
        dependency(&rep_a, "cache_no_occ"),
        Some(DependencyKind::Control)
    );
    assert!(
        rep_a
            .diagnostics
            .iter()
            .any(|d| d.message.contains("capability_occurrence list_other")),
        "expected diagnostic mentioning capability_occurrence list_other, got: {:?}",
        rep_a.diagnostics
    );

    // (b) Explicit `forbid` on `capability_occurrence(list_other)` MUST catch it.
    let forbid_occ = json!({
        "schema_version": 2,
        "nodes": [
            page_field("items", "items"),
            {"id": "other_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "list_other", "field_path": []}}
        ],
        "edges": [
            {"id": "forbid_cache_occ", "from": "items", "to": "other_occ", "label": "forbid"}
        ],
        "restrictions": []
    })
    .to_string();
    let rep_b = failed(&cached_src, &forbid_occ);
    assert_eq!(
        dependency(&rep_b, "forbid_cache_occ"),
        Some(DependencyKind::Control)
    );

    // (c) Allowing `capability_occurrence(list_other)` + B's payload fields PASSES.
    let allow_payload_and_occ = json!({
        "schema_version": 2,
        "nodes": [
            page_field("items", "items"),
            argument("rows_whole", "list_rows", json!([])),
            argument("other_cursor", "list_other", json!(["cursor"])),
            argument("other_search", "list_other", json!(["search"])),
            {"id": "other_occ", "kind": "sink", "endpoint": {"kind": "capability_occurrence", "capability": "list_other", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {
                "id": "cache_with_occ",
                "from": "items",
                "allow": ["rows_whole", "other_cursor", "other_search", "other_occ"],
                "label": "allow_only"
            }
        ]
    })
    .to_string();
    assert_eq!(
        run(&cached_src, &allow_payload_and_occ).unwrap().status,
        Some(ContractStatus::Checked)
    );

    // Without a shared cache, both (a) and (b) pass.
    assert_eq!(
        run(&uncached_src, &allow_payload_no_occ).unwrap().status,
        Some(ContractStatus::Checked)
    );
    assert_eq!(
        run(&uncached_src, &forbid_occ).unwrap().status,
        Some(ContractStatus::Checked)
    );
}

#[test]
fn grouped_restriction_shared_allow_and_cli_mixed_pass_violate_reporting() {
    use std::fs;
    use std::sync::Arc;

    let src = r#"app "GroupedCli" {
        layout workspace;
        data vault { v: text = ""; }
        data lobby { msg: text = ""; }
        capability save_vault writes vault.v;
        capability post_lobby writes lobby.msg;
        actor intake {
            uses save_vault, post_lobby;
            state first_name: text = "";
            state ssn: text = "";
            action save() { invoke save_vault(first_name); invoke save_vault(ssn); }
            action leak_ssn() { invoke post_lobby(ssn); }
            view {
                <input type="text" input="first_name" bind:value={first_name}>
                <input type="text" input="ssn" bind:value={ssn}>
                <button on:click={save()}>Save</button>
                <button on:click={leak_ssn()}>Leak</button>
            }
        }
    }"#;
    let policy_json = r#"{
        "schema_version": 3,
        "data": {
            "vault": {"fields": {"v": "text"}},
            "lobby": {"fields": {"msg": "text"}}
        },
        "capabilities": {
            "save_vault": {"store": "vault", "field": "v"},
            "post_lobby": {"store": "lobby", "field": "msg"}
        },
        "actors": {"intake": {"reads": [], "uses": ["save_vault", "post_lobby"]}}
    }"#;
    let contract_json = r#"{
        "schema_version": 2,
        "nodes": [
            {"id": "first_name", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/first_name", "field_path": []}},
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "vault", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_vault", "field_path": []}}
        ],
        "allow_lists": [
            {"id": "vault_only", "allow": ["vault"]}
        ],
        "edges": [],
        "restrictions": [
            {"id": "pii_group", "from": ["first_name", "ssn"], "allow_ref": "vault_only", "label": "allow_only"},
            {"id": "single_rule", "from": "first_name", "allow_ref": "vault_only", "label": "allow_only"}
        ]
    }"#;

    // 1. Verify shared `Arc<[String]>` allow list across grouped and single rules sharing `allow_ref`.
    let prog = parser::parse(src).unwrap();
    let pol: Policy = serde_json::from_str(policy_json).unwrap();
    let c = Contract::from_boundary(Some(contract_json)).unwrap();
    let failure =
        check::check_profile_with_contract(&prog, &pol, Profile::Uix1, ContractOptions::new(&c))
            .err()
            .expect("ssn leak must fail");
    let report = failure.report.expect("rule report");
    assert_eq!(report.rules.len(), 3);
    let r_first = &report.rules[0];
    let r_ssn = &report.rules[1];
    let r_single = &report.rules[2];
    assert_eq!(
        (
            r_first.id.as_str(),
            r_first.from.as_str(),
            r_first.grouped,
            r_first.status
        ),
        ("pii_group", "first_name", true, RuleStatus::Passed)
    );
    assert_eq!(
        (
            r_ssn.id.as_str(),
            r_ssn.from.as_str(),
            r_ssn.grouped,
            r_ssn.status
        ),
        ("pii_group", "ssn", true, RuleStatus::Violated)
    );
    assert_eq!(
        (
            r_single.id.as_str(),
            r_single.from.as_str(),
            r_single.grouped,
            r_single.status
        ),
        ("single_rule", "first_name", false, RuleStatus::Passed)
    );
    assert!(Arc::ptr_eq(
        r_first.allow.as_ref().unwrap(),
        r_ssn.allow.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        r_first.allow.as_ref().unwrap(),
        r_single.allow.as_ref().unwrap()
    ));

    // 2. Verify CLI reporting for BOTH `check` and `compile-wasm` prints
    //    `rule <id> (from <from>): <status>` for grouped rules and preserves
    //    `rule <id>: <status>` for single-source rules.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("wodget-grouped-cli-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let src_path = root.join("app.wodget");
    let pol_path = root.join("policy.json");
    let con_path = root.join("flow.contract.json");
    let out_dir = root.join("dist");
    fs::write(&src_path, src).unwrap();
    fs::write(&pol_path, policy_json).unwrap();
    fs::write(&con_path, contract_json).unwrap();

    let fc_flag = format!("--flow-contract={}", con_path.to_string_lossy());
    for args in [
        vec![
            fc_flag.clone(),
            "check".to_owned(),
            src_path.to_string_lossy().into_owned(),
            pol_path.to_string_lossy().into_owned(),
        ],
        vec![
            fc_flag,
            "compile-wasm".to_owned(),
            src_path.to_string_lossy().into_owned(),
            pol_path.to_string_lossy().into_owned(),
            out_dir.to_string_lossy().into_owned(),
        ],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "expected failure for {args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("rule pii_group (from first_name): passed"),
            "missing grouped passed line in stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("rule pii_group (from ssn): violated"),
            "missing grouped violated line in stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("rule single_rule: passed"),
            "single-source rule must keep backwards-compatible format in stderr:\n{stderr}"
        );
        assert!(
            !stderr.contains("rule single_rule (from"),
            "single-source rule must not include (from ...) in stderr:\n{stderr}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn grouped_1000_sources_sharing_1000_allow_entries_shares_allow_and_roots() {
    use std::sync::Arc;
    use std::time::Instant;

    let count = 1000usize;
    let mut store_fields_src = String::new();
    let mut store_fields_pol = serde_json::Map::new();
    let mut cap_decls = String::new();
    let mut cap_pol = serde_json::Map::new();
    let mut uses_list = Vec::with_capacity(count);
    let mut nodes_json = Vec::with_capacity(count * 2);
    let mut from_ids = Vec::with_capacity(count);
    let mut allow_ids = Vec::with_capacity(count);

    // 1000 allow entries (capabilities) + 1000 grouped source nodes (referencing
    // real user_input sites across 10 actors x 100 inputs, or 1000 distinct inputs).
    // Keep actor state/inputs compact while giving 1,000 distinct source nodes
    // and 1,000 distinct sink nodes in one shared `allow_ref` list.
    for i in 0..count {
        let f = format!("f{i:04}");
        let cap = format!("c{i:04}");
        store_fields_src.push_str(&format!("{f}: text = \"\"; "));
        store_fields_pol.insert(f.clone(), json!("text"));
        cap_decls.push_str(&format!("capability {cap} writes vault.{f}; "));
        cap_pol.insert(cap.clone(), json!({"store": "vault", "field": f}));
        uses_list.push(cap.clone());
        let sink_id = format!("k{i:04}");
        allow_ids.push(sink_id.clone());
        nodes_json.push(json!({
            "id": sink_id,
            "kind": "sink",
            "endpoint": {"kind": "capability_argument", "capability": cap, "field_path": []}
        }));
    }
    // 1000 grouped sources referencing 20 distinct inputs across 1 actor (50 aliases each
    // or 100 distinct inputs x 10 aliases -> still 1000 distinct contract source nodes
    // expanding to 1000 effective RuleReports sharing the 1000-entry allow_ref).
    let mut states_src = String::new();
    let mut inputs_view = String::new();
    let physical_inputs = 50usize;
    for p in 0..physical_inputs {
        states_src.push_str(&format!("state s{p:02}: text = \"\"; "));
        inputs_view.push_str(&format!(
            "<input type=\"text\" input=\"s{p:02}\" bind:value={{s{p:02}}}>"
        ));
    }
    for i in 0..count {
        let src_id = format!("u{i:04}");
        let phys = i % physical_inputs;
        from_ids.push(src_id.clone());
        nodes_json.push(json!({
            "id": src_id,
            "kind": "source",
            "endpoint": {"kind": "user_input", "input": format!("actor:A/s{phys:02}"), "field_path": []}
        }));
    }

    let src = format!(
        r#"app "Grouped1000" {{
            layout workspace;
            data vault {{ {store_fields_src} }}
            {cap_decls}
            actor A {{
                uses {};
                {states_src}
                action save() {{ invoke c0000(s00); }}
                view {{
                    {inputs_view}
                    <button on:click={{save()}}>Save</button>
                }}
            }}
        }}"#,
        uses_list.join(", ")
    );
    let pol: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {"vault": {"fields": store_fields_pol}},
        "capabilities": cap_pol,
        "actors": {"A": {"reads": [], "uses": uses_list}}
    }))
    .unwrap();
    let raw_contract = json!({
        "schema_version": 2,
        "nodes": nodes_json,
        "allow_lists": [
            {"id": "big_allow", "allow": allow_ids}
        ],
        "edges": [],
        "restrictions": [
            {"id": "big_group", "from": from_ids, "allow_ref": "big_allow", "label": "allow_only"}
        ]
    })
    .to_string();

    let prog = parser::parse(&src).unwrap();
    let contract = Contract::from_boundary(Some(&raw_contract)).unwrap();
    let started = Instant::now();
    let checked = check::check_profile_with_contract(
        &prog,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&contract),
    )
    .expect("1000x1000 grouped contract must pass");
    let elapsed = started.elapsed();
    let report = checked.flow_contract();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    assert_eq!(report.rules.len(), count);
    let first_allow = report.rules[0].allow.as_ref().unwrap();
    assert_eq!(first_allow.len(), count);
    for rule in &report.rules {
        assert!(rule.grouped);
        assert!(Arc::ptr_eq(first_allow, rule.allow.as_ref().unwrap()));
    }
    eprintln!(
        "BENCH_1000x1000: rules={} allow_len={} elapsed_ms={:.2}",
        report.rules.len(),
        first_allow.len(),
        elapsed.as_secs_f64() * 1000.0
    );
}

fn measure_peak_working_set_bytes() -> Option<u64> {
    std::env::var_os("WODGET_MEASURE_PEAK_WS")?;
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmHWM:") {
                    let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                    return Some(kb.saturating_mul(1024));
                }
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let pid = std::process::id();
        let output = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("(Get-Process -Id {pid}).PeakWorkingSet64"),
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

#[test]
fn perf_many_capabilities_shared_allow_list_projection_discovery() {
    use std::time::Instant;

    // 250 used list-bearing capabilities x 250 restrictions sharing one 250-entry
    // partial-field allow list. Without `AllowListProjectionIndex` this would
    // perform 250 * 250 * 250 = 15,625,000 contract node lookups during lowering.
    let cap_count = 250usize;
    let restriction_count = 250usize;
    let mut store_fields_src = String::new();
    let mut store_fields_pol = serde_json::Map::new();
    let mut cap_decls = String::new();
    let mut cap_pol = serde_json::Map::new();
    let mut uses_list = Vec::with_capacity(cap_count);
    let mut nodes_json = Vec::with_capacity(cap_count + 1);
    let mut allow_ids = Vec::with_capacity(cap_count);
    let mut action_defs = String::new();
    let mut buttons_view = String::new();

    nodes_json.push(json!({
        "id": "src_secret",
        "kind": "source",
        "endpoint": {"kind": "user_input", "input": "actor:A/secret", "field_path": []}
    }));

    for i in 0..cap_count {
        let field = format!("f_{i:03}");
        let cap = format!("op_{i:03}");
        store_fields_src.push_str(&format!("{field}: list<Row> = [];\n"));
        store_fields_pol.insert(field.clone(), json!({"list": {"record": "Row"}}));
        cap_decls.push_str(&format!("capability {cap} writes vault.{field};\n"));
        cap_pol.insert(cap.clone(), json!({"store": "vault", "field": field}));
        uses_list.push(cap.clone());
        let sink_id = format!("k_{i:03}");
        allow_ids.push(sink_id.clone());
        nodes_json.push(json!({
            "id": sink_id,
            "kind": "sink",
            "endpoint": {
                "kind": "capability_argument",
                "capability": cap,
                "field_path": [{"each": true}, "safe"]
            }
        }));
    }

    // Split 250 invocations across 5 actions (50 statements each, within action_block_statements).
    for chunk in 0..5 {
        let start = chunk * 50;
        let end = start + 50;
        action_defs.push_str(&format!("action run_{chunk}() {{\n"));
        for i in start..end {
            action_defs.push_str(&format!(
                "invoke op_{i:03}([Row {{ safe: secret, hidden: \"c\" }}]);\n"
            ));
        }
        action_defs.push_str("}\n");
        buttons_view.push_str(&format!(
            "<button on:click={{run_{chunk}()}}>Run {chunk}</button>\n"
        ));
    }

    let mut restrictions_json = Vec::with_capacity(restriction_count);
    for r in 0..restriction_count {
        restrictions_json.push(json!({
            "id": format!("r_{r:03}"),
            "from": "src_secret",
            "allow_ref": "shared_partial",
            "label": "allow_only"
        }));
    }

    let src = format!(
        r#"app "ManyCapsSharedAllow" {{
            layout workspace;
            record Row {{ safe: text; hidden: text; }}
            data vault {{ {store_fields_src} }}
            {cap_decls}
            actor A {{
                uses {};
                state secret: text = "";
                {action_defs}
                view {{
                    <input type="text" input="secret" bind:value={{secret}}>
                    {buttons_view}
                }}
            }}
        }}"#,
        uses_list.join(", ")
    );
    let pol: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {"vault": {"fields": store_fields_pol}},
        "capabilities": cap_pol,
        "records": {
            "Row": {"safe": "text", "hidden": "text"}
        },
        "actors": {"A": {"reads": [], "uses": uses_list}}
    }))
    .unwrap();
    let raw_contract = json!({
        "schema_version": 2,
        "nodes": nodes_json,
        "allow_lists": [
            {"id": "shared_partial", "allow": allow_ids}
        ],
        "edges": [],
        "restrictions": restrictions_json
    })
    .to_string();

    let prog = parser::parse(&src).unwrap();
    let contract = Contract::from_boundary(Some(&raw_contract)).unwrap();
    let started = Instant::now();
    let checked = check::check_profile_with_contract(
        &prog,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&contract),
    )
    .expect("250 used caps x 250 restrictions sharing partial allow list must pass");
    let elapsed = started.elapsed();
    let report = checked.flow_contract();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    assert_eq!(report.rules.len(), restriction_count);
    let peak_ws = measure_peak_working_set_bytes();
    eprintln!(
        "BENCH_MANY_CAPS: caps={cap_count} restrictions={restriction_count} allow_len={cap_count} elapsed_ms={:.2} peak_ws_bytes={:?}",
        elapsed.as_secs_f64() * 1000.0,
        peak_ws
    );
}

#[test]
fn perf_many_distinct_sources_500_inputs_shared_allow_list() {
    use std::time::Instant;

    // 500 genuinely distinct physical state/input sources across 5 actors (100
    // distinct inputs per actor) sharing a single allow_ref list.
    let actor_count = 5usize;
    let inputs_per_actor = 100usize;
    let total_sources = actor_count * inputs_per_actor;
    let cap_count = 50usize;

    let mut store_fields_src = String::new();
    let mut store_fields_pol = serde_json::Map::new();
    let mut cap_decls = String::new();
    let mut cap_pol = serde_json::Map::new();
    let mut uses_list = Vec::with_capacity(cap_count);
    let mut nodes_json = Vec::with_capacity(total_sources + cap_count);
    let mut allow_ids = Vec::with_capacity(cap_count);
    let mut from_ids = Vec::with_capacity(total_sources);

    for i in 0..cap_count {
        let f = format!("f{i:03}");
        let cap = format!("save_{i:03}");
        store_fields_src.push_str(&format!("{f}: text = \"\"; "));
        store_fields_pol.insert(f.clone(), json!("text"));
        cap_decls.push_str(&format!("capability {cap} writes vault.{f}; "));
        cap_pol.insert(cap.clone(), json!({"store": "vault", "field": f}));
        uses_list.push(cap.clone());
        let sink_id = format!("k_{i:03}");
        allow_ids.push(sink_id.clone());
        nodes_json.push(json!({
            "id": sink_id,
            "kind": "sink",
            "endpoint": {"kind": "capability_argument", "capability": cap, "field_path": []}
        }));
    }

    let mut actors_src = String::new();
    let mut actors_pol = serde_json::Map::new();
    for a in 0..actor_count {
        let actor_name = format!("A{a}");
        actors_pol.insert(actor_name.clone(), json!({"reads": [], "uses": uses_list}));
        let mut states = String::new();
        let mut inputs_view = String::new();
        let mut save_stmts = String::new();
        for j in 0..inputs_per_actor {
            let sname = format!("s{j:03}");
            states.push_str(&format!("state {sname}: text = \"\"; "));
            inputs_view.push_str(&format!(
                "<input type=\"text\" input=\"{sname}\" bind:value={{{sname}}}>"
            ));
            let target_cap = format!("save_{:03}", (a * inputs_per_actor + j) % cap_count);
            save_stmts.push_str(&format!("invoke {target_cap}({sname}); "));
            let src_id = format!("u_{a}_{j:03}");
            from_ids.push(src_id.clone());
            nodes_json.push(json!({
                "id": src_id,
                "kind": "source",
                "endpoint": {
                    "kind": "user_input",
                    "input": format!("actor:{actor_name}/{sname}"),
                    "field_path": []
                }
            }));
        }
        actors_src.push_str(&format!(
            r#"actor {actor_name} {{
                uses {};
                {states}
                action save_all() {{ {save_stmts} }}
                view {{
                    {inputs_view}
                    <button on:click={{save_all()}}>Save</button>
                }}
            }}"#,
            uses_list.join(", ")
        ));
    }

    let src = format!(
        r#"app "ManyDistinctSources" {{
            layout workspace;
            data vault {{ {store_fields_src} }}
            {cap_decls}
            {actors_src}
        }}"#
    );
    let pol: Policy = serde_json::from_value(json!({
        "schema_version": 3,
        "data": {"vault": {"fields": store_fields_pol}},
        "capabilities": cap_pol,
        "actors": actors_pol
    }))
    .unwrap();
    let raw_contract = json!({
        "schema_version": 2,
        "nodes": nodes_json,
        "allow_lists": [
            {"id": "vault_all", "allow": allow_ids}
        ],
        "edges": [],
        "restrictions": [
            {"id": "confine_500", "from": from_ids, "allow_ref": "vault_all", "label": "allow_only"}
        ]
    })
    .to_string();

    let prog = parser::parse(&src).unwrap();
    let contract = Contract::from_boundary(Some(&raw_contract)).unwrap();
    let started = Instant::now();
    let checked = check::check_profile_with_contract(
        &prog,
        &pol,
        Profile::Uix1,
        ContractOptions::new(&contract),
    )
    .expect("500 distinct physical sources sharing allow_ref must pass");
    let elapsed = started.elapsed();
    let report = checked.flow_contract();
    assert_eq!(report.status, Some(ContractStatus::Checked));
    assert_eq!(report.rules.len(), total_sources);
    assert_eq!(report.work.propagations, total_sources);
    let peak_ws = measure_peak_working_set_bytes();
    eprintln!(
        "BENCH_MANY_SOURCES: distinct_sources={total_sources} allow_len={cap_count} propagations={} elapsed_ms={:.2} peak_ws_bytes={:?}",
        report.work.propagations,
        elapsed.as_secs_f64() * 1000.0,
        peak_ws
    );
}

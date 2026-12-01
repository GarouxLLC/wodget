//! Compiler-derived evidence and deliberate mutations. Tests, not proofs.
use super::*;
use wodget::flow_contract::evidence::{self as ev, Capture, Evidence, Location, Status};

fn build() -> &'static str {
    static BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BUILD.get_or_init(|| {
        use sha2::Digest;
        format!(
            "{:x}",
            sha2::Sha256::digest(std::fs::read(std::env::current_exe().unwrap()).unwrap())
        )
    })
}
fn observe(source: &str, raw: &str, limits: Limits) -> Evidence {
    let program = parser::parse(source).unwrap();
    let policy = policy(&program);
    let contract = Contract::from_boundary(Some(raw)).unwrap();
    let options = ContractOptions {
        contract: &contract,
        limits,
    };
    let normal = check::check_profile_with_contract(&program, &policy, Profile::Uix1, options);
    let capture = Capture::new(build().into());
    let observed =
        check::check_profile_with_evidence(&program, &policy, Profile::Uix1, options, &capture);
    match (&normal, &observed) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a.flow_contract(), b.flow_contract());
            let a = wodget::web::emit(a);
            let b = wodget::web::emit(b);
            assert_eq!(a.files, b.files, "observation changes emitted files");
        }
        (Err(a), Err(b)) => {
            assert_eq!(a.diagnostic, b.diagnostic);
            assert_eq!(a.report, b.report);
        }
        _ => panic!("capture changes admission"),
    }
    let evidence = capture.snapshot().unwrap();
    let bytes = ev::encode(&evidence).unwrap();
    assert_eq!(ev::decode(&bytes).unwrap(), evidence);
    let replay = ev::replay(&bytes, build())
        .unwrap_or_else(|e| panic!("replay: {e}; status {:?}", evidence.status));
    assert_eq!(replay.status, evidence.status);
    evidence
}
fn relation(field: &str) -> String {
    contract(
        vec![
            result("source", "read_customer", None, json!([field])),
            argument("sink", "summarize", json!(["text"])),
        ],
        &[("forbid", "source", "sink")],
    )
}

fn focus_activation(field: &str) -> String {
    with_uses(
        &notes(
            FOCUS,
            &format!(
                r#"ref a:element_ref<focusable>;ref b:element_ref<focusable>;action go(){{let reply=await focus_input(FocusInput{{target:if value_or(customer.data,blank).{field}=="x" then a else b,prevent_scroll:true}});}}"#
            ),
            r#"<button on:click={go()}>Go</button><button ref={a} activate:click={copy_text(CopyInput{text:ClipboardText::literal("fixed")})} on:activation={done(event)}>Copy fixed</button><button ref={b}>Other</button>"#,
        ),
        "focus_input",
    )
}
fn reference_eligibility(field: &str) -> String {
    with_uses(&notes(FOCUS,FOCUS_ACTIONS,
        &format!(r#"{{#if value_or(customer.data,blank).{field}=="x"}}<input type="text" bind:value={{summary}} ref={{field}}>{{/if}}<button on:click={{go()}}>Go</button>"#)),"focus_input")
        .replace("set kept=value_or(customer.data,blank).notes;","set kept=\"\";")
}

#[test]
fn production_focus_activation_and_reference_eligibility_use_capability_seeds() {
    for field in ["notes", "name"] {
        let status = if field == "notes" {
            Status::RuleFailure
        } else {
            Status::Checked
        };
        let dependency = (field == "notes").then_some("control");
        for (source, sink) in [
            (focus_activation(field), "copy_text"),
            (reference_eligibility(field), "save_draft"),
        ] {
            let raw = contract(
                vec![
                    result("source", "read_customer", None, json!(["notes"])),
                    argument("sink", sink, json!([])),
                ],
                &[("forbid", "source", "sink")],
            );
            verify_case(&source, &raw, status.clone(), dependency);
        }
    }
}

fn corpus() -> Value {
    let mut cases = Vec::new();
    let mut add = |id: &str, source: String, raw: String, expected: &str| {
        let program = parser::parse(&source).unwrap();
        cases.push(json!({"id":id,"entry":"app.ifc","sources":{"app.ifc":source},"policy":policy(&program),"contract":serde_json::from_str::<Value>(&raw).unwrap(),"profile":"web-uix-1","expected":{"forbid":expected}}));
    };
    for (variant, field, status) in [
        ("flow", "notes", "violated"),
        ("separate", "name", "passed"),
    ] {
        add(
            &format!("direct-{variant}"),
            direct(),
            relation(field),
            status,
        );
        add(
            &format!("transitive-{variant}"),
            notes(
                "",
                r#"action send(){await summarize(Prompt{text:kept,style:""});}"#,
                r#"<button on:click={send()}>Send</button>"#,
            ),
            relation(field),
            status,
        );
        add(
            &format!("invocation-{variant}"),
            notes(
                "",
                r#"action send(){if(value_or(customer.data,blank).notes!=""){await summarize(Prompt{text:"constant",style:""});}}"#,
                r#"<button on:click={send()}>Send</button>"#,
            ),
            relation(field),
            status,
        );
        add(
            &format!("shared-state-{variant}"),
            with_clerk(&base()),
            contract(
                vec![
                    result("source", "read_customer", None, json!([field])),
                    argument("sink", "archive", json!(["reason"])),
                ],
                &[("forbid", "source", "sink")],
            ),
            status,
        );
        let shared=direct().replace("actor Reviewer{",r#"actor Other{uses read_customer; resource customer:Customer=read_customer(Empty{}); view{<p>{value_or(customer.data,Customer{name:"",notes:"",contact:null,tags:[]}).name}</p>}} actor Reviewer{"#);
        add(
            &format!("shared-capability-{variant}"),
            shared,
            relation(field),
            status,
        );
        for (source, sink, prefix) in [
            (focus_activation(field), "copy_text", "focus-activation"),
            (
                reference_eligibility(field),
                "save_draft",
                "reference-eligibility",
            ),
        ] {
            add(
                &format!("{prefix}-{variant}"),
                source,
                contract(
                    vec![
                        result("source", "read_customer", None, json!(["notes"])),
                        argument("sink", sink, json!([])),
                    ],
                    &[("forbid", "source", "sink")],
                ),
                status,
            );
        }
        let source = notes(
            "",
            r#"action stash(){set kept=value_or(feed.data,Ticket{body:""}).body;}"#,
            r#"<button on:click={stash()}>Stash</button>"#,
        );
        let (port, path) = if variant == "flow" {
            ("item", json!(["body"]))
        } else {
            ("error", json!([]))
        };
        add(
            &format!("stream-{variant}"),
            source,
            contract(
                vec![
                    result("source", "ticket_feed", Some(port), path),
                    argument("sink", "save_draft", json!([])),
                ],
                &[("forbid", "source", "sink")],
            ),
            status,
        );
    }
    json!({"schema":1,"cases":cases})
}

#[test]
fn production_fixture_corpus_matches_rust_scenarios() {
    let stored: Value = serde_json::from_str(include_str!(
        "../../fixtures/verification/flow-kernel/corpus.json"
    ))
    .unwrap();
    assert_eq!(stored, corpus());
}

#[test]
#[ignore = "maintainer fixture generation; the equality test is the required gate"]
fn regenerate_flow_evidence_corpus() {
    let destination =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/formal-corpus.json");
    std::fs::write(destination, serde_json::to_vec_pretty(&corpus()).unwrap()).unwrap();
}
fn direct() -> String {
    notes(
        "",
        r#"action send(){await summarize(Prompt{text:value_or(customer.data,blank).notes,style:""});}"#,
        r#"<button on:click={send()}>Send</button>"#,
    )
}
fn verify_case(source: &str, raw: &str, status: Status, dependency: Option<&str>) {
    let e = observe(source, raw, Limits::default());
    assert_eq!(e.status, status);
    assert_eq!(e.rules[0].dependency.as_deref(), dependency);
    let replay = ev::replay(&ev::encode(&e).unwrap(), build()).unwrap();
    assert_eq!(replay.capability_rules, vec!["forbid"]);
    assert!(replay.certificates > 0);
}

#[test]
fn production_direct_transitive_and_sibling_graphs_replay() {
    for source in [
        direct(),
        notes(
            "",
            r#"action send(){await summarize(Prompt{text:kept,style:""});}"#,
            r#"<button on:click={send()}>Send</button>"#,
        ),
    ] {
        verify_case(
            &source,
            &relation("notes"),
            Status::RuleFailure,
            Some("value"),
        );
        verify_case(&source, &relation("name"), Status::Checked, None);
    }
}

#[test]
fn production_capability_occurrence_is_a_control_flow() {
    let source = notes(
        "",
        r#"action send(){if(value_or(customer.data,blank).notes!=""){await summarize(Prompt{text:"constant",style:""});}}"#,
        r#"<button on:click={send()}>Send</button>"#,
    );
    verify_case(
        &source,
        &relation("notes"),
        Status::RuleFailure,
        Some("control"),
    );
    verify_case(&source, &relation("name"), Status::Checked, None);
}

#[test]
fn production_shared_store_and_stream_paths_replay() {
    for field in ["notes", "name"] {
        let raw = contract(
            vec![
                result("source", "read_customer", None, json!([field])),
                argument("sink", "archive", json!(["reason"])),
            ],
            &[("forbid", "source", "sink")],
        );
        verify_case(
            &with_clerk(&base()),
            &raw,
            if field == "notes" {
                Status::RuleFailure
            } else {
                Status::Checked
            },
            (field == "notes").then_some("value"),
        );
    }
    let source = notes(
        "",
        r#"action stash(){set kept=value_or(feed.data,Ticket{body:""}).body;}"#,
        r#"<button on:click={stash()}>Stash</button>"#,
    );
    for (port, path, status) in [
        ("item", json!(["body"]), Status::RuleFailure),
        ("error", json!([]), Status::Checked),
    ] {
        let raw = contract(
            vec![
                result("source", "ticket_feed", Some(port), path),
                argument("sink", "save_draft", json!([])),
            ],
            &[("forbid", "source", "sink")],
        );
        let dependency = (status == Status::RuleFailure).then_some("value");
        verify_case(&source, &raw, status, dependency);
    }
}

#[test]
fn production_aggregate_selection_keeps_both_actor_identities() {
    let source=direct().replace("actor Reviewer{",r#"actor Other{uses read_customer; resource customer:Customer=read_customer(Empty{}); view{<p>{value_or(customer.data,Customer{name:"",notes:"",contact:null,tags:[]}).name}</p>}} actor Reviewer{"#);
    let e = observe(&source, &relation("notes"), Limits::default());
    assert_eq!(e.status, Status::RuleFailure);
    let resolution = e.resolutions.iter().find(|r| r.id == "source").unwrap();
    assert_eq!(resolution.seeds.len(), 2);
    let actors: Vec<_> = resolution
        .seeds
        .iter()
        .map(
            |s| match &e.places.iter().find(|p| p.node == s.node).unwrap().location {
                Location::Port { actor, .. } => actor.as_str(),
                _ => panic!("not capability port"),
            },
        )
        .collect();
    assert_eq!(actors, vec!["Editor", "Other"]);
}

#[test]
fn evidence_mutations_cannot_create_graph_exclusion_or_valid_witness() {
    let base = observe(&direct(), &relation("notes"), Limits::default());
    let rejects = |e: &Evidence| assert!(ev::replay(&ev::canonical(e).unwrap(), build()).is_err());
    let mut e = base.clone();
    e.status = Status::Checked;
    e.rules[0].status = "passed".into();
    e.rules[0].dependency = None;
    rejects(&e);
    let mut e = base.clone();
    e.runs[0].queries.clear();
    rejects(&e);
    let mut e = base.clone();
    e.resolutions[0].id = e.resolutions[1].id.clone();
    rejects(&e);
    let mut e = base.clone();
    e.places.pop();
    rejects(&e);
    let mut e = base.clone();
    e.runs[0].roots.push(usize::MAX);
    rejects(&e);
    let mut e = base.clone();
    e.numeric_graph.as_mut().unwrap().edges[0].from = usize::MAX;
    rejects(&e);
    let mut e = base.clone();
    e.implementation[0].sha256 = "0".repeat(64);
    rejects(&e);
    let mut e = base.clone();
    e.runs[0]
        .queries
        .iter_mut()
        .find_map(|q| q.witness.as_mut())
        .unwrap()
        .edges
        .clear();
    rejects(&e);
    let mut e = base.clone();
    e.runs[0]
        .queries
        .iter_mut()
        .find(|q| q.witness.is_some())
        .unwrap()
        .witness = None;
    rejects(&e);
    let mut e = base.clone();
    let node = e.runs[0]
        .queries
        .iter()
        .find_map(|q| q.witness.as_ref())
        .unwrap()
        .node;
    e.runs[0].facts[node].clear();
    e.runs[0].solver[node].clear();
    rejects(&e);
    assert!(ev::replay(&ev::encode(&base).unwrap(), &"0".repeat(64)).is_err());
}

#[test]
fn strict_data_only_codec_rejects_ambiguous_or_unknown_formats() {
    let e = observe(&direct(), &relation("notes"), Limits::default());
    let text = String::from_utf8(ev::encode(&e).unwrap()).unwrap();
    assert!(ev::decode(format!(" {text}").as_bytes()).is_err());
    assert!(
        ev::decode(
            text.replacen('{', r#"{"model":"flow-kernel-model-v1","#, 1)
                .as_bytes()
        )
        .is_err()
    );
    assert!(
        ev::decode(
            text.replace("flow-kernel-model-v1", "flow-kernel-model-v2")
                .as_bytes()
        )
        .is_err()
    );
    assert!(ev::decode(text.replacen('{', r#"{"unknown":0,"#, 1).as_bytes()).is_err());
    assert!(ev::decode(b"{\"schema\":1e9999}").is_err());
    assert!(ev::decode(format!("{}0{}", "[".repeat(140), "]".repeat(140)).as_bytes()).is_err());
}

#[test]
fn incomplete_unresolved_and_empty_contract_never_gain_application_claims() {
    for limits in [
        Limits {
            graph_edges: 1,
            solve_steps: 20_000_000,
        },
        Limits {
            graph_edges: 400_000,
            solve_steps: 0,
        },
    ] {
        let e = observe(&direct(), &relation("notes"), limits);
        assert_eq!(e.status, Status::Incomplete);
        assert!(
            ev::replay(&ev::encode(&e).unwrap(), build())
                .unwrap()
                .capability_rules
                .is_empty()
        );
    }
    let raw = relation("missing");
    let e = observe(&direct(), &raw, Limits::default());
    assert_eq!(e.rules[0].status, "unresolved");
    assert!(
        ev::replay(&ev::encode(&e).unwrap(), build())
            .unwrap()
            .capability_rules
            .is_empty()
    );
    let e = observe(&direct(), &contract(vec![], &[]), Limits::default());
    assert_eq!(e.status, Status::NotRequested);
}

#[test]
fn invalid_capture_identity_does_not_change_normal_admission() {
    let program = parser::parse(&direct()).unwrap();
    let policy = policy(&program);
    let contract = Contract::empty();
    let capture = Capture::new("not-a-build-hash".into());
    assert!(
        check::check_profile_with_evidence(
            &program,
            &policy,
            Profile::Uix1,
            ContractOptions::new(&contract),
            &capture
        )
        .is_ok()
    );
    assert!(capture.snapshot().is_err());
}

#[test]
fn unicode_and_code_shaped_symbols_remain_data() {
    let mut e = observe(&direct(), &relation("name"), Limits::default());
    e.runs[0].names.extend([
        "😀".into(),
        "e\u{301}".into(),
        "\"}; unsafe { panic!() }; //".into(),
    ]);
    let bytes = ev::encode(&e).unwrap();
    assert_eq!(ev::replay(&bytes, build()).unwrap().status, Status::Checked);
}

#[test]
fn complete_evidence_cannot_hide_incomplete_diagnostics_or_budget_outcomes() {
    let base = observe(&direct(), &relation("name"), Limits::default());
    let reject = |e: &Evidence| assert!(ev::replay(&ev::canonical(e).unwrap(), build()).is_err());
    let mut e = base.clone();
    e.diagnostic = Some("FLOW_CONTRACT_INCOMPLETE".into());
    reject(&e);
    let mut e = base.clone();
    e.work = None;
    reject(&e);
    let mut e = base.clone();
    e.work.as_mut().unwrap().facts = 0;
    reject(&e);
    let mut e = base.clone();
    e.solve_steps_limit = 0;
    reject(&e);
    let mut e = base;
    e.status = Status::Incomplete;
    reject(&e);
}

#[test]
#[ignore = "explicit representative CRM evidence headroom measurement"]
fn measure_crm_evidence_headroom() {
    use std::time::Instant;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let linked = wodget::source_files::load(&root.join("examples/crm/app.wodget"), None).unwrap();
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/crm/policy.json")).unwrap();
    let contract=Contract::from_boundary(Some(r#"{"schema_version":1,"nodes":[{"id":"company_delivery","kind":"source","endpoint":{"kind":"capability_result","capability":"list_companies","field_path":[]}},{"id":"company_write","kind":"sink","endpoint":{"kind":"capability_argument","capability":"update_company","field_path":[]}}],"edges":[{"id":"company_exclusion","from":"company_delivery","to":"company_write","label":"forbid"}]}"#)).unwrap();
    let capture = Capture::new(build().into());
    let started = Instant::now();
    let result = check::check_profile_with_evidence(
        &linked.program,
        &policy,
        Profile::Legacy,
        ContractOptions::new(&contract),
        &capture,
    );
    assert!(
        result.as_ref().is_err_and(|f| f.report.is_some()),
        "CRM graph must be reached: {:?}",
        result.err().map(|f| f.diagnostic)
    );
    let compile_ms = started.elapsed().as_millis();
    let record = capture.snapshot().unwrap();
    let started = Instant::now();
    let bytes = ev::encode(&record).unwrap();
    let replay = ev::replay(&bytes, build()).unwrap();
    assert_eq!(replay.status, Status::RuleFailure);
    assert_eq!(replay.capability_rules, vec!["company_exclusion"]);
    let report = json!({"scope":"one legacy-profile CRM capability relation; not worst-case app bound","compile_capture_ms":compile_ms,"encode_replay_ms":started.elapsed().as_millis(),"serialized_bytes":bytes.len(),"byte_limit":ev::MAX_BYTES,"work":record.work,"replay":replay,"compiler_test_executable_sha256":build()});
    let encoded = serde_json::to_vec_pretty(&report).unwrap();
    println!("{}", String::from_utf8(encoded.clone()).unwrap());
    std::fs::write(root.join("target/crm-evidence-headroom.json"), encoded).unwrap();
}

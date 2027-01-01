//! Non-emitting transfer review. Every input is synthetic and local.
use serde_json::{Value, json};
use wodget::{Diagnostic, language::transfer, parser};

const DRAFT: &str = include_str!("../docs/t1-upload.wodget.txt");
const POLICY: &str = include_str!("../docs/t1-upload.policy.json");
const LOCAL: &str = include_str!("../docs/t1-local.wodget.txt");
const LOCAL_POLICY: &str = include_str!("../docs/t1-local.policy.json");

#[test]
fn release_and_retention_control_native_displays() {
    let src = LOCAL
        .replace(
            "on:click={discard()}",
            r#"disabled={message=="Read failed"} on:click={discard()}"#,
        )
        .replace("state message:", "state retain:bool=true; state message:")
        .replace("set rows=items;", "if (retain){set rows=items;}");
    let plan = json!({"schema_version":3,"local":json(include_str!("../docs/t1-local.example.json")),"network":{}});
    let r = report(&src, &json(LOCAL_POLICY), &plan).unwrap();
    for sink in ["host.selection", "host.capacity", "host.controls"] {
        let c = flow(&r, sink)["control"].to_string();
        for origin in ["state:retain", "state:message", "release_note.outcome"] {
            assert!(c.contains(origin), "{sink} missing {origin}");
        }
    }
}

#[test]
fn activation_and_implicit_host_sinks_are_reviewed() {
    let plan = json!({"schema_version":3,"local":json(include_str!("../docs/t1-local.example.json")),"network":{}});
    let invalid = LOCAL.replace("saved(event)", "labelled(\"Done\")").replace(
        "action saved(",
        "action labelled(label:text){set message=label;} action saved(",
    );
    assert!(report(&invalid, &json(LOCAL_POLICY), &plan).is_err());
    let reviewed = report(LOCAL, &json(LOCAL_POLICY), &plan).unwrap();
    for (sink, field) in [
        ("host.selection", "choose_notes.name"),
        ("host.capacity", "choose_notes.size"),
        ("host.announcement", "choose_notes.cancel"),
    ] {
        assert!(
            flow(&reviewed, sink)["payload"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == field)
        );
        let mut bad = reviewed.clone();
        bad["flows"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["to"] != sink);
        assert!(
            transfer::check(
                &parser::parse(LOCAL).unwrap(),
                LOCAL_POLICY,
                &plan.to_string(),
                &bad.to_string()
            )
            .is_err()
        );
    }
}

#[test]
fn cancellation_controls_steps_within_a_single_await() {
    let mut plan = json(PLAN);
    plan["network"]["upload_document"]["protocol"] = json(DELEGATED);
    let source = DRAFT
        .replace(
            "state message:",
            "state interrupt:bool=false; state message:",
        )
        .replace(
            "action send()",
            "action stop() { if (interrupt) { cancel action send; } } action send()",
        )
        .replace(
            "<div>",
            r#"<div><button type="button" on:click={stop()}>Stop</button>"#,
        )
        .replace("disabled={send.pending}", "")
        .replace("disabled={send.pending || !has_value(selection)}", "");
    let r = report(&source, &json(POLICY), &plan).unwrap();
    for step in [
        "put.dispatch",
        "put.payload.file_content",
        "confirm.dispatch",
        "confirm.payload.request_id",
    ] {
        let name = format!("upload_document.{step}");
        assert!(
            flow(&r, &name)["control"]
                .to_string()
                .contains("state:interrupt")
        );
        let mut bad = r.clone();
        bad["flows"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["to"] == name)
            .unwrap()["control"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f != "state:interrupt");
        assert!(
            transfer::check(
                &parser::parse(&source).unwrap(),
                POLICY,
                &plan.to_string(),
                &bad.to_string()
            )
            .is_err()
        );
    }
}

#[test]
fn local_profiles_do_not_inherit_permissions_or_network() {
    let policy = json(LOCAL_POLICY);
    let plan = json!({"schema_version":3,"local":json(include_str!("../docs/t1-local.example.json")),"network":{}});
    let r = report(LOCAL, &policy, &plan).unwrap();
    assert_eq!(r["connect_src"], json!([]));
    for sink in ["read_note.read", "save_note.save", "view"] {
        assert!(
            flow(&r, sink)["payload"]
                .to_string()
                .contains("choose_notes.file_content"),
            "{sink}"
        );
    }
    for i in 0..3 {
        let mut bad = plan.clone();
        bad["local"]["profiles"].as_array_mut().unwrap().remove(i);
        assert!(report(LOCAL, &policy, &bad).is_err());
    }
    let mut bad = plan.clone();
    bad["local"]["profiles"][2]["limits"]["max_save_bytes"] = json!(1);
    assert!(report(LOCAL, &policy, &bad).is_err());
}
const PLAN: &str = include_str!("../docs/t1-upload.plan.json");
const DELEGATED: &str = include_str!("../docs/t1-delegated.steps.json");
fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}
fn report(s: &str, policy: &Value, plan: &Value) -> Result<Value, Diagnostic> {
    let r = transfer::requirements(&parser::parse(s)?, &policy.to_string(), &plan.to_string())?;
    Ok(serde_json::to_value(r).unwrap())
}
fn flow<'a>(r: &'a Value, to: &str) -> &'a Value {
    r["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["to"] == to)
        .unwrap_or_else(|| panic!("missing {to}"))
}

#[test]
fn independent_approval_covers_every_step_field_and_flow() {
    let mut plan = json(PLAN);
    assert_eq!(
        plan["network"]["upload_document"]["protocol"],
        json(include_str!("../docs/t1-direct.steps.json"))
    );
    for protocol in [
        json(include_str!("../docs/t1-direct.steps.json")),
        json(DELEGATED),
    ] {
        let delegated = protocol["profile"] == "delegated";
        plan["network"]["upload_document"]["protocol"] = protocol;
        let r = report(DRAFT, &json(POLICY), &plan).unwrap();
        assert_eq!(
            r["connect_src"].as_array().unwrap().len(),
            if delegated { 2 } else { 1 }
        );
        let p = parser::parse(DRAFT).unwrap();
        let admit = |a: &Value| transfer::check(&p, POLICY, &plan.to_string(), &a.to_string());
        admit(&r).unwrap();
        let steps = &r["plan"]["network"]["upload_document"]["protocol"]["steps"];
        for (i, step) in steps.as_array().unwrap().iter().enumerate() {
            let id = step["id"].as_str().unwrap();
            flow(&r, &format!("upload_document.{id}.dispatch"));
            for field in step["discloses"].as_array().unwrap() {
                flow(
                    &r,
                    &format!("upload_document.{id}.payload.{}", field.as_str().unwrap()),
                );
            }
            for key in step.as_object().unwrap().keys() {
                let mut bad = r.clone();
                bad["plan"]["network"]["upload_document"]["protocol"]["steps"][i]
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
                assert!(admit(&bad).is_err(), "missing {id}.{key}");
            }
        }
        for i in 0..r["flows"].as_array().unwrap().len() {
            let mut bad = r.clone();
            bad["flows"].as_array_mut().unwrap().remove(i);
            assert!(admit(&bad).is_err());
        }
        if delegated {
            assert!(
                flow(&r, "upload_document.confirm.dispatch")["control"]
                    .to_string()
                    .contains("put.status")
            );
        }
        for part in [
            "policy",
            "plan_sha256",
            "connect_src",
            "schema_version",
            "feature",
        ] {
            let mut bad = r.clone();
            bad.as_object_mut().unwrap().remove(part);
            assert!(admit(&bad).is_err());
        }
        let mut extra = r.clone();
        extra["connect_src"]
            .as_array_mut()
            .unwrap()
            .push(json!("https://other.invalid"));
        assert!(admit(&extra).is_err());
        assert!(!r.to_string().contains("document-17"));
    }
}

#[test]
fn closed_documents_and_exact_grants() {
    let p = parser::parse(DRAFT).unwrap();
    for bad in [
        POLICY.replace(
            "\"schema_version\": 4",
            "\"schema_version\": 4,\"schema_version\": 4",
        ),
        POLICY.replace("\"main\"", "\"other\""),
        POLICY.replace("\"schema_version\": 4", "\"schema_version\": 3"),
        POLICY.replacen("\"file\": \"file\"", "\"file\": \"alias\"", 1),
        POLICY.replacen("\"send_name\": false", "\"send_name\": true", 1),
    ] {
        assert_ne!(bad, POLICY);
        assert!(transfer::requirements(&p, &bad, PLAN).is_err());
    }
    for (pointer, value) in [
        ("/local/profiles/0/actor", json!("other")),
        ("/local/profiles/0/multiple", json!(true)),
        ("/network/upload_document/picker", json!("other")),
        ("/network/upload_document/purpose", json!("other")),
        ("/network_limits/actor/max_dispatches", json!(0)),
        ("/network_limits/mount/max_attempted_bytes", json!(10)),
        ("/local/profiles/0/limits/max_file_bytes", json!(500000)),
        ("/schema_version", json!(2)),
    ] {
        let mut bad = json(PLAN);
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(report(DRAFT, &json(POLICY), &bad).is_err(), "{pointer}");
    }
    let mut plan = json(PLAN);
    plan["network"]["upload_document"]["secret"] = json!("UNIQUE_SENTINEL");
    let e = report(DRAFT, &json(POLICY), &plan).unwrap_err();
    assert!(!e.to_string().contains("UNIQUE_SENTINEL"));
}

#[test]
fn no_extra_local_paths_or_invocation_modes() {
    for ty in ["local::file", "option<SelectedFile>"] {
        let mut policy = json(POLICY);
        policy["records"]["UploadResult"]["copy"] = json!(ty);
        let source = DRAFT.replace(
            "record UploadResult { id:text;",
            &format!("record UploadResult {{ id:text; copy:{ty};"),
        );
        assert_eq!(
            report(&source, &policy, &json(PLAN)).unwrap_err().code,
            "TRANSFER_LOCAL_ESCAPE"
        );
    }
    let mut policy = json(POLICY);
    policy["records"]["UploadRequest"]["copy"] = json!("option<SelectedFile>");
    let source = DRAFT
        .replace(
            "document_id:text;",
            "document_id:text; copy:option<SelectedFile>;",
        )
        .replace(
            "document_id:\"document-17\"",
            "document_id:\"document-17\",copy:null",
        );
    let mut plan = json(PLAN);
    let s = &mut plan["network"]["upload_document"]["protocol"]["steps"][0];
    for k in ["route_fields", "discloses"] {
        s[k].as_array_mut().unwrap().insert(0, json!("copy"));
    }
    assert_eq!(
        report(&source, &policy, &plan).unwrap_err().code,
        "TRANSFER_LOCAL_ESCAPE"
    );
    for source in [DRAFT.replace("await settled","await"), DRAFT.replace("multiple:false","multiple:true"),
        DRAFT.replace("choose_file,upload_document","choose_file"),
        DRAFT.replace("set selection=item;","await settled r=upload_document(UploadRequest{file:item.file,document_id:item.name}); set selection=item;")]{
        assert!(report(&source,&json(POLICY),&json(PLAN)).is_err());
    }
}

#[test]
fn file_choice_and_payload_are_independently_reviewed() {
    let s = DRAFT
        .replace(
            "state message:",
            "state private_flag:bool=false; state message:",
        )
        .replace(
            "state private_flag:",
            "state alternate:option<SelectedFile>=null; state private_flag:",
        )
        .replace(
            "set selection=item;",
            "set alternate=selection; set selection=item;",
        )
        .replace(
            "match(selection) {",
            "match(if private_flag then selection else alternate) {",
        )
        .replace("document_id:\"document-17\"", "document_id:item.name");
    let r = report(&s, &json(POLICY), &json(PLAN)).unwrap();
    assert!(
        flow(&r, "upload_document.direct.payload.file_content")["control"]
            .to_string()
            .contains("state:private_flag")
    );
    assert!(
        flow(&r, "upload_document.direct.payload.document_id")["payload"]
            .to_string()
            .contains("choose_file.name")
    );
    let media = s.replace("document_id:item.name", "document_id:item.media_type");
    let base = report(&media, &json(POLICY), &json(PLAN)).unwrap();
    assert!(
        flow(&base, "upload_document.direct.payload.document_id")["payload"]
            .to_string()
            .contains("projection:SelectedFile.media_type")
    );
    assert!(transfer::check(&parser::parse(&s).unwrap(), POLICY, PLAN, &base.to_string()).is_err());
}

#[test]
fn ordinary_operations_retain_name_provenance_without_adapter_permission() {
    let mut policy = json(POLICY);
    policy["ports"]["lookup"] =
        json!({"kind":{"control":"query"},"input":"Lookup","output":"UploadResult"});
    policy["records"]["Lookup"] = json!({"dispatch":"text","status":"text"});
    let mut plan = json(PLAN);
    let mut protocol = json(DELEGATED);
    protocol["profile"] = json!("control");
    protocol["steps"].as_array_mut().unwrap().truncate(1);
    let step = &mut protocol["steps"][0];
    step["id"] = json!("control");
    step["path"] = json!("/lookup");
    step["route_fields"] = json!([]);
    step["discloses"] = json!(["dispatch", "status"]);
    step["result"] = json!("portable_result");
    plan["network"]["lookup"] = json!({"actor":"main","purpose":"review","protocol":protocol});
    let source=DRAFT.replace("actor main", "record Lookup { dispatch:text; status:text; } capability lookup query(Lookup) -> UploadResult; actor main")
        .replace("uses choose_file,", "uses lookup,choose_file,")
        .replace("await settled result=", "await settled reply=lookup(Lookup{dispatch:item.name,status:item.media_type}); await settled result=")
        .replace("state message:","state interrupt:bool=false; state message:")
        .replace("action send()", "action stop() { if (interrupt) { cancel action send; } } action send()")
        .replace("<div>",r#"<div><button type="button" on:click={stop()}>Stop</button>"#)
        .replace("disabled={send.pending}","")
        .replace("disabled={send.pending || !has_value(selection)}","");
    let r = report(&source, &policy, &plan).unwrap();
    let edge = flow(&r, "lookup.control.payload.dispatch");
    assert_eq!(flow(&r, "lookup.control.dispatch")["payload"], json!([]));
    flow(&r, "lookup.control.payload.status");
    let continuation = flow(&r, "upload_document.direct.dispatch")["control"].to_string();
    assert!(continuation.contains("lookup.control.status"));
    assert!(continuation.contains("state:interrupt"));
    let repeated = source
        .replace(
            "await settled reply=",
            r#"for pass in ["one","two"] limit 2 {await settled reply="#,
        )
        .replace("await settled result=", "} await settled result=");
    let loop_report = report(&repeated, &policy, &plan).unwrap();
    assert!(
        flow(&loop_report, "lookup.control.dispatch")["control"]
            .to_string()
            .contains("lookup.control.status")
    );
    assert!(edge["payload"].to_string().contains("choose_file.name"));
    let other = source.replace("dispatch:item.name", "dispatch:item.media_type");
    let approved = report(&other, &policy, &plan).unwrap();
    assert!(
        transfer::check(
            &parser::parse(&source).unwrap(),
            &policy.to_string(),
            &plan.to_string(),
            &approved.to_string()
        )
        .is_err()
    );
}

#[test]
fn content_provenance_reaches_a_separately_reviewed_control_operation() {
    let mut policy = json(LOCAL_POLICY);
    policy["ports"]["lookup"] =
        json!({"kind":{"control":"query"},"input":"Lookup","output":"Requested"});
    policy["records"]["Lookup"] = json!({"body":"NoteText"});
    let mut plan = json(PLAN);
    plan["local"] = json(include_str!("../docs/t1-local.example.json"));
    let mut protocol = json(DELEGATED);
    protocol["profile"] = json!("control");
    protocol["steps"].as_array_mut().unwrap().truncate(1);
    let step = &mut protocol["steps"][0];
    step["id"] = json!("control");
    step["path"] = json!("/lookup");
    step["route_fields"] = json!([]);
    step["discloses"] = json!(["body"]);
    step["result"] = json!("portable_result");
    plan["network"] = json!({"lookup":{"actor":"main","purpose":"notes","protocol":protocol}});
    let source=LOCAL.replace("actor main", "record Lookup { body:NoteText; } fn forward(value:NoteText) -> NoteText = value; capability lookup query(Lookup) -> Requested; actor main")
        .replace("uses choose_notes,","uses lookup,choose_notes,")
        .replace("action picked(", "derive outgoing:NoteText=forward(note); action picked(")
        .replace("action discard()", "action inspect() concurrency drop lifetime actor { await settled reply=lookup(Lookup{body:outgoing}); } action discard()")
        .replace("<div>",r#"<div><button type="button" on:click={inspect()}>Inspect</button>"#);
    let review = report(&source, &policy, &plan).unwrap();
    let edge = flow(&review, "lookup.control.payload.body");
    assert!(
        edge["payload"]
            .to_string()
            .contains("choose_notes.file_content")
    );
    let mut removed = review.clone();
    for row in removed["flows"].as_array_mut().unwrap() {
        if row["to"] == "lookup.control.payload.body" {
            row["payload"] = json!([]);
        }
    }
    assert!(
        transfer::check(
            &parser::parse(&source).unwrap(),
            &policy.to_string(),
            &plan.to_string(),
            &removed.to_string()
        )
        .is_err()
    );
}

#[test]
fn transfer_cli_reports_match_library_and_reject_missing_approval() {
    for case in ["read", "save", "combined"] {
        let base = format!("fixtures/language/transfers/{case}");
        let source = format!("{base}.wodget");
        let policy = format!("{base}.policy.json");
        let plan = format!("{base}.plan.json");
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args([
                "--target-profile=web-uix-1",
                "transfer-requirements",
                &source,
                &policy,
                &plan,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        let expected = report(
            &std::fs::read_to_string(&source).unwrap(),
            &json(&std::fs::read_to_string(&policy).unwrap()),
            &json(&std::fs::read_to_string(&plan).unwrap()),
        )
        .unwrap();
        assert_eq!(actual, expected);
        let wrong = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args([
                "--target-profile=web-uix-1",
                "transfer-check",
                &source,
                &policy,
                &plan,
                &policy,
            ])
            .output()
            .unwrap();
        assert!(!wrong.status.success() && wrong.stdout.is_empty());
        assert!(String::from_utf8_lossy(&wrong.stderr).contains("TRANSFER_APPROVAL"));
    }
}

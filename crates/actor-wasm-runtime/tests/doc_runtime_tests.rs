#![cfg(feature = "doc-engine")]

use actor_wasm_runtime::{
    doc_engine::{
        DocFormat, LinkPolicy, RouteRuleSpec, export_markdown, parse_markdown, sha256_hex,
    },
    ir_bin::{
        Action, Actor, BinaryOp, CONC_DROP, EffectIntent, EventBinding, EventInput, EventPayload,
        Expr, LIFE_ACTOR, MatchArm, MatchPattern, Node, OP_MUTATION, OP_QUERY, OP_STREAM,
        POLICY_ACTIVATION, PatchOp, Program, Resource, ResponseFrame, Stmt, WIR_MAGIC,
        WIR_VERSION_V2, decode_program, decode_response_frame,
        encode::{
            encode_deliver_error, encode_deliver_response, encode_event_input, encode_program,
        },
    },
    runtime::Runtime,
    value::{Value, parse_json},
};

fn lit_str(s: &str) -> Expr {
    Expr::Literal(Value::Text(s.to_owned()))
}
fn lit_num(n: f64) -> Expr {
    Expr::Literal(Value::Num(n))
}
fn local(name: &str) -> Expr {
    Expr::SrcLocal {
        name: name.to_owned(),
    }
}
fn state_expr(index: u32, name: &str) -> Expr {
    Expr::SrcState {
        scope: None,
        index,
        name: name.to_owned(),
    }
}

fn empty_actor(name: &str) -> Actor {
    Actor {
        name: name.to_owned(),
        reads: vec![],
        uses: vec![],
        state: vec![],
        scope_fields: vec![],
        derived: vec![],
        resources: vec![],
        resource_order: vec![],
        interactions: vec![],
        actions: vec![],
        view: vec![],
        headless: false,
        surfaces: vec![],
    }
}

fn load_and_mount(program: &Program) -> (Runtime, ResponseFrame) {
    let bytes = encode_program(program);
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.load_program_from_input(len), program.actors.len() as i32);
    assert_eq!(rt.mount(), 0);
    let frame = decode_response_frame(rt.output()).expect("decode mount frame");
    (rt, frame)
}

fn doc_call(rt: &mut Runtime, req: &Value) -> Value {
    let json = req.to_json_string();
    let len = rt.set_input_bytes(json.as_bytes()).expect("set doc input");
    assert_eq!(rt.doc_call_from_input(len), 0, "doc_call failed for {json}");
    let out = std::str::from_utf8(rt.output()).expect("utf8 output");
    parse_json(out).expect("parse doc_call response")
}

fn dispatch(rt: &mut Runtime, event: EventInput) -> ResponseFrame {
    let bytes = encode_event_input(&event);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    let rc = rt.dispatch_event_from_input(len);
    assert!(rc >= 0, "dispatch failed rc={rc}");
    decode_response_frame(rt.output()).expect("decode frame")
}

fn deliver_ok(rt: &mut Runtime, effect_id: u32, json: &str) -> ResponseFrame {
    let bytes = encode_deliver_response(effect_id, json);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_response_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode frame")
}

fn deliver_err(rt: &mut Runtime, effect_id: u32, code: &str, msg: &str) -> ResponseFrame {
    let bytes = encode_deliver_error(effect_id, code, msg);
    let len = rt.set_input_bytes(&bytes).expect("set input");
    assert_eq!(rt.deliver_error_from_input(len), 0);
    decode_response_frame(rt.output()).expect("decode frame")
}

#[test]
fn sha256_matches_standard_test_vector() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn markdown_parse_export_roundtrip_links_tables_tasks_and_warnings() {
    let policy = LinkPolicy {
        external_hosts: vec!["example.test".to_owned()],
        routes: vec![RouteRuleSpec {
            tag: "Item".to_owned(),
            path: "/items/:id".to_owned(),
            query: vec![],
        }],
        base_path: String::new(),
    };
    let md = concat!(
        "# Release plan\n\n",
        "A **bold**, _italic_, ~~struck~~, and `code` paragraph with ",
        "[allowed](https://example.test/docs) and [route](/items/42) and ",
        "[[ref:ticket:1|Ticket One]] and ![Diagram](arch-img).\n\n",
        "> Quoted note\n\n",
        "- [x] First task\n",
        "- [ ] Second task\n\n",
        "3. Ordered start\n\n",
        "| Name | Status |\n",
        "| --- | --- |\n",
        "| Alpha | Ready |\n\n",
        "```rust\nfn main() {}\n```\n\n",
        "---"
    );
    let parsed = parse_markdown(md, DocFormat::Markdown, true, &policy).expect("parse md");
    assert!(
        parsed.warnings.is_empty(),
        "warnings: {:?}",
        parsed.warnings
    );
    assert_eq!(parsed.omitted_warnings, 0);

    let exported =
        export_markdown(&parsed.doc, DocFormat::Markdown, true, &policy).expect("export");
    let reparsed = parse_markdown(&exported, DocFormat::Markdown, true, &policy).expect("reparse");
    assert!(reparsed.warnings.is_empty());
    assert_eq!(
        parsed.doc.digest, reparsed.doc.digest,
        "exported markdown must round-trip to identical canonical digest:\n{exported}"
    );

    // Plain format export & parse.
    let plain = export_markdown(&parsed.doc, DocFormat::Plain, true, &policy).expect("plain");
    assert!(plain.contains("Release plan"));
    assert!(plain.contains("Ticket One"));
    let plain_doc = parse_markdown(&plain, DocFormat::Plain, false, &policy).expect("parse plain");
    assert!(plain_doc.doc.node_count > 2);

    // Disallowed link & raw HTML produce closed warnings while preserving literal text.
    let warn_md = "Visit [bad](https://evil.test/x) and <b>raw</b>.\n\n    indented";
    let warned = parse_markdown(warn_md, DocFormat::Markdown, false, &policy).expect("parse warn");
    let codes: Vec<&str> = warned.warnings.iter().map(|w| w.code.as_str()).collect();
    assert!(codes.contains(&"link_rejected"), "{codes:?}");
    assert!(codes.contains(&"raw_html"), "{codes:?}");
    assert!(codes.contains(&"unsupported_syntax"), "{codes:?}");
}

#[test]
fn doc_call_parse_export_and_handle_roundtrip() {
    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("main")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, _) = load_and_mount(&prog);

    let parse_resp = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "source".into(),
                Value::Text("# Hello\n\nWorld **bold**".into()),
            ),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(false)),
        ]),
    );
    let reply = parse_resp.get_field("reply").expect("reply");
    assert_eq!(reply.get_field("tag"), Some(&Value::Text("Ok".into())));
    let doc_handle = reply
        .get_field("value")
        .and_then(|v| v.get_field("document"))
        .expect("document handle")
        .clone();
    assert!(doc_handle.is_doc_handle());
    let orig_digest = doc_handle
        .get_field("digest")
        .and_then(Value::as_str)
        .expect("digest")
        .to_owned();

    // Export using the opaque handle -> returns doc_text handle + raw_text.
    let export_resp = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_export".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), doc_handle),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(false)),
        ]),
    );
    let text_handle = export_resp
        .get_field("reply")
        .and_then(|r| r.get_field("value"))
        .and_then(|v| v.get_field("text"))
        .expect("text handle")
        .clone();
    assert!(text_handle.is_doc_handle());
    let raw_text = export_resp
        .get_field("raw_text")
        .and_then(Value::as_str)
        .expect("raw_text");
    assert!(raw_text.contains("# Hello"));
    assert!(raw_text.contains("**bold**"));

    // Reparse from the doc_text handle directly -> identical digest!
    let reparse_resp = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("source".into(), text_handle),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(false)),
        ]),
    );
    let re_digest = reparse_resp
        .get_field("reply")
        .and_then(|r| r.get_field("value"))
        .and_then(|v| v.get_field("document"))
        .and_then(|d| d.get_field("digest"))
        .and_then(Value::as_str)
        .expect("re_digest");
    assert_eq!(orig_digest, re_digest);
}

#[test]
fn editor_full_lifecycle_commands_undo_session_ack_dedup_and_export() {
    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("main")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, _) = load_and_mount(&prog);

    let link_policy = Value::record(vec![(
        "external_hosts".into(),
        Value::list(vec![Value::Text("example.test".into())]),
    )]);
    let parsed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "source".into(),
                Value::Text("# Title\n\nHello world\n\n- [ ] Ship feature".into()),
            ),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(true)),
        ]),
    );
    let initial_doc = parsed
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();

    // 1. Initial editor_sync mounts session and returns wire + reset(initial) + selection.
    let sync1 = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
            ("node_id".into(), Value::Num(1050.0)),
            ("link_policy".into(), link_policy.clone()),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("draft-1".into())),
                    ("revision".into(), Value::Text("0".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), initial_doc),
                    ("editable".into(), Value::Bool(true)),
                    ("reset_epoch".into(), Value::Text("0".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(sync1.get_field("ok"), Some(&Value::Bool(true)));
    assert_eq!(
        sync1.get_field("action"),
        Some(&Value::Text("present".into()))
    );
    let incarnation = sync1
        .get_field("incarnation")
        .and_then(Value::as_str)
        .expect("incarnation")
        .to_owned();
    let wire = sync1.get_field("wire").expect("wire");
    let nodes = wire.get_field("nodes").and_then(Value::as_list).unwrap();
    let hello_id = nodes
        .iter()
        .find(|n| {
            n.get_field("content")
                .and_then(|c| c.get_field("value"))
                .and_then(|v| v.get_field("text"))
                .and_then(Value::as_str)
                == Some("Hello world")
        })
        .and_then(|n| n.get_field("id"))
        .and_then(Value::as_str)
        .expect("hello text node")
        .to_owned();
    let task_id = nodes
        .iter()
        .find(|n| {
            n.get_field("content")
                .and_then(|c| c.get_field("tag"))
                .and_then(Value::as_str)
                == Some("task_item")
        })
        .and_then(|n| n.get_field("id"))
        .and_then(Value::as_str)
        .expect("task_item node")
        .to_owned();

    // 2. Type text via editor_input -> emits text_patch fast path + changed snapshot handle!
    let typed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
            (
                "command".into(),
                Value::variant(
                    "insert_text",
                    Value::record(vec![("text".into(), Value::Text("!".into()))]),
                ),
            ),
            (
                "selection".into(),
                Value::record(vec![
                    (
                        "anchor".into(),
                        Value::record(vec![
                            ("id".into(), Value::Text(hello_id.clone())),
                            ("offset".into(), Value::Num(11.0)),
                        ]),
                    ),
                    (
                        "focus".into(),
                        Value::record(vec![
                            ("id".into(), Value::Text(hello_id.clone())),
                            ("offset".into(), Value::Num(11.0)),
                        ]),
                    ),
                ]),
            ),
        ]),
    );
    assert_eq!(typed.get_field("changed"), Some(&Value::Bool(true)));
    assert_eq!(
        typed
            .get_field("text_patch")
            .and_then(|p| p.get_field("text")),
        Some(&Value::Text("Hello world!".into()))
    );
    let events = typed.get_field("events").and_then(Value::as_list).unwrap();
    let changed_ev = events
        .iter()
        .find(|e| {
            e.get_field("event")
                .and_then(|ev| ev.get_field("tag"))
                .and_then(Value::as_str)
                == Some("changed")
        })
        .expect("changed event");
    let seq1_doc = changed_ev
        .get_field("event")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();

    // 3. Echo acknowledgement via editor_sync -> action == "noop" (does not replace DOM!).
    let ack_sync = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
            ("node_id".into(), Value::Num(1050.0)),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("draft-1".into())),
                    ("revision".into(), Value::Text("1".into())),
                    ("ack_sequence".into(), Value::Text("1".into())),
                    ("ack_incarnation".into(), Value::Text(incarnation.clone())),
                    ("document".into(), seq1_doc),
                    ("editable".into(), Value::Bool(true)),
                    ("reset_epoch".into(), Value::Text("0".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        ack_sync.get_field("action"),
        Some(&Value::Text("noop".into()))
    );

    // 4. Select "world" and run editor_command toggle_strong + test request_id dedup!
    let _ = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_selection".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
            (
                "selection".into(),
                Value::record(vec![
                    (
                        "anchor".into(),
                        Value::record(vec![
                            ("id".into(), Value::Text(hello_id.clone())),
                            ("offset".into(), Value::Num(6.0)),
                        ]),
                    ),
                    (
                        "focus".into(),
                        Value::record(vec![
                            ("id".into(), Value::Text(hello_id)),
                            ("offset".into(), Value::Num(11.0)),
                        ]),
                    ),
                ]),
            ),
        ]),
    );

    let st = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_state".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("wref-0--0".into())),
                    ("session_id".into(), Value::Text("draft-1".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        st.get_field("reply").and_then(|r| r.get_field("tag")),
        Some(&Value::Text("Ok".into()))
    );
    let seq_str = st
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("state")
        .unwrap()
        .get_field("sequence")
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    assert_eq!(seq_str, "1");

    let bold_cmd_req = Value::record(vec![
        ("op".into(), Value::Text("editor_command".into())),
        ("actor_idx".into(), Value::Num(0.0)),
        ("link_policy".into(), link_policy),
        (
            "arg".into(),
            Value::record(vec![
                ("target".into(), Value::Text("wref-0--0".into())),
                ("session_id".into(), Value::Text("draft-1".into())),
                ("incarnation".into(), Value::Text(incarnation.clone())),
                ("request_id".into(), Value::Text("req-1".into())),
                ("expected_sequence".into(), Value::Text("1".into())),
                ("dedup_epoch".into(), Value::Text("0".into())),
                (
                    "command".into(),
                    Value::variant("toggle_strong", Value::Null),
                ),
            ]),
        ),
    ]);
    let cmd1 = doc_call(&mut rt, &bold_cmd_req);
    assert_eq!(cmd1.get_field("changed"), Some(&Value::Bool(true)));
    assert_eq!(
        cmd1.get_field("reply")
            .and_then(|r| r.get_field("value"))
            .and_then(|v| v.get_field("sequence")),
        Some(&Value::Text("2".into()))
    );

    // Exact replay of req-1 returns cached Ok without double-applying!
    let cmd1_replay = doc_call(&mut rt, &bold_cmd_req);
    assert_eq!(cmd1_replay.get_field("changed"), Some(&Value::Bool(false)));
    assert_eq!(
        cmd1_replay
            .get_field("reply")
            .and_then(|r| r.get_field("value"))
            .and_then(|v| v.get_field("sequence")),
        Some(&Value::Text("2".into()))
    );

    // 5. Toggle task checkbox via editor_input -> exports `- [x] Ship feature`!
    let toggled = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
            (
                "command".into(),
                Value::variant(
                    "toggle_task",
                    Value::record(vec![("id".into(), Value::Text(task_id))]),
                ),
            ),
        ]),
    );
    assert_eq!(toggled.get_field("changed"), Some(&Value::Bool(true)));
    let latest_doc = toggled
        .get_field("events")
        .and_then(Value::as_list)
        .unwrap()
        .iter()
        .find(|e| {
            e.get_field("event")
                .and_then(|ev| ev.get_field("tag"))
                .and_then(Value::as_str)
                == Some("changed")
        })
        .unwrap()
        .get_field("event")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();

    let exported = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_export".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), latest_doc),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(true)),
        ]),
    );
    let md_out = exported
        .get_field("raw_text")
        .and_then(Value::as_str)
        .expect("raw_text");
    assert!(md_out.contains("Hello&#32;**world**\\!"), "got: {md_out}");
    assert!(md_out.contains("- [x] Ship feature"), "got: {md_out}");

    // 6. Undo task toggle via editor_command -> returns to `- [ ] Ship feature`!
    let undo_res = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_command".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("wref-0--0".into())),
                    ("session_id".into(), Value::Text("draft-1".into())),
                    ("incarnation".into(), Value::Text(incarnation)),
                    ("request_id".into(), Value::Text("req-undo".into())),
                    ("expected_sequence".into(), Value::Text("3".into())),
                    ("dedup_epoch".into(), Value::Text("0".into())),
                    ("command".into(), Value::variant("undo", Value::Null)),
                ]),
            ),
        ]),
    );
    assert_eq!(undo_res.get_field("changed"), Some(&Value::Bool(true)));
    let undone_doc = undo_res
        .get_field("events")
        .and_then(Value::as_list)
        .unwrap()
        .iter()
        .find(|e| {
            e.get_field("event")
                .and_then(|ev| ev.get_field("tag"))
                .and_then(Value::as_str)
                == Some("changed")
        })
        .unwrap()
        .get_field("event")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();
    let exported2 = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_export".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), undone_doc),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(true)),
        ]),
    );
    assert!(
        exported2
            .get_field("raw_text")
            .and_then(Value::as_str)
            .unwrap()
            .contains("- [ ] Ship feature")
    );

    let disposed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_dispose".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("wref-0--0".into())),
        ]),
    );
    assert_eq!(disposed.get_field("ok"), Some(&Value::Bool(true)));
}

#[test]
fn reader_v2_outline_range_valid_decorations_and_events_on_real_wire_doc() {
    let policy = LinkPolicy::default();
    let parsed = parse_markdown(
        "# Release plan\n\nDefine the requirements.\n\n## Delivery\n\nRelease immediately.",
        DocFormat::Markdown,
        false,
        &policy,
    )
    .expect("parse plan");
    let wire_val = parsed.doc.normalized.clone();
    let nodes = wire_val
        .get_field("nodes")
        .and_then(Value::as_list)
        .unwrap();
    let heading1_id = nodes
        .iter()
        .find(|n| {
            n.get_field("content")
                .and_then(|c| c.get_field("tag"))
                .and_then(Value::as_str)
                == Some("heading")
        })
        .and_then(|n| n.get_field("id"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    let body_text_id = nodes
        .iter()
        .find(|n| {
            n.get_field("content")
                .and_then(|c| c.get_field("value"))
                .and_then(|v| v.get_field("text"))
                .and_then(Value::as_str)
                == Some("Define the requirements.")
        })
        .and_then(|n| n.get_field("id"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();

    let mut actor = empty_actor("review");
    actor.state.push(("doc".into(), wire_val.clone()));
    actor
        .state
        .push(("quote".into(), Value::Text("none".into())));
    actor.derived.push((
        "outline_count".into(),
        Expr::Length(Box::new(Expr::Call {
            name: "document_outline".into(),
            args: vec![state_expr(0, "doc")],
        })),
    ));
    actor.derived.push((
        "valid_range".into(),
        Expr::Call {
            name: "document_range_valid".into(),
            args: vec![
                state_expr(0, "doc"),
                lit_str("1"),
                Expr::Record(vec![
                    ("revision".into(), lit_str("1")),
                    (
                        "start".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str(&body_text_id)),
                            ("offset".into(), lit_num(0.0)),
                        ]),
                    ),
                    (
                        "end".into(),
                        Expr::Record(vec![
                            ("node".into(), lit_str(&body_text_id)),
                            ("offset".into(), lit_num(6.0)),
                        ]),
                    ),
                ]),
            ],
        },
    ));
    actor.actions.push(Action {
        name: "on_reader".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["ev".into()],
        body: vec![Stmt::Match {
            is_option: false,
            value: local("ev"),
            arms: vec![
                MatchArm {
                    pattern: MatchPattern::Named("SelectionChanged".into()),
                    binding: Some("info".into()),
                    body: vec![Stmt::Set {
                        scope: None,
                        path: vec!["quote".into()],
                        value: Expr::Field {
                            base: Box::new(local("info")),
                            name: "text".into(),
                        },
                    }],
                },
                MatchArm {
                    pattern: MatchPattern::Default,
                    binding: None,
                    body: vec![],
                },
            ],
        }],
    });
    actor.view.push(Node::Host {
        operation: "reader".into(),
        argument: Expr::Record(vec![
            ("revision".into(), lit_str("1")),
            ("document".into(), state_expr(0, "doc")),
        ]),
        event: Box::new(EventBinding {
            action: "on_reader".into(),
            arguments: vec![Expr::SrcInteraction {
                event: "event".into(),
            }],
            policy: None,
            activation: None,
        }),
        reference: Some(Box::new(lit_str("wref-reader-1"))),
        attributes: vec![],
    });
    actor.view.push(Node::Text {
        value: Expr::Call {
            name: "join".into(),
            args: vec![
                Expr::List(vec![
                    Expr::Derived {
                        index: 0,
                        name: "outline_count".into(),
                    },
                    Expr::Derived {
                        index: 1,
                        name: "valid_range".into(),
                    },
                    state_expr(1, "quote"),
                ]),
                lit_str("|"),
            ],
        },
    });

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, mount) = load_and_mount(&prog);

    // Outline has 2 headings (# Release plan, ## Delivery) and range is valid!
    assert!(mount.patches.iter().any(|p| matches!(
        p,
        PatchOp::CreateText { text, .. } if text == "2|true|none"
    )));
    let lid = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SyncHost {
                operation,
                listener_id,
                ..
            } if operation == "reader" => Some(*listener_id),
            _ => None,
        })
        .expect("reader host listener");

    // reader_prepare validates decorations & scroll targets inside WASM!
    let range = Value::record(vec![
        ("revision".into(), Value::Text("1".into())),
        (
            "start".into(),
            Value::record(vec![
                ("node".into(), Value::Text(body_text_id.clone())),
                ("offset".into(), Value::Num(0.0)),
            ]),
        ),
        (
            "end".into(),
            Value::record(vec![
                ("node".into(), Value::Text(body_text_id.clone())),
                ("offset".into(), Value::Num(6.0)),
            ]),
        ),
    ]);
    let prep = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("reader_prepare".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), wire_val.clone()),
            ("revision".into(), Value::Text("1".into())),
            (
                "decorations".into(),
                Value::list(vec![Value::record(vec![
                    ("key".into(), Value::Text("ann-1".into())),
                    ("class".into(), Value::Text("review-highlight".into())),
                    ("range".into(), range),
                ])]),
            ),
            (
                "scroll".into(),
                Value::record(vec![
                    ("revision".into(), Value::Text("1".into())),
                    ("node".into(), Value::Text(heading1_id)),
                    ("request".into(), Value::Text("1".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(prep.get_field("ok"), Some(&Value::Bool(true)));
    assert_eq!(prep.get_field("scroll_valid"), Some(&Value::Bool(true)));
    assert_eq!(
        prep.get_field("decorations")
            .and_then(Value::as_list)
            .map(<[Value]>::len),
        Some(1)
    );

    // reader_range_text handles reversed anchor/focus cleanly!
    let rtxt = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("reader_range_text".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), wire_val),
            ("revision".into(), Value::Text("1".into())),
            (
                "start".into(),
                Value::record(vec![
                    ("node".into(), Value::Text(body_text_id.clone())),
                    ("offset".into(), Value::Num(6.0)),
                ]),
            ),
            (
                "end".into(),
                Value::record(vec![
                    ("node".into(), Value::Text(body_text_id)),
                    ("offset".into(), Value::Num(0.0)),
                ]),
            ),
        ]),
    );
    assert_eq!(rtxt.get_field("valid"), Some(&Value::Bool(true)));
    assert_eq!(rtxt.get_field("text"), Some(&Value::Text("Define".into())));

    // Dispatch SelectionChanged JSON event into the actor!
    let ev_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: lid,
            payload: EventPayload::Json {
                json: r#"{"tag":"SelectionChanged","value":{"range":{"revision":"1","start":{"node":"x","offset":0},"end":{"node":"x","offset":6}},"text":"Define"}}"#.into(),
            },
        },
    );
    assert!(ev_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "2|true|Define"
    )));
}

#[test]
fn wir_v3_activation_effect_and_v2_backwards_compat() {
    let mut actor = empty_actor("act");
    actor.state.push(("msg".into(), Value::Text("idle".into())));
    actor
        .state
        .push(("payload".into(), Value::Text("copy-me".into())));
    actor.actions.push(Action {
        name: "copied".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["outcome".into()],
        body: vec![Stmt::Match {
            is_option: false,
            value: local("outcome"),
            arms: vec![
                MatchArm {
                    pattern: MatchPattern::Named("Returned".into()),
                    binding: Some("reply".into()),
                    body: vec![Stmt::Match {
                        is_option: false,
                        value: local("reply"),
                        arms: vec![
                            MatchArm {
                                pattern: MatchPattern::Named("Ok".into()),
                                binding: Some("v".into()),
                                body: vec![Stmt::Set {
                                    scope: None,
                                    path: vec!["msg".into()],
                                    value: Expr::Binary {
                                        op: BinaryOp::Add,
                                        lhs: Box::new(lit_str("ok:")),
                                        rhs: Box::new(local("v")),
                                    },
                                }],
                            },
                            MatchArm {
                                pattern: MatchPattern::Named("Error".into()),
                                binding: Some("e".into()),
                                body: vec![Stmt::Set {
                                    scope: None,
                                    path: vec!["msg".into()],
                                    value: Expr::Field {
                                        base: Box::new(local("e")),
                                        name: "code".into(),
                                    },
                                }],
                            },
                        ],
                    }],
                },
                MatchArm {
                    pattern: MatchPattern::Named("Failed".into()),
                    binding: Some("f".into()),
                    body: vec![Stmt::Set {
                        scope: None,
                        path: vec!["msg".into()],
                        value: Expr::Field {
                            base: Box::new(local("f")),
                            name: "code".into(),
                        },
                    }],
                },
                MatchArm {
                    pattern: MatchPattern::Default,
                    binding: None,
                    body: vec![],
                },
            ],
        }],
    });
    actor.view.push(Node::Element {
        tag: "button".into(),
        attributes: vec![],
        binding: None,
        events: vec![(
            "activation".into(),
            EventBinding {
                action: "copied".into(),
                arguments: vec![Expr::SrcInteraction {
                    event: "event".into(),
                }],
                policy: None,
                activation: Some((
                    "copy".into(),
                    Expr::Record(vec![("text".into(), state_expr(1, "payload"))]),
                )),
            },
        )],
        dynamic: vec![],
        children: vec![Node::Text {
            value: state_expr(0, "msg"),
        }],
    });

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let encoded = encode_program(&prog);
    assert_eq!(decode_program(&encoded).expect("decode v3"), prog);

    let (mut rt, mount) = load_and_mount(&prog);
    let act_lid = mount
        .patches
        .iter()
        .find_map(|p| match p {
            PatchOp::SetEventListener {
                event_name,
                listener_id,
                policy_flags,
                ..
            } if event_name == "activation" && (*policy_flags & POLICY_ACTIVATION != 0) => {
                Some(*listener_id)
            }
            _ => None,
        })
        .expect("activation listener");

    // 1. Trigger activation -> synchronously emits EffectIntent::Fetch("copy", {"text":"copy-me"}).
    let click_frame = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: act_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let eff_id = click_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                op_kind,
                operation,
                body_json,
                ..
            } if *op_kind == OP_MUTATION
                && operation == "copy"
                && body_json == r#"{"text":"copy-me"}"# =>
            {
                Some(*effect_id)
            }
            _ => None,
        })
        .expect("activation fetch effect");

    // Deliver Ok("copied") -> Wrapped into Returned(Ok("copied")) -> msg becomes "ok:copied"!
    let ok_frame = deliver_ok(&mut rt, eff_id, r#"{"tag":"Ok","value":"copied"}"#);
    assert!(ok_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "ok:copied"
    )));

    // 2. Trigger again and deliver Error(activation_required).
    let click2 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: act_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let eff2 = match &click2.effects[0] {
        EffectIntent::Fetch { effect_id, .. } => *effect_id,
        other => panic!("expected fetch, got {other:?}"),
    };
    let err_frame = deliver_ok(
        &mut rt,
        eff2,
        r#"{"tag":"Error","value":{"code":"activation_required","retry":"explicit","message":"need click"}}"#,
    );
    assert!(err_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "activation_required"
    )));

    // 3. Trigger again and deliver transport error -> Failed(denied).
    let click3 = dispatch(
        &mut rt,
        EventInput::DomEvent {
            listener_id: act_lid,
            payload: EventPayload::None { mods: 0 },
        },
    );
    let eff3 = match &click3.effects[0] {
        EffectIntent::Fetch { effect_id, .. } => *effect_id,
        other => panic!("expected fetch, got {other:?}"),
    };
    let fail_frame = deliver_err(&mut rt, eff3, "denied", "blocked");
    assert!(fail_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "denied"
    )));

    // 4. Verify WIR v2 backwards-compatible minimal program still decodes cleanly!
    let mut v2 = Vec::new();
    v2.extend_from_slice(&WIR_MAGIC);
    v2.extend_from_slice(&WIR_VERSION_V2.to_le_bytes());
    for _ in 0..6 {
        v2.extend_from_slice(&0u32.to_le_bytes()); // scalars, ops, stores, fns, actors, style_params
    }
    let decoded_v2 = decode_program(&v2).expect("decode v2");
    assert!(decoded_v2.actors.is_empty());
}

#[test]
fn ndjson_stream_incremental_items_and_clean_eof() {
    let mut actor = empty_actor("streamer");
    actor.state.push(("items".into(), Value::list(vec![])));
    actor.resources.push(Resource {
        name: "feed".into(),
        operation: "events_stream".into(),
        op_kind: OP_STREAM,
        query: None,
        argument: Expr::Record(vec![]),
        when: None,
        watch: None,
        ready: Some("on_item".into()),
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec![],
    });
    actor.resources.push(Resource {
        name: "summary".into(),
        operation: "fetch_summary".into(),
        op_kind: OP_QUERY,
        query: None,
        argument: Expr::Record(vec![(
            "last".into(),
            Expr::SrcResource {
                name: "feed".into(),
                member: "data".into(),
            },
        )]),
        when: None,
        watch: None,
        ready: None,
        family: None,
        cursor: None,
        cache: None,
        data_parents: vec!["feed".into()],
    });
    actor.resource_order = vec!["feed".into(), "summary".into()];
    actor.actions.push(Action {
        name: "on_item".into(),
        scope: None,
        concurrency: CONC_DROP,
        lifetime: LIFE_ACTOR,
        params: vec!["item".into()],
        body: vec![Stmt::Set {
            scope: None,
            path: vec!["items".into()],
            value: Expr::Call {
                name: "append".into(),
                args: vec![
                    state_expr(0, "items"),
                    Expr::Field {
                        base: Box::new(local("item")),
                        name: "msg".into(),
                    },
                ],
            },
        }],
    });
    actor.view.push(Node::Text {
        value: Expr::Call {
            name: "join".into(),
            args: vec![
                Expr::List(vec![
                    Expr::SrcResource {
                        name: "feed".into(),
                        member: "status".into(),
                    },
                    Expr::SrcResource {
                        name: "feed".into(),
                        member: "pending".into(),
                    },
                    Expr::SrcResource {
                        name: "feed".into(),
                        member: "complete".into(),
                    },
                    Expr::Call {
                        name: "join".into(),
                        args: vec![state_expr(0, "items"), lit_str(",")],
                    },
                ]),
                lit_str("|"),
            ],
        },
    });

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![actor],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, mount) = load_and_mount(&prog);
    let stream_eff = mount
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                op_kind,
                operation,
                ..
            } if *op_kind == OP_STREAM && operation == "events_stream" => Some(*effect_id),
            _ => None,
        })
        .expect("stream effect");

    // Item 1 arrives incrementally BEFORE EOF -> status="streaming", pending=true, complete=false!
    // AND dependent resource `summary` unlocks while `feed` is streaming!
    let f1 = deliver_ok(&mut rt, stream_eff, r#"{"msg":"one"}"#);
    assert!(f1.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "streaming|true|false|one"
    )));
    assert!(f1.effects.iter().any(|e| matches!(
        e,
        EffectIntent::Fetch { operation, .. } if operation == "fetch_summary"
    )));

    // Item 2 & Item 3 arrive incrementally without dropping prior items!
    let f2 = deliver_ok(&mut rt, stream_eff, r#"{"msg":"two"}"#);
    assert!(f2.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "streaming|true|false|one,two"
    )));
    let f3 = deliver_ok(&mut rt, stream_eff, r#"{"msg":"three"}"#);
    assert!(f3.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "streaming|true|false|one,two,three"
    )));

    // Clean EOF via actor_stream_complete -> status="ready", pending=false, complete=true!
    assert_eq!(rt.stream_complete(stream_eff), 0);
    let eof_frame = decode_response_frame(rt.output()).expect("decode eof");
    assert!(eof_frame.patches.iter().any(|p| matches!(
        p,
        PatchOp::SetText { text, .. } if text == "ready|false|true|one,two,three"
    )));

    // Late delivery after EOF is safely ignored!
    let late = deliver_ok(&mut rt, stream_eff, r#"{"msg":"late"}"#);
    assert!(late.patches.is_empty());
}

#[test]
fn editor_tables_containers_pending_marks_links_conflicts_and_readonly() {
    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("main")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, _) = load_and_mount(&prog);

    let link_policy = Value::record(vec![(
        "external_hosts".into(),
        Value::list(vec![Value::Text("example.test".into())]),
    )]);
    let parsed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("source".into(), Value::Text("Intro".into())),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(true)),
        ]),
    );
    let initial_doc = parsed
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();

    let sync = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            ("node_id".into(), Value::Num(1055.0)),
            ("link_policy".into(), link_policy.clone()),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("s1".into())),
                    ("revision".into(), Value::Text("0".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), initial_doc.clone()),
                    ("editable".into(), Value::Bool(true)),
                    ("reset_epoch".into(), Value::Text("0".into())),
                ]),
            ),
        ]),
    );
    let inc = sync
        .get_field("incarnation")
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    let sel = sync.get_field("selection").unwrap().clone();

    // Collapsed caret pending mark: toggle_strong then insert_text -> produces bold text!
    let _ = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            (
                "command".into(),
                Value::variant("toggle_strong", Value::Null),
            ),
            ("selection".into(), sel.clone()),
        ]),
    );
    let typed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            (
                "command".into(),
                Value::variant(
                    "insert_text",
                    Value::record(vec![("text".into(), Value::Text("Bold ".into()))]),
                ),
            ),
            ("selection".into(), sel),
        ]),
    );
    assert_eq!(typed.get_field("changed"), Some(&Value::Bool(true)));

    // Convert paragraph to heading(2), then insert a 2x2 table, add row/col, then delete table!
    for (seq, (req_id, cmd)) in (1u64..).zip([
        (
            "c1",
            Value::variant(
                "heading",
                Value::record(vec![("level".into(), Value::Text("2".into()))]),
            ),
        ),
        (
            "c2",
            Value::variant(
                "insert_table",
                Value::record(vec![
                    ("rows".into(), Value::Text("2".into())),
                    ("columns".into(), Value::Text("2".into())),
                ]),
            ),
        ),
        ("c3", Value::variant("add_row_after", Value::Null)),
        ("c4", Value::variant("add_column_after", Value::Null)),
        ("c5", Value::variant("delete_row", Value::Null)),
        ("c6", Value::variant("delete_column", Value::Null)),
        ("c7", Value::variant("delete_table", Value::Null)),
        ("c8", Value::variant("bullet_list", Value::Null)),
        ("c9", Value::variant("ordered_list", Value::Null)),
        ("c10", Value::variant("blockquote", Value::Null)),
        (
            "c11",
            Value::variant(
                "insert_image",
                Value::record(vec![
                    ("resource_key".into(), Value::Text("img-1".into())),
                    ("alt".into(), Value::Text("Alt".into())),
                    ("caption".into(), Value::Null),
                ]),
            ),
        ),
        (
            "c12",
            Value::variant(
                "insert_reference",
                Value::record(vec![
                    ("reference_key".into(), Value::Text("ref:1".into())),
                    ("label".into(), Value::Text("Ref 1".into())),
                ]),
            ),
        ),
    ]) {
        let r = doc_call(
            &mut rt,
            &Value::record(vec![
                ("op".into(), Value::Text("editor_command".into())),
                ("actor_idx".into(), Value::Num(0.0)),
                ("link_policy".into(), link_policy.clone()),
                (
                    "arg".into(),
                    Value::record(vec![
                        ("target".into(), Value::Text("ed-1".into())),
                        ("session_id".into(), Value::Text("s1".into())),
                        ("incarnation".into(), Value::Text(inc.clone())),
                        ("request_id".into(), Value::Text(req_id.into())),
                        ("expected_sequence".into(), Value::Text(seq.to_string())),
                        ("dedup_epoch".into(), Value::Text("0".into())),
                        ("command".into(), cmd),
                    ]),
                ),
            ]),
        );
        assert_eq!(
            r.get_field("reply").and_then(|v| v.get_field("tag")),
            Some(&Value::Text("Ok".into())),
            "command {req_id} failed: {}",
            r.to_json_string()
        );
    }

    // External revision change while dirty triggers conflict event!
    let other_doc = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("source".into(), Value::Text("External change".into())),
            ("format".into(), Value::Text("markdown".into())),
        ]),
    )
    .get_field("reply")
    .unwrap()
    .get_field("value")
    .unwrap()
    .get_field("document")
    .unwrap()
    .clone();
    let conflict_sync = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            ("node_id".into(), Value::Num(1055.0)),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("s1".into())),
                    ("revision".into(), Value::Text("5".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), other_doc),
                    ("editable".into(), Value::Bool(false)),
                    ("reset_epoch".into(), Value::Text("0".into())),
                ]),
            ),
        ]),
    );
    assert!(
        conflict_sync
            .get_field("events")
            .and_then(Value::as_list)
            .unwrap()
            .iter()
            .any(|e| {
                e.get_field("event")
                    .and_then(|ev| ev.get_field("tag"))
                    .and_then(Value::as_str)
                    == Some("conflict")
            })
    );

    // Readonly mode rejects edits with rejected(readonly)!
    let ro = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            (
                "command".into(),
                Value::variant(
                    "insert_text",
                    Value::record(vec![("text".into(), Value::Text("nope".into()))]),
                ),
            ),
        ]),
    );
    assert_eq!(ro.get_field("ok"), Some(&Value::Bool(false)));
    assert_eq!(
        ro.get_field("events").and_then(Value::as_list).unwrap()[0]
            .get_field("event")
            .unwrap()
            .get_field("value")
            .unwrap()
            .get_field("reason"),
        Some(&Value::Text("readonly".into()))
    );

    // Explicit reset increments reset_epoch and mints a fresh incarnation!
    let reset_sync = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-1".into())),
            ("node_id".into(), Value::Num(1055.0)),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("s1".into())),
                    ("revision".into(), Value::Text("6".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), initial_doc),
                    ("editable".into(), Value::Bool(true)),
                    ("reset_epoch".into(), Value::Text("1".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        reset_sync.get_field("action"),
        Some(&Value::Text("present".into()))
    );
    assert_ne!(
        reset_sync.get_field("incarnation").and_then(Value::as_str),
        Some(inc.as_str())
    );
}

#[test]
fn doc_engine_enforces_actor_ownership_fail_closed_across_all_paths() {
    use actor_wasm_runtime::{
        doc_engine::{DOC_MAX_RETAINED_HANDLES, DocEngine},
        vm::Vm,
    };

    let prog = Program {
        value_profile: Default::default(),
        scalars: vec![],
        operations: vec![],
        data_stores: vec![],
        functions: vec![],
        actors: vec![empty_actor("actor_a"), empty_actor("actor_b")],
        style_params: vec![],
        type_table: vec![],
        zone_tables: vec![],
        capabilities: vec![],
        store_field_types: vec![],
    };
    let (mut rt, _) = load_and_mount(&prog);

    // Actor 0 parses a document and exports a doc_text handle, plus mounts an editor.
    let parsed = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "source".into(),
                Value::Text("# Secret A\n\nPrivate body text.".into()),
            ),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(false)),
        ]),
    );
    let doc_handle_a = parsed
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone();
    let exported = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_export".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("document".into(), doc_handle_a.clone()),
            ("format".into(), Value::Text("markdown".into())),
            ("references".into(), Value::Bool(false)),
        ]),
    );
    let text_handle_a = exported
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("text")
        .unwrap()
        .clone();

    let sync_a = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("ed-a".into())),
            ("node_id".into(), Value::Num(2042.0)),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("sess-a".into())),
                    ("revision".into(), Value::Text("0".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), doc_handle_a.clone()),
                    ("editable".into(), Value::Bool(true)),
                    ("reset_epoch".into(), Value::Text("0".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(sync_a.get_field("ok"), Some(&Value::Bool(true)));
    let inc_a = sync_a
        .get_field("incarnation")
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();

    // 1. Actor 1 CANNOT doc_read Actor 0's doc_handle or text_handle.
    let read_doc_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("doc_read".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("value".into(), doc_handle_a.clone()),
        ]),
    );
    assert_eq!(read_doc_b.get_field("ok"), Some(&Value::Bool(false)));
    assert_eq!(
        read_doc_b.get_field("error"),
        Some(&Value::Text("stale_handle".into()))
    );
    let read_text_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("doc_read".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("value".into(), text_handle_a.clone()),
        ]),
    );
    assert_eq!(read_text_b.get_field("ok"), Some(&Value::Bool(false)));

    // 2. Actor 1 CANNOT document_export Actor 0's doc_handle or document_parse Actor 0's text_handle.
    let export_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_export".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("document".into(), doc_handle_a.clone()),
            ("format".into(), Value::Text("markdown".into())),
        ]),
    );
    assert_eq!(
        export_b.get_field("reply").and_then(|r| r.get_field("tag")),
        Some(&Value::Text("Error".into()))
    );
    let parse_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("document_parse".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("source".into(), text_handle_a),
            ("format".into(), Value::Text("markdown".into())),
        ]),
    );
    assert_eq!(
        parse_b.get_field("reply").and_then(|r| r.get_field("tag")),
        Some(&Value::Text("Error".into()))
    );

    // 3. Actor 1 CANNOT reader_prepare or reader_range_text Actor 0's doc_handle.
    let prep_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("reader_prepare".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("document".into(), doc_handle_a.clone()),
            ("revision".into(), Value::Text("1".into())),
        ]),
    );
    assert_eq!(prep_b.get_field("ok"), Some(&Value::Bool(false)));
    let range_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("reader_range_text".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("document".into(), doc_handle_a.clone()),
            ("revision".into(), Value::Text("1".into())),
            ("start".into(), Value::Null),
            ("end".into(), Value::Null),
        ]),
    );
    assert_eq!(range_b.get_field("ok"), Some(&Value::Bool(false)));

    // 4. Actor 1 CANNOT access Actor 0's mounted editor via editor_state, editor_command (by id OR node_id),
    //    editor_sync, editor_input, editor_selection, editor_flush, or editor_dispose!
    for target in ["ed-a", "2042"] {
        let st_b = doc_call(
            &mut rt,
            &Value::record(vec![
                ("op".into(), Value::Text("editor_state".into())),
                ("actor_idx".into(), Value::Num(1.0)),
                (
                    "arg".into(),
                    Value::record(vec![
                        ("target".into(), Value::Text(target.into())),
                        ("session_id".into(), Value::Text("sess-a".into())),
                    ]),
                ),
            ]),
        );
        assert_eq!(
            st_b.get_field("reply").and_then(|r| r.get_field("tag")),
            Some(&Value::Text("Error".into())),
            "cross-actor editor_state({target}) must fail closed"
        );
        let cmd_b = doc_call(
            &mut rt,
            &Value::record(vec![
                ("op".into(), Value::Text("editor_command".into())),
                ("actor_idx".into(), Value::Num(1.0)),
                (
                    "arg".into(),
                    Value::record(vec![
                        ("target".into(), Value::Text(target.into())),
                        ("session_id".into(), Value::Text("sess-a".into())),
                        ("incarnation".into(), Value::Text(inc_a.clone())),
                        ("request_id".into(), Value::Text("evil-req".into())),
                        ("expected_sequence".into(), Value::Text("0".into())),
                        ("dedup_epoch".into(), Value::Text("0".into())),
                        (
                            "command".into(),
                            Value::variant("toggle_strong", Value::Null),
                        ),
                    ]),
                ),
            ]),
        );
        assert_eq!(
            cmd_b.get_field("reply").and_then(|r| r.get_field("tag")),
            Some(&Value::Text("Error".into())),
            "cross-actor editor_command({target}) must fail closed"
        );
    }

    let sync_hijack = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_sync".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("editor_id".into(), Value::Text("ed-a".into())),
            ("node_id".into(), Value::Num(2042.0)),
            (
                "input".into(),
                Value::record(vec![
                    ("session_id".into(), Value::Text("sess-a".into())),
                    ("revision".into(), Value::Text("1".into())),
                    ("ack_sequence".into(), Value::Null),
                    ("ack_incarnation".into(), Value::Null),
                    ("document".into(), doc_handle_a.clone()),
                    ("editable".into(), Value::Bool(false)),
                    ("reset_epoch".into(), Value::Text("1".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(sync_hijack.get_field("ok"), Some(&Value::Bool(false)));
    assert_eq!(
        sync_hijack.get_field("error"),
        Some(&Value::Text("invalid_document".into()))
    );

    let dispose_hijack = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_dispose".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("editor_id".into(), Value::Text("ed-a".into())),
        ]),
    );
    assert_eq!(dispose_hijack.get_field("ok"), Some(&Value::Bool(false)));

    // Missing actor_idx fails closed (never defaults to actor 0).
    let read_no_actor = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("doc_read".into())),
            ("value".into(), doc_handle_a.clone()),
        ]),
    );
    assert_eq!(read_no_actor.get_field("ok"), Some(&Value::Bool(false)));

    // Actor 0's editor and handles remain completely intact!
    let st_a = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_state".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("ed-a".into())),
                    ("session_id".into(), Value::Text("sess-a".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        st_a.get_field("reply").and_then(|r| r.get_field("tag")),
        Some(&Value::Text("Ok".into()))
    );

    // 5. Builtins `document_outline` and `document_range_valid` enforce owner == caller_actor.
    let mut vm = Vm::new(prog);
    let policy = LinkPolicy::default();
    let parsed_doc = parse_markdown(
        "# Heading A\n\nBody text.",
        DocFormat::Markdown,
        false,
        &policy,
    )
    .expect("parse");
    let body_id = parsed_doc
        .doc
        .normalized
        .get_field("nodes")
        .and_then(Value::as_list)
        .unwrap()
        .iter()
        .find(|n| {
            n.get_field("content")
                .and_then(|c| c.get_field("value"))
                .and_then(|v| v.get_field("text"))
                .and_then(Value::as_str)
                == Some("Body text.")
        })
        .and_then(|n| n.get_field("id"))
        .and_then(Value::as_str)
        .unwrap()
        .to_owned();
    let handle_0 = std::sync::Arc::make_mut(&mut vm.docs)
        .store_doc(0, "document", parsed_doc.doc)
        .expect("store_doc");
    let valid_range = Value::record(vec![
        ("revision".into(), Value::Text("1".into())),
        (
            "start".into(),
            Value::record(vec![
                ("node".into(), Value::Text(body_id.clone())),
                ("offset".into(), Value::Num(0.0)),
            ]),
        ),
        (
            "end".into(),
            Value::record(vec![
                ("node".into(), Value::Text(body_id)),
                ("offset".into(), Value::Num(4.0)),
            ]),
        ),
    ]);
    let outline_expr = Expr::Call {
        name: "document_outline".into(),
        args: vec![Expr::Literal(handle_0.clone())],
    };
    let range_expr = Expr::Call {
        name: "document_range_valid".into(),
        args: vec![
            Expr::Literal(handle_0),
            lit_str("1"),
            Expr::Literal(valid_range),
        ],
    };
    assert_eq!(
        vm.eval_expr_fresh(0, &outline_expr, &[], None, "")
            .unwrap()
            .as_list()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        vm.eval_expr_fresh(0, &range_expr, &[], None, "").unwrap(),
        Value::Bool(true)
    );
    // Actor 1 gets empty outline and false range validity for Actor 0's handle!
    assert_eq!(
        vm.eval_expr_fresh(1, &outline_expr, &[], None, "")
            .unwrap()
            .as_list()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        vm.eval_expr_fresh(1, &range_expr, &[], None, "").unwrap(),
        Value::Bool(false)
    );

    // 6. Per-actor DOC_MAX_RETAINED_HANDLES quotas: Actor 0 cannot evict Actor 1's handles!
    let mut engine = DocEngine::new();
    let base_doc = parse_markdown("hello", DocFormat::Markdown, false, &policy)
        .expect("parse")
        .doc;
    let b_doc_handle = engine.store_doc(1, "document", base_doc.clone()).unwrap();
    let b_doc_id = b_doc_handle
        .get_field("$doc_handle")
        .and_then(Value::as_num)
        .unwrap() as u64;
    let b_text_handle = engine.store_text(1, "actor-b-secret".into()).unwrap();
    let b_text_id = b_text_handle
        .get_field("$doc_handle")
        .and_then(Value::as_num)
        .unwrap() as u64;

    let mut a_first_doc_id = 0u64;
    let mut a_first_text_id = 0u64;
    for i in 0..(DOC_MAX_RETAINED_HANDLES + 16) {
        let dh = engine.store_doc(0, "document", base_doc.clone()).unwrap();
        let th = engine.store_text(0, format!("a-{i}")).unwrap();
        if i == 0 {
            a_first_doc_id = dh.get_field("$doc_handle").and_then(Value::as_num).unwrap() as u64;
            a_first_text_id = th.get_field("$doc_handle").and_then(Value::as_num).unwrap() as u64;
        }
    }

    // Actor 0's oldest handles were evicted by Actor 0's own quota...
    assert!(engine.get_doc_by_handle(0, a_first_doc_id).is_none());
    assert!(engine.get_text_by_handle(0, a_first_text_id).is_none());
    // ...while Actor 1's handles are completely untouched!
    assert!(engine.get_doc_by_handle(1, b_doc_id).is_some());
    assert_eq!(
        engine.get_text_by_handle(1, b_text_id),
        Some("actor-b-secret")
    );
    // And Actor 0 still cannot read Actor 1's handles!
    assert!(engine.get_doc_by_handle(0, b_doc_id).is_none());
    assert!(engine.get_text_by_handle(0, b_text_id).is_none());
}

#[test]
fn doc_engine_editor_ops_require_actor_idx_and_isolate_identical_editor_ids() {
    let prog = Program {
        actors: vec![empty_actor("alpha"), empty_actor("beta")],
        ..Program::default()
    };
    let mut rt = Runtime::new();
    let wir = encode_program(&prog);
    let len = rt.set_input_bytes(&wir).unwrap();
    assert_eq!(rt.load_program_from_input(len), 2);
    assert_eq!(rt.mount(), 0);

    let parse_for = |rt: &mut Runtime, actor_idx: f64, src: &str| {
        doc_call(
            rt,
            &Value::record(vec![
                ("op".into(), Value::Text("document_parse".into())),
                ("actor_idx".into(), Value::Num(actor_idx)),
                ("source".into(), Value::Text(src.into())),
                ("format".into(), Value::Text("markdown".into())),
            ]),
        )
        .get_field("reply")
        .unwrap()
        .get_field("value")
        .unwrap()
        .get_field("document")
        .unwrap()
        .clone()
    };
    let doc_a = parse_for(&mut rt, 0.0, "Alpha text");
    let doc_b = parse_for(&mut rt, 1.0, "Beta text");

    // Both Actor 0 and Actor 1 mount editors using the EXACT SAME editor_id `"shared-ed"`.
    let sync_actor = |rt: &mut Runtime, actor_idx: f64, doc: Value, sess: &str, nid: f64| {
        let resp = doc_call(
            rt,
            &Value::record(vec![
                ("op".into(), Value::Text("editor_sync".into())),
                ("actor_idx".into(), Value::Num(actor_idx)),
                ("editor_id".into(), Value::Text("shared-ed".into())),
                ("node_id".into(), Value::Num(nid)),
                (
                    "input".into(),
                    Value::record(vec![
                        ("session_id".into(), Value::Text(sess.into())),
                        ("revision".into(), Value::Text("1".into())),
                        ("ack_sequence".into(), Value::Null),
                        ("ack_incarnation".into(), Value::Null),
                        ("document".into(), doc),
                        ("editable".into(), Value::Bool(true)),
                        ("reset_epoch".into(), Value::Text("0".into())),
                    ]),
                ),
            ]),
        );
        assert_eq!(resp.get_field("ok"), Some(&Value::Bool(true)));
        resp
    };
    let sync_a = sync_actor(&mut rt, 0.0, doc_a, "sess-a", 100.0);
    let sync_b = sync_actor(&mut rt, 1.0, doc_b, "sess-b", 200.0);
    let sel_a = sync_a.get_field("selection").unwrap().clone();
    let sel_b = sync_b.get_field("selection").unwrap().clone();

    // Missing or null actor_idx MUST fail closed for editor_input, editor_selection,
    // editor_flush, and editor_dispose.
    for actor_field in [None, Some(Value::Null)] {
        let with_actor = |mut fields: Vec<(String, Value)>| {
            if let Some(v) = &actor_field {
                fields.push(("actor_idx".into(), v.clone()));
            }
            Value::record(fields)
        };
        let inp = doc_call(
            &mut rt,
            &with_actor(vec![
                ("op".into(), Value::Text("editor_input".into())),
                ("editor_id".into(), Value::Text("shared-ed".into())),
                (
                    "command".into(),
                    Value::variant(
                        "insert_text",
                        Value::record(vec![("text".into(), Value::Text("X".into()))]),
                    ),
                ),
                ("selection".into(), sel_a.clone()),
            ]),
        );
        assert_eq!(inp.get_field("ok"), Some(&Value::Bool(false)));

        let sel_res = doc_call(
            &mut rt,
            &with_actor(vec![
                ("op".into(), Value::Text("editor_selection".into())),
                ("editor_id".into(), Value::Text("shared-ed".into())),
                ("selection".into(), sel_a.clone()),
            ]),
        );
        assert_eq!(sel_res.get_field("ok"), Some(&Value::Bool(false)));

        let flush_res = doc_call(
            &mut rt,
            &with_actor(vec![
                ("op".into(), Value::Text("editor_flush".into())),
                ("editor_id".into(), Value::Text("shared-ed".into())),
            ]),
        );
        assert_eq!(flush_res.get_field("ok"), Some(&Value::Bool(false)));

        let disp_res = doc_call(
            &mut rt,
            &with_actor(vec![
                ("op".into(), Value::Text("editor_dispose".into())),
                ("editor_id".into(), Value::Text("shared-ed".into())),
            ]),
        );
        assert_eq!(disp_res.get_field("ok"), Some(&Value::Bool(false)));
    }

    // Actor 0 edits its `"shared-ed"`; Actor 1's `"shared-ed"` must remain unaffected.
    let edit_a = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_input".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            ("editor_id".into(), Value::Text("shared-ed".into())),
            (
                "command".into(),
                Value::variant(
                    "insert_text",
                    Value::record(vec![("text".into(), Value::Text("!".into()))]),
                ),
            ),
            ("selection".into(), sel_a),
        ]),
    );
    assert_eq!(edit_a.get_field("ok"), Some(&Value::Bool(true)));
    assert_eq!(edit_a.get_field("changed"), Some(&Value::Bool(true)));

    // Actor 1 cannot select/flush Actor 0's editor and sees its own untouched sequence == "0".
    let sel_b_res = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_selection".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("editor_id".into(), Value::Text("shared-ed".into())),
            ("selection".into(), sel_b),
        ]),
    );
    assert_eq!(sel_b_res.get_field("ok"), Some(&Value::Bool(true)));
    let flush_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_flush".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("editor_id".into(), Value::Text("shared-ed".into())),
        ]),
    );
    assert_eq!(flush_b.get_field("ok"), Some(&Value::Bool(true)));
    assert_eq!(
        flush_b
            .get_field("events")
            .and_then(Value::as_list)
            .map(<[_]>::len),
        Some(0),
        "Actor 1 flush must not observe Actor 0's editor"
    );
    let st_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_state".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("shared-ed".into())),
                    ("session_id".into(), Value::Text("sess-b".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        st_b.get_field("reply")
            .and_then(|r| r.get_field("value"))
            .and_then(|v| v.get_field("state"))
            .and_then(|s| s.get_field("sequence")),
        Some(&Value::Text("0".into()))
    );

    // Actor 1 disposing `"shared-ed"` MUST NOT dispose Actor 0's `"shared-ed"`.
    let disp_b = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_dispose".into())),
            ("actor_idx".into(), Value::Num(1.0)),
            ("editor_id".into(), Value::Text("shared-ed".into())),
        ]),
    );
    assert_eq!(disp_b.get_field("ok"), Some(&Value::Bool(true)));

    let st_a = doc_call(
        &mut rt,
        &Value::record(vec![
            ("op".into(), Value::Text("editor_state".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("shared-ed".into())),
                    ("session_id".into(), Value::Text("sess-a".into())),
                ]),
            ),
        ]),
    );
    assert_eq!(
        st_a.get_field("reply").and_then(|r| r.get_field("tag")),
        Some(&Value::Text("Ok".into())),
        "Actor 0's editor must remain alive after Actor 1 disposes its same-named editor"
    );
    assert_eq!(
        st_a.get_field("reply")
            .and_then(|r| r.get_field("value"))
            .and_then(|v| v.get_field("state"))
            .and_then(|s| s.get_field("sequence")),
        Some(&Value::Text("1".into()))
    );
}

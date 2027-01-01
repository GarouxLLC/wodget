use super::*;
use serde_json::Value as Json;
use wodget::language::transfer;
const NOW: Clock = Clock {
    monotonic: 10,
    unix: Some(1893456000),
};
const APP: &str = include_str!("../../../docs/t1-upload.wodget.txt");
const POLICY: &str = include_str!("../../../docs/t1-upload.policy.json");
const PLAN: &str = include_str!("../../../docs/t1-upload.plan.json");
const STEPS: &str = include_str!("../../../docs/t1-delegated.steps.json");

fn install(path: Path, delegated: bool, source: &str) -> Host {
    let mut plan: Json = serde_json::from_str(PLAN).unwrap();
    if delegated {
        plan["network"]["upload_document"]["protocol"] = serde_json::from_str(STEPS).unwrap();
    }
    configured(path, source, POLICY, plan, delegated)
}
fn configured(path: Path, source: &str, policy: &str, plan: Json, delegated: bool) -> Host {
    let source = wodget::parser::parse(source).unwrap();
    let plan = plan.to_string();
    let approval =
        serde_json::to_string(&transfer::requirements(&source, policy, &plan).unwrap()).unwrap();
    let d = || Deployment {
        path,
        actor: 0,
        slots: vec!["main".into()],
        module: [4; 32],
    };
    let (pins, image) = d()
        .reviewed_transport(&source, policy, &plan, &approval)
        .unwrap();
    let (shell, csp) = pins.assets(&image).unwrap();
    assert_eq!(shell, TRANSPORT_SHELL);
    assert!(csp.contains("https://app.example.invalid"));
    assert_eq!(csp.contains("https://objects.example.invalid"), delegated);
    let scope = Scope {
        instance: 1,
        generation: 1,
        session: 1,
        policy_revision: 1,
        public_namespace: 1,
    };
    let (runtime, caller) = Session::install(pins, &image, 1, scope).unwrap();
    Host {
        runtime,
        caller,
        held: vec![],
        exchange: None,
        aborting: None,
        dropping: None,
        action: None,
        removing: false,
        cursor: 0,
        pending: None,
    }
}
fn at(h: &mut Host, now: Clock, input: Input) -> Json {
    serde_json::from_slice(&h.step(now, input, h.cursor).unwrap()).unwrap()
}
fn step(h: &mut Host, i: Input) -> Json {
    at(h, NOW, i)
}
fn ack(h: &mut Host, r: Json) -> Json {
    ack_at(h, r, NOW)
}
fn ack_at(h: &mut Host, r: Json, now: Clock) -> Json {
    let f = &r["frame"];
    at(
        h,
        now,
        Input::Ack {
            key: f["key"].as_u64().unwrap(),
            applied: f["count"].as_u64().unwrap() as u32,
            result: 1,
        },
    )
}
fn start(path: Path, delegated: bool) -> (Host, Json) {
    begin(install(path, delegated, APP))
}
fn staged(mut h: Host) -> (Host, Json) {
    let m = step(&mut h, Input::Mount);
    let a = ack(&mut h, m);
    assert_eq!(a["uploads"], json!([]));
    assert!(
        h.step(
            NOW,
            Input::Begin {
                action: "send".into()
            },
            0
        )
        .is_err()
    );
    step(
        &mut h,
        Input::Pick {
            serial: 1,
            active: true,
            trusted: true,
        },
    );
    let f = step(
        &mut h,
        Input::Offer {
            rows: vec![InputRow {
                name: "private.pdf".into(),
                media: "application/pdf".into(),
                bytes: 4,
            }],
        },
    );
    let a = ack(&mut h, f);
    assert_eq!(a["uploads"], json!(["send"]));
    let r = step(
        &mut h,
        Input::Upload {
            action: "send".into(),
        },
    );
    assert!(r["dispatch"].is_null());
    (h, r)
}
fn ready(h: Host) -> Host {
    let (mut h, r) = staged(h);
    let ready = ack(&mut h, r);
    assert_eq!(ready["follow"], "Dispatch", "{ready}");
    h
}

#[test]
fn uncommitted_actions_and_offline_deployments_cannot_issue() {
    for delegated in [false, true] {
        let (mut h, f) = staged(install(Path::WebStatic, delegated, APP));
        assert!(h.step(NOW, Input::Dispatch, h.cursor).is_err());
        let r = step(
            &mut h,
            Input::Ack {
                key: f["frame"]["key"].as_u64().unwrap(),
                result: 0,
                applied: 0,
            },
        );
        assert!(r["dispatch"].is_null());
        assert_eq!(r["follow"], "Recover");
        let r = step(&mut h, Input::Recover);
        let done = ack(&mut h, r);
        assert!(done["dispatch"].is_null());
        assert!(h.exchange.is_none());
    }
    let source = wodget::parser::parse(APP).unwrap();
    let report =
        serde_json::to_string(&transfer::requirements(&source, POLICY, PLAN).unwrap()).unwrap();
    let deployment = || Deployment {
        path: Path::WebStatic,
        actor: 0,
        slots: vec!["main".into()],
        module: [4; 32],
    };
    let (mut offline, image) = deployment()
        .reviewed_image(&source, POLICY, PLAN, &report)
        .unwrap();
    let (online, net_image) = deployment()
        .reviewed_transport(&source, POLICY, PLAN, &report)
        .unwrap();
    let (shell, policy) = offline.assets(&image).unwrap();
    assert!(!shell.contains("fetch("));
    assert!(!policy.contains("app.example.invalid"));
    assert!(online.assets(&image).is_err());
    assert!(offline.assets(&net_image).is_err());
    offline.shell = online.shell;
    offline.csp = online.csp;
    assert!(offline.assets(&image).is_err());
    let changed = PLAN.replace("app.example.invalid", "other.example.invalid");
    assert!(
        deployment()
            .reviewed_transport(&source, POLICY, &changed, &report)
            .is_err()
    );
}
fn begin(h: Host) -> (Host, Json) {
    let mut h = ready(h);
    let request = step(&mut h, Input::Dispatch);
    assert_eq!(request["status"], "issued", "{request}");
    assert!(h.step(NOW, Input::Dispatch, h.cursor).is_err());
    assert!(
        h.step(
            NOW,
            Input::Upload {
                action: "send".into()
            },
            0
        )
        .is_err()
    );
    (h, request["dispatch"].clone())
}

#[test]
fn url_budget_after_percent_encoding_settles_before_dispatch() {
    for delegated in [false, true] {
        let path = if delegated { "prepare" } else { "upload" };
        let prefix = format!("https://app.example.invalid/documents/{path}?document_id=");
        for length in [8192, 8193] {
            let remaining = length - prefix.len();
            let arg = " ".repeat(remaining / 3) + &"x".repeat(remaining % 3);
            let src = APP.replace("document-17", &arg);
            let mut h = ready(install(Path::WebStatic, delegated, &src));
            let r = step(&mut h, Input::Dispatch);
            if length == 8192 {
                assert_eq!(r["dispatch"]["url"].as_str().unwrap().len(), 8192);
            } else {
                assert!(r["dispatch"].is_null());
                assert_eq!(r["follow"], "Resume");
                let r = step(&mut h, Input::Resume);
                assert_eq!(r["evidence"], json!({"tag":"Failed","reason":"Budget"}));
                assert!(
                    r["frame"]["status"]
                        .as_str()
                        .unwrap()
                        .contains("Upload refused")
                );
            }
        }
    }
}
fn descriptor(request: &Json) -> Json {
    let meta: Json = serde_json::from_str(request["metadata"].as_str().unwrap()).unwrap();
    json!({"version":1,"request_id":meta["request_id"],"upload_id":"upload-1","expected_bytes":4,
        "url":"https://objects.example.invalid/staging/obj-1?q=2%2F3&a=1","method":"PUT",
        "headers":{"content-type":"application/pdf","if-none-match":"*"},"expires_at":"2030-01-01T00:01:00Z"})
}
fn reply(status: u16, s: String) -> Input {
    Input::NetworkReply {
        status,
        body: Some(s),
    }
}

#[test]
fn one_body_and_one_portable_completion_on_every_projection() {
    for path in [
        Path::WebStatic,
        Path::WebSes,
        Path::Immediate,
        Path::Shared,
        Path::Staged,
    ] {
        for delegated in [false, true] {
            let (mut h, request) = start(path, delegated);
            assert_eq!(request["credentials"], "same-origin");
            assert!(
                request["url"]
                    .as_str()
                    .unwrap()
                    .ends_with("?document_id=document-17")
            );
            assert!(!request.to_string().contains("private.pdf"));
            if delegated {
                assert!(request["file"].is_null());
                let g = descriptor(&request);
                let prepared = h.cursor;
                let r = step(&mut h, reply(200, g.to_string()));
                assert_eq!(r["follow"], "Dispatch", "{r}");
                assert!(!r.to_string().contains("obj-1"));
                let put = step(&mut h, Input::Dispatch);
                let req = &put["dispatch"];
                assert_eq!(req["url"], g["url"]);
                assert_eq!(req["credentials"], "omit");
                assert_eq!(req["headers"], g["headers"]);
                assert_eq!(req["file"], 0);
                assert!(req["metadata"].is_null());
                assert!(h.step(NOW, reply(200, g.to_string()), prepared).is_err());
                let stored = step(&mut h, reply(200, String::new()));
                assert_eq!(stored["follow"], "Dispatch");
                let c = step(&mut h, Input::Dispatch);
                assert!(c["dispatch"]["file"].is_null());
                let fields: Json =
                    serde_json::from_str(c["dispatch"]["metadata"].as_str().unwrap()).unwrap();
                assert_eq!(
                    fields,
                    json!({"upload_id":"upload-1","request_id":g["request_id"]})
                );
            } else {
                assert_eq!(request["file"], 0);
                assert_eq!(request["method"], "POST");
                assert!(request["metadata"].is_null());
            }
            let s = step(&mut h, reply(200, json!({"id":"accepted"}).to_string()));
            assert_eq!(s["follow"], "Resume");
            let r = step(&mut h, Input::Resume);
            assert_eq!(r["evidence"]["tag"], "Returned", "{r}");
            let done = ack(&mut h, r);
            assert_eq!(done["status"], "finished");
            assert!(h.exchange.is_none());
            assert!(h.step(NOW, Input::Dispatch, h.cursor).is_err());
        }
    }
}

#[test]
fn malformed_or_unapproved_grants_stop_before_put() {
    for (key, value) in [
        ("request_id", json!("unrelated")),
        ("expected_bytes", json!(3)),
        ("expires_at", json!("2030-01-01T00:00:00Z")),
        ("expires_at", json!("2030-01-01T00:05:01Z")),
        ("expires_at", json!("2030-01-01T00:00:60Z")),
        ("expires_at", json!("2030-01-01X00:01:00Z")),
        ("expires_at", json!("2030-01-01\u{0}00:01:00Z")),
        (
            "headers",
            json!({"content-type":"text/plain","if-none-match":"*"}),
        ),
        (
            "headers",
            json!({"content-type":"application/pdf","if-none-match":"*","cookie":"x"}),
        ),
        (
            "headers",
            json!({"content-type":"application/pdf","Content-Type":"application/pdf","if-none-match":"*"}),
        ),
        ("method", json!("POST")),
        ("version", json!(2)),
        ("unexpected", json!(true)),
        (
            "url",
            json!("https://objects.example.invalid/staging/../key?x"),
        ),
        (
            "url",
            json!("https://objects.example.invalid/staging/k%2Fe?x"),
        ),
        (
            "url",
            json!("https://objects.example.invalid/staging/key?x#fragment"),
        ),
        (
            "url",
            json!("https://objects.example.invalid:80/staging/key?x"),
        ),
        (
            "url",
            json!("https://foo@objects.example.invalid/staging/key?x"),
        ),
        (
            "url",
            json!("https://objects.example.invalid/staging/key?x%2"),
        ),
    ] {
        let (mut h, request) = start(Path::WebStatic, true);
        let mut g = descriptor(&request);
        g[key] = value;
        let r = step(&mut h, reply(200, g.to_string()));
        assert_ne!(r["follow"], "Dispatch", "{key}");
        assert!(r["dispatch"].is_null());
    }
}
#[test]
fn storage_refusal_and_invalid_portable_results_never_report_success() {
    for (status, text) in [
        (201, r#"{"id":"ok"}"#.into()),
        (200, r#" ["ok"]"#.into()),
        (200, json!({"id":"x".repeat(129)}).to_string()),
        (200, json!({"id":"é"}).to_string()),
        (200, json!({"id":"a\nb"}).to_string()),
        (200, r#"{"id":"ok","extra":1}"#.into()),
        (200, r#"{"id":"a","id":"b"}"#.into()),
        (200, json!({"id":"x".repeat(32768)}).to_string()),
    ] {
        let (mut h, _) = start(Path::WebStatic, false);
        let r = step(&mut h, reply(status, text));
        assert_eq!(r["follow"], "Resume");
        let r = step(&mut h, Input::Resume);
        assert_eq!(r["evidence"]["tag"], "Unknown");
    }
    let (mut h, p) = start(Path::WebStatic, true);
    step(&mut h, reply(200, descriptor(&p).to_string()));
    step(&mut h, Input::Dispatch);
    assert_eq!(step(&mut h, reply(403, String::new()))["follow"], "Resume");
}

#[test]
fn transport_serializes_picker_even_without_a_pending_guard() {
    let src = APP.replace("disabled={send.pending} ", "");
    let (mut h, _) = begin(install(Path::WebStatic, false, &src));
    assert_eq!(step(&mut h, Input::Poll)["enabled"], false);
    assert!(matches!(
        h.step(
            NOW,
            Input::Pick {
                serial: 2,
                active: true,
                trusted: true
            },
            0
        ),
        Err(Error::Busy)
    ));
    let later = Clock {
        monotonic: 105,
        unix: Some(1893456095),
    };
    let r = at(
        &mut h,
        later,
        reply(200, json!({"id":"x".repeat(128)}).to_string()),
    );
    assert_eq!(r["follow"], "Resume");
    let r = at(&mut h, later, Input::Resume);
    assert_eq!(r["evidence"]["tag"], "Returned");
}

#[test]
fn reject_non_scalar_route_fields_at_packaging() {
    let src = APP
        .replace("document_id:text", "document_id:list<text>")
        .replace(
            "document_id:\"document-17\"",
            "document_id:[\"document-17\"]",
        );
    let source = wodget::parser::parse(&src).unwrap();
    let policy = POLICY.replace(
        "\"document_id\": \"text\"",
        "\"document_id\": \"list<text>\"",
    );
    let report =
        serde_json::to_string(&transfer::requirements(&source, &policy, PLAN).unwrap()).unwrap();
    let deployment = Deployment {
        path: Path::WebStatic,
        actor: 0,
        slots: vec!["main".into()],
        module: [4; 32],
    };
    assert!(
        deployment
            .reviewed_transport(&source, &policy, PLAN, &report)
            .is_err()
    );
}

#[test]
fn positional_grants_and_confirmations_are_not_records() {
    let (mut h, request) = start(Path::WebStatic, true);
    let g = descriptor(&request);
    let list = json!([
        g["version"],
        g["request_id"],
        g["upload_id"],
        g["method"],
        g["url"],
        g["headers"],
        g["expected_bytes"],
        g["expires_at"]
    ]);
    let r = step(&mut h, reply(200, list.to_string()));
    assert_eq!(r["follow"], "Resume");
    assert!(r["dispatch"].is_null());

    let (mut h, request) = start(Path::WebStatic, true);
    let mut g = descriptor(&request);
    g["headers"] = json!({"Content-Type":"application/pdf","If-None-Match":"*"});
    step(&mut h, reply(200, g.to_string()));
    step(&mut h, Input::Dispatch);
    step(&mut h, reply(200, String::new()));
    step(&mut h, Input::Dispatch);
    let r = step(&mut h, reply(200, json!(["accepted"]).to_string()));
    assert_eq!(r["follow"], "Resume");
    let r = step(&mut h, Input::Resume);
    assert_eq!(r["evidence"]["tag"], "Unknown");
}

#[test]
fn grant_rechecked_before_issue_and_active_job_aborted_on_close() {
    for now in [
        Clock {
            monotonic: 11,
            unix: None,
        },
        Clock {
            monotonic: 70,
            ..NOW
        },
        Clock {
            unix: Some(1893456061),
            ..NOW
        },
    ] {
        let (mut h, p) = start(Path::WebStatic, true);
        step(&mut h, reply(200, descriptor(&p).to_string()));
        let r = at(&mut h, now, Input::Dispatch);
        assert!(r["dispatch"].is_null());
    }
    let (mut h, _) = start(Path::WebStatic, false);
    step(&mut h, Input::Close);
    let mut aborted = false;
    for _ in 0..12 {
        let r = step(&mut h, Input::Poll);
        if r["abort"] == true {
            step(&mut h, Input::Aborted);
            aborted = true;
            break;
        }
    }
    assert!(aborted);
    assert!(
        h.step(NOW, reply(200, json!({"id":"late"}).to_string()), h.cursor)
            .is_err()
    );
}

#[test]
fn expired_job_cannot_expire_the_terminal_frame() {
    for delegated in [false, true] {
        for late in [false, true] {
            let (mut h, _) = start(Path::WebStatic, delegated);
            let end = h.runtime.deadline().unwrap();
            let now = Clock {
                monotonic: end,
                unix: Some(NOW.unix.unwrap() + end - NOW.monotonic),
            };
            let event = if late {
                reply(200, json!({"id":"late"}).to_string())
            } else {
                Input::Poll
            };
            let settlement = at(&mut h, now, event);
            assert_eq!(settlement["follow"], "Resume");
            let frame = at(&mut h, now, Input::Resume);
            assert_eq!(frame["evidence"]["tag"], "Unknown");
            assert!(
                frame["frame"]["status"]
                    .as_str()
                    .unwrap()
                    .contains("uncertain")
            );
            let done = ack_at(&mut h, frame, now);
            assert_eq!(done["status"], "finished");
            assert_eq!(done["live"], true);
            assert_eq!(done["selected"].as_array().unwrap().len(), 1);
            assert_eq!(at(&mut h, now, Input::Poll)["abort"], true);
            at(&mut h, now, Input::Aborted);
            assert_eq!(at(&mut h, now, Input::Poll)["status"], "quiet");
            let next = at(
                &mut h,
                now,
                Input::Upload {
                    action: "send".into(),
                },
            );
            assert_eq!(ack_at(&mut h, next, now)["follow"], "Dispatch");
            assert_eq!(at(&mut h, now, Input::Dispatch)["status"], "issued");
        }
    }
}

#[test]
fn route_arguments_and_body_use_distinct_limits() {
    let mut plan: Json = serde_json::from_str(PLAN).unwrap();
    plan["local"]["profiles"][0]["limits"]["max_file_bytes"] = json!(4);
    plan["network"]["upload_document"]["protocol"]["steps"][0]["max_request_bytes"] = json!(4);
    let (_, request) = begin(configured(
        Path::WebStatic,
        APP,
        POLICY,
        plan.clone(),
        false,
    ));
    assert_eq!(request["file"], 0);
    assert!(
        request["url"]
            .as_str()
            .unwrap()
            .ends_with("document_id=document-17")
    );

    let mut protocol: Json = serde_json::from_str(STEPS).unwrap();
    protocol["steps"][0]["max_request_bytes"] = json!(4);
    plan["network"]["upload_document"]["protocol"] = protocol;
    let (mut h, frame) = staged(configured(Path::WebStatic, APP, POLICY, plan, true));
    let refusal = ack(&mut h, frame);
    assert_eq!(refusal["follow"], "Resume");
    assert!(refusal["dispatch"].is_null());
    let resumed = step(&mut h, Input::Resume);
    assert_eq!(
        resumed["evidence"],
        json!({"tag":"Failed","reason":"Budget"})
    );
    assert!(
        resumed["frame"]["status"]
            .as_str()
            .unwrap()
            .contains("Upload refused")
    );
}

#[test]
fn keyed_removal_tracks_inflight_upload_without_authored_guard() {
    let mut policy: Json =
        serde_json::from_str(include_str!("../../../docs/t2-selection.policy.json")).unwrap();
    let upload: Json = serde_json::from_str(POLICY).unwrap();
    policy["purpose"] = json!("review");
    policy["ports"]["upload_document"] = upload["ports"]["upload_document"].clone();
    for record in ["UploadRequest", "UploadResult"] {
        policy["records"][record] = upload["records"][record].clone();
    }
    let mut plan: Json = serde_json::from_str(PLAN).unwrap();
    let profile = &mut plan["local"]["profiles"][0];
    profile["picker"] = json!("choose_notes");
    profile["release"] = json!("release_note");
    profile["multiple"] = json!(true);
    plan["network"]["upload_document"]["picker"] = json!("choose_notes");
    let send = APP
        .split("action send")
        .nth(1)
        .unwrap()
        .split("view {")
        .next()
        .unwrap()
        .replace("match(selection)", "match(find(rows,r=>true))");
    let source=include_str!("../../../docs/t2-selection.wodget.txt")
        .replace("actor main", "record UploadRequest { file:local::file; document_id:text; } record UploadResult { id:text; } capability upload_document mutation(UploadRequest) -> UploadResult; actor main")
        .replace("uses choose_notes,release_note;", "uses choose_notes,release_note,upload_document;")
        .replace("view {",&format!("action send{send}view {{"))
        .replace("{#each",r#"<button type="button" disabled={!has_value(find(rows,r=>true))} on:click={send()}>Send</button> {#each"#);
    let (mut h, _) = begin(configured(
        Path::WebStatic,
        &source,
        &policy.to_string(),
        plan,
        false,
    ));
    let row = &step(&mut h, Input::Poll)["selected"][0];
    assert_eq!(row["remove_enabled"], false);
    let id = row["selection_id"].as_str().unwrap().to_owned();
    assert!(matches!(
        h.step(NOW, Input::Remove { id: id.clone() }, 0),
        Err(Error::Busy)
    ));
    step(&mut h, reply(200, json!({"id":"accepted"}).to_string()));
    let resumed = step(&mut h, Input::Resume);
    assert_eq!(ack(&mut h, resumed)["selected"][0]["remove_enabled"], true);
    let removal = step(&mut h, Input::Remove { id });
    assert_eq!(ack(&mut h, removal)["follow"], "Resume");
    let resumed = step(&mut h, Input::Resume);
    assert_eq!(resumed["evidence"]["tag"], "Returned");
    assert_eq!(ack(&mut h, resumed)["selected"], json!([]));
}

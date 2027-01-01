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
        exports: local::Exports::default(),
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

macro_rules! profile {
    ($name:literal,$path:expr) => {{
        local_host(
            $path,
            include_str!(concat!(
                "../../../fixtures/language/transfers/",
                $name,
                ".wodget"
            )),
            include_str!(concat!(
                "../../../fixtures/language/transfers/",
                $name,
                ".policy.json"
            )),
            serde_json::from_str(include_str!(concat!(
                "../../../fixtures/language/transfers/",
                $name,
                ".plan.json"
            )))
            .unwrap(),
        )
    }};
}
fn later(seconds: u64) -> Clock {
    Clock {
        monotonic: NOW.monotonic + seconds,
        unix: NOW.unix.map(|n| n + seconds),
    }
}
fn issued_save() -> Input {
    Input::SaveIssued {
        serial: 2,
        requested: true,
    }
}

#[test]
fn independent_url_cleanup_preserves_frame_dispatch_reply_and_resume() {
    for path in PATHS {
        for read in [true, false] {
            for boundary in 0..5 {
                let mut h = profile!("combined", path);
                offer_note(&mut h, 2);
                step(&mut h, save(2));
                let issued = step(&mut h, issued_save());
                assert_eq!(issued["evidence"]["tag"], "Returned");
                ack(&mut h, issued);
                let time = |stage| later(if stage < boundary { 29 } else { 30 });
                let f = at(
                    &mut h,
                    later(29),
                    Input::Upload {
                        action: if read { "read_first" } else { "send" }.into(),
                    },
                );
                assert_eq!(ack_at(&mut h, f, time(0))["follow"], "Dispatch");
                let dispatch = at(&mut h, time(1), Input::Dispatch);
                assert_eq!(
                    dispatch["dispatch"]["method"],
                    if read { "READ" } else { "POST" }
                );
                let reply = if read {
                    Input::ReadReply(b"ok".to_vec())
                } else {
                    reply(200, json!({"id":"accepted"}).to_string())
                };
                assert_eq!(at(&mut h, time(2), reply)["follow"], "Resume");
                let terminal = at(&mut h, time(3), Input::Resume);
                assert_eq!(terminal["evidence"]["tag"], "Returned");
                assert_eq!(ack_at(&mut h, terminal, time(4))["status"], "finished");
                assert_eq!(at(&mut h, later(30), Input::Poll)["revoke"], 2);
                assert_eq!(at(&mut h, later(31), Input::Poll)["status"], "quiet");
                assert_eq!(h.runtime.usage().dispatches, u32::from(!read));
                assert_eq!(at(&mut h, later(31), save(3))["export"]["serial"], 3);
            }
        }
    }
}

#[test]
fn url_maintenance_does_not_replace_a_delegated_step_or_cancel() {
    for stage in 0..3 {
        for cancel in [true, false] {
            let mut plan: Json = serde_json::from_str(include_str!(
                "../../../fixtures/language/transfers/combined.plan.json"
            ))
            .unwrap();
            plan["network"]["upload_document"]["protocol"] = serde_json::from_str(STEPS).unwrap();
            for owner in ["actor", "mount"] {
                plan["network_limits"][owner]["max_dispatches"] = json!(3);
            }
            let mut h = local_host(
                Path::WebStatic,
                include_str!("../../../fixtures/language/transfers/combined.wodget"),
                include_str!("../../../fixtures/language/transfers/combined.policy.json"),
                plan,
            );
            offer_note(&mut h, 4);
            step(&mut h, save(2));
            let issued = step(&mut h, issued_save());
            ack(&mut h, issued);
            let frame = at(
                &mut h,
                later(29),
                Input::Upload {
                    action: "send".into(),
                },
            );
            ack_at(&mut h, frame, later(29));
            for index in 0..=2 {
                let request = at(
                    &mut h,
                    later(if index > stage { 30 } else { 29 }),
                    Input::Dispatch,
                );
                let now = later(if index >= stage { 30 } else { 29 });
                assert!(!request["dispatch"].is_null());
                if cancel && index == stage {
                    assert_eq!(at(&mut h, now, Input::Cancel)["follow"], "Resume");
                    break;
                }
                let body = match index {
                    0 => descriptor(&request["dispatch"])
                        .to_string()
                        .replace("application/pdf", "text/plain"),
                    1 => String::new(),
                    _ => json!({"id":"accepted"}).to_string(),
                };
                let r = at(&mut h, now, reply(200, body));
                assert_eq!(r["follow"], if index == 2 { "Resume" } else { "Dispatch" });
            }
            let terminal = at(&mut h, later(30), Input::Resume);
            assert_eq!(
                terminal["evidence"]["tag"],
                if cancel { "Unknown" } else { "Returned" }
            );
            ack_at(&mut h, terminal, later(30));
            if cancel {
                assert_eq!(at(&mut h, later(30), Input::Poll)["abort"], true);
                at(&mut h, later(30), Input::Aborted);
            }
            assert_eq!(at(&mut h, later(30), Input::Poll)["revoke"], 2);
            assert_eq!(at(&mut h, later(30), Input::Poll)["status"], "quiet");
        }
    }
}

#[test]
fn missing_late_and_rejected_save_acknowledgements_do_not_replay_or_leak() {
    for path in PATHS {
        for reject in [None, Some(0), Some(1), Some(2)] {
            let mut h = profile!("save", path);
            step(&mut h, save(2));
            let now = later(31);
            if let Some(result) = reject {
                let f = at(&mut h, now, issued_save());
                assert_eq!(f["evidence"]["tag"], "Returned");
                let key = f["frame"]["key"].as_u64().unwrap();
                let done = at(
                    &mut h,
                    now,
                    Input::Ack {
                        key,
                        result,
                        applied: u32::from(result == 1)
                            * f["frame"]["count"].as_u64().unwrap() as u32,
                    },
                );
                assert!(done["evidence"].is_null() && done["export"].is_null());
            }
            let revoked = at(&mut h, now, Input::Poll);
            assert_eq!(revoked["revoke"], 2);
            if reject.is_none() {
                assert_eq!(revoked["status"], "save-unacknowledged");
            }
            assert!(h.step(now, issued_save(), 0).is_err());
            assert_eq!(h.runtime.usage().urls, 0);
            assert_eq!(at(&mut h, now, Input::Poll)["status"], "quiet");
            if !h.runtime.closed {
                assert_eq!(at(&mut h, now, save(3))["export"]["serial"], 3);
            }
        }
    }
}

#[test]
fn frameless_recovery_and_close_do_not_repeat_continuations() {
    let source = NOTES.replace("<p>{note}</p>", &"<p>{note}</p>".repeat(4));
    for path in PATHS {
        for close in [true, false] {
            let mut h = local_host(path, &source, NOTES_POLICY, notes_plan());
            offer_note(&mut h, 65536);
            let f = step(
                &mut h,
                Input::Upload {
                    action: "read_first".into(),
                },
            );
            ack(&mut h, f);
            step(&mut h, Input::Dispatch);
            if close {
                let end = later(150);
                at(&mut h, end, Input::Close);
                let retired = at(&mut h, end, Input::Poll);
                assert_eq!(retired["status"], "retired");
                assert!(retired["frame"].is_null() && retired["follow"].is_null());
                assert!(h.step(end, Input::ReadReply(vec![1]), h.cursor).is_err());
                continue;
            }
            step(&mut h, Input::ReadReply(vec![b'x'; 65536]));
            let failed = step(&mut h, Input::Resume);
            assert!(failed["frame"].is_null() && failed["evidence"].is_null());
            assert_eq!(failed["follow"], "Recover");
            let recovery = step(&mut h, Input::Recover);
            assert_eq!(recovery["evidence"]["tag"], "Returned");
            assert_eq!(ack(&mut h, recovery)["status"], "finished");
            assert!(step(&mut h, Input::Poll)["evidence"].is_null());
        }
    }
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
            step(&mut h, Input::Close);
            for _ in 0..8 {
                let next = step(&mut h, Input::Poll);
                if next["status"] == "quiet" {
                    break;
                }
                assert_eq!(next["status"], "disposed");
                step(&mut h, Input::Dropped);
            }
            let u = h.runtime.usage();
            assert_eq!(
                (
                    u.held,
                    u.bytes,
                    u.grants,
                    u.reservations,
                    u.controls,
                    u.bodies
                ),
                (0, 0, 0, 0, 0, 0)
            );
            assert!(h.held.is_empty() && h.action.is_none() && h.aborting.is_none());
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

const PATHS: [Path; 5] = [
    Path::WebStatic,
    Path::WebSes,
    Path::Shared,
    Path::Immediate,
    Path::Staged,
];

fn advance_to(path: Path, stage: usize) -> Host {
    let mut h = ready(install(path, stage > 0, APP));
    for i in 1..stage {
        let issued = step(&mut h, Input::Dispatch);
        let body = if i == 1 {
            descriptor(&issued["dispatch"]).to_string()
        } else {
            String::new()
        };
        let old = h.cursor;
        let next = step(&mut h, reply(200, body));
        assert_eq!(next["follow"], "Dispatch");
        assert!(h.step(NOW, reply(200, String::new()), old).is_err());
    }
    h
}

#[test]
fn cancellation_loss_late_events_and_next_action_at_every_boundary() {
    // direct, prepare, put, confirm
    for path in PATHS {
        for stage in 0..4 {
            for stop in 0..4 {
                let mut h = advance_to(path, stage);
                if stop != 0 {
                    let r = step(&mut h, Input::Dispatch);
                    assert_eq!(r["status"], "issued");
                    assert!(h.step(NOW, Input::Dispatch, h.cursor).is_err());
                }
                let issued = h.cursor;
                let mut clock = NOW;
                let interrupted = match stop {
                    0 | 1 => step(&mut h, Input::Cancel),
                    2 => step(
                        &mut h,
                        Input::NetworkReply {
                            status: 0,
                            body: None,
                        },
                    ),
                    _ => {
                        clock.monotonic = h.runtime.deadline().unwrap();
                        clock.unix = Some(NOW.unix.unwrap() + clock.monotonic - NOW.monotonic);
                        at(&mut h, clock, Input::Poll)
                    }
                };
                assert_eq!(
                    interrupted["follow"], "Resume",
                    "{path:?}/{stage}/{stop} {interrupted}"
                );
                assert!(h.step(clock, reply(200, String::new()), issued).is_err());
                let result = at(&mut h, clock, Input::Resume);
                let expected = if stop == 0 && stage < 2 {
                    "Cancelled"
                } else {
                    "Unknown"
                };
                assert_eq!(result["evidence"]["tag"], expected, "{stage} {stop}");
                if expected == "Unknown" {
                    assert!(result["evidence"]["id"].is_string());
                }
                let done = ack_at(&mut h, result, clock);
                assert_eq!(done["status"], "finished");
                let mut aborts = 0;
                loop {
                    let drain = at(&mut h, clock, Input::Poll);
                    if drain["status"] == "quiet" {
                        break;
                    }
                    assert_eq!(drain["abort"], true);
                    aborts += 1;
                    at(&mut h, clock, Input::Aborted);
                }
                assert_eq!(aborts, usize::from(matches!(stop, 1 | 3)));
                let u = h.runtime.usage();
                assert_eq!(
                    (u.bodies, u.controls, u.grants, u.reservations),
                    (0, 0, 0, 0)
                );
                let next = at(
                    &mut h,
                    clock,
                    Input::Upload {
                        action: "send".into(),
                    },
                );
                assert_eq!(ack_at(&mut h, next, clock)["follow"], "Dispatch");
                assert!(h.step(clock, reply(200, String::new()), issued).is_err());
                assert_eq!(at(&mut h, clock, Input::Dispatch)["status"], "issued");
            }
        }
    }
}

#[test]
fn terminal_evidence_survives_view_failure_without_replay() {
    for path in PATHS {
        for stage in [0, 3] {
            for reject in [0, 1, 2] {
                let mut h = advance_to(path, stage);
                step(&mut h, Input::Dispatch);
                let issued = h.cursor;
                step(&mut h, reply(200, json!({"id":"accepted"}).to_string()));
                assert!(h.step(NOW, Input::Cancel, issued).is_err());
                let result = step(&mut h, Input::Resume);
                assert_eq!(result["evidence"]["tag"], "Returned");
                let key = result["frame"]["key"].as_u64().unwrap();
                let failed = step(
                    &mut h,
                    Input::Ack {
                        key,
                        result: if reject == 2 { 2 } else { 0 },
                        applied: 0,
                    },
                );
                assert!(
                    h.step(
                        NOW,
                        Input::Ack {
                            key,
                            result: 1,
                            applied: 0
                        },
                        0
                    )
                    .is_err()
                );
                assert!(failed["dispatch"].is_null());
                if reject == 2 || path == Path::Staged {
                    assert_eq!(failed["closed"], true, "{path:?}: {failed}");
                    assert_eq!(step(&mut h, Input::Poll)["evidence"]["tag"], "Returned");
                } else {
                    assert_eq!(failed["follow"], "Recover");
                    let recovery = step(&mut h, Input::Recover);
                    assert_eq!(recovery["evidence"]["tag"], "Returned");
                    if reject == 1 {
                        let key = recovery["frame"]["key"].as_u64().unwrap();
                        assert_eq!(
                            step(
                                &mut h,
                                Input::Ack {
                                    key,
                                    result: 0,
                                    applied: 0
                                }
                            )["closed"],
                            true
                        );
                    } else {
                        assert_eq!(ack(&mut h, recovery)["status"], "finished");
                        assert_eq!(step(&mut h, Input::Poll)["status"], "quiet");
                        let new = step(
                            &mut h,
                            Input::Upload {
                                action: "send".into(),
                            },
                        );
                        assert_eq!(ack(&mut h, new)["follow"], "Dispatch");
                    }
                }
                assert!(h.step(NOW, reply(200, String::new()), issued).is_err());
            }
        }
    }
}

fn local_host(path: Path, source: &str, policy: &str, plan: Json) -> Host {
    let src = wodget::parser::parse(source).unwrap();
    let plan = plan.to_string();
    let approval =
        serde_json::to_string(&transfer::requirements(&src, policy, &plan).unwrap()).unwrap();
    let deployment = Deployment {
        actor: 0,
        path,
        slots: vec!["main".into()],
        module: [3; 32],
    };
    let combined = source.contains("upload_document");
    let (pins, image) = if combined {
        deployment.reviewed_combined(&src, policy, &plan, &approval)
    } else {
        deployment.reviewed_local(&src, policy, &plan, &approval)
    }
    .unwrap();
    let (shell, csp) = pins.assets(&image).unwrap();
    if combined {
        assert_eq!(shell, COMBINED_SHELL);
        assert!(csp.contains("connect-src 'self' https://app.example.invalid"));
        assert_eq!(
            csp.contains("https://objects.example.invalid"),
            plan.contains("https://objects.example.invalid")
        );
    } else {
        assert_eq!(shell, LOCAL_SHELL);
        assert!(!shell.contains("await fetch("));
        assert_eq!(csp, crate::csp(path));
    }
    let (runtime, caller) = Session::install(
        pins,
        &image,
        1,
        Scope {
            instance: 1,
            generation: 1,
            session: 1,
            policy_revision: 1,
            public_namespace: 1,
        },
    )
    .unwrap();
    let mut h = Host {
        exports: Default::default(),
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
    };
    let m = step(&mut h, Input::Mount);
    ack(&mut h, m);
    h
}

const NOTES: &str = include_str!("../../../docs/t1-local.wodget.txt");
const NOTES_POLICY: &str = include_str!("../../../docs/t1-local.policy.json");
fn notes_plan() -> Json {
    json!({"schema_version":3,"local":serde_json::from_str::<Json>(include_str!("../../../docs/t1-local.example.json")).unwrap(),"network":{}})
}

fn offer_note(h: &mut Host, len: u64) {
    step(
        h,
        Input::Pick {
            serial: 1,
            trusted: true,
            active: true,
        },
    );
    let picked = step(
        h,
        Input::Offer {
            rows: vec![InputRow {
                bytes: len,
                name: "note.txt".into(),
                media: "text/plain".into(),
            }],
        },
    );
    assert_eq!(ack(h, picked)["status"], "published");
}

fn read_note(h: &mut Host, raw: Vec<u8>) -> Json {
    let frame = step(
        h,
        Input::Upload {
            action: "read_first".into(),
        },
    );
    assert_eq!(ack(h, frame)["follow"], "Dispatch");
    let cmd = step(h, Input::Dispatch);
    assert_eq!(cmd["dispatch"]["method"], "READ");
    let cursor = h.cursor;
    assert!(h.step(NOW, Input::Dispatch, cursor).is_err());
    assert_eq!(step(h, Input::ReadReply(raw))["follow"], "Resume");
    assert!(h.step(NOW, Input::ReadReply(vec![]), cursor).is_err());
    let result = step(h, Input::Resume);
    let evidence = result["evidence"].clone();
    assert_eq!(ack(h, result)["status"], "finished");
    evidence
}
fn save(serial: u64) -> Input {
    Input::Save {
        serial,
        active: true,
        trusted: true,
    }
}

#[test]
fn local_read_export_round_trip_and_cleanup() {
    for path in PATHS {
        let mut h = local_host(path, NOTES, NOTES_POLICY, notes_plan());
        let content = "a\r\n🌊é";
        let raw = format!("\u{feff}{content}").into_bytes();
        offer_note(&mut h, raw.len() as u64);
        assert_eq!(read_note(&mut h, raw)["tag"], "Returned");
        assert_eq!(h.runtime.usage().reads, 0);
        assert!(
            h.step(
                NOW,
                Input::Save {
                    serial: 2,
                    active: false,
                    trusted: true
                },
                0
            )
            .is_err()
        );
        let refused = step(&mut h, save(2));
        assert_eq!(refused["export"]["text"], content);
        let ack_failed = step(
            &mut h,
            Input::SaveIssued {
                serial: 2,
                requested: false,
            },
        );
        ack(&mut h, ack_failed);
        assert_eq!(h.runtime.usage().urls, 0);
        let request = step(&mut h, save(3));
        assert_eq!(
            request["export"],
            json!({"name":"note.txt","text":content,"serial":3})
        );
        assert_eq!(h.runtime.usage().urls, 1);
        let issued = step(
            &mut h,
            Input::SaveIssued {
                serial: 3,
                requested: true,
            },
        );
        ack(&mut h, issued);
        assert!(h.step(NOW, save(3), 0).is_err());
        // The actor's one-URL ceiling is lower than the mount limit.
        let denied = step(&mut h, save(4));
        assert!(denied["export"].is_null());
        ack(&mut h, denied);
        assert_eq!(h.runtime.usage().urls, 1);
        step(&mut h, Input::Close);
        assert_eq!(step(&mut h, Input::Poll)["revoke"], 3);
        assert_eq!(step(&mut h, Input::Poll)["status"], "disposed");
        step(&mut h, Input::Dropped);
        assert_eq!(step(&mut h, Input::Poll)["status"], "quiet");
        assert_eq!(h.runtime.usage().urls, 0);
    }
}
#[test]
fn local_read_refuses_malformed_short_or_oversize_without_partial_delivery() {
    for raw in [vec![0xff, 0xff], vec![b'x'], vec![b'x'; 3]] {
        let mut h = local_host(Path::WebStatic, NOTES, NOTES_POLICY, notes_plan());
        offer_note(&mut h, 2);
        assert_eq!(read_note(&mut h, raw)["tag"], "Failed");
        assert_eq!(h.runtime.text(h.caller).unwrap(), "Read failed\n");
    }
    let src = NOTES.replace("max_utf16_units:65536", "max_utf16_units:1");
    let policy = NOTES_POLICY.replace("\"max_utf16_units\": 65536", "\"max_utf16_units\": 1");
    let mut h = local_host(Path::WebStatic, &src, &policy, notes_plan());
    offer_note(&mut h, 4);
    assert_eq!(read_note(&mut h, "🌊".as_bytes().to_vec())["tag"], "Failed");
}
#[test]
fn no_extra_grants_and_no_unsafe_basename() {
    let (mut h, _) = start(Path::WebStatic, false);
    assert!(h.step(NOW, save(2), 0).is_err());
    assert!(h.step(NOW, Input::ReadReply(vec![0]), h.cursor).is_err());
    for name in ["../note.txt", "CON.txt", "note.exe", "bad/name.txt"] {
        let mut h = local_host(
            Path::WebStatic,
            &NOTES.replace("note.txt", name),
            NOTES_POLICY,
            notes_plan(),
        );
        let refusal = step(&mut h, save(1));
        assert!(refusal["export"].is_null());
        ack(&mut h, refusal);
        assert_eq!(h.runtime.usage().urls, 0);
    }
}

#[test]
fn rejected_release_continuation_keeps_surviving_identity_usable() {
    let mut h = profile!("combined", Path::WebStatic);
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
            rows: [2, 3]
                .into_iter()
                .map(|bytes| InputRow {
                    bytes,
                    name: "same.txt".into(),
                    media: "text/plain".into(),
                })
                .collect(),
        },
    );
    ack(&mut h, f);
    let first = step(
        &mut h,
        Input::Upload {
            action: "discard".into(),
        },
    );
    assert_eq!(ack(&mut h, first)["follow"], "Resume");
    let result = step(&mut h, Input::Resume);
    let rejected = step(
        &mut h,
        Input::Ack {
            key: result["frame"]["key"].as_u64().unwrap(),
            result: 0,
            applied: 0,
        },
    );
    assert_eq!(rejected["follow"], "Recover");
    let recovery = step(&mut h, Input::Recover);
    assert_eq!(
        ack(&mut h, recovery)["selected"].as_array().unwrap().len(),
        1
    );
    assert_eq!(step(&mut h, Input::Poll)["dropIndex"], 0);
    step(&mut h, Input::Dropped);
    assert_eq!(h.runtime.usage().bytes, 3);
    assert_eq!(read_note(&mut h, b"two".to_vec())["tag"], "Returned");
    assert_eq!(h.runtime.text(h.caller).unwrap(), "Read complete\ntwo");
}

#[test]
fn grants_compose_without_inheriting_another_operation() {
    for path in PATHS {
        let mut save_only = profile!("save", path);
        assert!(
            save_only
                .step(
                    NOW,
                    Input::Pick {
                        serial: 1,
                        active: true,
                        trusted: true
                    },
                    0
                )
                .is_err()
        );
        let requested = step(&mut save_only, save(2));
        assert_eq!(requested["export"]["text"], "Local note");
        let f = step(
            &mut save_only,
            Input::SaveIssued {
                serial: 2,
                requested: true,
            },
        );
        ack(&mut save_only, f);
        let later = Clock {
            monotonic: NOW.monotonic + 31,
            ..NOW
        };
        assert_eq!(at(&mut save_only, later, Input::Poll)["revoke"], 2);
        assert_eq!(save_only.runtime.usage().urls, 0);
        let mut read = profile!("read", path);
        offer_note(&mut read, 2);
        assert!(read.step(NOW, save(2), 0).is_err());
        assert!(
            read.step(
                NOW,
                Input::Upload {
                    action: "send".into()
                },
                0
            )
            .is_err()
        );
        assert_eq!(read_note(&mut read, b"ok".to_vec())["tag"], "Returned");
        let mut both = profile!("combined", path);
        offer_note(&mut both, 2);
        assert_eq!(read_note(&mut both, b"ok".to_vec())["tag"], "Returned");
        assert_eq!(both.runtime.usage().dispatches, 0);
        let stage = step(
            &mut both,
            Input::Upload {
                action: "send".into(),
            },
        );
        assert_eq!(ack(&mut both, stage)["follow"], "Dispatch");
        let request = step(&mut both, Input::Dispatch);
        assert_eq!(
            request["dispatch"]["url"],
            "https://app.example.invalid/documents/upload?document_id=document-17"
        );
        assert_eq!(request["dispatch"]["file"], 0);
        assert_eq!(both.runtime.usage().dispatches, 1);
    }
}

#[test]
fn read_budget_is_cumulative_and_stale_replies_cannot_overwrite_text() {
    let mut plan = notes_plan();
    plan["local"]["profiles"][1]["limits"]["max_read_bytes"] = json!(65536);
    let mut h = local_host(Path::WebStatic, NOTES, NOTES_POLICY, plan);
    offer_note(&mut h, 65536);
    assert_eq!(read_note(&mut h, vec![b'x'; 65536])["tag"], "Returned");
    let next = step(
        &mut h,
        Input::Upload {
            action: "read_first".into(),
        },
    );
    let refused = ack(&mut h, next);
    assert_eq!(refused["follow"], "Resume");
    assert!(refused["dispatch"].is_null());
    let terminal = step(&mut h, Input::Resume);
    assert_eq!(terminal["evidence"]["reason"], "Budget");
    ack(&mut h, terminal);
    assert_eq!(h.runtime.usage().read_bytes, 65536);
    assert!(
        h.runtime
            .text(h.caller)
            .unwrap()
            .ends_with(&"x".repeat(65536))
    );
}

#[test]
fn a_read_reply_at_expiry_cannot_publish_or_settle_twice() {
    for path in PATHS {
        let mut h = local_host(path, NOTES, NOTES_POLICY, notes_plan());
        offer_note(&mut h, 2);
        let frame = step(
            &mut h,
            Input::Upload {
                action: "read_first".into(),
            },
        );
        assert_eq!(ack(&mut h, frame)["follow"], "Dispatch");
        assert_eq!(step(&mut h, Input::Dispatch)["dispatch"]["method"], "READ");
        let cursor = h.cursor;
        let end = h.runtime.deadline().unwrap();
        let now = Clock {
            monotonic: end,
            unix: Some(NOW.unix.unwrap() + end - NOW.monotonic),
        };
        let settle = at(&mut h, now, Input::ReadReply(b"ok".to_vec()));
        assert_eq!(settle["follow"], "Resume");
        let terminal = at(&mut h, now, Input::Resume);
        assert_eq!(terminal["evidence"]["tag"], "Failed");
        assert_eq!(ack_at(&mut h, terminal, now)["status"], "finished");
        assert_eq!(h.runtime.text(h.caller).unwrap(), "Read failed\n");
        assert!(
            h.step(now, Input::ReadReply(b"ok".to_vec()), cursor)
                .is_err()
        );
        assert_eq!(at(&mut h, now, Input::Poll)["abort"], true);
        at(&mut h, now, Input::Aborted);
        assert_eq!(at(&mut h, now, Input::Poll)["status"], "quiet");
        assert_eq!(h.runtime.usage().read_bytes, 2);
    }
}

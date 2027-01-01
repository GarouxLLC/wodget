use super::*;
fn fixture() -> Service {
    let mut service = Service::new(std::env::temp_dir().join(nonce()), 10001, false);
    service.access.until = u64::MAX;
    service
}
fn login(s: &mut Service) {
    let r = Request {
        method: "POST".into(),
        target: "/login".into(),
        headers: [
            ("host".into(), "documents.wodget.test".into()),
            ("sec-fetch-dest".into(), "document".into()),
            ("origin".into(), DOCS.into()),
        ]
        .into(),
        bytes: vec![],
    };
    assert_eq!(s.docs(r).0, 303);
    let code = s.login.as_ref().unwrap().0.clone();
    let r = Request {
        method: "GET".into(),
        target: format!("/start/{code}"),
        headers: [
            ("host".into(), "review.wodget.test".into()),
            ("sec-fetch-dest".into(), "document".into()),
        ]
        .into(),
        bytes: vec![],
    };
    assert_eq!(s.app(r, &Assets::new()).0, 200);
}
fn fenced(s: &mut Service, id: &str) -> Value {
    let row = s.db.prepare(id, sample().len(), 1, None).unwrap();
    s.db.close(id, Phase::Cancelled).unwrap();
    s.tick(2);
    json!({"parent":"marsh","request":id,"upload":row.upload,"revision":s.db.row(id).unwrap().revision})
}
fn reserve(s: &mut Service, v: &Value) -> String {
    s.api("/api/retry_attachment", v, 3).unwrap()["ticket"]
        .as_str()
        .unwrap()
        .into()
}
fn prepare(s: &mut Service, id: u64, t: u64) -> Option<Value> {
    s.api("/documents/prepare?document_id=marsh",&json!({"request_id":format!("request-{id}-0-1"),"purpose":"review","size":sample().len(),"media_type":MIME}),t)
}
#[test]
fn competing_retries_are_addressed_single_use_and_expire() {
    let mut s = fixture();
    let a = fenced(&mut s, "a");
    let b = fenced(&mut s, "b");
    let ta = reserve(&mut s, &a);
    let tb = reserve(&mut s, &b);
    let stale = reserve(&mut s, &b);
    let expired = reserve(&mut s, &a);
    let second = s.allocate(Some(&tb), 4).unwrap();
    let first = s.allocate(Some(&ta), 5).unwrap();
    assert!(s.allocate(Some(&tb), 6).is_none());
    let other = s.allocate(Some(&stale), 6).unwrap();
    let r = prepare(&mut s, second, 7).unwrap();
    assert_eq!(
        s.db.row("b").unwrap().successor.as_deref(),
        r["request_id"].as_str()
    );
    assert!(prepare(&mut s, other, 8).is_none());
    assert!(s.db.row("a").unwrap().successor.is_none());
    assert!(s.allocate(Some(&expired), 184).is_none());
    assert!(prepare(&mut s, first, 185).is_none());
}
#[test]
fn mount_quota_is_reclaimed() {
    let mut s = fixture();
    fenced(&mut s, "request-1-0-1");
    let mut seen = std::collections::BTreeSet::from([1]);
    for t in [1, 302, 603] {
        for _ in 0..128 {
            assert!(seen.insert(s.allocate(None, t).unwrap()))
        }
        assert!(s.allocate(None, t).is_none());
    }
}
#[test]
fn sign_in_retires_old_control_state_but_keeps_history() {
    let mut s = fixture();
    login(&mut s);
    let old = (s.session.clone(), s.access.cookie.clone());
    let old_generation = s.generation;
    let a = fenced(&mut s, "a");
    fenced(&mut s, "b");
    fenced(&mut s, "c");
    let token = reserve(&mut s, &a);
    let mount = s.allocate(None, 4).unwrap();
    let mut lookup = json!({"request":"","upload":"","parent":"marsh","cursor":""});
    let history = s.db.page(&lookup, 4).unwrap();
    lookup["cursor"] = history["cursor"].clone();
    s.access.until = 0;
    login(&mut s);
    assert_ne!(s.session, old.0);
    assert_ne!(s.access.cookie, old.1);
    // A stale tab may automatically receive the new cookie. Its own client
    // generation must still be rejected before dispatch.
    let post = |generation: u64| Request {
        method: "POST".into(),
        target: "/api/dispatch".into(),
        headers: [
            ("host".into(), "review.wodget.test".into()),
            ("cookie".into(), s.session.clone()),
            ("origin".into(), APP.into()),
            ("content-type".into(), "application/json".into()),
            ("x-review-generation".into(), generation.to_string()),
        ]
        .into(),
        bytes: serde_json::to_vec("synthetic").unwrap(),
    };
    let (stale, current) = (post(old_generation), post(s.generation));
    assert_eq!(s.app(stale, &Assets::new()).0, 401);
    assert_eq!(s.app(current, &Assets::new()).0, 200);
    let pins = Request {
        method: "GET".into(),
        target: "/pins".into(),
        headers: [
            ("host".into(), "review.wodget.test".into()),
            ("cookie".into(), s.session.clone()),
            ("x-review-generation".into(), old_generation.to_string()),
        ]
        .into(),
        bytes: vec![],
    };
    let assets = Assets::from([("/pins".into(), ("application/json", b"{}".to_vec()))]);
    assert_eq!(s.app(pins, &assets).0, 401);
    assert!(s.mounts.is_empty());
    assert!(s.allocate(Some(&token), 5).is_none());
    assert!(prepare(&mut s, mount, 5).is_none());
    assert!(s.db.page(&lookup, 5).is_none());
    assert_eq!(s.db.rows().len(), 3);
}
#[test]
fn listed_actions_follow_the_selected_representation() {
    let mut s = fixture();
    for (revision, view, preview, download) in [
        ("Original", false, false, true),
        ("Office", true, true, true),
        ("Image", true, false, true),
        ("Text", true, false, true),
        ("Active", false, false, false),
        ("R0", true, false, true),
        ("R1", true, true, true),
        ("R2", false, false, false),
    ] {
        let query = json!({"id":"marsh","revision":revision});
        let listed = s.api("/api/actions", &query, 1).unwrap();
        assert_eq!(
            listed,
            json!({
                "revision":revision, "view_ok":view, "preview":preview, "download":download
            })
        );
        s.access.blocked.insert(revision.into());
        let blocked = s.api("/api/actions", &query, 2).unwrap();
        assert_eq!(
            blocked,
            json!({
                "revision":revision, "view_ok":false, "preview":false, "download":false
            })
        );
    }
}
#[test]
fn authorization_is_rechecked_before_writes() {
    let mut s = fixture();
    let mount = s.allocate(None, 2).unwrap();
    let prepared = prepare(&mut s, mount, 3).unwrap();
    let request = prepared["request_id"].as_str().unwrap();
    s.db.stage(request, &sample(), 4).unwrap();
    let confirm = json!({"request_id":request,"upload_id":prepared["upload_id"]});
    s.access.parent = "another".into();
    assert!(s.api("/documents/confirm", &confirm, 5).is_none());
    assert!(
        s.api(
            "/api/attachment_status",
            &json!({"parent":"marsh","cursor":"","request":"","upload":""}),
            5
        )
        .is_none()
    );
    assert!(s.db.published("R2").is_none());
    s.access.parent = "marsh".into();
    s.api("/documents/confirm", &confirm, 6).unwrap();
    let input = json!({"parent":"marsh","revision":"R2","reviewer":"Jay","notes":"Checked"});
    s.access.blocked.insert("R2".into());
    for path in ["/api/save_review", "/api/approve_review"] {
        assert!(s.api(path, &input, 7).is_none());
    }
    s.access.blocked.clear();
    s.access.downloads = false;
    assert_eq!(
        s.api("/api/actions", &json!({"id":"marsh","revision":"R2"}), 8)
            .unwrap(),
        json!({"revision":"R2","download":false,"view_ok":true,"preview":true})
    );
    assert_eq!(s.api("/api/save_review", &input, 9).unwrap()["ok"], true);
}

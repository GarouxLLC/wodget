use super::{
    delivery::Access,
    ledger::{Ledger, Phase::*},
    sample,
    storage::nonce,
    tls::Request,
};
use serde_json::json;
fn local() -> Ledger {
    Ledger::open(std::env::temp_dir().join(nonce()))
}

#[test]
fn durable_recovery_and_fenced_replacement() {
    let dir = std::env::temp_dir().join(nonce());
    let mut db = Ledger::open(dir.clone());
    let file = sample();
    let size = file.len();
    let create = |db: &mut Ledger, id: &str| db.prepare(id, size, 100, None).unwrap();
    let a = create(&mut db, "attempt-A");
    assert_eq!(create(&mut db, "attempt-A").upload, a.upload);
    assert!(db.prepare("attempt-A", size + 1, 100, None).is_none());
    assert!(db.confirm("attempt-A", &a.upload, 101).is_none());
    db.stage("attempt-A", &file, 102).unwrap();
    drop(db);
    let mut db = Ledger::open(dir.clone());
    assert_eq!(db.row("attempt-A").unwrap().phase, Stored);
    assert!(db.published("R2").is_none());
    let published = db.confirm("attempt-A", &a.upload, 103).unwrap();
    db.close("attempt-A", Cancelled).unwrap();
    assert_eq!(
        db.confirm("attempt-A", &a.upload, 104).unwrap().document,
        published.document
    );
    assert_eq!(db.rows().len(), 1);
    let b = create(&mut db, "attempt-B");
    db.close(&b.request, Cancelled).unwrap();
    assert!(db.stage(&b.request, &file, 106).is_none());
    assert!(db.confirm(&b.request, &b.upload, 106).is_none());
    drop(db);
    let mut db = Ledger::open(dir.clone());
    let closing = db.row(&b.request).unwrap().clone();
    assert_eq!(closing.phase, Closing);
    let replace = |db: &mut Ledger, id: &str, version| {
        db.prepare(id, size, 108, Some((b.request.clone(), version)))
    };
    assert!(replace(&mut db, "c", closing.revision).is_none());
    db.sweep(107).unwrap();
    let version = db.row(&b.request).unwrap().revision;
    assert!(replace(&mut db, "c", closing.revision).is_none());
    let c = replace(&mut db, "c", version).unwrap();
    assert_eq!(replace(&mut db, "c", version).unwrap().upload, c.upload);
    assert!(replace(&mut db, "d", version).is_none());
    assert!(replace(&mut db, "d", version + 1).is_none());
    db.stage("c", b"unapproved", 109).unwrap();
    db.sweep(110).unwrap();
    assert_eq!(db.row("c").unwrap().phase, Rejected);
    let d = create(&mut db, "d");
    db.stage("d", &file, 120).unwrap();
    db.close("d", Cancelled).unwrap();
    assert!(db.confirm("d", &d.upload, 125).is_none());
    create(&mut db, "expiring");
    db.sweep(200).unwrap();
    assert_eq!(db.row("expiring").unwrap().public()["retry"], "wait");
    db.sweep(201).unwrap();
    db.clean();
    assert_eq!(db.row("expiring").unwrap().phase, Expired);
    assert!(!dir.join(d.upload).exists());
    let mut fresh = Ledger::open(dir);
    assert_eq!(fresh.published("R2").unwrap(), file);
    let lookup = |cursor: &str| json!({"parent":"marsh","cursor":cursor,"request":"","upload":""});
    let mut page = fresh.page(&lookup(""), 202).unwrap();
    let mut count = 0;
    let mut attached = 0;
    loop {
        for row in page["entries"].as_array().unwrap() {
            count += 1;
            if row["phase"] == "attached" {
                attached += 1;
            }
        }
        let cursor = page["cursor"].as_str().unwrap();
        if cursor.is_empty() {
            break;
        }
        let query = lookup(cursor);
        page = fresh.page(&query, 203).unwrap();
        assert!(fresh.page(&query, 203).is_none());
    }
    assert_eq!((count, attached), (5, 1));
    assert_eq!(
        fresh
            .page(
                &json!({"parent":"marsh","request":"missing","cursor":"","upload":""}),
                203
            )
            .unwrap()["entries"],
        json!([])
    );
}
#[test]
fn snapshot_is_immutable_and_expires() {
    let mut db = local();
    for id in ["one", "two", "three"] {
        db.prepare(id, 1, 0, None).unwrap();
    }
    let mut q = json!({"parent":"marsh","cursor":"","request":"","upload":""});
    let old = db.page(&q, 1).unwrap();
    let exp = db.page(&q, 1).unwrap();
    db.close("one", Cancelled).unwrap();
    q["cursor"] = old["cursor"].clone();
    assert_eq!(db.page(&q, 2).unwrap()["entries"][0]["phase"], "pending");
    q["cursor"] = exp["cursor"].clone();
    assert!(db.page(&q, 62).is_none());
}
#[test]
fn exact_version_ranges_and_reauthorization() {
    let mut db = local();
    let bytes = sample();
    let n = bytes.len();
    let row = db.prepare("a", n, 10, None).unwrap();
    db.stage("a", &bytes, 11).unwrap();
    let mut access = Access::new("identity".into(), 10);
    let mut r = Request {
        method: "GET".into(),
        target: "/v1/documents/marsh/revisions/R2/preview.pdf".into(),
        headers: [
            ("host".into(), "documents.wodget.test".into()),
            ("cookie".into(), "identity".into()),
        ]
        .into(),
        bytes: vec![],
    };
    assert_eq!(access.serve(&r, &db, 12).0, 403);
    assert_eq!(access.reads, 0);
    db.confirm("a", &row.upload, 12).unwrap();
    let all = access.serve(&r, &db, 13);
    assert_eq!(all.0, 200);
    assert_eq!(all.3, bytes);
    assert_eq!(all.1, "application/pdf");
    let tag = all
        .2
        .lines()
        .find_map(|s| s.strip_prefix("ETag: "))
        .unwrap()
        .to_string();
    for expected in [
        "inline",
        "frame-ancestors https://review.wodget.test",
        "nosniff",
        "no-referrer",
        "Accept-Ranges: bytes",
    ] {
        assert!(all.2.contains(expected))
    }
    r.method = "HEAD".into();
    assert_eq!(access.serve(&r, &db, 14).0, 200);
    r.method = "GET".into();
    for (raw, start, end) in [
        ("0-8".into(), 0, 9),
        ("-8".into(), n - 8, n),
        ("100-".into(), 100, n),
        (format!("{}-", n - 1), n - 1, n),
    ] {
        r.headers.insert("range".into(), format!("bytes={raw}"));
        let part = access.serve(&r, &db, 15);
        assert_eq!(part.0, 206);
        assert_eq!(part.3, bytes[start..end]);
        assert!(part.2.contains(&format!("bytes {start}-{}/{n}", end - 1)));
    }
    r.headers.insert("range".into(), "bytes=999999-".into());
    let bad = access.serve(&r, &db, 16);
    assert_eq!(bad.0, 416);
    assert!(bad.2.contains(&format!("bytes */{n}")));
    r.headers.insert("range".into(), "bytes=0-1,5-6".into());
    assert_eq!(access.serve(&r, &db, 16).0, 200);
    r.headers.insert("range".into(), "bytes=0-1".into());
    r.headers.insert("if-range".into(), "other".into());
    assert_eq!(access.serve(&r, &db, 16).0, 200);
    r.headers.insert("if-range".into(), tag.clone());
    assert_eq!(access.serve(&r, &db, 16).0, 206);
    r.headers.insert("if-none-match".into(), tag);
    assert_eq!(access.serve(&r, &db, 16).0, 304);
    let reads = access.reads;
    access.allowed = false;
    assert_eq!(access.serve(&r, &db, 16).0, 403);
    access.allowed = true;
    access.parent = "other".into();
    assert_eq!(access.serve(&r, &db, 16).0, 403);
    access.parent = "marsh".into();
    assert_eq!(access.serve(&r, &db, 3000).0, 403);
    access.blocked.insert("R2".into());
    assert_eq!(access.serve(&r, &db, 16).0, 403);
    access.blocked.clear();
    for bad in ["R3", "..", "R2?", "R2/other", "R%32"] {
        r.target = format!("/v1/documents/marsh/revisions/{bad}/view");
        assert_eq!(access.serve(&r, &db, 16).0, 403);
    }
    r.headers.remove("cookie");
    r.target = "/v1/documents/marsh/revisions/R2/view".into();
    assert_eq!(access.serve(&r, &db, 16).0, 403);
    assert_eq!(access.reads, reads);
}
#[test]
fn allowed_representations_and_denied_actions() {
    let db = local();
    let mut access = Access::new("identity".into(), 0);
    for (revision, view, preview, download) in [
        ("Office", 200, 200, 200),
        ("Original", 403, 403, 200),
        ("Text", 200, 403, 200),
        ("Image", 200, 403, 200),
        ("Active", 403, 403, 403),
        ("R0", 200, 403, 200),
        ("R1", 200, 200, 200),
    ] {
        for (action, status) in [
            ("view", view),
            ("preview.pdf", preview),
            ("download", download),
        ] {
            assert_eq!(access.permits(revision, action, &db), status == 200);
            let r = Request {
                method: "GET".into(),
                target: format!("/v1/documents/marsh/revisions/{revision}/{action}"),
                headers: [
                    ("host".into(), "documents.wodget.test".into()),
                    ("cookie".into(), "identity".into()),
                ]
                .into(),
                bytes: vec![],
            };
            let response = access.serve(&r, &db, 2);
            assert_eq!(response.0, status);
            if action != "preview.pdf" {
                assert!(response.2.contains("frame-ancestors 'none'"))
            }
            if status == 200 && action == "download" {
                assert!(response.2.contains("attachment"));
                access.downloads = false;
                assert_eq!(access.serve(&r, &db, 2).0, 403);
                access.downloads = true;
            }
        }
    }
}

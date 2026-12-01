use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::{
    ast::Value,
    boundary::model::FailureCode,
    providers::neutral::{
        Error,
        abi::{Completion, TransportOffer},
        plans::{self, Verdict},
    },
};

fn plan() -> Json {
    json!({"schema_version":1,"family":"transport","audience":"synthetic-service","destination":"https://example.invalid","transport":{
        "origin":"https://example.invalid","path":[{"kind":"literal","value":"records"},{"kind":"parameter","name":"id"}],"query":{"version":32},"method":"PATCH","headers":{"content-type":{"kind":"fixed","value":"application/json"},"if-match":{"kind":"text","max_bytes":256}},"credential_headers":{"authorization":8192},"credentials":"omit","request_bytes":67108864,"response_bytes":67108864,"deadline_ms":60000,
        "evaluator":{"schema_version":1,"rules":[{"status":409,"body_sha256":format!("{:x}",Sha256::digest(b"not applied")),"headers":{"content-type":"text/plain"},"verdict":"not_applied","completion":{"tag":"failed","code":"conflict"}},{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]}
    }})
}

#[test]
fn independent_plan_canonical_identity_pins_authority_without_secrets() {
    let p = plans::parse(&plan().to_string()).unwrap();
    assert_eq!(
        p.digest(),
        format!("{:x}", Sha256::digest(p.canonical_bytes()))
    );
    assert_eq!(
        plans::parse(std::str::from_utf8(p.canonical_bytes()).unwrap())
            .unwrap()
            .digest(),
        p.digest()
    );
    let mut omitted = plan();
    let rule = &mut omitted["transport"]["evaluator"]["rules"][1];
    rule.as_object_mut().unwrap().remove("body_sha256");
    rule["completion"]
        .as_object_mut()
        .unwrap()
        .remove("variant");
    assert_eq!(
        plans::parse(&omitted.to_string()).unwrap().digest(),
        p.digest()
    );
    let mut changed = plan();
    changed["transport"]["headers"]["if-match"]["max_bytes"] = 128.into();
    assert_ne!(
        plans::parse(&changed.to_string()).unwrap().digest(),
        p.digest()
    );
    changed = plan();
    changed["credentials"] = "secret".into();
    assert!(plans::parse(&changed.to_string()).is_err());
    for family in ["invocation", "clock", "session"] {
        assert!(plans::parse(&json!({"schema_version":1,"family":family,"audience":"current_invocation","destination":format!("host:{family}")}).to_string()).is_ok());
    }
}

#[test]
fn complete_buffered_plan_is_explicit_and_does_not_reinterpret_legacy_bounds() {
    let mut p = plan();
    p["schema_version"] = json!(2);
    p["transport"]["request_bytes"] = json!(0);
    p["transport"]["response_bytes"] = json!(0);
    let checked = plans::parse(&p.to_string()).unwrap();
    let offer = TransportOffer {
        status: 200,
        headers: BTreeMap::new(),
        body: b"complete".to_vec(),
    };
    assert_eq!(
        plans::evaluate(
            &checked,
            &offer,
            &Completion::Ok(Value::Text("complete".into()))
        )
        .unwrap(),
        Verdict::Applied
    );
    p["schema_version"] = json!(1);
    assert!(plans::parse(&p.to_string()).is_err());
    p["schema_version"] = json!(2);
    p["transport"]["stream"] =
        json!({"abi":"pn_stream1","chunk_bytes":1,"chunks":1,"staging_bytes":1});
    assert!(plans::parse(&p.to_string()).is_err());
}

#[test]
fn incremental_plan_is_explicit_pinned_and_bounded() {
    use wodget::providers::neutral::abi::StreamRead;
    assert!(StreamRead::Chunk { bytes: vec![] }.validate(10).is_err());
    assert!(
        StreamRead::Chunk {
            bytes: vec![240, 159, 152, 128]
        }
        .validate(3)
        .is_err()
    );
    let chunk = StreamRead::Chunk {
        bytes: vec![240, 159],
    };
    chunk.validate(2).unwrap(); // Transport chunks can split a UTF-8 scalar.
    assert_eq!(
        serde_json::from_value::<StreamRead>(serde_json::to_value(&chunk).unwrap()).unwrap(),
        chunk
    );
    StreamRead::Eof {}.validate(1).unwrap();
    for raw in [
        json!({"tag":"chunk","bytes":[256]}),
        json!({"tag":"eof","bytes":[]}),
        json!({"tag":"unknown"}),
    ] {
        assert!(serde_json::from_value::<StreamRead>(raw).is_err());
    }
    let old = plans::parse(&plan().to_string()).unwrap();
    let mut p = plan();
    p["transport"]["stream"] = json!(null);
    assert_eq!(plans::parse(&p.to_string()).unwrap().digest(), old.digest());
    p["transport"]["stream"] =
        json!({"abi":"pn_stream1","chunk_bytes":65536,"chunks":1000000,"staging_bytes":67108864});
    let incremental = plans::parse(&p.to_string()).unwrap();
    let mut unknown_end = p.clone();
    unknown_end["transport"]["evaluator"]["rules"][1]["completion"] =
        json!({"tag":"end","variant":"forged"});
    assert!(plans::parse(&unknown_end.to_string()).is_err());
    assert_ne!(incremental.digest(), old.digest());
    assert_eq!(
        plans::parse(std::str::from_utf8(incremental.canonical_bytes()).unwrap())
            .unwrap()
            .digest(),
        incremental.digest()
    );
    for (key, value) in [
        ("abi", json!("pn_stream2")),
        ("chunk_bytes", json!(0)),
        ("chunk_bytes", json!(67108865)),
        ("chunks", json!(0)),
        ("chunks", json!(1000001)),
        ("staging_bytes", json!(65535)),
        ("staging_bytes", json!(67108865)),
        ("unknown", json!(true)),
    ] {
        let mut bad = p.clone();
        bad["transport"]["stream"][key] = value;
        assert!(plans::parse(&bad.to_string()).is_err(), "{key}");
    }
    for invalid in [json!(false), json!(0), json!([]), json!({})] {
        let mut bad = p.clone();
        bad["transport"]["stream"] = invalid;
        assert!(plans::parse(&bad.to_string()).is_err());
    }
}

/// S13: a host plan has no `classification` and a transport plan has no
/// `response_classification`. A plan that carries either is a schema error.
/// Both supported plan revisions exclude removed classification fields.
#[test]
fn plan_rejects_the_removed_classification_members() {
    plans::parse(&plan().to_string()).unwrap();
    for label in ["public", "private"] {
        let mut labelled = plan();
        labelled["classification"] = json!(label);
        assert_eq!(
            plans::parse(&labelled.to_string()).err(),
            Some(Error::Schema),
            "classification {label}"
        );
        let mut labelled = plan();
        labelled["transport"]["response_classification"] = json!(label);
        assert_eq!(
            plans::parse(&labelled.to_string()).err(),
            Some(Error::Schema),
            "response_classification {label}"
        );
        for family in ["invocation", "clock", "session"] {
            let host = json!({"schema_version":1,"family":family,"audience":"current_invocation","destination":format!("host:{family}"),"classification":label});
            assert_eq!(
                plans::parse(&host.to_string()).err(),
                Some(Error::Schema),
                "{family} {label}"
            );
        }
    }
    let mut next = plan();
    next["schema_version"] = json!(3);
    assert_eq!(plans::parse(&next.to_string()).err(), Some(Error::Version));
    // The canonical plan, which the digest covers, has neither member.
    let canonical = plans::parse(&plan().to_string()).unwrap();
    let canonical = std::str::from_utf8(canonical.canonical_bytes()).unwrap();
    assert!(!canonical.contains("classification"));
}

#[test]
fn transport_plan_rejects_ambient_authority_and_unbounded_or_malformed_rules() {
    for origin in [
        "http://example.invalid",
        "https://user:pass@example.invalid",
        "https://example.invalid/",
        "https://example.invalid:443",
        "https://EXAMPLE.invalid",
        "https://example.invalid\\evil",
        "https://example.invalid?x=y",
        "https://example.invalid:0001",
        "https://example.invalid:0",
    ] {
        let mut p = plan();
        p["destination"] = origin.into();
        p["transport"]["origin"] = origin.into();
        assert!(plans::parse(&p.to_string()).is_err(), "{origin}");
    }
    for name in [
        "cookie",
        "authorization",
        "host",
        "sec-fetch-site",
        "proxy-authorization",
    ] {
        let mut p = plan();
        p["transport"]["headers"][name] = json!({"kind":"text","max_bytes":128});
        assert!(plans::parse(&p.to_string()).is_err(), "{name}");
    }
    for (field, value) in [
        ("request_bytes", 0),
        ("response_bytes", 67108865),
        ("deadline_ms", 3600001),
    ] {
        let mut p = plan();
        p["transport"][field] = value.into();
        assert!(plans::parse(&p.to_string()).is_err());
    }
    let mut p = plan();
    p["transport"]["path"][0]["value"] = "..".into();
    assert!(plans::parse(&p.to_string()).is_err());
    p = plan();
    p["transport"]["evaluator"]["rules"][0]["body_sha256"] = Json::Null;
    assert!(plans::parse(&p.to_string()).is_err());
    p = plan();
    p["transport"]["evaluator"]["rules"][0]["completion"] = json!({"tag":"ok","variant":null});
    assert!(plans::parse(&p.to_string()).is_err());
}

#[test]
fn refusal_requires_actual_body_headers_status_and_consistent_completion() {
    let p = plans::parse(&plan().to_string()).unwrap();
    let offer = TransportOffer {
        status: 409,
        headers: BTreeMap::from([("content-type".into(), "text/plain".into())]),
        body: b"not applied".to_vec(),
    };
    assert_eq!(
        plans::evaluate(&p, &offer, &Completion::Failed(FailureCode::Conflict)),
        Ok(Verdict::NotApplied)
    );
    assert!(plans::evaluate(&p, &offer, &Completion::Failed(FailureCode::Unavailable)).is_err());
    assert!(plans::evaluate(&p, &offer, &Completion::Ok(Value::Text("forged".into()))).is_err());
    for altered in [
        TransportOffer {
            status: 403,
            ..offer.clone()
        },
        TransportOffer {
            headers: BTreeMap::new(),
            ..offer.clone()
        },
        TransportOffer {
            body: b"applied".to_vec(),
            ..offer.clone()
        },
    ] {
        assert!(plans::evaluate(&p, &altered, &Completion::Failed(FailureCode::Conflict)).is_err());
    }
    let mut ambiguous = plan();
    let duplicate = ambiguous["transport"]["evaluator"]["rules"][0].clone();
    ambiguous["transport"]["evaluator"]["rules"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    let p = plans::parse(&ambiguous.to_string()).unwrap();
    assert!(plans::evaluate(&p, &offer, &Completion::Failed(FailureCode::Conflict)).is_err());
}

#[test]
fn stream_end_requires_its_own_receipt_constraint_and_cannot_establish_refusal() {
    let mut raw = plan();
    raw["transport"]["evaluator"]["rules"][1]["completion"] = json!({"tag":"end"});
    let checked = plans::parse(&raw.to_string()).unwrap();
    let offer = TransportOffer {
        status: 200,
        headers: BTreeMap::new(),
        body: vec![],
    };
    assert_eq!(
        plans::evaluate(&checked, &offer, &Completion::End),
        Ok(Verdict::Applied)
    );
    assert!(
        plans::evaluate(
            &checked,
            &offer,
            &Completion::Ok(Value::Text("forged".into()))
        )
        .is_err()
    );
    assert!(
        plans::evaluate(
            &plans::parse(&plan().to_string()).unwrap(),
            &offer,
            &Completion::End
        )
        .is_err()
    );
    raw["transport"]["evaluator"]["rules"][0]["completion"] = json!({"tag":"end"});
    assert!(plans::parse(&raw.to_string()).is_err());
}

use serde_json::json;
use wodget::{
    ast::{Parameter, Program, Record, Type, Value},
    parser,
    values::{documents as doc, wire},
};

fn program() -> Program {
    let mut p = parser::parse(include_str!("../examples/p1-values.wodget")).unwrap();
    p.records.push(Record {
        type_parameters: vec![],
        span: Default::default(),
        name: "ContentEnvelope".into(),
        fields: [
            ("document", Type::Document),
            ("source", Type::DocText),
            ("title", Type::Text),
            ("items", Type::List(Box::new(Type::Number))),
        ]
        .into_iter()
        .map(|(name, ty)| Parameter {
            span: Default::default(),
            name: name.into(),
            ty,
        })
        .collect(),
    });
    p
}
fn empty() -> serde_json::Value {
    json!({"version":1,"root":"r","nodes":[{"id":"r","content":{"tag":"document","value":{"children":[]}}}]})
}
fn envelope() -> serde_json::Value {
    json!({"document":empty(),"source":"hello","title":"ordinary","items":[1,2]})
}

#[test]
fn declared_fields_select_special_codecs_and_preserve_ordinary_limits() {
    let p = program();
    let ty = Type::Record("ContentEnvelope".into());
    let mut raw = envelope();
    raw["source"] = json!("a".repeat(doc::MAX_SOURCE_BYTES));
    let value = wire::decode(&p, &ty, &raw.to_string()).unwrap();
    let Value::Object(fields) = &value else {
        panic!("envelope")
    };
    assert!(matches!(fields["document"], Value::Document(_)));
    assert!(matches!(fields["source"], Value::DocText(_)));
    assert!(matches!(fields["title"], Value::Text(_)));
    wire::decode(&p, &ty, &wire::encode(&p, &ty, &value).unwrap()).unwrap();
    raw["source"] = json!("a".repeat(doc::MAX_SOURCE_BYTES + 1));
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_err());
    raw["source"] = json!("hello");
    raw["title"] = json!("x".repeat(4097));
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_err());
    raw["title"] = json!("valid");
    raw["items"] = json!(vec![0; 1001]);
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_err());
    raw["items"] = json!(vec![0; 1000]);
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_ok());
}

#[test]
fn large_document_crosses_special_wire_path_without_widening_lists_or_text() {
    let p = program();
    let raw = large_wire();
    let value = wire::decode(&p, &Type::Document, &raw).unwrap();
    let Value::Document(document) = &value else {
        panic!("document")
    };
    assert_eq!(document.node_count(), 5000);
    let encoded = wire::encode(&p, &Type::Document, &value).unwrap();
    let again = wire::decode(&p, &Type::Document, &encoded).unwrap();
    let Value::Document(again) = again else {
        panic!("document")
    };
    assert_eq!(again.digest(), document.digest());
}
fn large_wire() -> String {
    let id = |n| format!("{n:06}{}", "\0".repeat(45));
    let mut nodes = vec![];
    let mut items = vec![];
    for i in 0..1500 {
        let at = 2 + 3 * i;
        items.push(id(at));
        nodes.push(
            json!({"id":id(at),"content":{"tag":"list_item","value":{"children":[id(at+1)]}}}),
        );
        nodes.push(
            json!({"id":id(at+1),"content":{"tag":"paragraph","value":{"children":[id(at+2)]}}}),
        );
        nodes.push(json!({"id":id(at+2),"content":{"tag":"text","value":{"text":if i==0 {"a".repeat(20000)} else {"x".into()},"marks":[]}}}));
    }
    nodes.push(json!({"id":id(1),"content":{"tag":"bullet_list","value":{"children":items}}}));
    let mut blocks = vec![id(1)];
    for i in 0..249 {
        let at = 4502 + 2 * i;
        blocks.push(id(at));
        nodes.push(
            json!({"id":id(at),"content":{"tag":"paragraph","value":{"children":[id(at+1)]}}}),
        );
        nodes.push(json!({"id":id(at+1),"content":{"tag":"text","value":{"text":"x","marks":[]}}}));
    }
    nodes.push(json!({"id":id(0),"content":{"tag":"document","value":{"children":blocks}}}));
    assert_eq!(nodes.len(), 5000);
    let raw = json!({"version":1,"root":id(0),"nodes":nodes}).to_string();
    assert!(raw.len() > 3_000_000 && raw.len() < doc::MAX_WIRE_BYTES);
    raw
}

#[test]
#[ignore = "manual large-document timing; no machine-dependent CI threshold"]
fn measure_document_admission_and_immutable_export() {
    let raw = large_wire();
    let document = doc::decode(&raw, &doc::NoLinks).unwrap();
    fn measure(mut run: impl FnMut()) -> f64 {
        run();
        let start = std::time::Instant::now();
        for _ in 0..5 {
            run();
        }
        start.elapsed().as_secs_f64() * 1000.0 / 5.0
    }
    let admission = measure(|| {
        std::hint::black_box(doc::decode(&raw, &doc::NoLinks).unwrap());
    });
    let export = measure(|| {
        std::hint::black_box(
            doc::export(
                &document,
                doc::Format::Markdown,
                doc::ParseOptions::default(),
                &doc::NoLinks,
            )
            .unwrap(),
        );
    });
    println!(
        "document_performance {}",
        json!({"build":if cfg!(debug_assertions){"debug"}else{"release"},"nodes":document.node_count(),"wire_bytes":raw.len(),"samples":5,"admission_ms":admission,"immutable_export_ms":export})
    );
}

#[test]
fn content_frame_limits_follow_declared_slots_and_eight_field_ceiling() {
    let p = program();
    assert_eq!(doc::frame_limit(&p, &Type::Text).unwrap(), wire::MAX_BYTES);
    assert_eq!(
        doc::frame_limit(&p, &Type::Document).unwrap(),
        6 * 1024 * 1024
    );
    assert_eq!(
        doc::frame_limit(&p, &Type::DocText).unwrap(),
        3 * 1024 * 1024
    );
    assert_eq!(
        doc::frame_limit(&p, &Type::Record("ContentEnvelope".into())).unwrap(),
        7 * 1024 * 1024
    );
    let list = Type::List(Box::new(Type::Document));
    assert_eq!(doc::frame_limit(&p, &list).unwrap(), 16 * 1024 * 1024);
    assert!(wire::decode(&p, &list, &json!(vec![empty(); 8]).to_string()).is_ok());
    assert!(wire::decode(&p, &list, &json!(vec![empty(); 9]).to_string()).is_err());
    let short = r#""ok""#;
    let at_limit = format!("{}{short}", " ".repeat(3 * 1024 * 1024 - short.len()));
    assert!(wire::decode(&p, &Type::DocText, &at_limit).is_ok());
    assert!(wire::decode(&p, &Type::DocText, &format!(" {at_limit}")).is_err());
}

#[test]
fn special_values_are_nominal_and_not_ordinary_text_or_structural_records() {
    let p = program();
    let text = Value::DocText(doc::DocText::new("small").unwrap());
    assert!(wire::encode(&p, &Type::Text, &text).is_err());
    assert!(wire::encode(&p, &Type::DocText, &Value::Text("small".into())).is_err());
    let ordinary: Value = serde_json::from_value(empty()).unwrap();
    assert!(matches!(ordinary, Value::Object(_)));
    assert!(wire::encode(&p, &Type::Document, &ordinary).is_err());
    let decoded: Value = serde_json::from_str(r#""small""#).unwrap();
    assert!(matches!(decoded, Value::Text(_)));
    assert_eq!(
        serde_json::to_string(&Type::DocText).unwrap(),
        r#""doc_text""#
    );
}

#[test]
fn document_frames_keep_duplicate_key_and_ordinary_aggregate_checks() {
    let mut p = program();
    p.records.last_mut().unwrap().fields.push(Parameter {
        span: Default::default(),
        name: "many".into(),
        ty: Type::List(Box::new(Type::Text)),
    });
    let ty = Type::Record("ContentEnvelope".into());
    let mut raw = envelope();
    raw["many"] = json!(vec!["x".repeat(4096); 500]);
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_err());
    raw["many"] = json!([]);
    let repeated = raw
        .to_string()
        .replacen("\"version\":1", "\"version\":1,\"version\":1", 1);
    assert!(wire::decode(&p, &ty, &repeated).is_err());
    assert!(wire::decode(&p, &ty, &raw.to_string()).is_ok());
}

#[test]
fn document_wire_links_require_explicit_destination_policy() {
    struct Links;
    impl doc::LinkAdmission for Links {
        fn allows_route(&self, _: &str, _: &std::collections::BTreeMap<String, String>) -> bool {
            false
        }
        fn allows_external(&self, href: &str) -> bool {
            href == "https://example.test/approved"
        }
    }
    let p = program();
    let document = doc::parse(
        "[Approved](https://example.test/approved)",
        doc::Format::Markdown,
        doc::ParseOptions::default(),
        &Links,
    )
    .unwrap()
    .document;
    let ty = Type::Option(Box::new(Type::Document));
    assert!(wire::decode(&p, &ty, document.canonical()).is_err());
    let value = wire::decode_with_links(&p, &ty, document.canonical(), &Links).unwrap();
    assert!(wire::encode(&p, &ty, &value).is_err());
    assert!(wire::encode_with_links(&p, &ty, &value, &Links).is_ok());
    assert!(matches!(
        wire::decode(&p, &ty, "null").unwrap(),
        Value::Null
    ));
}

#[test]
fn tagged_document_results_and_outcomes_round_trip() {
    let mut p = program();
    p.unions.push(wodget::ast::Union {
        type_parameters: vec![],
        span: Default::default(),
        variant_spans: vec![],
        name: "ContentResult".into(),
        variants: vec![
            (
                "Loaded".into(),
                Some(Type::Record("ContentEnvelope".into())),
            ),
            ("Empty".into(), None),
        ],
    });
    let union = Type::Record("ContentResult".into());
    for (ty, raw) in [
        (union.clone(), json!({"tag":"Loaded","value":envelope()})),
        (
            Type::Outcome(Box::new(union)),
            json!({"tag":"Returned","value":{"tag":"Loaded","value":envelope()}}),
        ),
        (
            Type::Snapshot(Box::new(Type::Document)),
            json!({"tag":"Ready","value":empty()}),
        ),
        (
            Type::Snapshot(Box::new(Type::Document)),
            json!({"tag":"Failed","value":{"code":"protocol","retry":"never"}}),
        ),
    ] {
        let value = wire::decode(&p, &ty, &raw.to_string()).unwrap();
        let encoded = wire::encode(&p, &ty, &value).unwrap();
        let again = wire::decode(&p, &ty, &encoded).unwrap();
        assert_eq!(wire::encode(&p, &ty, &again).unwrap(), encoded);
    }
}

#[test]
fn raw_document_span_includes_whitespace_within_a_larger_response_frame() {
    let p = program();
    let raw =
        empty()
            .to_string()
            .replacen('{', &format!("{{{}", " ".repeat(doc::MAX_WIRE_BYTES)), 1);
    assert!(raw.len() < doc::frame_limit(&p, &Type::Document).unwrap());
    assert!(wire::decode(&p, &Type::Document, &raw).is_err());
    let nested =
        format!("{{\"document\":{raw},\"source\":\"text\",\"title\":\"valid\",\"items\":[]}}");
    assert!(wire::decode(&p, &Type::Record("ContentEnvelope".into()), &nested).is_err());
    let list = format!("[{raw}]");
    assert!(wire::decode(&p, &Type::List(Box::new(Type::Document)), &list).is_err());
}

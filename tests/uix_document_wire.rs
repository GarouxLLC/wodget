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
        name: "DocEnvelope".into(),
        fields: [
            ("title", Type::Text),
            ("source", Type::Text),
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

#[test]
fn ordinary_record_wire_codec_enforces_standard_limits_without_special_document_handles() {
    let p = program();
    let ty = Type::Record("DocEnvelope".into());
    let raw = json!({"title":"ordinary","source":"hello","items":[1,2]});
    let value = wire::decode(&p, &ty, &raw.to_string()).unwrap();
    let Value::Object(fields) = &value else {
        panic!("envelope")
    };
    assert!(matches!(fields["title"], Value::Text(_)));
    assert!(matches!(fields["source"], Value::Text(_)));
    let encoded = wire::encode(&p, &ty, &value).unwrap();
    let decoded = wire::decode(&p, &ty, &encoded).unwrap();
    assert_eq!(wire::encode(&p, &ty, &decoded).unwrap(), encoded);

    // Ordinary text and list limits still hold without widened document exceptions.
    let mut oversized = raw.clone();
    oversized["title"] = json!("x".repeat(4097));
    assert!(wire::decode(&p, &ty, &oversized.to_string()).is_err());
    let mut oversized_list = raw;
    oversized_list["items"] = json!(vec![0; 1001]);
    assert!(wire::decode(&p, &ty, &oversized_list.to_string()).is_err());
}

#[test]
fn frame_limit_uses_ordinary_wire_bounds_for_all_types() {
    let p = program();
    assert_eq!(doc::frame_limit(&p, &Type::Text).unwrap(), wire::MAX_BYTES);
    assert_eq!(
        doc::frame_limit(&p, &Type::Record("DocEnvelope".into())).unwrap(),
        wire::MAX_BYTES
    );
}

#[test]
fn retired_document_type_names_do_not_deserialize() {
    for name in ["\"document\"", "\"document_value\"", "\"doc_text\""] {
        assert!(
            serde_json::from_str::<Type>(name).is_err(),
            "{name} must be rejected after Pre-Stage 6 decoupling"
        );
    }
}

#[test]
fn duplicate_json_keys_and_tagged_outcomes_round_trip() {
    let mut p = program();
    p.unions.push(wodget::ast::Union {
        type_parameters: vec![],
        span: Default::default(),
        variant_spans: vec![],
        name: "DocResult".into(),
        variants: vec![
            ("Loaded".into(), Some(Type::Record("DocEnvelope".into()))),
            ("Empty".into(), None),
        ],
    });
    let envelope = json!({"title":"ok","source":"# Hi","items":[1]});
    let repeated = r#"{"title":"ok","title":"ok","source":"x","items":[]}"#;
    assert!(wire::decode(&p, &Type::Record("DocEnvelope".into()), repeated).is_err());

    let union = Type::Record("DocResult".into());
    for (ty, raw) in [
        (union.clone(), json!({"tag":"Loaded","value":envelope})),
        (
            Type::Outcome(Box::new(union)),
            json!({"tag":"Returned","value":{"tag":"Loaded","value":envelope}}),
        ),
        (
            Type::Snapshot(Box::new(Type::Record("DocEnvelope".into()))),
            json!({"tag":"Ready","value":envelope}),
        ),
        (
            Type::Snapshot(Box::new(Type::Record("DocEnvelope".into()))),
            json!({"tag":"Failed","value":{"code":"protocol","retry":"never"}}),
        ),
    ] {
        let value = wire::decode(&p, &ty, &raw.to_string()).unwrap();
        let encoded = wire::encode(&p, &ty, &value).unwrap();
        let again = wire::decode(&p, &ty, &encoded).unwrap();
        assert_eq!(wire::encode(&p, &ty, &again).unwrap(), encoded);
    }
}

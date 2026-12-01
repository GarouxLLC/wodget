use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, fs, path::Path};
use wodget::{
    ast::{self, Value},
    providers::neutral::{
        Error,
        abi::{self, Completion, Member},
        codec,
        contract::{self, Contract, Definition, Kind, Limits, Operation, Type},
        schema,
    },
    values::Scalar,
};

fn named(name: &str) -> Type {
    Type::Named { name: name.into() }
}
fn option(item: Type) -> Type {
    Type::Option {
        item: Box::new(item),
    }
}
fn list(item: Type) -> Type {
    Type::List {
        item: Box::new(item),
    }
}
fn contract() -> Contract {
    Contract {
        schema_version: 1,
        abi: "pn2".into(),
        codec: "pn_value1".into(),
        schemas: BTreeMap::from([
            (
                "Id".into(),
                Definition::Scalar {
                    scalar: Scalar::Integer {
                        bits: 64,
                        signed: false,
                    },
                },
            ),
            (
                "Money".into(),
                Definition::Scalar {
                    scalar: Scalar::Decimal {
                        precision: 38,
                        scale: 2,
                    },
                },
            ),
            (
                "Row".into(),
                Definition::Record {
                    fields: BTreeMap::from([
                        ("id".into(), named("Id")),
                        ("memo".into(), option(Type::Text)),
                    ]),
                },
            ),
            (
                "Result".into(),
                Definition::Union {
                    variants: BTreeMap::from([
                        ("absent".into(), None),
                        ("found".into(), Some(named("Row"))),
                        ("nested".into(), Some(named("Inner"))),
                    ]),
                },
            ),
            (
                "Inner".into(),
                Definition::Union {
                    variants: BTreeMap::from([("maybe".into(), Some(option(Type::Number)))]),
                },
            ),
        ]),
        operations: BTreeMap::from([(
            "read".into(),
            Operation {
                kind: Kind::Query,
                input: named("Id"),
                output: named("Result"),
                ports: vec![contract::Port {
                    id: "transport.response".into(),
                    direction: contract::Direction::Ingress,
                    family: contract::EffectFamily::Transport,
                    schema: Type::Text,
                }],
                limits: Limits::default(),
                errors: "host_failure1".into(),
                retry: "no_automatic_retry".into(),
            },
        )]),
    }
}
fn checked() -> contract::CheckedContract {
    contract::validate(contract()).unwrap()
}

#[test]
fn extended_provider_contract_preserves_large_values_and_legacy_admission() {
    let mut wire = serde_json::to_value(contract()).unwrap();
    wire["schema_version"] = json!(2);
    wire["schemas"]["Money"]["scalar"] = json!({"kind":"decimal","precision":1000,"scale":2});
    let extended = contract::parse(&wire.to_string()).expect("explicit wire value extension");
    let amount = Value::Text(format!("{}.12", "9".repeat(998)));
    let text = Value::Text("complete".repeat(1000));
    for (ty, value) in [(named("Money"), amount), (Type::Text, text.clone())] {
        let encoded = codec::encode(&extended, &ty, &value, Limits::default()).unwrap();
        let decoded = codec::decode(&extended, &ty, &encoded, Limits::default()).unwrap();
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            serde_json::to_value(decoded).unwrap()
        );
    }
    wire["schema_version"] = json!(1);
    assert!(
        contract::parse(&wire.to_string()).is_err(),
        "legacy contracts cannot acquire wider scalar semantics"
    );
    assert!(codec::encode(&checked(), &Type::Text, &text, Limits::default()).is_err());
}

#[test]
fn extended_provider_result_count_is_complete_without_legacy_item_ceiling() {
    let mut wire = serde_json::to_value(contract()).unwrap();
    wire["schema_version"] = json!(2);
    wire["operations"]["read"]["limits"] = json!({"bytes":0,"nodes":0,"depth":64,"items":0});
    let checked = contract::parse(&wire.to_string()).unwrap();
    let limits = checked.contract().operations["read"].limits;
    let values = Value::List(vec![Value::Bool(true); 100_001]);
    let ty = list(Type::Bool);
    let encoded = codec::encode(&checked, &ty, &values, limits).unwrap();
    let Value::List(decoded) = codec::decode(&checked, &ty, &encoded, limits).unwrap() else {
        panic!("list")
    };
    assert_eq!(decoded.len(), 100_001);
    wire["schema_version"] = json!(1);
    assert!(contract::parse(&wire.to_string()).is_err());
}

#[test]
fn extended_json_scalar_preserves_open_business_json_without_numeric_rounding() {
    let mut wire = serde_json::to_value(contract()).unwrap();
    wire["schema_version"] = json!(2);
    wire["schemas"]["Json"] = json!({"kind":"scalar","scalar":{"kind":"json"}});
    let checked = contract::parse(&wire.to_string()).unwrap();
    let text = " {\"number\":9007199254740993,\"nested\":[null,true,{\"__proto__\":\"data\"}]} ";
    let value = Value::Text(text.into());
    let encoded = codec::encode(&checked, &named("Json"), &value, Limits::default()).unwrap();
    assert_eq!(
        serde_json::to_value(
            codec::decode(&checked, &named("Json"), &encoded, Limits::default()).unwrap()
        )
        .unwrap(),
        serde_json::to_value(value).unwrap()
    );
    for invalid in [
        "{\"x\":1,\"x\":2}",
        "{\"x\":1,\"\\u0078\":2}",
        "[1,]",
        "NaN",
    ] {
        assert!(
            codec::encode(
                &checked,
                &named("Json"),
                &Value::Text(invalid.into()),
                Limits::default()
            )
            .is_err()
        );
    }
    wire["schema_version"] = json!(1);
    assert!(contract::parse(&wire.to_string()).is_err());
}
fn obj(values: &[(&str, Value)]) -> Value {
    Value::Object(
        values
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
fn variant(tag: &str, value: Value) -> Value {
    obj(&[("tag", Value::Text(tag.into())), ("value", value)])
}
fn roundtrip(ty: &Type, value: &Value) -> String {
    let c = checked();
    let encoded = codec::encode(&c, ty, value, Limits::default()).unwrap();
    let decoded = codec::decode(&c, ty, &encoded, Limits::default()).unwrap();
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        serde_json::to_value(&decoded).unwrap()
    );
    assert_eq!(
        encoded,
        codec::encode(&c, ty, &decoded, Limits::default()).unwrap()
    );
    encoded
}

#[test]
fn exact_values_options_patch_presence_and_nested_union_roundtrip() {
    assert_eq!(
        roundtrip(&named("Id"), &Value::Text("18446744073709551615".into())),
        r#"{"tag":"scalar","type":"Id","value":"18446744073709551615"}"#
    );
    roundtrip(
        &named("Money"),
        &Value::Text("123456789012345678901234567890123456.78".into()),
    );
    roundtrip(&Type::Text, &Value::Text("😀 e\u{301} 日本語".into()));
    roundtrip(&Type::Number, &Value::Number(1.5));
    assert_eq!(
        codec::encode(
            &checked(),
            &Type::Number,
            &Value::Number(-0.0),
            Limits::default()
        )
        .unwrap(),
        r#"{"tag":"number","value":0.0}"#
    );
    roundtrip(&option(Type::Number), &Value::Null);
    roundtrip(&option(Type::Number), &Value::Number(3.0));
    roundtrip(
        &list(option(Type::Number)),
        &Value::List(vec![Value::Null, Value::Number(1.0)]),
    );
    let row = obj(&[
        ("id", Value::Text("9007199254740993".into())),
        ("memo", Value::Null),
    ]);
    roundtrip(&named("Row"), &row);
    roundtrip(&named("Result"), &variant("found", row));
    roundtrip(&named("Result"), &variant("absent", Value::Null));
    roundtrip(
        &named("Result"),
        &variant("nested", variant("maybe", Value::Null)),
    );
    let patch = Type::Patch {
        record: "Row".into(),
    };
    assert_ne!(
        roundtrip(&patch, &obj(&[])),
        roundtrip(&patch, &obj(&[("memo", Value::Null)]))
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&roundtrip(
            &patch,
            &obj(&[("memo", Value::Null)])
        ))
        .unwrap(),
        json!({"fields":[["memo",{"tag":"option","value":null}]],"tag":"patch","type":"Row"})
    );
}

#[test]
fn value_mutations_reject_missing_unknown_duplicate_nominal_and_invalid_unicode() {
    let c = checked();
    for (ty, raw) in [
        (Type::Text, r#"{"tag":"text","value":"a","value":"b"}"#),
        (Type::Text, r#"{"tag":"text","value":"\ud800"}"#),
        (Type::Text, r#"{"tag":"text","value":"x","secret":true}"#),
        (Type::Number, r#"{"tag":"number","value":1e999}"#),
        (Type::Number, r#"{"tag":"number","value":"1"}"#),
        (option(Type::Text), r#"{"tag":"option"}"#),
        (option(Type::Text), "null"),
        (
            named("Id"),
            r#"{"tag":"scalar","type":"Money","value":"1"}"#,
        ),
        (named("Id"), r#"{"tag":"scalar","type":"Id","value":"01"}"#),
        (
            named("Id"),
            r#"{"tag":"scalar","type":"Id","value":9007199254740993}"#,
        ),
        (
            named("Result"),
            r#"{"tag":"union","type":"Result","variant":"absent"}"#,
        ),
        (
            named("Result"),
            r#"{"tag":"union","type":"Result","variant":"absent","payload":{"tag":"text","value":"x"}}"#,
        ),
        (
            named("Row"),
            r#"{"tag":"record","type":"Row","fields":[["memo",{"tag":"option","value":null}],["id",{"tag":"scalar","type":"Id","value":"1"}]]}"#,
        ),
        (
            Type::Patch {
                record: "Row".into(),
            },
            r#"{"tag":"patch","type":"Row","fields":[["memo",{"tag":"option","value":null}],["memo",{"tag":"option","value":null}]]}"#,
        ),
    ] {
        assert!(
            codec::decode(&c, &ty, raw, Limits::default()).is_err(),
            "accepted {raw}"
        );
    }
    for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert_eq!(
            codec::encode(&c, &Type::Number, &Value::Number(value), Limits::default()),
            Err(Error::Value)
        );
    }
    assert!(
        codec::encode(
            &c,
            &named("Row"),
            &obj(&[("id", Value::Text("1".into()))]),
            Limits::default()
        )
        .is_err()
    );
}

#[test]
fn contract_encoding_versions_canonical_identity_and_closed_shapes() {
    let c = checked();
    let bytes = c.canonical_bytes();
    assert_eq!(
        bytes,
        contract::parse(std::str::from_utf8(bytes).unwrap())
            .unwrap()
            .canonical_bytes()
    );
    let pretty = serde_json::to_string_pretty(c.contract()).unwrap();
    assert_eq!(c.digest(), contract::parse(&pretty).unwrap().digest());
    for (key, val, error) in [
        ("abi", json!("pn1"), Error::Version),
        ("abi", json!("pn3"), Error::Version),
        ("codec", json!("plain_json"), Error::Version),
        ("schema_version", json!(3), Error::Version),
        ("secret", json!(true), Error::Schema),
    ] {
        let mut json = serde_json::to_value(c.contract()).unwrap();
        json[key] = val;
        assert_eq!(
            contract::parse(&json.to_string()).err(),
            Some(error),
            "{key}"
        );
    }
    assert!(pretty.contains("\"abi\": \"pn2\""));
    assert_eq!(
        contract::parse(&pretty.replacen(
            "\"abi\": \"pn2\"",
            "\"abi\": \"pn2\", \"abi\": \"pn2\"",
            1
        ))
        .err(),
        Some(Error::Encoding)
    );
    let mut different = contract();
    different.schemas.insert(
        "Id".into(),
        Definition::Scalar {
            scalar: Scalar::Integer {
                bits: 32,
                signed: false,
            },
        },
    );
    assert_ne!(c.digest(), contract::validate(different).unwrap().digest());
    let mut different = contract();
    let duplicate = different.operations["read"].ports[0].clone();
    different
        .operations
        .get_mut("read")
        .unwrap()
        .ports
        .push(duplicate);
    assert!(contract::validate(different).is_err());
}

/// S11: `pn2` supersedes `pn1`. A `pn1` contract is a version error, decided
/// before its members are read, so it is the same error with and without the
/// removed port `classification`. A `pn2` contract that carries the member is
/// a schema error: it is not a member of a `pn2` port.
#[test]
fn pn1_contract_is_a_version_error_and_pn2_port_has_no_classification() {
    assert_eq!(contract::ABI, "pn2");
    let current = serde_json::to_value(checked().contract()).unwrap();
    assert_eq!(current["abi"], "pn2");
    let port = &current["operations"]["read"]["ports"][0];
    let mut members = port.as_object().unwrap().keys().collect::<Vec<_>>();
    members.sort();
    assert_eq!(members, ["direction", "family", "id", "schema"]);
    for label in ["public", "private"] {
        let mut labelled = current.clone();
        labelled["operations"]["read"]["ports"][0]["classification"] = json!(label);
        assert_eq!(
            contract::parse(&labelled.to_string()).err(),
            Some(Error::Schema),
            "pn2 {label}"
        );
        labelled["abi"] = json!("pn1");
        assert_eq!(
            contract::parse(&labelled.to_string()).err(),
            Some(Error::Version),
            "pn1 {label}"
        );
    }
    let mut old = current.clone();
    old["abi"] = json!("pn1");
    assert_eq!(
        contract::parse(&old.to_string()).err(),
        Some(Error::Version)
    );
    let mut typed = contract();
    typed.abi = "pn1".into();
    assert_eq!(contract::validate(typed).err(), Some(Error::Version));
}

#[test]
fn unsupported_handles_nested_options_and_recursive_schemas_reject() {
    for ty in [
        ast::Type::Document,
        ast::Type::DocumentValue,
        ast::Type::DocText,
        ast::Type::Null,
        ast::Type::Never,
        ast::Type::Option(Box::new(ast::Type::Option(Box::new(ast::Type::Text)))),
    ] {
        assert!(Type::from_language(&ty).is_err());
    }
    for ty in [
        Type::Text,
        option(named("Id")),
        list(named("Row")),
        Type::Patch {
            record: "Row".into(),
        },
    ] {
        assert_eq!(Type::from_language(&ty.to_language()).unwrap(), ty);
    }
    for invalid in [
        option(option(Type::Text)),
        list(option(option(Type::Text))),
        named("Missing"),
    ] {
        let mut c = contract();
        c.schemas.insert(
            "Hidden".into(),
            Definition::Record {
                fields: BTreeMap::from([("bad".into(), invalid)]),
            },
        );
        assert!(contract::validate(c).is_err());
    }
    let mut c = contract();
    c.schemas.insert(
        "Cycle".into(),
        Definition::Record {
            fields: BTreeMap::from([("self".into(), named("Cycle"))]),
        },
    );
    assert!(contract::validate(c).is_err());
}

#[test]
fn limits_bound_metadata_payload_depth_and_wire_work_independently() {
    let c = checked();
    let ty = list(Type::Bool);
    let value = Value::List(vec![Value::Bool(true); 10]);
    let encoded = codec::encode(&c, &ty, &value, Limits::default()).unwrap();
    for limits in [
        Limits {
            bytes: 16,
            ..Limits::default()
        },
        Limits {
            nodes: 5,
            ..Limits::default()
        },
        Limits {
            items: 5,
            ..Limits::default()
        },
    ] {
        assert!(codec::encode(&c, &ty, &value, limits).is_err());
        assert!(codec::decode(&c, &ty, &encoded, limits).is_err());
    }
    let mut nested = Type::Bool;
    for _ in 0..66 {
        nested = list(nested);
    }
    let mut bad = contract();
    bad.operations.get_mut("read").unwrap().input = nested;
    assert!(contract::validate(bad).is_err());
    let deep = format!("{}true{}", "[".repeat(300), "]".repeat(300));
    assert!(codec::decode(&c, &Type::Bool, &deep, Limits::default()).is_err());
    // The oversized document is a valid one with insignificant whitespace
    // added before its closing brace: at the limit it parses to the same
    // contract, and one byte over it is a budget error.
    let valid = serde_json::to_string(&contract()).unwrap();
    let digest = contract::parse(&valid).unwrap().digest();
    let padded = |length: usize| {
        let body = valid.strip_suffix('}').unwrap();
        format!("{body}{}}}", " ".repeat(length - valid.len()))
    };
    let at_limit = padded(contract::MAX_CONTRACT_BYTES);
    assert_eq!(at_limit.len(), contract::MAX_CONTRACT_BYTES);
    assert_eq!(contract::parse(&at_limit).unwrap().digest(), digest);
    let too_many = padded(contract::MAX_CONTRACT_BYTES + 1);
    assert_eq!(too_many.len(), contract::MAX_CONTRACT_BYTES + 1);
    assert!(matches!(contract::parse(&too_many), Err(Error::Budget)));
}

#[test]
fn repeated_schema_references_are_memoized_and_depth_is_not_bypassed_by_cache() {
    let mut c = contract();
    for i in 0..24 {
        c.schemas.insert(
            format!("Layer{i:02}"),
            Definition::Record {
                fields: (0..8)
                    .map(|j| {
                        (
                            format!("f{j}"),
                            if i == 0 {
                                Type::Text
                            } else {
                                named(&format!("Layer{:02}", i - 1))
                            },
                        )
                    })
                    .collect(),
            },
        );
    }
    let c = contract::validate(c).unwrap();
    assert!(c.schema_work() < 600, "{} visits", c.schema_work());
    let mut bad = c.contract().clone();
    let mut deep = named("Layer23");
    for _ in 0..45 {
        deep = list(deep);
    }
    bad.operations.get_mut("read").unwrap().input = deep;
    assert!(matches!(contract::validate(bad), Err(Error::Budget)));
}

#[test]
fn metadata_collection_limits_roundtrip_above_declaration_count() {
    let mut c = contract();
    c.schemas.clear();
    let op = c.operations.get_mut("read").unwrap();
    op.input = Type::Bool;
    op.output = Type::Bool;
    op.ports = (0..=contract::MAX_DECLARATIONS)
        .map(|i| contract::Port {
            id: format!("p{i}"),
            direction: contract::Direction::Ingress,
            family: contract::EffectFamily::Completion,
            schema: Type::Bool,
        })
        .collect();
    let c = contract::validate(c).unwrap();
    assert!(c.canonical_bytes().len() < contract::MAX_CONTRACT_BYTES);
    assert_eq!(
        c.canonical_bytes(),
        contract::parse(std::str::from_utf8(c.canonical_bytes()).unwrap())
            .unwrap()
            .canonical_bytes()
    );
}

#[test]
fn unit_variants_and_scalar_enum_entries_consume_metadata_work() {
    let mut c = contract();
    let before = contract::validate(c.clone()).unwrap().schema_work();
    c.schemas.insert(
        "Units".into(),
        Definition::Union {
            variants: (0..1000).map(|i| (format!("v{i}"), None)).collect(),
        },
    );
    c.schemas.insert(
        "Enum".into(),
        Definition::Scalar {
            scalar: Scalar::Enum {
                values: vec!["first".into(), "second".into()],
            },
        },
    );
    assert_eq!(contract::validate(c).unwrap().schema_work() - before, 1004);
}

#[test]
fn abi_method_sets_failure_codes_and_terminal_forms_are_closed() {
    assert!(
        abi::factory(&[Member {
            name: "create",
            callable: true
        }])
        .is_ok()
    );
    assert!(
        abi::factory(&[Member {
            name: "create",
            callable: false
        }])
        .is_err()
    );
    for kind in [Kind::Query, Kind::Mutation, Kind::Stream] {
        let name = if kind == Kind::Stream {
            "subscribe"
        } else {
            "invoke"
        };
        assert!(
            abi::instance(
                kind,
                &[
                    Member {
                        name,
                        callable: true
                    },
                    Member {
                        name: "dispose",
                        callable: true
                    }
                ]
            )
            .is_ok()
        );
        assert!(
            abi::instance(
                kind,
                &[
                    Member {
                        name,
                        callable: true
                    },
                    Member {
                        name: "dispose",
                        callable: false
                    }
                ]
            )
            .is_err()
        );
        assert!(
            abi::instance(
                kind,
                &[
                    Member {
                        name,
                        callable: true
                    },
                    Member {
                        name: "extra",
                        callable: true
                    }
                ]
            )
            .is_err()
        );
        assert!(
            abi::instance(
                kind,
                &[
                    Member {
                        name,
                        callable: true
                    },
                    Member {
                        name,
                        callable: true
                    }
                ]
            )
            .is_err()
        );
        assert!(
            abi::instance(
                kind,
                &[
                    Member {
                        name: "invoke",
                        callable: true
                    },
                    Member {
                        name: "subscribe",
                        callable: true
                    },
                    Member {
                        name: "dispose",
                        callable: true
                    }
                ]
            )
            .is_err()
        );
        for raw in [
            r#"{"tag":"failed","code":"cancelled"}"#,
            r#"{"tag":"failed","code":"unavailable","refused":true}"#,
            r#"{"tag":"failed","code":"protocol","retry":"safe"}"#,
            r#"{"tag":"end","value":null}"#,
        ] {
            assert!(
                abi::completion(&checked(), kind, &Type::Text, raw, Limits::default()).is_err()
            );
        }
        for code in wodget::boundary::model::FailureCode::ALL {
            let raw = json!({"tag":"failed","code":code}).to_string();
            assert!(
                matches!(abi::completion(&checked(),kind,&Type::Text,&raw,Limits::default()).unwrap(),Completion::Failed(c) if c==*code)
            );
        }
    }
    assert!(
        matches!(abi::completion(&checked(),Kind::Query,&Type::Text,r#"{"tag":"ok","value":{"tag":"text","value":"😀"}}"#,Limits::default()).unwrap(),Completion::Ok(Value::Text(v)) if v=="😀")
    );
    assert!(
        abi::completion(
            &checked(),
            Kind::Stream,
            &Type::Text,
            r#"{"tag":"ok","value":{"tag":"text","value":"x"}}"#,
            Limits::default()
        )
        .is_err()
    );
    assert!(
        abi::completion(
            &checked(),
            Kind::Query,
            &Type::Text,
            r#"{"tag":"end"}"#,
            Limits::default()
        )
        .is_err()
    );
    assert!(matches!(
        abi::completion(
            &checked(),
            Kind::Stream,
            &Type::Text,
            r#"{"tag":"end"}"#,
            Limits::default()
        )
        .unwrap(),
        Completion::End
    ));
}

#[test]
fn transport_offers_are_bounded_byte_data_not_authority() {
    let good = abi::TransportOffer {
        status: 200,
        headers: BTreeMap::from([("content-type".into(), "application/octet-stream".into())]),
        body: vec![0, 255, 128],
    };
    good.validate(1024).unwrap();
    assert!(good.validate(3).is_err());
    for status in [0, 99, 600] {
        let mut bad = good.clone();
        bad.status = status;
        assert!(bad.validate(1024).is_err());
    }
    for (name, value) in [
        ("Set-Cookie", "a"),
        ("a\nb", "x"),
        ("x", "secret\r\nheader"),
    ] {
        let mut bad = good.clone();
        bad.headers.insert(name.into(), value.into());
        assert!(bad.validate(1024).is_err());
    }
    let mut raw = serde_json::to_value(&good).unwrap();
    raw["refused"] = json!(true);
    assert!(serde_json::from_value::<abi::TransportOffer>(raw).is_err());
}

#[test]
fn published_schema_goldens_are_current() {
    for (name, value) in schemas() {
        let path = Path::new("fixtures/provider-neutral").join(name);
        let actual: Json = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(actual, value, "stale {name}");
    }
    // Cross-check representative serialized types against the published enum sets.
    let s = schema::contract();
    assert_eq!(s["properties"]["abi"]["const"], json!(contract::ABI));
    let a = schema::abi();
    // S15, S16: the published ids name the label-free revisions.
    for (value, id) in [
        (&s, "urn:interface:provider-neutral:contract:3"),
        (&a, "urn:interface:provider-neutral:pn2:2"),
        (
            &schema::host_plan(),
            "urn:interface:provider-neutral:host-plan:3",
        ),
        (&schema::build(), "urn:interface:provider-neutral:build:3"),
        (
            &schema::admission(),
            "urn:interface:provider-neutral:admission:3",
        ),
        (
            &schema::value(),
            "urn:interface:provider-neutral:pn_value1:2",
        ),
        (
            &schema::session_snapshot(),
            "urn:interface:provider-neutral:session-snapshot:1",
        ),
    ] {
        assert_eq!(value["$id"], id);
        let text = value.to_string();
        for removed in [
            "classification",
            "response_classification",
            "disclosures",
            "\"accepts\"",
            "\"returns\"",
            "flow_analysis",
            "\"clearance\"",
        ] {
            assert!(!text.contains(removed), "{id} {removed}");
        }
    }
    assert!(!Path::new("fixtures/provider-neutral/pn1.schema.json").exists());
    assert_eq!(
        a["$defs"]["failure"]["properties"]["code"]["enum"],
        json!(wodget::boundary::model::FailureCode::ALL)
    );
}
fn schemas() -> [(&'static str, Json); 7] {
    [
        ("contract.schema.json", schema::contract()),
        ("pn_value1.schema.json", schema::value()),
        ("pn2.schema.json", schema::abi()),
        ("host-plan.schema.json", schema::host_plan()),
        ("session-snapshot.schema.json", schema::session_snapshot()),
        ("build.schema.json", schema::build()),
        ("admission.schema.json", schema::admission()),
    ]
}
#[test]
#[ignore = "explicit schema publication; ordinary checks never rewrite goldens"]
fn publish_schemas() {
    for (name, value) in schemas() {
        fs::write(
            Path::new("fixtures/provider-neutral").join(name),
            format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
        )
        .unwrap();
    }
}

#[test]
fn scaled_application_headroom() {
    // Metadata for 100 actors with 100 distinct operations each, separate from
    // a 100,000-row list payload. No production performance claim or timer gate.
    let start = std::time::Instant::now();
    let mut c = contract();
    let template = c.operations["read"].clone();
    c.operations.clear();
    for actor in 0..100 {
        for operation in 0..100 {
            c.operations
                .insert(format!("actor{actor}.op{operation}"), template.clone());
        }
    }
    let c = contract::validate(c).unwrap();
    let bytes = c.canonical_bytes();
    let c = contract::parse(std::str::from_utf8(bytes).unwrap()).unwrap();
    let metadata_time = start.elapsed();
    assert!(c.schema_work() < contract::MAX_SCHEMA_WORK / 10);
    assert!(bytes.len() < contract::MAX_CONTRACT_BYTES / 4);
    let start = std::time::Instant::now();
    let row = obj(&[
        ("id", Value::Text("9007199254740993".into())),
        ("memo", Value::Text("synthetic row".into())),
    ]);
    let values = Value::List(vec![row; 100_000]);
    let ty = list(named("Row"));
    let encoded = codec::encode(&c, &ty, &values, Limits::default()).unwrap();
    let decoded = codec::decode(&c, &ty, &encoded, Limits::default()).unwrap();
    assert!(matches!(decoded,Value::List(v) if v.len()==100_000));
    assert!(encoded.len() < Limits::default().bytes / 2);
    eprintln!(
        "PN02 headroom: 100 actors x 100 operations, {} metadata bytes, {} graph visits in {:?}; 100000 rows, {} wire bytes in {:?}",
        bytes.len(),
        c.schema_work(),
        metadata_time,
        encoded.len(),
        start.elapsed()
    );
}
#[test]
fn host_plan_digest_uses_sorted_canonical_members_under_feature_unification() {
    use sha2::{Digest, Sha256};
    use wodget::providers::neutral::plans;
    let checked = plans::parse(r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#).unwrap();
    let canonical = br#"{"audience":"current_invocation","destination":"host:invocation","family":"invocation","schema_version":1}"#;
    assert_eq!(checked.canonical_bytes(), canonical);
    assert_eq!(checked.digest(), format!("{:x}", Sha256::digest(canonical)));
}

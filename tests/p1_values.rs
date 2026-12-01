#[path = "support/p1_values.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    ast::{Type, Value},
    compile,
    flow_contract::vocabulary::DependencyKind,
    parser,
    values::{Scalar, collections, wire},
    web::profile::Profile,
};

#[test]
fn scalar_constraints_and_exact_arithmetic() {
    for case in fixture::cases() {
        let scalar: Scalar = serde_json::from_value(case["scalar"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(scalar.normalize(case["input"].as_str().unwrap())).unwrap(),
            case["expected"],
            "{case}"
        );
    }
    let money = Scalar::Decimal {
        precision: 18,
        scale: 2,
    };
    assert_eq!(
        money.add("9007199254740993.00", "0.01"),
        Some("9007199254740993.01".into())
    );
    assert_eq!(money.add("9999999999999999.99", "0.01"), None);
    assert_eq!(money.add("-0.01", "0.01"), Some("0.00".into()));
    let large = Scalar::Decimal {
        precision: 38,
        scale: 1,
    };
    assert_eq!(
        large.add(
            "-8507059173023461586584365185794205286.4",
            "-8507059173023461586584365185794205286.4"
        ),
        None
    );
    assert!(
        !Scalar::Decimal {
            precision: 1001,
            scale: 2
        }
        .valid()
    );
    assert!(
        !Scalar::Integer {
            bits: 65,
            signed: false
        }
        .valid()
    );
}
#[test]
fn wire_roundtrips_exact_tokens_and_rejects_malformed_or_oversized_input() {
    let p = parser::parse(fixture::SOURCE).unwrap();
    let count = Type::Record("Count".into());
    let v = wire::decode(&p, &count, "9007199254740993").unwrap();
    assert!(matches!(&v,Value::Text(s)if s=="9007199254740993"));
    assert_eq!(wire::encode(&p, &count, &v).unwrap(), "9007199254740993");
    for bad in [
        "\"9007199254740993\"",
        "1e3",
        "1.0",
        "01",
        "9223372036854775808",
        "{}",
    ] {
        assert!(wire::decode(&p, &count, bad).is_err(), "{bad}");
    }
    let input = Type::Record("PageInput".into());
    for bad in [
        "{\"page_size\":1,\"page_size\":2}",
        "{\"page_size\":1,\"extra\":0}",
        "{}",
        "{\"page_size\":\"1\"}",
    ] {
        assert!(wire::decode(&p, &input, bad).is_err(), "{bad}");
    }
    assert!(wire::decode(&p, &Type::Text, "\"\\ud800\"").is_err());
    assert!(wire::decode(&p, &Type::Text, &format!("\"{}\"", "a".repeat(2_000_000))).is_err());
    assert!(
        wire::decode(
            &p,
            &Type::List(Box::new(Type::Number)),
            &format!("[{}]", vec!["0"; 1001].join(","))
        )
        .is_err()
    );
    assert!(
        wire::decode(
            &p,
            &Type::Number,
            &format!("{}0{}", "[".repeat(33), "]".repeat(33))
        )
        .is_err()
    );
}
#[test]
fn fixture_responses_use_pinned_operation_shapes() {
    let p = parser::parse(fixture::SOURCE).unwrap();
    for (path, query, name) in [
        ("/api/companies", "page_size=50", "CompanyPage"),
        ("/api/opportunities-pipeline", "", "Pipeline"),
    ] {
        let raw = wodget::providers::wire_fixture::respond(path, query).unwrap();
        let t = Type::Record(name.into());
        let v = wire::decode(&p, &t, &raw).unwrap();
        wire::decode(&p, &t, &wire::encode(&p, &t, &v).unwrap()).unwrap();
    }
    assert_eq!(
        wodget::providers::wire_fixture::respond("/api/companies", "page_size=201"),
        Err(400)
    );
    assert_eq!(
        wodget::providers::wire_fixture::respond("/api/companies", "page_size=1&page_size=2"),
        Err(400)
    );
    for binding in fixture::policy().providers.values() {
        let cfg = binding.configuration.as_ref().unwrap();
        assert!(cfg["operation_id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(cfg["method"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(!binding.path.is_empty());
    }
}
#[test]
fn collection_semantics_preserve_order_ties_and_work_bounds() {
    let p = parser::parse(fixture::SOURCE).unwrap();
    let items: Vec<_> = [0., 1., 2., 3.].into_iter().map(Value::Number).collect();
    let keys: Vec<_> = [2., 1., 1., 2.].into_iter().map(Value::Number).collect();
    let run = |mode| {
        serde_json::to_value(collections::project(&p, mode, &items, &keys, &Type::Number).unwrap())
            .unwrap()
    };
    assert_eq!(run("sort_by"), json!([1.0, 2.0, 0.0, 3.0]));
    assert_eq!(run("sort_desc_by"), json!([0.0, 3.0, 1.0, 2.0]));
    assert_eq!(run("distinct_by"), json!([0.0, 1.0]));
    let keys = vec![Value::Text("x".repeat(30000)); 2];
    assert!(
        collections::project(
            &p,
            "sort_by",
            &items[..2],
            &keys,
            &Type::Record("NoteBody".into())
        )
        .is_err()
    );
    let keys = vec![Value::Text("😀".into()), Value::Text("\u{e000}".into())];
    assert_eq!(
        serde_json::to_value(
            collections::project(&p, "sort_by", &items[..2], &keys, &Type::Text).unwrap()
        )
        .unwrap(),
        json!([1.0, 0.0])
    );
}

#[test]
fn canonical_keys_wire_emission_and_optional_byte_budgets_agree() {
    let mut p = parser::parse(fixture::SOURCE).unwrap();
    p.scalars.insert(
        "TestBody".into(),
        Scalar::Text {
            max_utf8_bytes: 400_000,
            max_utf16_units: None,
        },
    );
    let t = Type::List(Box::new(Type::Option(Box::new(Type::Record(
        "TestBody".into(),
    )))));
    let notes = Value::List(vec![Value::Text("a".repeat(400_000)); 3]);
    let raw = wire::encode(&p, &t, &notes).unwrap();
    assert!(wire::decode(&p, &t, &raw).is_ok());
    for (name, raw, expected) in [
        ("Count", "-0", "0"),
        (
            "Id",
            "ABCDEFAB-1234-ABCD-9876-ABCDEFABCDEF",
            "abcdefab-1234-abcd-9876-abcdefabcdef",
        ),
        (
            "Moment",
            "2026-01-02T02:00:00+02:00",
            "2026-01-02T00:00:00.000Z",
        ),
    ] {
        let encoded =
            wire::encode(&p, &Type::Record(name.into()), &Value::Text(raw.into())).unwrap();
        assert_eq!(
            encoded,
            if name == "Count" {
                expected.into()
            } else {
                serde_json::to_string(expected).unwrap()
            }
        );
    }
    let items = [Value::Number(0.), Value::Number(1.)];
    for (name, keys, mode, expected) in [
        (
            "Moment",
            ["2026-01-02T02:00:00+02:00", "2026-01-02T01:00:00Z"],
            "sort_by",
            json!([0., 1.]),
        ),
        (
            "Id",
            [
                "ABCDEFAB-1234-ABCD-9876-ABCDEFABCDEF",
                "abcdefab-1234-abcd-9876-abcdefabcdef",
            ],
            "distinct_by",
            json!([0.]),
        ),
    ] {
        let keys = keys.map(|s| Value::Text(s.into()));
        assert_eq!(
            serde_json::to_value(
                collections::project(&p, mode, &items, &keys, &Type::Record(name.into())).unwrap()
            )
            .unwrap(),
            expected
        );
    }
}
#[test]
fn aliases_policy_modules_and_component_types_stay_checked() {
    compile(fixture::SOURCE, &fixture::policy()).unwrap();
    let bad_event = fixture::SOURCE
        .replace(
            "action touched()",
            "action event_capture(value:text){} action touched()",
        )
        .replace(
            "on:input={touched()}",
            "on:input={event_capture(event.value)}",
        );
    assert_eq!(
        compile(&bad_event, &fixture::policy()).err().unwrap().code,
        "DOM_EVENT"
    );
    let mut policy = fixture::policy();
    policy.scalars.insert(
        "Money".into(),
        Scalar::Decimal {
            precision: 19,
            scale: 2,
        },
    );
    assert_eq!(
        compile(fixture::SOURCE, &policy).err().unwrap().code,
        "SCHEMA_AUTHORITY"
    );
    let mut policy = fixture::policy();
    policy
        .providers
        .get_mut("companies")
        .unwrap()
        .configuration
        .as_mut()
        .unwrap()["parameters"] = json!([]);
    assert_eq!(
        compile(fixture::SOURCE, &policy).err().unwrap().code,
        "WIRE_BINDING"
    );
    assert!(
        compile(
            &fixture::SOURCE.replace("state zero:Money=\"0.00\"", "state zero:Money=0.00"),
            &fixture::policy()
        )
        .is_err()
    );
    assert!(
        compile(
            &fixture::SOURCE.replace("value={value_or(amount,zero)}", "value={raw}"),
            &fixture::policy()
        )
        .is_err()
    );
    let sources=std::collections::BTreeMap::from([("main.ifc".into(),"app \"Modules\" {import {Money as Amount, parse} from \"./money.ifc\";layout workspace;actor main {state zero:Amount=\"0.00\";derive value:Amount=value_or(parse(\"1.25\"),zero);view{<p>{value}</p>}}}".into()),("money.ifc".into(),"module { export type Money=decimal {precision:18;scale:2;};export fn parse(s:text)->option<Money>=Money(s);}".into())]);
    let linked = wodget::modules::link("main.ifc", &sources).unwrap();
    let p:wodget::check::Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    linked.check(&p).unwrap();
}
#[test]
fn parse_and_collection_keys_of_what_is_typed_control_what_is_published() {
    let policy:wodget::check::Policy=serde_json::from_value(json!({"schema_version":3,"data":{"shared":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"shared","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}})).unwrap();
    let program = |expr: &str| {
        format!(
            "app \"Typed\" {{layout workspace;type Money=decimal {{precision:18;scale:2;}};data shared {{value:number=0;}}capability publish writes shared.value;actor main {{uses publish;state secret:text=\"1.00\";action send(){{invoke publish({expr});}}view{{<input type=\"text\" input=\"secret\" bind:value={{secret}}><button on:click={{send()}}>Send</button>}}}}}}"
        )
    };
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("published", "publish", json!([])),
        ],
        &[("secret_is_not_published", "secret", "published")],
    );
    for expr in [
        "length(distinct_by([1,2],n=>secret))",
        "length(sort_by([1,2],n=>secret))",
        "if has_value(Money(secret)) then 1 else 2",
    ] {
        let source = program(expr);
        compile(&source, &policy).unwrap();
        let report = flow_contract::violated(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &contract,
        );
        assert_eq!(
            report.rules[0].dependency,
            Some(DependencyKind::Control),
            "{expr}"
        );
    }
    // Counter-cases: the same input named and bound, and keys and a parse that
    // do not read it.
    for expr in [
        "length(distinct_by([1,2],n=>n))",
        "length(sort_by([1,2],n=>n))",
        "if has_value(Money(\"1.00\")) then 1 else 2",
    ] {
        let source = program(expr);
        compile(&source, &policy).unwrap();
        flow_contract::passed(
            &parser::parse(&source).unwrap(),
            &policy,
            Profile::Legacy,
            &contract,
        );
    }
}

#[test]
fn wire_admission_is_closed_and_repeated_schema_references_are_bounded() {
    let base = fixture::policy();
    for (key, value) in [
        ("method", json!("POST")),
        ("request_bytes", json!(8193)),
        ("response_bytes", json!(2_000_001)),
        ("unexpected", json!(true)),
        (
            "parameters",
            json!([{"field":"page_size","location":"path","name":"id"}]),
        ),
    ] {
        let mut policy = fixture::policy();
        policy
            .providers
            .get_mut("companies")
            .unwrap()
            .configuration
            .as_mut()
            .unwrap()[key] = value;
        assert_eq!(
            compile(fixture::SOURCE, &policy).err().unwrap().code,
            "WIRE_BINDING"
        );
    }
    for name in ["compare", "sort_by", "checked_add", "trim"] {
        assert!(
            compile(
                &fixture::SOURCE.replace("type Money", &format!("type {name}")),
                &base
            )
            .is_err()
        );
    }
    let mut source = fixture::SOURCE.to_string();
    let mut policy = base;
    // Sixteen named levels with four repeated edges per level: admission must
    // visit declarations/edges once rather than expand 4^15 record occurrences.
    let mut records = String::from("record Level0 {a:text;}");
    policy.records.insert(
        "Level0".into(),
        std::collections::BTreeMap::from([("a".into(), Type::Text)]),
    );
    for level in 1..16 {
        let prev = format!("Level{}", level - 1);
        records.push_str(&format!(
            "record Level{level} {{a:{prev};b:{prev};c:{prev};d:{prev};}}"
        ));
        policy.records.insert(
            format!("Level{level}"),
            ["a", "b", "c", "d"]
                .into_iter()
                .map(|n| (n.into(), Type::Record(prev.clone())))
                .collect(),
        );
    }
    source = source.replace("layout workspace;", &format!("layout workspace;{records}"));
    // Use a separate operation so the example's typed view stays unchanged.
    source = source.replace(
        "layout workspace;",
        "layout workspace; capability repeated query(Empty)->Level15;",
    );
    let mut operation = fixture::policy().operations.remove("pipeline").unwrap();
    operation.output = Type::Record("Level15".into());
    policy.operations.insert("repeated".into(), operation);
    // Binding identity is policy-owned and can share the same read plan.
    compile(&source, &policy).unwrap();
    let p = parser::parse(fixture::SOURCE).unwrap();
    let large = Value::List(vec![Value::Text("x".repeat(400_000)); 6]);
    assert!(
        wire::encode(
            &p,
            &Type::List(Box::new(Type::Record("NoteBody".into()))),
            &large
        )
        .is_err()
    );
}

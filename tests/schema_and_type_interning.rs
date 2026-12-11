use std::collections::BTreeMap;
use wodget::{check::Policy, modules, web};

#[test]
fn unreachable_imported_schemas_are_pruned_from_runtime_config() {
    let library = r#"
module {
  export type UsedTag = text { max_utf8_bytes: 32; };
  export type UnusedScalar = text { max_utf8_bytes: 64; };
  export record NestedLeaf { tag: UsedTag; }
  export record UsedRecord { leaf: NestedLeaf; }
  export record UnusedLibraryRecord { label: text; count: number; }
  export union UnusedLibraryUnion { Alpha; Beta(text); }
}
"#;
    let app = r#"
app "Schema pruning" {
  import { UsedRecord, UnusedLibraryRecord, UnusedLibraryUnion, UnusedScalar } from "./lib.wodget";
  layout workspace;
  record LocalAppRecord { id: text; }
  actor main {
    state item: UsedRecord = { leaf: { tag: "ready" } };
    view {
      <p>{item.leaf.tag}</p>
    }
  }
}
"#;
    let linked = modules::link(
        "app.wodget",
        &BTreeMap::from([
            ("app.wodget".into(), app.into()),
            ("lib.wodget".into(), library.into()),
        ]),
    )
    .unwrap();
    let policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let checked = linked.check(&policy).unwrap();
    // Compile-time linked program still retains all declared schemas.
    assert!(
        linked
            .program
            .records
            .iter()
            .any(|r| r.name == "M$lib.wodget::UnusedLibraryRecord")
    );

    let js = web::emit(&checked).files.remove("app.js").unwrap();
    let config_raw = js
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let config: serde_json::Value = serde_json::from_str(config_raw).unwrap();

    // Entry-app schemas and reachable imported schemas (including transitive field types) remain.
    assert!(config["records"].get("LocalAppRecord").is_some());
    assert!(config["records"].get("M$lib.wodget::UsedRecord").is_some());
    assert!(config["records"].get("M$lib.wodget::NestedLeaf").is_some());
    assert!(config["scalars"].get("M$lib.wodget::UsedTag").is_some());

    // Unreachable imported schemas are omitted from runtime config.
    assert!(
        config["records"]
            .get("M$lib.wodget::UnusedLibraryRecord")
            .is_none()
    );
    assert!(
        config["unions"]
            .get("M$lib.wodget::UnusedLibraryUnion")
            .is_none()
    );
    assert!(
        config["scalars"]
            .get("M$lib.wodget::UnusedScalar")
            .is_none()
    );
}

#[test]
fn repeated_structured_type_descriptors_are_interned_per_actor() {
    let source = r#"
app "Type interning" {
  layout workspace;
  type ShortName = text { max_utf8_bytes: 64; };
  actor main {
    state a: ShortName = " Alice ";
    state b: ShortName = " Bob ";
    state c: ShortName = " Carol ";
    derive trimmed_a: ShortName = trim(a);
    derive trimmed_b: ShortName = lower_ascii(b);
    derive trimmed_c: ShortName = upper_ascii(c);
    view {
      <p>{trimmed_a}{trimmed_b}{trimmed_c}</p>
    }
  }
}
"#;
    let policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let program = wodget::parser::parse(source).unwrap();
    let checked = wodget::check::check(&program, &policy).unwrap();
    let js = web::emit(&checked).files.remove("app.js").unwrap();
    let config_raw = js
        .split_once("const program = ")
        .unwrap()
        .1
        .split_once(";\n")
        .unwrap()
        .0;
    let config: serde_json::Value = serde_json::from_str(config_raw).unwrap();
    let actor_code = config["actors"][0]["code"].as_str().unwrap();

    assert!(
        actor_code.contains("const $t=harden([{\"record\":\"ShortName\"}]);"),
        "expected frozen interned type table in actor code: {actor_code}"
    );
    assert_eq!(
        actor_code.matches("{\"record\":\"ShortName\"}").count(),
        1,
        "structured type descriptor should be serialized once in actor code"
    );
    assert_eq!(
        actor_code.matches("$t[0]").count(),
        3,
        "all three built-in calls should reference $t[0]"
    );
}

#[test]
fn single_emitted_structured_type_inside_pure_builtin_does_not_create_t_table() {
    let policy = Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let single_source = r#"
app "Single pure type" {
  layout workspace;
  actor main {
    state names: list<text> = ["Alice"];
    view {
      <p>{text(has_value(item_at(names, 0)))}</p>
    }
  }
}
"#;
    let p_single = wodget::parser::parse(single_source).unwrap();
    let checked_single =
        wodget::check::check_profile(&p_single, &policy, web::profile::Profile::Uix1).unwrap();
    let js_single = web::emit(&checked_single).files.remove("app.js").unwrap();
    let cfg_single: serde_json::Value = serde_json::from_str(
        js_single
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0,
    )
    .unwrap();
    let single_actor = cfg_single["actors"][0]["code"].as_str().unwrap();
    assert!(
        !single_actor.contains("const $t="),
        "a single emitted structured type inside text(has_value(item_at(...))) must not create $t: {single_actor}"
    );
    assert_eq!(
        single_actor.matches("{\"option\":\"text\"}").count(),
        1,
        "structured option descriptor should appear once inline"
    );

    let twice_source = r#"
app "Repeated pure type" {
  layout workspace;
  actor main {
    state names: list<text> = ["Alice", "Bob"];
    view {
      <p>{text(has_value(item_at(names, 0))) + text(has_value(item_at(names, 1)))}</p>
    }
  }
}
"#;
    let p_twice = wodget::parser::parse(twice_source).unwrap();
    let checked_twice =
        wodget::check::check_profile(&p_twice, &policy, web::profile::Profile::Uix1).unwrap();
    let js_twice = web::emit(&checked_twice).files.remove("app.js").unwrap();
    let cfg_twice: serde_json::Value = serde_json::from_str(
        js_twice
            .split_once("const program = ")
            .unwrap()
            .1
            .split_once(";\n")
            .unwrap()
            .0,
    )
    .unwrap();
    let twice_actor = cfg_twice["actors"][0]["code"].as_str().unwrap();
    assert!(
        twice_actor.contains("const $t=harden([{\"option\":\"text\"}]);"),
        "genuinely repeated structured type must still intern into $t: {twice_actor}"
    );
    assert_eq!(twice_actor.matches("$t[0]").count(), 2);
}

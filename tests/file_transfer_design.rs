//! Pre-R1 compatibility and syntax trials. No test grants file access.
use wodget::{check, parser, web::profile::Profile};

#[test]
fn local_file_and_grant_names_are_still_application_types() {
    let source = r#"
    app "Existing names" {
      layout workspace;
      record file_ref { name:text; }
      record file { name:text; }
      record upload_grant { title:text; }
      record local<T:Value> { item:T; }
      actor main {
        state rows:list<local<file_ref>>=[];
        state files:list<local<file>>=[];
        state ticket:option<upload_grant>=null;
        view { <p>{length(rows)+length(files)}</p> }
      }
    }"#;
    let program = parser::parse(source).unwrap();
    let policy = check::Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    ).unwrap();
    check::check_profile(&program, &policy, Profile::Uix1).unwrap();
}

#[test]
fn minimal_upload_and_domain_example_are_separate_source_contracts() {
    let draft = include_str!("../docs/t1-upload.wodget.txt");
    let attachment = include_str!("../docs/t1-attachment.wodget.txt");
    for source in [draft, attachment] {
        let formatted = wodget::language::formatter::format(source).unwrap();
        assert!(formatted.contains("local::file"));
        assert_eq!(
            formatted,
            wodget::language::formatter::format(&formatted).unwrap()
        );
        rejected(&parser::parse(source).unwrap(), "TRANSFER_PROFILE");
    }
    let app = parser::parse(draft).unwrap();
    let ops: Vec<_> = app.operations.iter().map(|op| op.name.as_str()).collect();
    assert_eq!(ops, ["choose_file", "upload_document"]);
    assert_eq!(app.actors[0].uses, ops);
    assert!(
        app.operations
            .iter()
            .all(|op| op.kind == wodget::ast::OperationKind::Mutation)
    );
    let sample: serde_json::Value =
        serde_json::from_str(include_str!("../docs/t1-delegated-put.example.json")).unwrap();
    let binding = &sample["families"][0];
    let app = parser::parse(attachment).unwrap();
    let actor = &app.actors[0];
    assert_eq!(binding["actor"], actor.name);
    let mut names = std::collections::BTreeSet::new();
    for role in ["picker", "upload", "status", "recover", "cancel", "release"] {
        let name = binding[role].as_str().unwrap();
        assert!(names.insert(name));
        assert!(actor.uses.iter().any(|op| op == name));
        let op = app.operations.iter().find(|op| op.name == name).unwrap();
        assert_eq!(
            op.kind,
            if role == "status" {
                wodget::ast::OperationKind::Query
            } else {
                wodget::ast::OperationKind::Mutation
            }
        );
    }
    assert_eq!(names.len(), app.operations.len());
    assert_eq!(names.len(), actor.uses.len());
    let steps = binding["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps.iter().filter(|s| s["body"] == "file").count(), 1);
    assert_eq!(steps[1]["destination"], "storage");
    let mut predecessor = "commit";
    for step in steps {
        assert_eq!(step["after"], predecessor);
        predecessor = step["id"].as_str().unwrap();
        assert!(!names.contains(step["id"].as_str().unwrap()));
        assert!(step["discloses"].is_array());
    }
    assert_eq!(predecessor, "confirm");
    for key in ["status", "recover", "cancel"] {
        assert!(binding["independent_routes"][key].is_string());
    }
}

fn policy() -> check::Policy {
    check::Policy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    ).unwrap()
}

fn rejected(program: &wodget::ast::Program, code: &str) -> wodget::Diagnostic {
    let policy = policy();
    let error = check::check_profile(program, &policy, Profile::Uix1)
        .err()
        .expect("must not emit");
    assert_eq!(error.code, code, "{error:?}");
    assert!(error.range.is_some(), "{error:?}");
    let result = check::check_profile_recovering(program, &policy, Profile::Uix1);
    assert!(result.checked.is_none());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|e| e.code == code && e.range == error.range),
        "{:?}",
        result.diagnostics
    );
    error
}

fn trial(declarations: &str, body: &str, view: &str) -> String {
    format!(
        r#"app "Types" {{ layout workspace;
        record Batch {{ rows:list<Row>; }}
        record Row {{ name:text; file:local::file; }}
        {declarations}
        actor main {{
          state batch:Batch={{rows:[]}};
          {body}
          view {{ {view} }}
        }}
    }}"#
    )
}

#[test]
fn local_types_are_source_only_and_gate_both_profiles_at_the_type() {
    use wodget::ast::{LocalKind, Type};
    let source = include_str!("../docs/t1-upload.wodget.txt");
    let p = parser::parse(source).unwrap();
    let error = rejected(&p, "TRANSFER_PROFILE");
    let range = error.range.unwrap();
    assert_eq!(&source[range.start..range.end], "local::file");
    let legacy = check::check_profile(&p, &policy(), Profile::Legacy)
        .err()
        .unwrap();
    assert_eq!(legacy.code, error.code);
    assert_eq!(legacy.range, error.range);
    let ty = Type::Local(LocalKind::File);
    assert_eq!(wodget::ide::types::format_type(&ty), "local::file");
    assert!(serde_json::from_value::<Type>(serde_json::to_value(ty).unwrap()).is_err());
    let invalid = source.replace("local::file", "local::other");
    let error = parser::parse(&invalid).unwrap_err();
    assert_eq!(error.code, "TRANSFER_TYPE");
    let range = error.range.unwrap();
    assert_eq!(&invalid[range.start..range.end], "other");
    let (_, errors) = parser::parse_recovering(&invalid);
    assert!(errors.iter().any(|e| e.code == "TRANSFER_TYPE"));
    assert!(parser::parse(&source.replace("local::file", "local: :file")).is_err());
    assert_eq!(
        parser::parse(&source.replace("local::file", "local::file<text>"))
            .unwrap_err()
            .code,
        "TRANSFER_TYPE"
    );
}

#[test]
fn only_empty_local_roots_and_portable_projections_reach_the_profile_gate() {
    let source = trial(
        "fn label(row:Row)->text=row.name;",
        "state saved:option<Batch>=null; derive names:list<text>=map(batch.rows,item=>label(item));",
        "<p>{length(names)}</p>",
    );
    rejected(&parser::parse(&source).unwrap(), "TRANSFER_PROFILE");
    for initial in ["{rows:[]}", "{rows:[{}]}"] {
        let invalid = source.replace("option<Batch>=null", &format!("option<Batch>={initial}"));
        rejected(&parser::parse(&invalid).unwrap(), "TRANSFER_INITIAL");
    }
    let invalid = source.replace("rows:[]", "rows:[{}]");
    rejected(&parser::parse(&invalid).unwrap(), "TRANSFER_INITIAL");
}

#[test]
fn indirect_local_paths_cannot_escape_through_schemas_or_generic_constraints() {
    for decl in [
        "data shared { items:option<Batch>=null; }",
        "union Envelope { Wrapped(list<Batch>); }",
        "record Invalid { edit:patch<Batch>; }",
        "record Invalid { saved:snapshot<Batch>; }",
        "record Invalid { status:outcome<Batch>; }",
        "component Card { prop item:Batch; view { <p>card</p> } }",
        "component Card { event deliver:list<Batch>; view { <p>card</p> } }",
        "component Card { state rows:list<Row>=[]; view { <p>card</p> } }",
    ] {
        let p = parser::parse(&trial(decl, "", "<p>ok</p>")).unwrap();
        rejected(&p, "TRANSFER_LOCAL_ESCAPE");
    }
    for bound in ["Value", "Wire", "Key", "Ordered"] {
        let source = trial(
            &format!("record Wrapper<T:{bound}> {{ item:T; }}"),
            "state rows:list<Wrapper<Batch>>=[];",
            "<p>ok</p>",
        );
        rejected(&parser::parse(&source).unwrap(), "GENERIC");
    }
}

#[test]
fn captures_comparisons_conversions_and_rendering_fail_at_the_expression() {
    for (body, view, offending) in [
        ("", "<p>{batch.rows==batch.rows}</p>", "batch.rows"),
        ("", "<p>{text(batch)}</p>", "batch"),
        (
            "",
            "<p>{length(sort_by(batch.rows,row=>row.file))}</p>",
            "row.file",
        ),
        ("", "<p>{batch.rows}</p>", "batch.rows"),
        ("", "<div title={batch}></div>", "batch"),
        (
            "",
            "{#each batch.rows as item key item.name}<p>{item.name}</p>{/each}",
            "batch.rows",
        ),
        (
            "action send(value:Batch) {}",
            r#"<button type="button" on:click={send(batch)}>send</button>"#,
            "batch",
        ),
        (
            "",
            "<p>{has_value(decode_json::<Batch>(raw))}</p>",
            "decode_json::<Batch>(raw)",
        ),
    ] {
        let src = trial(
            "type JsonValue=json;",
            &format!(r#"state raw:JsonValue="null"; {body}"#),
            view,
        );
        let error = rejected(&parser::parse(&src).unwrap(), "TRANSFER_LOCAL_ESCAPE");
        let range = error.range.unwrap();
        assert_eq!(&src[range.start..range.end], offending, "{view}");
        if offending == "batch" {
            assert!(error.message.contains("Batch.rows[].file"), "{error:?}");
        }
    }
}

#[test]
fn editor_completes_qualified_types_in_partial_declarations() {
    use wodget::ide::{IdeEngine, WorkspaceSnapshot};
    let mut snapshot = WorkspaceSnapshot::new();
    let source = r#"app "Editor" { layout workspace; record Row { item:local::"#;
    snapshot.set_file("app.wodget", source).unwrap();
    let mut engine = IdeEngine::new(snapshot);
    let labels: Vec<_> = engine
        .completions("app.wodget", 1, source.len() + 1)
        .into_iter()
        .map(|item| item.label)
        .collect();
    assert_eq!(labels, ["file"]);
    let mut full = WorkspaceSnapshot::new();
    full.set_file("app.wodget", format!("{source}file; }} }}"))
        .unwrap();
    let help = IdeEngine::new(full)
        .hover("app.wodget", 1, source.len() + 2)
        .unwrap();
    assert_eq!(help.ty.as_deref(), Some("local::file"));
    assert!(help.contents.contains("transfer-requirements"));
    let mut snapshot = WorkspaceSnapshot::new();
    let partial = format!("{source}up");
    snapshot.set_file("app.wodget", &partial).unwrap();
    let items = IdeEngine::new(snapshot).completions("app.wodget", 1, partial.len() + 1);
    assert!(items.is_empty());
}

#[test]
fn linked_local_alias_retains_its_defining_file_and_transitive_restrictions() {
    let lib = "module {export record Item {selected:local::file;}}";
    let app = r#"app "Linked" {layout workspace;import {Item as Pick} from "./lib.wodget";
        actor main {state rows:list<Pick>=[];view {<p>{length(rows)}</p>}}}"#;
    for (expr, code) in [
        ("length(rows)", "TRANSFER_PROFILE"),
        ("rows==rows", "TRANSFER_LOCAL_ESCAPE"),
    ] {
        let sources = [
            ("lib.wodget".into(), lib.into()),
            ("app.wodget".into(), app.replace("length(rows)", expr)),
        ]
        .into();
        let linked = wodget::modules::link("app.wodget", &sources).unwrap();
        let error = rejected(&linked.program, code);
        let file = error.file.unwrap();
        let expected = if code == "TRANSFER_PROFILE" {
            "lib.wodget"
        } else {
            "app.wodget"
        };
        assert_eq!(
            linked
                .manifest
                .files
                .iter()
                .find(|f| f.id == file)
                .unwrap()
                .path,
            expected
        );
    }
}

#[test]
fn local_example_has_independent_bindings_and_no_network_configuration() {
    let sample: serde_json::Value =
        serde_json::from_str(include_str!("../docs/t1-local.example.json")).unwrap();
    let profiles = sample["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 3);
    assert_eq!(profiles[0]["profile"], "selection-v1");
    assert_eq!(profiles[1]["profile"], "read-utf8-v1");
    assert_eq!(profiles[1]["picker"], profiles[0]["picker"]);
    assert_eq!(profiles[2]["profile"], "save-text-v1");
    assert!(profiles[2].get("picker").is_none());
    for profile in profiles {
        for key in [
            "control_routes",
            "destination",
            "credentials",
            "prepare",
            "transfer",
        ] {
            assert!(profile.get(key).is_none());
        }
        assert!(
            profile["limits"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.as_u64().is_some_and(|n| n > 0))
        );
    }
}

#[test]
fn upload_grants_have_no_public_type_or_recovery_path() {
    let source = r#"app "Removed" {layout workspace;
        record Ticket { proof:option<local::upload_grant>; }
        actor main {view {<p>ok</p>}}
    }"#;
    let error = parser::parse(source).unwrap_err();
    let range = error.range.unwrap();
    assert_eq!(error.code, "TRANSFER_TYPE");
    assert_eq!(&source[range.start..range.end], "upload_grant");
    assert_eq!(error.message, "expected local::file");
    let (_, errors) = parser::parse_recovering(source);
    assert!(
        errors
            .iter()
            .any(|d| d.code == error.code && d.range == error.range)
    );
    assert!(wodget::language::formatter::format(source).is_err());
    assert!(serde_json::from_str::<wodget::ast::Type>(r#"{"local":"upload_grant"}"#).is_err());
}

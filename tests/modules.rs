#[path = "support/flow_contract.rs"]
mod contracts;
#[path = "support/modules.rs"]
mod fixture;
use std::collections::BTreeMap;
use wodget::{
    flow_contract::vocabulary::DependencyKind, modules, parser, source_files, web::profile::Profile,
};
fn sources(app: &str, library: &str) -> BTreeMap<String, String> {
    [
        ("app.wodget".into(), app.into()),
        ("lib.wodget".into(), library.into()),
    ]
    .into()
}
#[test]
fn modules_link_aliases_reexports_diamonds_and_private_helpers_deterministically() {
    let sources = fixture::sources();
    let a = modules::link("app.wodget", &sources).unwrap();
    assert_eq!(a.manifest.files.len(), 6);
    assert_eq!(a.program.components.len(), 2);
    assert_eq!(a.program.records.len(), 1);
    let policy = fixture::policy();
    let out = a.compile(&policy, false).unwrap();
    assert!(out.files["modules.json"].contains("M$ui/models.wodget::Item"));
    assert_eq!(
        out.files["app.css"].matches(".ui-counter.positive").count(),
        1
    );
    assert_eq!(
        out.files,
        modules::link("./app.wodget", &sources)
            .unwrap()
            .compile(&policy, false)
            .unwrap()
            .files
    );
    assert_eq!(
        parser::parse(&sources["app.wodget"]).unwrap_err().code,
        "MODULE_RESOLUTION"
    );
}
#[test]
fn modules_reject_private_access_missing_names_cycles_and_authority_declarations() {
    let app = "app \"x\" {layout workspace;import {Public} from \"./lib.wodget\"; actor main {view {<Public></Public>}}}";
    let lib = "module {component Private {view {<p>private</p>}} export component Public {view {<Private></Private>}}}";
    modules::link("app.wodget", &sources(app, lib)).unwrap();
    for (a, l, code) in [
        (
            app.replace("{Public}", "{Private}"),
            lib.into(),
            "MODULE_EXPORT",
        ),
        (
            app.replace("<Public>", "<Private>")
                .replace("</Public>", "</Private>"),
            lib.into(),
            "MODULE_NAME",
        ),
        (
            app.into(),
            lib.replace("<Private>", "<Missing>")
                .replace("</Private>", "</Missing>"),
            "MODULE_NAME",
        ),
        (
            app.into(),
            "module {import \"./lib.wodget\";}".into(),
            "MODULE_CYCLE",
        ),
        (app.into(), "app \"not a module\" {}".into(), "MODULE_KIND"),
        (
            app.into(),
            "module {actor hidden {view {<p>no</p>}}}".into(),
            "PARSE",
        ),
        (
            app.into(),
            "module {capability hidden query(text)->text;}".into(),
            "PARSE",
        ),
        (
            app.into(),
            "module {export {Hidden};}".into(),
            "MODULE_EXPORT",
        ),
        (
            app.replace("{Public}", "{Public, Public}"),
            lib.into(),
            "MODULE_BINDING",
        ),
    ] {
        assert_eq!(
            modules::link("app.wodget", &sources(&a, &l))
                .err()
                .unwrap()
                .code,
            code
        );
    }
}
#[test]
fn modules_do_not_capture_importer_functions_and_keep_nominal_identity() {
    let app = "app \"x\" {layout workspace;import {f} from \"./lib.wodget\";fn secret()->text=\"app\";actor main {view {<p>{f()}</p>}}}";
    assert_eq!(
        modules::link(
            "app.wodget",
            &sources(app, "module {export fn f()->text=secret();}")
        )
        .err()
        .unwrap()
        .code,
        "MODULE_NAME"
    );
    let app = "app \"x\" {layout workspace;import {Thing, make} from \"./lib.wodget\";record Other {x:text;}actor main {derive wrong:Other=make();view{<p>{wrong.x}</p>}}}";
    let linked = modules::link(
        "app.wodget",
        &sources(
            app,
            "module {export record Thing {x:text;}export fn make()->Thing=Thing {x:\"x\"};}",
        ),
    )
    .unwrap();
    let p=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    assert_eq!(linked.check(&p).err().unwrap().code, "TYPE");
}
#[test]
fn modules_paths_limits_and_file_loader_are_bounded() {
    for path in [
        "https://example.com/a.wodget",
        "/a.wodget",
        "C:/a.wodget",
        "../outside.wodget",
        "./a\\b.wodget",
        "./a",
        "./CON.wodget",
        "./a//b.wodget",
    ] {
        assert!(modules::resolve_path("app.wodget", path).is_err(), "{path}");
    }
    assert_eq!(
        modules::resolve_path("ui/index.wodget", "../types.wodget").unwrap(),
        "types.wodget"
    );
    let mut files = BTreeMap::new();
    files.insert(
        "app.wodget".into(),
        "app \"x\" {layout workspace;import \"./0.wodget\";}".into(),
    );
    for i in 0..33 {
        files.insert(
            format!("{i}.wodget"),
            format!("module {{import \"./{}.wodget\";}}", i + 1),
        );
    }
    assert_eq!(
        modules::link("app.wodget", &files).err().unwrap().code,
        "MODULE_LIMIT"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let loaded = source_files::load(&root.join("examples/modules/app.wodget"), None).unwrap();
    loaded.check(&fixture::policy()).unwrap();
    assert!(
        source_files::load(
            &root.join("examples/modules/app.wodget"),
            Some(&root.join("examples/modules/ui"))
        )
        .is_err()
    );
}

#[test]
fn imported_functions_carry_flows_and_module_diagnostics() {
    // F1, invoke delivery into an operation: converted. The input reaches the
    // capability argument through a function imported from another module.
    let app = r#"app "x" {layout workspace;import {identity} from "./lib.wodget";
data output {value:text="";} capability publish writes output.value;
actor main {uses publish;state secret:text="secret";action send(){invoke publish(identity(secret));}view{<input input="secret" bind:value={secret}><button on:click={send()}>Send</button>}}}"#;
    let p=serde_json::from_str(r#"{"schema_version":3,"data":{"output":{"fields":{"value":"text"}}},"capabilities":{"publish":{"store":"output","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    let linked = modules::link(
        "app.wodget",
        &sources(app, "module {export fn identity(value:text)->text=value;}"),
    )
    .unwrap();
    linked.check(&p).unwrap();
    let text = contracts::contract(
        vec![
            contracts::input("secret", "actor:main/secret"),
            contracts::argument("publish", "publish", serde_json::json!([])),
        ],
        &[("r", "secret", "publish")],
    );
    let report = contracts::violated(&linked.program, &p, Profile::Legacy, &text);
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    let fixed = modules::link(
        "app.wodget",
        &sources(
            &app.replace("identity(secret)", "identity(\"fixed\")"),
            "module {export fn identity(value:text)->text=value;}",
        ),
    )
    .unwrap();
    contracts::passed(&fixed.program, &p, Profile::Legacy, &text);
    let mut files = fixture::sources();
    files.insert(
        "ui/models.wodget".into(),
        files["ui/models.wodget"].replace("\"Library: \" + value", "true + value"),
    );
    let linked = modules::link("app.wodget", &files).unwrap();
    let e = linked.check(&fixture::policy()).err().unwrap();
    assert_eq!(e.source.as_deref(), Some("ui/models.wodget"));
    assert_eq!(e.line, 4);
    assert_eq!(e.code, "TYPE");
}

#[test]
fn imported_operation_types_require_independent_canonical_policy_schemas() {
    let app = r#"app "x" {layout workspace;import {Row} from "./lib.wodget";capability rows query(text)->Row;actor main {uses rows;resource item:Row=rows("");view {<p>Rows</p>}}}"#;
    let linked = modules::link(
        "app.wodget",
        &sources(app, "module {export record Row {name:text;}}"),
    )
    .unwrap();
    let mut p:wodget::check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["rows"]}},"records":{"M$lib.wodget::Row":{"name":"text"}},"operations":{"rows":{"kind":"query","input":"text","output":{"record":"M$lib.wodget::Row"},"binding":"rows"}},"providers":{"rows":{"transport":"json","path":"/demo-api/rows"}}}"#).unwrap();
    linked.check(&p).unwrap();
    p.records.remove("M$lib.wodget::Row");
    assert!(linked.check(&p).is_err());
}

#[test]
fn module_visibility_and_export_kinds_cannot_be_bypassed() {
    let mut files = fixture::sources();
    for (from, to) in [
        ("Counter as ClickCounter", "Counter as lower"),
        ("Item, Tone", "Item as text, Tone"),
        ("make_item }", "clean_label }"),
        ("./ui/index.wodget", "../ui/index.wodget"),
    ] {
        let mut invalid = files.clone();
        invalid.insert("app.wodget".into(), files["app.wodget"].replace(from, to));
        assert!(modules::link("app.wodget", &invalid).is_err(), "{from}");
    }
    files.insert(
        "ui/card.wodget".into(),
        "module {export component Card {view{<host capability=\"hidden\" value={1}></host>}}}"
            .into(),
    );
    assert_eq!(
        modules::link("app.wodget", &files).err().unwrap().code,
        "MODULE_AUTHORITY"
    );
    let app = "app \"x\" {layout workspace;import {Thing} from \"./lib.wodget\";actor main {view{<Thing></Thing>}}}";
    assert_eq!(
        modules::link(
            "app.wodget",
            &sources(app, "module {export record Thing {name:text;}}")
        )
        .err()
        .unwrap()
        .code,
        "MODULE_KIND"
    );
}

#[test]
fn standalone_file_compilation_preserves_existing_output_and_namespaces() {
    let source = include_str!("../examples/crm.wodget");
    let policy = serde_json::from_str(include_str!("../examples/crm-policy.json")).unwrap();
    let mut direct = wodget::compile(source, &policy).unwrap();
    let linked = modules::link(
        "app.wodget",
        &BTreeMap::from([("app.wodget".into(), source.into())]),
    )
    .unwrap();
    let mut from_file = linked.compile(&policy, true).unwrap();
    from_file.files.remove("modules.json");
    // Source identities distinguish anonymous input from a loaded project file;
    // the remaining AST/IR and all executable artifacts stay identical.
    for name in ["ast.json", "ir.json"] {
        let mut anonymous: serde_json::Value =
            serde_json::from_str(&direct.files.remove(name).unwrap()).unwrap();
        let loaded: serde_json::Value =
            serde_json::from_str(&from_file.files.remove(name).unwrap()).unwrap();
        assert_eq!(anonymous["sources"]["0"]["path"], "input.ifc");
        assert_eq!(loaded["sources"]["0"]["path"], "app.wodget");
        anonymous["sources"]["0"]["path"] = "app.wodget".into();
        assert_eq!(anonymous, loaded);
    }
    assert_eq!(direct.files, from_file.files);
}

#[test]
fn filesystem_loader_rejects_case_aliases_and_imports_outside_the_root() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("modules-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("App.wodget"),
        "app \"x\" {import \"./library.wodget\";}",
    )
    .unwrap();
    std::fs::write(root.join("Library.wodget"), "module {}").unwrap();
    assert!(source_files::load(&root.join("App.wodget"), None).is_err());
    std::fs::write(
        root.join("App.wodget"),
        "app \"x\" {import \"../Library.wodget\";}",
    )
    .unwrap();
    assert_eq!(
        source_files::load(&root.join("App.wodget"), None)
            .err()
            .unwrap()
            .code,
        "MODULE_PATH"
    );
    std::fs::write(
        root.join("App.wodget"),
        "app \"x\" {import \"./Library.wodget\";}",
    )
    .unwrap();
    source_files::load(&root.join("App.wodget"), None).unwrap();
    let canonical = root.canonicalize().unwrap();
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .canonicalize()
        .unwrap();
    assert!(canonical.starts_with(&target));
    std::fs::remove_dir_all(canonical).unwrap();
}

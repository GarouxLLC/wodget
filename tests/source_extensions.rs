use std::{collections::BTreeMap, fs, path::Path, process::Command};
use wodget::{check, flow_contract, modules, source_files};

fn policy() -> check::Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
fn mixed(entry: &str) -> BTreeMap<String, String> {
    [
        (
            entry.to_owned(),
            r#"app "Extensions" {layout workspace;
          import {first} from "./same.wodget";import {second} from "./same.ifc";
          actor main {derive result:number=first()+second();view{<p>{result}</p>}}}"#
                .to_owned(),
        ),
        (
            "same.wodget".into(),
            "module{export fn first()->number=1;}".into(),
        ),
        (
            "same.ifc".into(),
            "module{export fn second()->number=2;}".into(),
        ),
    ]
    .into()
}

#[test]
fn both_suffixes_are_explicit_and_keep_normal_path_restrictions() {
    for suffix in ["wodget", "ifc"] {
        assert_eq!(
            modules::resolve_path("app.wodget", &format!("./ui/view.{suffix}")).unwrap(),
            format!("ui/view.{suffix}")
        );
        assert_eq!(
            modules::resolve_path("", &format!("./app.{suffix}")).unwrap(),
            format!("app.{suffix}")
        );
    }
    for path in [
        "./view",
        "./view.WODGET",
        "./view.IFC",
        "./view.wodget.js",
        "../view.wodget",
        "https://example.test/view.wodget",
    ] {
        assert_eq!(
            modules::resolve_path("app.wodget", path).unwrap_err().code,
            "MODULE_PATH",
            "{path}"
        );
    }
}

#[test]
fn legacy_and_canonical_entries_can_import_each_other_without_aliasing() {
    for entry in ["app.wodget", "app.ifc"] {
        let sources = mixed(entry);
        let linked = modules::link(entry, &sources).unwrap();
        let paths: Vec<_> = linked
            .manifest
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert!(paths.contains(&"same.wodget") && paths.contains(&"same.ifc"));
        linked.compile(&policy(), false).unwrap();
        let mut missing = sources.clone();
        missing.remove("same.wodget");
        assert!(
            modules::link(entry, &missing).is_err(),
            "must not fall back to same.ifc"
        );
    }
}

#[test]
fn flow_contract_module_owners_accept_both_suffixes_without_normalizing_them() {
    for suffix in ["wodget", "ifc"] {
        let owner = format!("component:M$ui/view.{suffix}::Widget");
        assert!(flow_contract::contract::valid_input_owner(&owner));
        let text=serde_json::json!({"schema_version":1,"nodes":[{"id":"input","kind":"source","endpoint":{"kind":"user_input","input":format!("{owner}/change"),"field_path":[]}}],"edges":[]}).to_string();
        // The structural owner admission is also used by parsed input endpoints.
        // Use the published endpoint shape instead of assuming an extension alias.
        assert!(
            flow_contract::schema::contract()
                .to_string()
                .contains("wodget|ifc")
        );
        assert!(flow_contract::parse(&text).is_ok());
    }
    for owner in [
        "component:M$ui/view.txt::Widget",
        "component:M$ui/view.wodget.js::Widget",
        "actor:M$ui/view.wodget::Widget",
    ] {
        assert!(!flow_contract::contract::valid_input_owner(owner));
    }
}

#[test]
fn cli_loading_formatting_and_migration_accept_both_source_suffixes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("source-extensions-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("policy.json"),
        serde_json::to_string(&policy()).unwrap(),
    )
    .unwrap();
    for entry in ["app.wodget", "app.ifc"] {
        for (name, source) in mixed(entry) {
            fs::write(root.join(name), source).unwrap();
        }
        source_files::load(&root.join(entry), None)
            .unwrap()
            .compile(&policy(), false)
            .unwrap();
        for args in [
            vec!["fmt", "--write", entry],
            vec!["fmt", "--check", entry],
            vec!["check", entry, "policy.json"],
            vec!["migrate-labels", "--check", entry],
        ] {
            let out = Command::new(env!("CARGO_BIN_EXE_wodget"))
                .current_dir(&root)
                .args(&args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let resolved = root.canonicalize().unwrap();
    assert!(
        resolved.starts_with(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("test-output")
                .canonicalize()
                .unwrap()
        )
    );
    fs::remove_dir_all(resolved).unwrap();
}

#[test]
fn package_inventory_finds_file_imports_without_granting_packages() {
    let source = include_str!("../examples/sankey-wasm-layout/app.std.wodget");
    assert_eq!(modules::dependencies(source).unwrap(), ["./theme.wodget"]);
    let invalid = source.replace("charts.sankey", "charts.unknown");
    assert_eq!(
        modules::dependencies(&invalid).unwrap_err().code,
        "STD_EXPORT"
    );
    assert_eq!(
        wodget::parser::parse(source).unwrap_err().code,
        "STD_MANIFEST"
    );
}

#[test]
fn every_example_uses_canonical_sources_and_all_import_targets_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![root.join("examples"), root.join("libraries")];
    let mut count = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                pending.push(path);
                continue;
            }
            assert_ne!(
                path.extension().and_then(|s| s.to_str()),
                Some("ifc"),
                "{}",
                path.display()
            );
            if path.extension().and_then(|s| s.to_str()) != Some("wodget") {
                continue;
            }
            count += 1;
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            for import in modules::dependencies(&fs::read_to_string(&path).unwrap()).unwrap() {
                let target = modules::resolve_path(&relative, &import).unwrap();
                assert!(
                    root.join(&target).is_file(),
                    "{} imports missing {target}",
                    path.display()
                );
            }
        }
    }
    assert!(count >= 79);
}

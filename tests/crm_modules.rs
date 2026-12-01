use std::{collections::BTreeSet, fs, path::Path};
use wodget::{check::Policy, source_files};

#[test]
fn crm_feature_modules_share_nominal_types_and_require_explicit_policy_schemas() {
    let linked = source_files::load(Path::new("examples/crm/app.wodget"), None).unwrap();
    let paths: BTreeSet<_> = linked
        .manifest
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(paths.len(), linked.manifest.files.len());
    for file in [
        "features/companies.wodget",
        "features/people.wodget",
        "features/pipeline.wodget",
        "model/primitives.wodget",
        "navigation/routes.wodget",
        "ui/board-status.wodget",
    ] {
        assert!(paths.contains(file), "{file}");
    }
    let actors: BTreeSet<_> = linked
        .program
        .actors
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(
        actors,
        [
            "shell",
            "workspace_member",
            "company",
            "person",
            "opportunity",
            "note",
            "task",
            "favorite",
            "search",
            "saved",
            "board"
        ]
        .into()
    );
    let row = linked
        .program
        .records
        .iter()
        .find(|r| r.name == "M$features/companies.wodget::companyRow")
        .unwrap();
    assert_eq!(
        serde_json::to_value(&row.fields.iter().find(|f| f.name == "id").unwrap().ty).unwrap(),
        serde_json::json!({"record":"M$model/primitives.wodget::Id"})
    );
    let mut policy: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("examples/crm/policy.json").unwrap()).unwrap();
    let row = policy["records"]
        .as_object_mut()
        .unwrap()
        .remove("M$features/companies.wodget::companyRow")
        .unwrap();
    policy["records"]["companyRow"] = row;
    assert!(
        linked
            .check(&serde_json::from_value::<Policy>(policy).unwrap())
            .is_err(),
        "moving a type must not silently update policy authority"
    );
}

#[test]
fn complete_module_manifest_is_portable_to_an_isolated_acceptance_root() {
    let root = Path::new("examples/crm");
    let linked = source_files::load(&root.join("app.wodget"), None).unwrap();
    let copy = Path::new("test-output").join(format!("crm-module-copy-{}", std::process::id()));
    for file in &linked.manifest.files {
        let target = copy.join(&file.path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(root.join(&file.path), target).unwrap();
    }
    let moved = source_files::load(&copy.join("app.wodget"), None).unwrap();
    assert_eq!(
        serde_json::to_value(&linked.program).unwrap(),
        serde_json::to_value(&moved.program).unwrap()
    );
    let policy: Policy =
        serde_json::from_str(&fs::read_to_string(root.join("policy.json")).unwrap()).unwrap();
    moved.check(&policy).unwrap();
}

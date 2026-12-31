//! Rebuild the same offline apps with the example authors' explicit records,
//! operations and provider mappings. Keep local inputs and operation names
//! identical so network loaders and naming do not skew the comparison.
use std::{collections::BTreeMap, path::Path};
use wodget::{
    check::Policy,
    language::stdlib::{self, Resolved},
    modules,
    providers::neutral::{admission, doc_markdown, sankey},
};

pub fn example(root: &Path, editor: bool, explicit: bool) -> Resolved {
    let (entry, policy) = if editor {
        ("uix-document-editor", "uix-document-editor-policy")
    } else {
        ("sankey-wasm-layout/app", "sankey-wasm-layout/policy")
    };
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let file = format!("{entry}.std.wodget");
    if !explicit {
        return stdlib::load(
            &root.join(&file),
            None,
            Policy::from_json(&read(&format!("{policy}.std.json"))).unwrap(),
            read(&format!("{entry}.std.json")).as_bytes(),
        )
        .unwrap();
    }
    let original = read(&format!("{entry}.wodget"));
    let mut source = read(&file).split_once(';').unwrap().1.to_owned();
    let mut policy = Policy::from_json(&read(&format!("{policy}.json"))).unwrap();
    let (first, last, loader, renames): (_, _, _, &[(&str, &str)]) = if editor {
        (
            "  record DocMark",
            "  record DocumentStyle",
            "load",
            &[
                ("export_doc", "markdown.export_document"),
                ("normalize_cmd", "markdown.normalize_command"),
                ("parse", "markdown.parse_document"),
            ],
        )
    } else {
        (
            "  record SankeyRawNode",
            "  // --- Raw Domain",
            "load_scenario",
            &[("compute_sankey", "charts.sankey")],
        )
    };
    let mut declarations =
        original[original.find(first).unwrap()..original.find(last).unwrap()].to_owned();
    let actor = policy.actors.values_mut().next().unwrap();
    actor.uses.retain(|name| name != loader);
    policy.operations.remove(loader);
    policy.providers.remove(loader);
    for record in ["LoadInput", "Loaded", "ScenarioQuery"] {
        policy.records.remove(record);
    }
    for &(old, qualified) in renames {
        let name = qualified.replace('.', "_");
        source = source.replace(qualified, &name);
        let op = original
            .lines()
            .find(|line| line.trim_start().starts_with(&format!("capability {old} ")))
            .unwrap();
        declarations.push_str(&op.replacen(old, &name, 1));
        declarations.push('\n');
        let mut operation = policy.operations.remove(old).unwrap();
        operation.binding = name.clone();
        policy.operations.insert(name.clone(), operation);
        let binding = policy.providers.remove(old).unwrap();
        policy.providers.insert(name.clone(), binding);
        *actor.uses.iter_mut().find(|s| s.as_str() == old).unwrap() = name;
    }
    source.insert_str(source.rfind('}').unwrap(), &declarations);
    let mut sources = BTreeMap::from([("app.wodget".into(), source)]);
    if !editor {
        sources.insert(
            "theme.wodget".into(),
            read("sankey-wasm-layout/theme.wodget"),
        );
    }
    let linked = modules::link("app.wodget", &sources).unwrap();
    let (pkg, approval) = if editor {
        doc_markdown::package_and_approval_for_policy(&policy, stdlib::MARKDOWN_SHA256)
    } else {
        sankey::package_and_approval_for_policy(&policy, stdlib::CHARTS_SHA256)
    }
    .unwrap();
    Resolved {
        linked,
        policy,
        admission: Some((admission::Inputs::validate(pkg).unwrap(), approval)),
    }
}

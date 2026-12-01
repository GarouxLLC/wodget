//! Actual module sources and operator policy; no runtime admission bypass.
use std::collections::BTreeMap;
use wodget::{
    artifacts::Artifacts,
    check::Policy,
    modules,
    web::{self, profile::Profile},
};

pub fn sources() -> BTreeMap<String, String> {
    [
        (
            "app.wodget",
            include_str!("../../examples/uix-references/app.wodget"),
        ),
        (
            "field.wodget",
            include_str!("../../examples/uix-references/field.wodget"),
        ),
    ]
    .into_iter()
    .map(|(name, source)| (name.into(), source.into()))
    .collect()
}

pub fn policy() -> Policy {
    serde_json::from_str(include_str!("../../examples/uix-references/policy.json")).unwrap()
}

pub fn compile() -> Artifacts {
    compile_sources(&sources())
}

pub fn compile_sources(sources: &BTreeMap<String, String>) -> Artifacts {
    let linked = modules::link("app.wodget", sources).unwrap();
    let policy = policy();
    web::emit(&linked.check_profile(&policy, Profile::Uix1).unwrap())
}

pub fn compile_static() -> Artifacts {
    let linked = modules::link("app.wodget", &sources()).unwrap();
    let policy = policy();
    web::static_execution::emit(&linked.check_profile(&policy, Profile::Uix1).unwrap(), None)
        .unwrap()
}

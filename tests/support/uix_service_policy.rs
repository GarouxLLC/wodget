//! Synthetic operator schemas shared by service source/browser fixtures.
use wodget::{ast::Program, check::Policy};
pub fn schemas(p: &Program) -> Policy {
    let mut policy:Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    policy.scalars = p.scalars.clone();
    policy.records = p
        .records
        .iter()
        .map(|r| {
            (
                r.name.clone(),
                r.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    policy.unions = p
        .unions
        .iter()
        .map(|u| (u.name.clone(), u.variants.iter().cloned().collect()))
        .collect();
    policy
}

use std::collections::BTreeMap;
use wodget::{
    modules,
    providers::neutral::{admission, authoring},
    web::profile::Profile,
};
fn source() -> String {
    let variants = std::iter::once(200)
        .chain(400..=599)
        .map(|n| format!("Status{n}(text);"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "app \"Statuses\" {{layout workspace;union Response{{{variants}}}actor main{{view{{<p>Ready</p>}}}}}}"
    )
}
fn check(source: &str) -> Result<(), wodget::Diagnostic> {
    let program = modules::link(
        "app.ifc",
        &BTreeMap::from([("app.ifc".into(), source.into())]),
    )?
    .program;
    let prepared = authoring::derive(&program, &BTreeMap::new(), &BTreeMap::new())?;
    let inputs = admission::Inputs::validate(admission::Package {
        schema_version: 1,
        contracts: BTreeMap::new(),
        bindings: BTreeMap::new(),
    })
    .unwrap();
    admission::check(
        &program,
        &prepared.policy,
        Profile::Uix1,
        &inputs,
        &prepared.approval,
    )?;
    Ok(())
}
#[test]
fn large_http_union_preserves_every_variant() {
    check(&source()).unwrap();
}
#[test]
fn large_unions_still_reject_duplicate_and_unknown_payload() {
    let duplicate = source().replace("Status599(text);", "Status598(text);");
    assert_eq!(check(&duplicate).unwrap_err().code, "DUPLICATE");
    let unknown = source().replace("Status599(text);", "Status599(Missing);");
    assert_eq!(check(&unknown).unwrap_err().code, "UNKNOWN_TYPE");
}
#[test]
fn large_union_matches_require_every_variant() {
    let arms = std::iter::once(200)
        .chain(400..=599)
        .map(|n| format!("Status{n}(value)=>{{}}"))
        .collect::<Vec<_>>()
        .join("");
    let action = format!("action visit(response:Response){{match(response){{{arms}}}}}");
    let complete = source().replace("view{", &format!("{action}view{{"));
    check(&complete).unwrap();
    let partial = complete.replace("Status599(value)=>{}", "");
    let error = check(&partial).unwrap_err();
    assert_eq!(error.code, "TYPE");
    assert!(error.message.contains("every variant"), "{error}");
}

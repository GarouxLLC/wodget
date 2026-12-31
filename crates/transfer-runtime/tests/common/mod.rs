use transfer_core::*;
use transfer_runtime::*;
use wodget::{check, language::transfer, parser, wasm::ir_encode};
pub const ALL: [Path; 5] = [
    Path::WebSes,
    Path::WebStatic,
    Path::Shared,
    Path::Immediate,
    Path::Staged,
];
pub fn fixture() -> (wodget::ast::Program, &'static str, &'static str, String) {
    let source = parser::parse(include_str!("../../../../docs/t1-upload.wodget.txt")).unwrap();
    let policy = include_str!("../../../../docs/t1-upload.policy.json");
    let plan = include_str!("../../../../docs/t1-upload.plan.json");
    // Synthetic fixture only. Live approvals must come from the operator.
    let expected = transfer::requirements(&source, policy, plan).unwrap();
    (
        source,
        policy,
        plan,
        serde_json::to_string(&expected).unwrap(),
    )
}
pub fn view(path: Path) -> Vec<u8> {
    if path.web() {
        return include_bytes!("projection.js").to_vec();
    }
    let program = parser::parse(include_str!("projection.wodget")).unwrap();
    let policy=check::Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"uses":[],"reads":[]}}}"#).unwrap();
    let checked = check::check(&program, &policy).unwrap();
    if path == Path::Shared {
        ir_encode::encode_checked(&checked).unwrap()
    } else {
        ir_encode::encode_actor_slice_default(&checked, Some(&policy), 0).unwrap()
    }
}
pub fn package(path: Path, module: Digest) -> (Pins, Vec<u8>) {
    let (source, policy, plan, approval) = fixture();
    Deployment {
        path,
        actor: 0,
        slots: vec!["main".into()],
        module,
        neutral: false,
    }
    .reviewed_image(&source, policy, plan, &approval, &view(path))
    .unwrap()
}

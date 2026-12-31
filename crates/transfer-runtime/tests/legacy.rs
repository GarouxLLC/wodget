//! Captured with this inventory against git archive 14a92b2. Keep the
//! ordinary fixture and expected artifacts independent of transfer packaging.
fn inventory() -> std::collections::BTreeMap<String, (usize, String)> {
    use sha2::{Digest, Sha256};
    use wodget::{check, parser, wasm::ir_encode, web};
    let program = parser::parse(include_str!("common/projection.wodget")).unwrap();
    let policy=check::Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"uses":[],"reads":[]}}}"#).unwrap();
    let checked = check::check(&program, &policy).unwrap();
    let bundle = web::emit(&checked);
    let mut files = std::collections::BTreeMap::new();
    let mut add = |name: String, bytes: &[u8]| {
        assert!(
            files
                .insert(name, (bytes.len(), format!("{:x}", Sha256::digest(bytes))))
                .is_none()
        );
    };
    for (name, s) in &bundle.files {
        add(format!("web/{name}"), s.as_bytes());
    }
    assert!(bundle.binary_files.is_empty());
    add(
        "shared.wir".into(),
        &ir_encode::encode_checked(&checked).unwrap(),
    );
    add(
        "isolated.wir".into(),
        &ir_encode::encode_actor_slice_default(&checked, Some(&policy), 0).unwrap(),
    );
    files
}
#[test]
fn disabled_output_matches_pre_handshake_compiler() {
    let expected = serde_json::from_str(include_str!("common/14a92b2.json")).unwrap();
    assert_eq!(inventory(), expected);
}

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wodget::providers::neutral::{
    files,
    material::{self, Dependency, Material},
};

fn sample() -> Material {
    Material {
        source: "({create(){return {invoke:async input=>({tag:'ok',value:input}),dispose(){}};}})"
            .into(),
        licenses: BTreeMap::from([("local".into(), "Synthetic local test license.\n".into())]),
        dependencies: vec![],
    }
}

#[test]
fn factory_source_is_one_expression_with_no_module_imports() {
    use wodget::providers::neutral::source;
    for valid in [
        sample().source.as_str(),
        "({create(){/* import(x) */const pattern=/import\\(['\"]/; const text=`import text`;return {invoke:async input=>({tag:'ok',value:input}),dispose(){}};}})",
        "(()=>{let local=0;return {create(){return {invoke:async input=>({tag:'ok',value:input}),dispose(){local++;}};}};})()",
    ] {
        assert!(source::validate(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "import x from './x.js';",
        "({create(){return import('./x.js');}})",
        "({create(){return `${import('./x.js')}`;}})",
        "({create(){return import.meta.url;}})",
        "({}); globalThis.fetch('https://example.invalid');",
        "({create(})",
        "// comment only",
        "await Promise.resolve({create(){}})",
        "({create(a,a){}})",
        "(()=>{let a;let a;return {create(){}}})()",
    ] {
        assert!(source::validate(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn material_inventory_is_deterministic_and_keeps_exact_source_and_license_bytes() {
    let mut input = sample();
    let dep = |name: &str| Dependency {
        name: name.into(),
        version: "1.0.0".into(),
        sha256: "a".repeat(64),
        licenses: vec!["local".into()],
    };
    input.dependencies = vec![dep("second"), dep("first")];
    let a = material::validate(input.clone()).unwrap();
    input.dependencies.reverse();
    let b = material::validate(input.clone()).unwrap();
    assert_eq!(
        serde_json::to_vec(a.inventory()).unwrap(),
        serde_json::to_vec(b.inventory()).unwrap()
    );
    assert_eq!(a.source(), input.source);
    assert_eq!(a.licenses(), &input.licenses);
    assert_eq!(
        a.inventory().source_sha256,
        format!("{:x}", Sha256::digest(input.source.as_bytes()))
    );
    input.source.push('\n');
    assert_ne!(
        material::validate(input).unwrap().inventory().source_sha256,
        a.inventory().source_sha256
    );
}

#[test]
fn material_rejects_missing_licenses_duplicate_dependencies_and_bounded_text() {
    let mut input = sample();
    input.licenses.clear();
    assert!(material::validate(input).is_err());
    for value in [
        "".into(),
        " \n".into(),
        "bad\0license".into(),
        "x".repeat(material::MAX_LICENSE_BYTES + 1),
    ] {
        let mut input = sample();
        input.licenses.insert("local".into(), value);
        assert!(material::validate(input).is_err());
    }
    for value in [
        "".into(),
        "bad\0source".into(),
        "x".repeat(material::MAX_SOURCE_BYTES + 1),
    ] {
        let mut input = sample();
        input.source = value;
        assert!(material::validate(input).is_err());
    }
    let mut input = sample();
    input.dependencies.push(Dependency {
        name: "one".into(),
        version: "1".into(),
        sha256: "b".repeat(64),
        licenses: vec!["missing".into()],
    });
    assert!(material::validate(input.clone()).is_err());
    input.dependencies[0].licenses = vec!["local".into()];
    input.dependencies.push(input.dependencies[0].clone());
    assert!(material::validate(input).is_err());
}

#[test]
fn material_acquisition_is_explicit_contained_utf8_and_never_executes_source() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "provider-material-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("provider.js"), "throw Error('not executed');").unwrap();
    std::fs::write(root.join("LICENSE.txt"), "Synthetic test license.").unwrap();
    let request = || files::MaterialRequest {
        source: "./provider.js".into(),
        licenses: BTreeMap::from([("local".into(), "./LICENSE.txt".into())]),
        dependencies: vec![],
    };
    assert_eq!(
        files::load_material(&root, request()).unwrap().source(),
        "throw Error('not executed');"
    );
    for path in [
        "../outside.js",
        "https://example.invalid/a.js",
        "./PROVIDER.js",
        "./missing.js",
    ] {
        let mut r = request();
        r.source = path.into();
        assert!(files::load_material(&root, r).is_err(), "{path}");
    }
    std::fs::write(
        root.join("LICENSE.txt"),
        vec![b'x'; material::MAX_LICENSE_BYTES],
    )
    .unwrap();
    let mut expanded = request();
    expanded.licenses = (0..513)
        .map(|i| (format!("license-{i}"), "./LICENSE.txt".into()))
        .collect();
    assert!(
        files::load_material(&root, expanded)
            .unwrap_err()
            .message
            .contains("expanded")
    );
    std::fs::write(root.join("provider.js"), [0xff]).unwrap();
    assert!(files::load_material(&root, request()).is_err());
}

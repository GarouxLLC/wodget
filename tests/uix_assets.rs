use wodget::assets::{FontFormat, validate_font, validate_image};

#[test]
fn licensed_static_font_fixture_passes_container_admission() {
    let bytes = include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf");
    assert_eq!(validate_font(bytes).unwrap(), FontFormat::Ttf);
    assert!(include_str!("../fixtures/uix-assets/OFL.txt").contains("SIL OPEN FONT LICENSE"));
    assert!(validate_image(bytes).is_err());
    let woff2 = include_bytes!("../fixtures/uix-assets/RobotoMono-Regular.woff2");
    assert_eq!(validate_font(woff2).unwrap(), FontFormat::Woff2);
    assert!(
        include_str!("../fixtures/uix-assets/RobotoMono-LICENSE.txt").contains("Apache License")
    );
    assert!(validate_image(woff2).is_err());
}

#[test]
fn encoded_synthetic_image_fixtures_pass_framing_and_reject_truncation() {
    use wodget::assets::{Dimensions, ImageFormat};
    for (bytes, expected) in [
        (
            include_bytes!("../fixtures/uix-assets/synthetic.jpg").as_slice(),
            ImageFormat::Jpeg,
        ),
        (
            include_bytes!("../fixtures/uix-assets/synthetic.webp").as_slice(),
            ImageFormat::Webp,
        ),
    ] {
        assert_eq!(
            validate_image(bytes).unwrap(),
            (
                expected,
                Dimensions {
                    width: 16,
                    height: 12
                }
            )
        );
        assert!(validate_font(bytes).is_err());
        for end in [0, 4, bytes.len() / 2, bytes.len() - 1] {
            assert!(
                validate_image(&bytes[..end]).is_err(),
                "{expected:?} at {end}"
            );
        }
    }
}

#[test]
fn unknown_and_active_document_bytes_are_not_images_or_fonts() {
    for bytes in [
        b"<svg></svg>".as_slice(),
        b"<html>unsafe</html>",
        b"data:image/png;base64,AAAA",
        b"GIF89a",
        b"",
        b"wOFF",
    ] {
        assert!(validate_image(bytes).is_err());
        assert!(validate_font(bytes).is_err());
    }
}

fn bundle() -> wodget::artifacts::Artifacts {
    use wodget::artifacts::{Artifacts, BinaryArtifact};
    let mut out = Artifacts::default();
    out.files
        .insert("index.html".into(), "<!doctype html>\r\n<p>😀</p>".into());
    out.files.insert(
        "licenses/Outfit.txt".into(),
        include_str!("../fixtures/uix-assets/OFL.txt").into(),
    );
    out.binary_files.insert(
        "assets/font.ttf".into(),
        BinaryArtifact::font(include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec())
            .unwrap(),
    );
    out
}

fn directory(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!(
            "bundle-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
}

#[test]
fn text_and_binary_bundles_are_reproducible_and_replaced_as_a_complete_set() {
    use wodget::artifacts::{BUNDLE_MANIFEST, BundleManifest, EntryKind};
    let out = bundle();
    let dir = directory("roundtrip");
    let manifest = out.manifest().unwrap();
    assert_eq!(manifest, out.manifest().unwrap());
    assert_eq!(manifest.entries[0].kind, EntryKind::Binary);
    assert_eq!(manifest.entries[0].mime.as_deref(), Some("font/ttf"));
    out.write_to(&dir).unwrap();
    let stored: BundleManifest =
        serde_json::from_slice(&std::fs::read(dir.join(BUNDLE_MANIFEST)).unwrap()).unwrap();
    assert_eq!(stored, manifest);
    for entry in &manifest.entries {
        assert_eq!(
            std::fs::read(dir.join(&entry.path)).unwrap(),
            out.bytes(&entry.path).unwrap()
        );
    }
    let mut next = wodget::artifacts::Artifacts::default();
    next.files.insert("index.html".into(), "replacement".into());
    next.write_to(&dir).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("index.html")).unwrap(),
        "replacement"
    );
    assert!(!dir.join("assets").exists());
    assert!(!dir.join("licenses").exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
}

#[test]
fn bundle_paths_and_manifests_reject_collisions_and_unsafe_names() {
    for name in [
        "../escape",
        "/root",
        "C:/drive",
        "a\\b",
        "a//b",
        "./x",
        "NUL.txt",
        "a/COM1",
        "a/x.",
        "bundle.json",
        "bundle.json/file",
    ] {
        let mut out = bundle();
        out.files.insert(name.into(), "bad".into());
        assert!(out.manifest().is_err(), "{name}");
    }
    for (first, second) in [
        ("assets/font.ttf", "assets/font.ttf"),
        ("A/x", "a/y"),
        ("folder", "folder/file"),
        ("Index.html", "index.html"),
    ] {
        let mut out = bundle();
        out.files.insert(first.into(), "a".into());
        out.files.insert(second.into(), "b".into());
        assert!(out.manifest().is_err(), "{first}, {second}");
    }
    let manifest = bundle().manifest().unwrap();
    for mutate in [
        |m: &mut wodget::artifacts::BundleManifest| m.schema = 99,
        |m: &mut wodget::artifacts::BundleManifest| m.entries.reverse(),
        |m: &mut wodget::artifacts::BundleManifest| m.entries[0].mime = Some("text/html".into()),
        |m: &mut wodget::artifacts::BundleManifest| m.entries[0].sha256 = "A".repeat(64),
    ] {
        let mut bad = manifest.clone();
        mutate(&mut bad);
        assert!(bad.validate().is_err());
    }
    let mut encoded = serde_json::to_value(manifest).unwrap();
    encoded["unknown"] = true.into();
    assert!(serde_json::from_value::<wodget::artifacts::BundleManifest>(encoded).is_err());
}

#[test]
fn bundle_replacement_preserves_unrelated_or_modified_content() {
    let out = bundle();
    let unrelated = directory("unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();
    std::fs::write(unrelated.join("notes.txt"), "keep").unwrap();
    assert!(out.write_to(&unrelated).is_err());
    assert_eq!(
        std::fs::read_to_string(unrelated.join("notes.txt")).unwrap(),
        "keep"
    );
    let modified = directory("modified");
    out.write_to(&modified).unwrap();
    std::fs::write(modified.join("index.html"), "manual change").unwrap();
    assert!(out.write_to(&modified).is_err());
    assert_eq!(
        std::fs::read_to_string(modified.join("index.html")).unwrap(),
        "manual change"
    );
    let extra = directory("extra");
    out.write_to(&extra).unwrap();
    std::fs::write(extra.join("notes.txt"), "keep").unwrap();
    assert!(out.write_to(&extra).is_err());
    assert!(extra.join("notes.txt").is_file());
}

#[test]
fn asset_symbols_deduplicate_payloads_and_retain_licenses_deterministically() {
    use wodget::assets::bundle::{self, AssetInput, AssetKind};
    let snapshots = std::collections::BTreeMap::from([
        (
            "fonts/body.ttf".into(),
            include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        (
            "fonts/OFL.txt".into(),
            include_bytes!("../fixtures/uix-assets/OFL.txt").to_vec(),
        ),
    ]);
    let inputs = vec![
        AssetInput {
            symbol: "ui/b.ifc::Body".into(),
            kind: AssetKind::Font,
            path: "fonts/body.ttf".into(),
            licenses: vec!["fonts/OFL.txt".into()],
        },
        AssetInput {
            symbol: "app.ifc::Body".into(),
            kind: AssetKind::Font,
            path: "fonts/body.ttf".into(),
            licenses: vec!["fonts/OFL.txt".into()],
        },
    ];
    let packaged = bundle::build(&inputs, &snapshots).unwrap();
    assert_eq!(packaged.payloads.len(), 1);
    assert_eq!(packaged.licenses.len(), 1);
    assert_eq!(packaged.manifest.assets.len(), 2);
    assert_eq!(packaged.manifest.assets[0].symbol, "app.ifc::Body");
    assert_eq!(
        packaged.manifest.assets[0].path,
        packaged.manifest.assets[1].path
    );
    assert_eq!(
        packaged.manifest.assets[0].sha256,
        "df5b046d486d1b79ae185b5d4322f755ebb3c59582a4d80c5e7b5cfe5340b4f8"
    );
    let mut reversed = inputs.clone();
    reversed.reverse();
    assert_eq!(
        bundle::build(&reversed, &snapshots).unwrap().manifest,
        packaged.manifest
    );
    let entry = &packaged.manifest.assets[0];
    entry.verify_payload(&snapshots["fonts/body.ttf"]).unwrap();
    assert!(entry.verify_payload(b"corrupt").is_err());
    let mut out = wodget::artifacts::Artifacts::default();
    packaged.insert_into(&mut out).unwrap();
    out.write_to(&directory("content-addressed")).unwrap();
    assert_eq!(out.binary_files.len(), 1);
    assert_eq!(out.files.len(), 2); // manifest plus the retained license
    for mutate in [
        |input: &mut AssetInput| input.path = "../escape.ttf".into(),
        |input: &mut AssetInput| input.kind = AssetKind::Image,
        |input: &mut AssetInput| input.licenses = vec!["missing.txt".into()],
    ] {
        let mut bad = inputs[0].clone();
        mutate(&mut bad);
        assert!(bundle::build(&[bad], &snapshots).is_err());
    }
    assert!(bundle::build(&[inputs[0].clone(), inputs[0].clone()], &snapshots).is_err());
}

#[test]
fn asset_declarations_link_relative_to_defining_modules_and_capture_immutable_bytes() {
    use std::collections::BTreeMap;
    use wodget::{language::formatter, modules};
    let app = r#"app "Assets" {layout workspace;
      import { BodyFont as imported, Body } from "../ui/index.ifc";
      font Local {regular: imported; weight: 600; style: italic; display: optional;}
      actor main {view{<p>Ready</p>}}}"#;
    let library = r#"module {
      export asset body: font from "../fonts/body.ttf" licenses ["../fonts/OFL.txt"];
      export font Body {regular: body; weight: 400; style: normal; display: swap;}
    }"#;
    let sources = BTreeMap::from([
        ("pages/app.ifc".into(), app.into()),
        (
            "ui/index.ifc".into(),
            r#"module {export {body as BodyFont, Body} from "./fonts.ifc";}"#.into(),
        ),
        ("ui/fonts.ifc".into(), library.into()),
        (
            "unused.ifc".into(),
            "malformed source must stay unreachable".into(),
        ),
    ]);
    for source in [app, library] {
        let formatted = formatter::format(source).unwrap();
        assert_eq!(formatter::format(&formatted).unwrap(), formatted);
        if source == library {
            assert!(formatted.contains("licenses [\"../fonts/OFL.txt\"]"));
        }
    }
    let linked = modules::link("pages/app.ifc", &sources).unwrap();
    assert_eq!(linked.manifest.schema_version, 3);
    assert_eq!(linked.program.assets[0].name, "M$ui/fonts.ifc::body");
    assert_eq!(linked.program.fonts.len(), 2);
    assert!(
        linked
            .program
            .fonts
            .iter()
            .all(|face| face.regular == "M$ui/fonts.ifc::body")
    );
    assert!(linked.asset_bundle().is_err()); // source alone cannot supply bytes
    let mut bytes = BTreeMap::from([
        (
            "fonts/body.ttf".into(),
            include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        (
            "fonts/OFL.txt".into(),
            include_bytes!("../fixtures/uix-assets/OFL.txt").to_vec(),
        ),
        ("unused.ttf".into(), b"invalid unreferenced bytes".to_vec()),
    ]);
    let linked = linked.with_asset_snapshots(&bytes).unwrap();
    let policy: wodget::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    assert_eq!(
        linked
            .check_profile(&policy, wodget::web::profile::Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
    let checked = linked
        .check_profile(&policy, wodget::web::profile::Profile::Uix1)
        .unwrap();
    let out = wodget::web::emit(&checked);
    assert_eq!(out.binary_files.len(), 1);
    assert_eq!(out.files["app.css"].matches("@font-face").count(), 2);
    assert_eq!(out.files["index.html"].matches("as=\"font\"").count(), 1);
    bytes.get_mut("fonts/body.ttf").unwrap().fill(0);
    let packaged = linked.asset_bundle().unwrap();
    assert_eq!(packaged.manifest.assets.len(), 1);
    assert_eq!(packaged.manifest.assets[0].symbol, "ui/fonts.ifc::body");
    assert_eq!(packaged.payloads.len(), 1);
    assert_eq!(packaged.licenses.len(), 1);
    let encoded = serde_json::to_string(&linked.program).unwrap();
    assert!(!encoded.contains("OPEN FONT LICENSE"));
    assert!(!encoded.contains("asset_snapshots"));
    let span = linked.program.assets[0].span;
    let file = &linked.program.sources[&span.file.unwrap()];
    assert_eq!(file.path(), "ui/fonts.ifc");
    assert!(span.range.is_some());
}

#[test]
fn asset_source_admission_rejects_invalid_faces_paths_and_missing_licenses() {
    use std::collections::BTreeMap;
    use wodget::{modules, parser};
    for declaration in [
        r#"asset bad: download from "./x.pdf";"#,
        r#"font Body {regular: f; weight: 1.5; style: normal; display: swap;}"#,
        r#"font Body {regular: f; weight: 1001; style: normal; display: swap;}"#,
        r#"font Body {regular: f; weight: 400; style: oblique; display: swap;}"#,
        r#"font Body {regular: f; weight: 400; style: normal; display: fetch;}"#,
        r#"font Body {regular: f; weight: 400; weight: 500; style: normal; display: swap;}"#,
        r#"font Body {regular: f;}"#,
    ] {
        assert!(
            parser::parse(&format!("app \"bad\" {{{declaration}}}")).is_err(),
            "{declaration}"
        );
    }
    for path in [
        "../escape.ttf",
        "/root.ttf",
        "C:/font.ttf",
        "https://host/font.ttf",
        "./NUL.ttf",
        "./x.ttf?x",
        "./a//x.ttf",
        "./x.",
    ] {
        let source = format!("app \"bad\" {{asset f:font from \"{path}\";}}");
        let linked =
            modules::link("app.ifc", &BTreeMap::from([("app.ifc".into(), source)])).unwrap();
        assert!(linked.asset_bundle().is_err(), "{path}");
    }
    let source = r#"app "bad" {asset f:font from "./font.ttf" licenses ["./absent.txt"]; font Body {regular:f;weight:400;style:normal;display:swap;} }"#;
    let sources = BTreeMap::from([("app.ifc".into(), source.into())]);
    let bytes = BTreeMap::from([(
        "font.ttf".into(),
        include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
    )]);
    assert!(
        modules::link("app.ifc", &sources)
            .unwrap()
            .with_asset_snapshots(&bytes)
            .is_err()
    );
    // License requirements depend on the supplied font's distribution terms;
    // source admission does not infer those terms or require a fictitious notice.
    let source = source.replace(" licenses [\"./absent.txt\"]", "");
    let sources = BTreeMap::from([("app.ifc".into(), source)]);
    let linked = modules::link("app.ifc", &sources)
        .unwrap()
        .with_asset_snapshots(&bytes)
        .unwrap();
    assert!(
        linked.asset_bundle().unwrap().manifest.assets[0]
            .licenses
            .is_empty()
    );
    let bad = sources["app.ifc"].replace("regular:f", "regular:unknown");
    assert_eq!(
        modules::link("app.ifc", &BTreeMap::from([("app.ifc".into(), bad)]))
            .err()
            .unwrap()
            .code,
        "MODULE_NAME"
    );
}

#[test]
fn filesystem_asset_capture_is_root_contained_case_exact_and_stable_after_load() {
    use wodget::source_files;
    let root = directory("capture");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::create_dir_all(root.join("fonts")).unwrap();
    std::fs::write(root.join("app.ifc"), r#"app "Capture" {import "./lib/fonts.ifc";layout workspace;actor main{view{<p>Local</p>}}}"#).unwrap();
    let library = r#"module {export asset body:font from "../fonts/Body.ttf" licenses ["../fonts/OFL.txt"]; }"#;
    std::fs::write(root.join("lib/fonts.ifc"), library).unwrap();
    std::fs::write(
        root.join("fonts/Body.ttf"),
        include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf"),
    )
    .unwrap();
    std::fs::write(
        root.join("fonts/OFL.txt"),
        include_bytes!("../fixtures/uix-assets/OFL.txt"),
    )
    .unwrap();
    let captured = source_files::load(&root.join("app.ifc"), None).unwrap();
    let before = captured.asset_bundle().unwrap().manifest;
    std::fs::write(root.join("fonts/Body.ttf"), b"corrupt after capture").unwrap();
    assert_eq!(captured.asset_bundle().unwrap().manifest, before);
    assert!(source_files::load(&root.join("app.ifc"), None).is_err());
    std::fs::write(
        root.join("fonts/Body.ttf"),
        include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf"),
    )
    .unwrap();
    for bad in [
        library.replace("Body.ttf", "body.ttf"),
        library.replace("../fonts/Body.ttf", "../../escape.ttf"),
    ] {
        std::fs::write(root.join("lib/fonts.ifc"), bad).unwrap();
        assert!(source_files::load(&root.join("app.ifc"), None).is_err());
    }
}

#[test]
fn mutated_asset_bundles_and_path_collisions_fail_before_publication() {
    use wodget::{
        artifacts::Artifacts,
        assets::bundle::{self, AssetInput, AssetKind},
    };
    let inputs = [AssetInput {
        symbol: "app.ifc::body".into(),
        kind: AssetKind::Font,
        path: "font.ttf".into(),
        licenses: vec!["OFL.txt".into()],
    }];
    let snapshots = std::collections::BTreeMap::from([
        (
            "font.ttf".into(),
            include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        (
            "OFL.txt".into(),
            include_bytes!("../fixtures/uix-assets/OFL.txt").to_vec(),
        ),
    ]);
    for mutate in [
        |b: &mut bundle::AssetBundle| b.manifest.assets[0].bytes += 1,
        |b: &mut bundle::AssetBundle| b.payloads.clear(),
        |b: &mut bundle::AssetBundle| b.licenses.clear(),
        |b: &mut bundle::AssetBundle| b.licenses.values_mut().next().unwrap().push('!'),
    ] {
        let mut b = bundle::build(&inputs, &snapshots).unwrap();
        mutate(&mut b);
        let mut out = Artifacts::default();
        out.files.insert("index.html".into(), "keep".into());
        assert!(b.insert_into(&mut out).is_err());
        assert_eq!(out.files.len(), 1);
        assert!(out.binary_files.is_empty());
    }
    for existing in ["ASSETS.JSON", "assets", "LICENSES/extra.txt"] {
        let mut out = Artifacts::default();
        out.files.insert(existing.into(), "keep".into());
        assert!(
            bundle::build(&inputs, &snapshots)
                .unwrap()
                .insert_into(&mut out)
                .is_err()
        );
        assert_eq!(out.files.len(), 1);
        assert!(out.binary_files.is_empty());
    }
}

#[test]
fn asset_limits_apply_across_the_module_graph() {
    use std::collections::BTreeMap;
    use wodget::modules;
    let library = |count| {
        format!(
            "module {{{}}}",
            (0..count)
                .map(|n| format!("asset f{n}:font from \"./font.ttf\";"))
                .collect::<String>()
        )
    };
    let sources = BTreeMap::from([
        (
            "app.ifc".into(),
            "app \"limits\" {import \"./a.ifc\";import \"./b.ifc\";}".into(),
        ),
        ("a.ifc".into(), library(130)),
        ("b.ifc".into(), library(127)),
    ]);
    let linked = modules::link("app.ifc", &sources).unwrap();
    assert_eq!(linked.asset_bundle().err().unwrap().code, "ASSET_LIMIT");
}

#[cfg(windows)]
#[test]
fn filesystem_asset_capture_rejects_directory_junctions() {
    use std::os::windows::process::CommandExt;
    let parent = directory("junction");
    let root = parent.join("project");
    let outside = parent.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("font.ttf"),
        include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf"),
    )
    .unwrap();
    std::fs::write(
        root.join("app.ifc"),
        r#"app "Linked" {asset f:font from "./fonts/font.ttf";}"#,
    )
    .unwrap();
    let junction = root.join("fonts");
    let output = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = wodget::source_files::load(&root.join("app.ifc"), None);
    // Removing the junction itself does not remove its target directory.
    std::fs::remove_dir(&junction).unwrap();
    assert!(outside.join("font.ttf").is_file());
    assert_eq!(result.err().unwrap().code, "MODULE_IO");
}
#[test]
fn license_text_bounds_are_enforced_before_packaging() {
    use wodget::assets::bundle::{self, AssetInput, AssetKind};
    let input = AssetInput {
        symbol: "font".into(),
        kind: AssetKind::Font,
        path: "font.ttf".into(),
        licenses: vec!["notice.txt".into()],
    };
    let mut snapshots = std::collections::BTreeMap::from([
        (
            "font.ttf".into(),
            include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec(),
        ),
        ("notice.txt".into(), vec![b'x'; 262144]),
    ]);
    let bundle = bundle::build(std::slice::from_ref(&input), &snapshots).unwrap();
    assert_eq!(bundle.licenses.values().next().unwrap().len(), 262144);
    for (bytes, reason) in [
        (vec![], "1..262144"),
        (vec![b'x'; 262145], "1..262144"),
        (vec![0xff], "UTF-8"),
        (b"notice\0text".to_vec(), "NUL"),
    ] {
        snapshots.insert("notice.txt".into(), bytes);
        assert!(
            bundle::build(std::slice::from_ref(&input), &snapshots)
                .err()
                .unwrap()
                .message
                .contains(reason),
            "{reason}"
        );
    }
}

#[test]
fn bundle_budget_counts_distinct_bytes_at_128_mib() {
    use wodget::assets::{
        self,
        bundle::{self, AssetInput, AssetKind},
    };
    let mut inputs = Vec::new();
    let mut snapshots = std::collections::BTreeMap::new();
    // Valid container framing with inert trailing padding; no decoder claim.
    for i in 0..33 {
        let mut bytes = include_bytes!("../fixtures/uix-assets/Outfit-Regular.ttf").to_vec();
        bytes.resize(assets::MAX_FONT_BYTES, 0);
        *bytes.last_mut().unwrap() = i;
        let path = format!("font-{i}.ttf");
        snapshots.insert(path.clone(), bytes);
        inputs.push(AssetInput {
            symbol: format!("font_{i}"),
            kind: AssetKind::Font,
            path,
            licenses: vec![],
        });
    }
    {
        let bundle = bundle::build(&inputs[..32], &snapshots).unwrap();
        assert_eq!(
            bundle
                .payloads
                .values()
                .map(|p| p.bytes().len())
                .sum::<usize>(),
            assets::MAX_BUNDLE_BYTES
        );
    }
    assert!(
        bundle::build(&inputs, &snapshots)
            .err()
            .unwrap()
            .message
            .contains("128 MiB")
    );
    inputs[32].path = inputs[0].path.clone();
    let bundle = bundle::build(&inputs, &snapshots).unwrap();
    assert_eq!(bundle.payloads.len(), 32);
    assert_eq!(bundle.manifest.assets.len(), 33);
}

#[cfg(windows)]
#[test]
fn bundle_writer_resolves_junction_parents_but_rejects_linked_output() {
    use std::os::windows::process::CommandExt;
    use std::{fs, process::Command};
    use wodget::artifacts::Artifacts;
    let root = directory("writer-junction");
    let actual = root.join("actual");
    fs::create_dir_all(&actual).unwrap();
    let link = root.join("parent-link");
    let junction = |link: &std::path::Path, target: &std::path::Path| {
        let output = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    junction(&link, &actual);
    let mut out = Artifacts::default();
    out.files.insert("index.html".into(), "first".into());
    out.write_to(&link.join("dist")).unwrap();
    out.files.insert("index.html".into(), "second".into());
    out.write_to(&link.join("dist")).unwrap();
    assert_eq!(
        fs::read_to_string(actual.join("dist/index.html")).unwrap(),
        "second"
    );
    fs::write(
        root.join("app.ifc"),
        r#"app "Junction cwd" {layout workspace;actor main{view{<p>ok</p>}}}"#,
    )
    .unwrap();
    fs::write(root.join("policy.json"), r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .current_dir(&link)
        .arg("compile-web")
        .arg(root.join("app.ifc"))
        .arg(root.join("policy.json"))
        .arg(actual.join("absolute-output"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output_link = root.join("output-link");
    junction(&output_link, &actual.join("dist"));
    assert!(out.write_to(&output_link).is_err());
    assert_eq!(
        fs::read_to_string(actual.join("dist/index.html")).unwrap(),
        "second"
    );
    fs::remove_dir(&output_link).unwrap();
    fs::remove_dir(&link).unwrap();
}

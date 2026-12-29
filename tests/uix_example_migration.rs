//! Repository-wide presentation compatibility. Filesystem discovery is test IO;
//! all admission and CSS comparisons use the ordinary checked compiler pipeline.
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use wodget::{check::Policy, lexer, parser, source_files, web};

#[path = "../examples/provider-neutral/fixture.rs"]
#[allow(dead_code)]
mod provider_fixture;

/// The provider-neutral example has no policy file: its language policy is
/// built with its provider inputs by `examples/provider-neutral/fixture.rs`
/// (`tests/provider_example.rs` admits it through neutral admission).
const PROVIDER_NEUTRAL: &str = "examples/provider-neutral/app.wodget";

fn policy(entry: &str) -> (String, Policy) {
    if entry == PROVIDER_NEUTRAL {
        use wodget::providers::neutral::abi::{Delivery, Trust};
        let fixture = provider_fixture::Fixture::new(
            "http://127.0.0.1:19876",
            Delivery::Runtime,
            Trust::TrustedHost,
        );
        return (
            "examples/provider-neutral/fixture.rs".into(),
            fixture.policy,
        );
    }
    let path = policy_path(entry);
    let policy = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    (path, policy)
}

fn entries(directory: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        assert!(
            !kind.is_symlink(),
            "example inventory must not follow links"
        );
        if kind.is_dir() {
            entries(&entry.path(), out);
        } else if entry
            .path()
            .extension()
            .is_some_and(|ext| ext == "ifc" || ext == "wodget")
        {
            let source = fs::read_to_string(entry.path()).unwrap();
            let tokens = lexer::lex(&source).unwrap();
            if matches!(&tokens[0].kind, lexer::Kind::Ident(name) if name == "app") {
                out.push(entry.path().to_str().unwrap().replace('\\', "/"));
            }
        }
    }
}

fn policy_path(entry: &str) -> String {
    match entry {
        "examples/studio.wodget"
        | "examples/invalid-control-flow.wodget"
        | "examples/invalid-private-flow.wodget" => "examples/policy.json".into(),
        "examples/uix-defaults.wodget"
        | "examples/uix-events.wodget"
        | "examples/uix-outputs.wodget"
        | "examples/uix-slots.wodget" => "examples/uix-native-policy.json".into(),
        _ if entry.ends_with("/app.wodget") => entry.replace("/app.wodget", "/policy.json"),
        _ => entry.replace(".wodget", "-policy.json"),
    }
}

fn expected_profiles(entry: &str) -> [&'static str; 2] {
    match entry {
        "examples/map.wodget"
        | "examples/modules/app.wodget"
        | "examples/hello-world/app.wodget"
        | "examples/layout-slots/app.wodget"
        | "examples/crm-app/app.wodget"
        | "examples/crm-board/app.wodget"
        | "examples/crm/app.wodget"
        | "examples/ecommerce-store/app.wodget"
        | "examples/p4-company.wodget"
        | "examples/p5-company.wodget"
        | "examples/p6-workspace.wodget"
        | "examples/studio.wodget"
        | "examples/viz-d3/app.wodget" => ["ok", "ok"],
        // The website's SSN example: like Hello World, it compiles with no flow
        // contract under both profiles; its contract is checked in site/src.
        "examples/pii-flow/app.wodget" => ["ok", "ok"],
        // Migrated to idiomatic web-uix-1 typed boolean aria-expanded={expanded};
        // web-legacy expects string-typed aria-expanded and rejects with TYPE.
        "examples/chat.wodget" | "examples/crm.wodget" => ["TYPE", "ok"],
        // LAB-043: these two compile with no flow contract. Each is rejected
        // only with the contract file beside it (tests/compiler.rs).
        "examples/invalid-control-flow.wodget" | "examples/invalid-private-flow.wodget" => ["ok", "ok"],
        "examples/uix-defaults.wodget"
        | "examples/uix-outputs.wodget"
        | "examples/uix-generics.wodget"
        | "examples/ui-controls/app.wodget"
        | "examples/ui-listbox/app.wodget"
        | "examples/ui-combobox/app.wodget"
        | "examples/ui-tabs/app.wodget"
        | "examples/ui-menu/app.wodget"
        | "examples/ui-notices/app.wodget"
        | "examples/uix-references/app.wodget"
        | "examples/uix-slots.wodget"
        // The document examples, added after this list was first written,
        // use document values and host views that only web-uix-1 has.
        | "examples/document-interaction.wodget"
        | "examples/plan-review/app.wodget"
        | "examples/canvas-board/app.wodget"
        | "examples/document-editor/app.wodget"
        | "examples/tier1-charts/app.wodget"
        | "examples/tier1-themes/app.wodget"
        | "examples/viz-d3-layouts/app.wodget"
        | "examples/viz-force-network/app.wodget"
        | "examples/viz-gallery/app.wodget"
        | "examples/viz-scatter/app.wodget"
        | "examples/viz-tile-map/app.wodget" => ["UIX_PROFILE", "ok"],
        "examples/message-workspace.wodget" => ["UIX_PROFILE", "ok"],
        "examples/uix-events.wodget" => ["UIX_EVENT_POLICY", "ok"],
        // Neutral bindings are admitted only with provider inputs and an
        // operator approval; an ordinary profile check refuses them.
        PROVIDER_NEUTRAL
        | "examples/sankey-wasm-layout/app.wodget"
        | "examples/uix-document-editor.wodget"
        | "examples/uix-document-reader.wodget"
        | "examples/uix-document-values.wodget" => ["PN_INPUTS", "PN_INPUTS"],
        // Visualization and WASM-actor examples that compile cleanly under both profiles.
        "examples/viz-force-graph/app.wodget"
        | "examples/viz-plotly/app.wodget"
        | "examples/viz-sankey/app.wodget"
        | "examples/wasm-actor-prototype/apps/interactive-map/app.wodget" => ["ok", "ok"],
        "examples/uix-formatting.wodget" => ["UIX_FORMAT", "ok"],
        "examples/uix-presentation/app.wodget" => ["UIX_PROFILE", "ok"],
        "examples/uix-native.wodget" => ["UNKNOWN_TYPE", "ok"],
        // Under the label system these four were `FLOW_DENIED` in web-uix-1.
        // `intent-playground` and `p2-company` named the sink
        // `native:focus:automatic:native -> browser-focus` (F1, automatic
        // focus, presentation only). `developer-guide` and `p1-values` named
        // a write of local state through a binding action
        // (`binding:announcement`, `binding:note`; F1, local-state hop).
        // Neither sink is an endpoint a contract can name, so neither veto has
        // a successor check.
        "examples/developer-guide/app.wodget"
        | "examples/intent-playground.wodget"
        | "examples/p1-values.wodget"
        | "examples/p2-company.wodget" => ["ok", "ok"],
        _ => panic!("new example needs an explicit migration decision: {entry}"),
    }
}

#[test]
fn legacy_css_matches_recorded_foundation_digests() {
    let pins: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!("../fixtures/legacy-css-sha256.json")).unwrap();
    assert_eq!(pins.len(), 15);
    for (entry, digest) in pins {
        // Maintained examples migrated to idiomatic web-uix-1; check the pinned
        // CSS under web-uix-1 and verify identical emitted CSS under web-legacy
        // for every example that remains legacy-compatible.
        let entry = entry.replace(".ifc", ".wodget");
        let linked = source_files::load(Path::new(&entry), None).unwrap();
        let policy: Policy =
            serde_json::from_str(&fs::read_to_string(policy_path(&entry)).unwrap()).unwrap();
        let checked = linked
            .check_profile(&policy, web::profile::Profile::Uix1)
            .unwrap();
        // Stylesheet text is copied from the source, so a CRLF checkout
        // (`core.autocrlf`) puts CR into the emitted CSS. The pins are of the
        // bytes a checkout with the stored LF line endings produces.
        let css = web::emit(&checked).files["app.css"].replace("\r\n", "\n");
        assert_eq!(
            format!("{:x}", Sha256::digest(css.as_bytes())),
            digest,
            "{entry}"
        );
        if expected_profiles(&entry)[0] == "ok" {
            let legacy = linked
                .check_profile(&policy, web::profile::Profile::Legacy)
                .unwrap();
            let legacy_css = web::emit(&legacy).files["app.css"].replace("\r\n", "\n");
            assert_eq!(legacy_css, css, "legacy CSS diverged for {entry}");
        }
    }
}

#[test]
fn self_contained_presentation_assets_match_pinned_fixtures() {
    for name in ["Outfit-Regular.ttf", "OFL.txt", "synthetic.webp"] {
        assert_eq!(
            fs::read(format!("examples/uix-presentation/assets/{name}")).unwrap(),
            fs::read(format!("fixtures/uix-assets/{name}")).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn every_example_has_profile_and_stylesheet_migration_evidence() {
    let mut apps = vec![];
    entries(Path::new("examples"), &mut apps);
    apps.sort();
    let style_policy: Policy = serde_json::from_str(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    ).unwrap();
    let mut evidence = vec![];
    for entry in apps {
        let root = matches!(
            entry.as_str(),
            "examples/ui-controls/app.wodget"
                | "examples/ui-listbox/app.wodget"
                | "examples/ui-combobox/app.wodget"
                | "examples/ui-tabs/app.wodget"
                | "examples/ui-menu/app.wodget"
                | "examples/ui-notices/app.wodget"
                | "examples/plan-review/app.wodget"
                | "examples/message-workspace.wodget"
                | "examples/document-interaction.wodget"
                | "examples/canvas-board/app.wodget"
                | "examples/document-editor/app.wodget"
                | "examples/tier1-agent-ui/app.wodget"
                | "examples/tier1-agent-ui/invalid-exfil.wodget"
                | "examples/tier1-charts/app.wodget"
                | "examples/tier1-themes/app.wodget"
                | "examples/viz-d3-layouts/app.wodget"
                | "examples/viz-force-network/app.wodget"
                | "examples/viz-gallery/app.wodget"
                | "examples/viz-scatter/app.wodget"
                | "examples/viz-tile-map/app.wodget"
        )
        .then(|| Path::new("."));
        let linked = source_files::load(Path::new(&entry), root).unwrap();
        let (policy_file, policy) = policy(&entry);
        // Check the source as well as its stylesheet. UIX-only syntax must not
        // be disguised as a CSS failure.
        let mut outcomes = vec![];
        let mut styles = vec![];
        let mut program = parser::parse(
            "app \"Style audit\" {layout workspace;actor main {view {<p>Audit</p>}}}",
        )
        .unwrap();
        program.layout = linked.program.layout.clone();
        program.styles = linked.program.styles.clone();
        for (profile, expected) in [web::profile::Profile::Legacy, web::profile::Profile::Uix1]
            .into_iter()
            .zip(expected_profiles(&entry))
        {
            let outcome = match linked.check_profile(&policy, profile) {
                Ok(_) => {
                    assert_eq!(expected, "ok", "{entry} {profile:?}");
                    "ok".to_owned()
                }
                Err(error) => {
                    assert_eq!(error.code, expected, "{entry} {profile:?}: {error}");
                    format!("{}: {}", error.code, error.message)
                }
            };
            outcomes.push(outcome);
            styles.push(
                wodget::check::check_profile(&program, &style_policy, profile)
                    .map(|checked| web::emit(&checked).files["app.css"].clone())
                    .map_err(|error| format!("{}: {}", error.code, error.message)),
            );
        }
        let typed_style_example = matches!(
            entry.as_str(),
            "examples/plan-review/app.wodget" | "examples/message-workspace.wodget"
        );
        let uix_only_style_example = matches!(
            entry.as_str(),
            "examples/canvas-board/app.wodget"
                | "examples/document-editor/app.wodget"
                | "examples/tier1-agent-ui/app.wodget"
                | "examples/tier1-agent-ui/invalid-exfil.wodget"
                | "examples/tier1-charts/app.wodget"
                | "examples/tier1-themes/app.wodget"
                | "examples/viz-d3-layouts/app.wodget"
                | "examples/viz-force-network/app.wodget"
                | "examples/viz-gallery/app.wodget"
                | "examples/viz-scatter/app.wodget"
                | "examples/viz-tile-map/app.wodget"
        );
        if typed_style_example {
            assert!(
                styles[0]
                    .as_ref()
                    .unwrap_err()
                    .starts_with("STYLE_PARAMETER"),
                "{entry}: {:?}",
                styles[0]
            );
            assert!(styles[1].is_ok(), "{entry}: {:?}", styles[1]);
        } else if uix_only_style_example {
            assert!(
                styles[0]
                    .as_ref()
                    .unwrap_err()
                    .starts_with("UIX_STYLE_PROFILE"),
                "{entry}: {:?}",
                styles[0]
            );
            assert!(styles[1].is_ok(), "{entry}: {:?}", styles[1]);
        } else {
            assert!(styles[0].is_ok(), "{entry}: {:?}", styles[0]);
            assert_eq!(
                styles[0], styles[1],
                "CSS bytes differ between profiles: {entry}"
            );
        }
        println!(
            "{entry}: {outcomes:?}; stylesheet: {:?}",
            styles
                .iter()
                .map(|s| s.as_ref().map(|_| "ok"))
                .collect::<Vec<_>>()
        );
        evidence.push(serde_json::json!({"entry":entry,"policy":policy_file,"sources":linked.manifest.files,"profiles":outcomes,
            "stylesheets":styles.iter().map(|s| s.as_ref().map(|css| format!("{:x}", Sha256::digest(css.as_bytes())))).collect::<Vec<_>>() }));
    }
    fs::create_dir_all("test-output").unwrap();
    fs::write(
        "test-output/uix-example-migration.json",
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "requires UIX_BASELINE_COMPILER pointing to the documented Foundation comparison build; that build reads label-era source and cannot compile the migrated examples (LAB-043)"]
fn legacy_rendered_bytes_match_foundation_with_recorded_correctness_overlays() {
    use std::process::Command;
    let root = std::env::current_dir().unwrap();
    let baseline = std::env::var_os("UIX_BASELINE_COMPILER").expect("UIX_BASELINE_COMPILER");
    let current = env!("CARGO_BIN_EXE_wodget");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let output_root = root.join(format!("test-output/legacy-compat-{stamp}"));
    let mut apps = vec![];
    entries(Path::new("examples"), &mut apps);
    apps.sort();
    let mut evidence = vec![];
    // The provider-neutral example postdates the Foundation comparison and
    // has no policy file for `compile-web` (see `PROVIDER_NEUTRAL`).
    for entry in apps
        .into_iter()
        .filter(|entry| entry != PROVIDER_NEUTRAL && expected_profiles(entry)[0] == "ok")
    {
        let key = entry.replace(['/', '.'], "_");
        let mut outputs = vec![];
        for (label, compiler) in [
            ("before", baseline.as_os_str()),
            ("after", std::ffi::OsStr::new(current)),
        ] {
            let out = output_root.join(&key).join(label);
            let result = Command::new(compiler)
                .args(["--target-profile=web-legacy", "compile-web"])
                .arg(root.join(&entry))
                .arg(root.join(policy_path(&entry)))
                .arg(&out)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{label} {entry}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            outputs.push(out);
        }
        let mut artifacts = vec![];
        for artifact in ["index.html", "app.css", "app.js"] {
            let before = fs::read(outputs[0].join(artifact)).unwrap();
            let after = fs::read(outputs[1].join(artifact)).unwrap();
            assert_eq!(before.len(), after.len(), "{entry}: {artifact} length");
            assert!(before == after, "{entry}: {artifact} bytes");
            artifacts.push(serde_json::json!({"path":artifact,"sha256":format!("{:x}",Sha256::digest(&after))}));
        }
        evidence.push(
            serde_json::json!({"entry":entry,"policy":policy_path(&entry),"artifacts":artifacts}),
        );
    }
    assert_eq!(
        evidence.len(),
        16,
        "review newly added or removed legacy apps"
    );
    let overlays: Vec<_> = ["src/backends/web/drag/geometry.rs", "src/backends/web/drag/input.rs"]
        .into_iter().map(|path| serde_json::json!({"path":path,"sha256":format!("{:x}",Sha256::digest(fs::read(path).unwrap()))})).collect();
    fs::write("test-output/uix-m2-legacy-byte-compatibility.json",serde_json::to_vec_pretty(&serde_json::json!({
        "controlled_overlays":overlays,
        "claim":"Rendered-byte comparison after applying the same separately recorded correctness changes to both compilers; not whole-commit byte identity.",
        "examples":evidence
    })).unwrap()).unwrap();
}

#[test]
fn cli_defaults_to_web_uix_1_and_honors_web_legacy_opt_out() {
    use std::process::Command;
    assert_eq!(
        web::profile::Profile::default(),
        web::profile::Profile::Uix1
    );
    let bin = env!("CARGO_BIN_EXE_wodget");

    // Without any profile flag, UIX-1 examples pass `check`.
    let uix_default = Command::new(bin)
        .args([
            "check",
            "examples/uix-slots.wodget",
            "examples/uix-native-policy.json",
        ])
        .output()
        .unwrap();
    assert!(
        uix_default.status.success(),
        "default profile must admit web-uix-1: {}",
        String::from_utf8_lossy(&uix_default.stderr)
    );

    // Explicit `--target-profile=web-legacy` and `--profile=web-legacy` both
    // still select legacy mode: reject UIX-1 syntax and admit legacy chat.ifc.
    for flag in ["--target-profile=web-legacy", "--profile=web-legacy"] {
        let legacy_rejects_uix = Command::new(bin)
            .args([
                flag,
                "check",
                "examples/uix-slots.wodget",
                "examples/uix-native-policy.json",
            ])
            .output()
            .unwrap();
        assert!(
            !legacy_rejects_uix.status.success(),
            "{flag} must reject web-uix-1 syntax"
        );
        assert!(
            String::from_utf8_lossy(&legacy_rejects_uix.stderr).contains("UIX_PROFILE"),
            "{flag}: {}",
            String::from_utf8_lossy(&legacy_rejects_uix.stderr)
        );

        let legacy_admits_archived_chat = Command::new(bin)
            .args([
                flag,
                "check",
                "fixtures/provider-neutral/legacy-sources/chat.ifc",
                "fixtures/provider-neutral/legacy-sources/chat-policy.json",
            ])
            .output()
            .unwrap();
        assert!(
            legacy_admits_archived_chat.status.success(),
            "{flag} must admit legacy chat.ifc: {}",
            String::from_utf8_lossy(&legacy_admits_archived_chat.stderr)
        );
    }

    // Default web-uix-1 rejects legacy string-typed aria-expanded in archived chat.ifc.
    let default_rejects_legacy_chat = Command::new(bin)
        .args([
            "check",
            "fixtures/provider-neutral/legacy-sources/chat.ifc",
            "fixtures/provider-neutral/legacy-sources/chat-policy.json",
        ])
        .output()
        .unwrap();
    assert!(
        !default_rejects_legacy_chat.status.success(),
        "default web-uix-1 must reject legacy string-typed aria-expanded"
    );
    assert!(
        String::from_utf8_lossy(&default_rejects_legacy_chat.stderr).contains("UIX_ATTRIBUTE_TYPE"),
        "{}",
        String::from_utf8_lossy(&default_rejects_legacy_chat.stderr)
    );
}

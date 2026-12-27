//! Deterministic integration tests for the Opinionated Local-SVG Charts Library
//! (`libraries/charts/`) and the interactive Wodget Charts Gallery (`examples/tier1-charts/`).
//!
//! Test evidence only (C1 boundary): verifies canonical formatting, `web-uix-1`
//! admission, zero-capability isolation, and `compile-wasm` artifact invariants.

use serde_json::Value;
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy,
    language::formatter::format as format_wodget,
    source_files,
    wasm::{WIR_MAGIC, WasmEmitOptions, compile_wasm_linked},
    web::profile::Profile,
};

const CHART_LIBRARY_FILES: &[&str] = &[
    "libraries/charts/types.wodget",
    "libraries/charts/math.wodget",
    "libraries/charts/bar-chart.wodget",
    "libraries/charts/area-line-chart.wodget",
    "libraries/charts/radar-chart.wodget",
    "libraries/charts/donut-chart.wodget",
    "libraries/charts/sparkline.wodget",
    "libraries/charts/styles.wodget",
];

const GALLERY_ENTRY: &str = "examples/tier1-charts/app.wodget";
const GALLERY_POLICY: &str = "examples/tier1-charts/policy.json";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-tier1-charts-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn tier1_charts_sources_are_formatted_and_capability_free() {
    let root = repo_root();

    for rel in CHART_LIBRARY_FILES
        .iter()
        .copied()
        .chain(std::iter::once(GALLERY_ENTRY))
    {
        let path = root.join(rel);
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"))
            .replace("\r\n", "\n");
        let formatted =
            format_wodget(&raw).unwrap_or_else(|e| panic!("failed to format {rel}: {e}"));
        assert_eq!(
            raw, formatted,
            "{rel} is not canonically formatted; run `cargo run --locked -- fmt {rel}`"
        );
    }

    for rel in CHART_LIBRARY_FILES {
        let raw = fs::read_to_string(root.join(rel)).expect("read chart module");
        assert!(
            !raw.contains("capability "),
            "{rel} must remain 100% capability-free"
        );
        for forbidden in [
            "<foreignObject",
            "<script",
            "<style",
            "<animate",
            "<filter",
            "<use",
        ] {
            assert!(
                !raw.contains(forbidden),
                "{rel} must not contain disallowed SVG tag {forbidden}"
            );
        }
    }
}

#[test]
fn tier1_charts_gallery_checks_and_compiles_to_wasm_under_web_uix_1() {
    let root = repo_root();
    let entry = root.join(GALLERY_ENTRY);
    let policy_raw = fs::read_to_string(root.join(GALLERY_POLICY)).expect("read policy.json");
    let policy = Policy::from_json(&policy_raw).expect("parse policy.json");

    thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let linked =
                source_files::load(&entry, Some(&root)).expect("load linked gallery modules");

            // 1. Strict web-uix-1 check must pass cleanly with zero errors.
            linked
                .check_profile(&policy, Profile::Uix1)
                .expect("tier1-charts gallery must pass web-uix-1 check");

            // 2. Compile to WebAssembly under web-uix-1 (0 B app.js, 0 B ses.js).
            let bundle = compile_wasm_linked(
                &linked,
                &policy,
                Profile::Uix1,
                None,
                &WasmEmitOptions::default(),
            )
            .expect("tier1-charts gallery must compile to WASM under web-uix-1");

            assert!(
                !bundle.manifest.ses_required,
                "WASM bundle must not require SES"
            );
            assert!(
                !bundle.manifest.artifacts.contains_key("app.js"),
                "WASM bundle must emit 0 B app.js"
            );
            assert!(
                !bundle.manifest.artifacts.contains_key("ses.js"),
                "WASM bundle must emit 0 B ses.js"
            );
            assert_eq!(bundle.manifest.actor_count, 1);
            assert_eq!(bundle.manifest.actor_names, vec!["gallery"]);
            assert!(
                bundle.manifest.actor_grants.is_empty(),
                "gallery actor must hold zero capability grants"
            );
            assert!(
                bundle.broker_plans.is_empty(),
                "gallery must have zero network broker plans"
            );

            // Validate emitted per-actor WIR binary header and non-trivial payload.
            assert!(
                bundle.app_wir.is_none(),
                "per-actor isolated bundle must not emit aggregate app.wir"
            );
            let actor_wirs: Vec<(&String, &Vec<u8>)> = bundle
                .binary_files
                .iter()
                .filter(|(name, _)| name.starts_with("actor-") && name.ends_with(".wir"))
                .collect();
            assert!(
                !actor_wirs.is_empty(),
                "per-actor isolated bundle must emit actor WIR slice(s)"
            );
            let total_wir_bytes: usize = actor_wirs
                .iter()
                .map(|(name, bytes)| {
                    assert!(
                        bytes.starts_with(WIR_MAGIC),
                        "{name} must start with WIR_MAGIC"
                    );
                    bytes.len()
                })
                .sum();
            assert!(
                total_wir_bytes > 4_096,
                "compiled actor WIR slices should be non-trivial, got {total_wir_bytes} bytes",
            );

            // Validate emitted CSS preserves publication-grade chart tokens & media rules.
            let css = &bundle.app_css;
            assert!(
                !css.contains("url("),
                "emitted app.css must contain no url()"
            );
            for needle in [
                ".wc-card",
                ".wc-bar-rect",
                ".wc-donut-seg",
                ".wc-radar-ring",
                ".wc-spark-svg",
                "prefers-color-scheme",
                "prefers-reduced-motion",
                "tabular-nums",
            ] {
                assert!(css.contains(needle), "emitted app.css missing `{needle}`");
            }

            // Validate manifest.json parses and matches emitted bundle metadata.
            let manifest_json: Value =
                serde_json::from_str(&bundle.manifest_json).expect("parse manifest.json");
            assert_eq!(manifest_json["ses_required"], Value::Bool(false));
            assert_eq!(manifest_json["actor_count"], Value::from(1));
            assert!(manifest_json["artifacts"]["actor-0.wir"].is_object());
            assert!(manifest_json["artifacts"].get("app.wir").is_none());
            assert!(manifest_json["artifacts"]["app.css"].is_object());
            assert!(manifest_json["artifacts"]["dom-shell.mjs"].is_object());
            assert!(manifest_json["artifacts"].get("app.js").is_none());
            assert!(manifest_json["artifacts"].get("ses.js").is_none());

            // Validate standalone HTML shell.
            let html = bundle.index_html.as_deref().expect("standalone index.html");
            assert!(html.contains("app.css"));
            assert!(html.contains("dom-shell.mjs"));
            assert!(html.contains("manifest.json"));
        })
        .expect("spawn compile thread")
        .join()
        .expect("compile thread panicked");
}

#[test]
fn tier1_charts_cli_fmt_check_and_compile_wasm_succeed() {
    let root = repo_root();
    let bin = env!("CARGO_BIN_EXE_wodget");

    // 1. `wodget fmt --check` on every chart module and gallery entry.
    for rel in CHART_LIBRARY_FILES
        .iter()
        .copied()
        .chain(std::iter::once(GALLERY_ENTRY))
    {
        let output = Command::new(bin)
            .args(["fmt", "--check"])
            .arg(root.join(rel))
            .output()
            .expect("run wodget fmt --check");
        assert!(
            output.status.success(),
            "wodget fmt --check failed for {rel}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // 2. `wodget --root <repo> --target-profile=web-uix-1 check` on gallery.
    let check_out = Command::new(bin)
        .arg("--root")
        .arg(&root)
        .args(["--target-profile=web-uix-1", "check"])
        .arg(root.join(GALLERY_ENTRY))
        .arg(root.join(GALLERY_POLICY))
        .output()
        .expect("run wodget check");
    assert!(
        check_out.status.success(),
        "wodget check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check_out.stdout),
        String::from_utf8_lossy(&check_out.stderr)
    );

    // 3. `wodget --root <repo> --target-profile=web-uix-1 compile-wasm` on gallery.
    let out_dir = unique_temp_dir("cli-wasm");
    let compile_out = Command::new(bin)
        .arg("--root")
        .arg(&root)
        .args(["--target-profile=web-uix-1", "compile-wasm"])
        .arg(root.join(GALLERY_ENTRY))
        .arg(root.join(GALLERY_POLICY))
        .arg(&out_dir)
        .output()
        .expect("run wodget compile-wasm");
    assert!(
        compile_out.status.success(),
        "wodget compile-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );

    assert!(out_dir.join("actor-0.wir").is_file(), "missing actor-0.wir");
    assert!(
        !out_dir.join("app.wir").exists(),
        "per-actor bundle must not emit app.wir"
    );
    assert!(out_dir.join("app.css").is_file(), "missing app.css");
    assert!(
        out_dir.join("manifest.json").is_file(),
        "missing manifest.json"
    );
    assert!(
        out_dir.join("dom-shell.mjs").is_file(),
        "missing dom-shell.mjs"
    );
    assert!(out_dir.join("index.html").is_file(), "missing index.html");
    assert!(
        !out_dir.join("app.js").exists(),
        "app.js must not be emitted"
    );
    assert!(
        !out_dir.join("ses.js").exists(),
        "ses.js must not be emitted"
    );

    let wir_bytes = fs::read(out_dir.join("actor-0.wir")).expect("read actor-0.wir");
    assert!(wir_bytes.starts_with(WIR_MAGIC));
    let manifest_text = fs::read_to_string(out_dir.join("manifest.json")).expect("read manifest");
    let manifest: Value = serde_json::from_str(&manifest_text).expect("valid manifest.json");
    assert_eq!(manifest["ses_required"], Value::Bool(false));

    let _ = fs::remove_dir_all(&out_dir);
}

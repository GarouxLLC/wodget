//! Explicit real-Chromium test gate; discovering zero cases is a failure.
use crate::{build, digest, process};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::Duration,
};
const GRAPH_CASES: [&str; 2] = [
    "flow_evidence_browser::formal_corpus_capability_delivery_controls_native_activation",
    "flow_evidence_browser::formal_corpus_capability_delivery_controls_reference_eligibility",
];
const FETCH_CASES: [&str; 5] = [
    "actor_fetch_mediation_browser::confined_fetch_query_mutation_and_stream_match_model_in_both_deliveries",
    "actor_fetch_mediation_browser::confined_fetch_authority_and_request_denials_have_no_native_dispatch",
    "actor_fetch_mediation_browser::confined_fetch_retirement_before_and_after_dispatch_matches_model",
    "actor_fetch_mediation_browser::confined_fetch_instances_cannot_share_facets_or_reuse_invocation_strings",
    "actor_fetch_mediation_browser::confined_fetch_mount_rejects_wrong_binding_plan_and_approval_before_startup",
];
pub fn run(root: &Path, out: &Path, fetch: bool) -> Result<(), Box<dyn std::error::Error>> {
    run_suite(root, out, if fetch { Suite::Fetch } else { Suite::Graph })
}

pub fn release(root: &Path, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    run_suite(root, out, Suite::Release)
}

#[derive(Clone, Copy)]
enum Suite {
    Graph,
    Fetch,
    Release,
}

fn run_suite(root: &Path, out: &Path, suite: Suite) -> Result<(), Box<dyn std::error::Error>> {
    let root = root.canonicalize()?;
    if out.exists() {
        return Err("browser output must be new".into());
    }
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    let mut files = Vec::new();
    for directory in [
        "src",
        "tests",
        "crates/flow-kernel-checked/src",
        "crates/fetch-boundary-checked/src",
        "crates/actor-wasm-runtime/src",
        "crates/fetch-broker-wasm/src",
        "crates/gateway-capability-wasm/src",
        "crates/wodget-dom-vocab/src",
        "harnesses/release-hardening/src",
    ] {
        crate::sources(&root.join(directory), &mut files)?;
    }
    files.extend(
        [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "vendor/ses-2.3.0.umd.min.js",
            "verification/actor-fetch/runtime-sources.json",
        ]
        .map(|p| root.join(p)),
    );
    let mut sources = BTreeMap::new();
    for path in files {
        sources.insert(
            path.strip_prefix(&root)?
                .to_string_lossy()
                .replace('\\', "/"),
            digest(&fs::read(path)?),
        );
    }
    let mut reports = Vec::new();
    let runs = match suite {
        Suite::Fetch => 40,
        Suite::Graph => 8,
        Suite::Release => 12,
    };
    if matches!(suite, Suite::Fetch) {
        reports.push(group(
            &root,
            &out,
            "",
            &FETCH_CASES,
            "actor_fetch_mediation_browser::",
            36,
        )?);
        let control = "pn_runtime_browser::pn_conformance_observes_trusted_ambient_violations_and_confined_denial";
        reports.push(group(&root, &out, "scope-", &[control], control, 4)?);
    } else if matches!(suite, Suite::Graph) {
        reports.push(group(
            &root,
            &out,
            "",
            &GRAPH_CASES,
            "flow_evidence_browser::",
            8,
        )?);
    } else {
        let guides = [
            "developer_guide_browser::developer_guide_hello_world_updates_bindings_actions_and_branches",
            "developer_guide_browser::developer_guide_edits_save_privately_and_publish_to_the_reader",
        ];
        reports.push(group(
            &root,
            &out,
            "tutorial-",
            &guides,
            "developer_guide_browser::",
            2,
        )?);
        for (prefix, case, count) in [
            (
                "composition-",
                "composition_map_chart_keyboard_pointer_identity_and_disposal",
                1,
            ),
            (
                "keys-",
                "composition_browser_key_planner_matches_reference",
                1,
            ),
            (
                "focus-",
                "renderer_native_drafts_composition_focus_and_blur",
                1,
            ),
            (
                "navigation-",
                "navigation_typed_urls_history_encoding_and_subscription_lifetime",
                1,
            ),
            (
                "modes-",
                "pn_runtime_browser::pn_source_delivery_modes_preserve_semantics_and_fresh_instances",
                4,
            ),
            (
                "session-",
                "pn_runtime_browser::pn_mount_session_generation_retires_calls_and_closes_subscription_races",
                1,
            ),
            (
                "stream-",
                "composition_stream_replacement_invalid_frames_and_page_disposal",
                1,
            ),
        ] {
            reports.push(group(&root, &out, prefix, &[case], case, count)?);
        }
    }
    for (path, hash) in &sources {
        if digest(&fs::read(root.join(path))?) != *hash {
            return Err(format!("source changed during browser gate: {path}").into());
        }
    }
    fs::write(
        out.join("report.json"),
        serde_json::to_vec_pretty(
            &json!({"schema":2,"status":"browser_correspondence_test_evidence_only","sources":sources,"groups":reports,"browser_runs":runs,"driver_sha256":digest(&fs::read(std::env::current_exe()?)?)}),
        )?,
    )?;
    println!(
        "Chromium correspondence passed: {} concrete runs; test evidence only",
        runs
    );
    Ok(())
}

fn group(
    root: &Path,
    out: &Path,
    prefix: &str,
    cases: &[&str],
    filter: &str,
    runs: usize,
) -> Result<Value, Box<dyn std::error::Error>> {
    let mut list = build::cargo(root)?;
    list.args([
        "test",
        "--locked",
        "--offline",
        "--test",
        "browser",
        filter,
        "--",
        "--list",
        "--ignored",
    ]);
    let discovery = format!("{prefix}discovery");
    let chromium = format!("{prefix}chromium");
    if !process::run(&mut list, out, &discovery, Duration::from_secs(300))?.success() {
        return Err("browser test discovery failed".into());
    }
    let text = fs::read_to_string(out.join(format!("{discovery}.stdout")))?;
    let found: BTreeSet<_> = text
        .lines()
        .filter_map(|s| s.strip_suffix(": test"))
        .collect();
    if found != cases.iter().copied().collect() {
        return Err("missing or unexpected browser correspondence cases".into());
    }
    let mut command = build::cargo(root)?;
    command.args([
        "test",
        "--locked",
        "--offline",
        "--test",
        "browser",
        filter,
        "--",
        "--ignored",
        "--test-threads=1",
        "--nocapture",
    ]);
    if !process::run(&mut command, out, &chromium, Duration::from_secs(900))?.success() {
        return Err("Chromium correspondence failed".into());
    }
    let bytes = fs::read(out.join(format!("{chromium}.stdout")))?;
    let text = std::str::from_utf8(&bytes)?;
    if !text.contains(&format!(
        "test result: ok. {} passed; 0 failed; 0 ignored;",
        cases.len()
    )) || text.matches("Real browser PASS:").count() != runs
    {
        return Err("incomplete Chromium case/run evidence".into());
    }
    let mut observed = Vec::new();
    let mut identities = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for line in text.lines() {
        let Some((_, path)) = line.split_once("Real browser PASS: ") else {
            continue;
        };
        let result = Path::new(path.trim()).canonicalize()?;
        let run = result
            .parent()
            .ok_or("missing browser evidence directory")?;
        if result.file_name().is_none_or(|n| n != "result.html")
            || run.parent() != Some(root.join("test-output").as_path())
        {
            return Err("browser evidence outside expected test-output root".into());
        }
        crate::gate::ordinary_file(run)?;
        if !paths.insert(run.to_path_buf()) {
            return Err("reused browser evidence directory".into());
        }
        let version: Value = serde_json::from_slice(&fs::read(run.join("browser-version.json"))?)?;
        let launcher: Value =
            serde_json::from_slice(&fs::read(run.join("browser-launcher.json"))?)?;
        for key in ["product", "revision", "jsVersion", "protocolVersion"] {
            if version[key].as_str().is_none_or(str::is_empty) {
                return Err("missing browser identity".into());
            }
        }
        if launcher["sha256"].as_str().is_none_or(|s| s.len() != 64) {
            return Err("missing browser launcher hash".into());
        }
        identities.insert(serde_json::to_string(
            &json!({"version":version,"launcher":launcher}),
        )?);
        let mut artifacts = BTreeMap::new();
        for file in [
            "result.html",
            "network.json",
            "effects.json",
            "browser-version.json",
            "browser-launcher.json",
            "actor-fetch-correspondence.json",
            "actor-fetch-scope-control.json",
        ] {
            let path = run.join(file);
            if path.exists() {
                crate::gate::ordinary_file(&path)?;
                artifacts.insert(file, digest(&fs::read(path)?));
            }
        }
        if filter.starts_with("actor_fetch_")
            && !artifacts.contains_key("actor-fetch-correspondence.json")
        {
            return Err("missing model correspondence record".into());
        }
        if prefix == "scope-" && !artifacts.contains_key("actor-fetch-scope-control.json") {
            return Err("missing scope control record".into());
        }
        observed.push(json!({"directory":run.strip_prefix(root)?.to_string_lossy().replace('\\',"/"),"artifacts":artifacts}));
    }
    if observed.len() != runs || identities.len() != 1 {
        return Err("incomplete runs or browser changed during correspondence".into());
    }
    Ok(
        json!({"cases":cases,"browser_runs":runs,"stdout_file":format!("{chromium}.stdout"),"stdout_sha256":digest(&bytes),"browser_identity":serde_json::from_str::<Value>(identities.first().unwrap())?,"observations":observed}),
    )
}

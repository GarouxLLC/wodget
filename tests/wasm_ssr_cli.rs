//! CLI and manifest integration tests for Wodget Option A HTML streaming
//! (`--enable-ssr`) and Option B AOT forward-compatibility (Precaution P1).

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(windows)]
use wodget::wasm::read_generation_state;
use wodget::wasm::{ActorIsolationMode, RuntimeRefs, WasmManifest};

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn strip_js_comments(source: &str) -> String {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    if !parsed.errors.is_empty() {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0usize;
    for comment in &parsed.program.comments {
        let start = comment.span.start as usize;
        let end = comment.span.end as usize;
        if start >= cursor && end <= source.len() {
            out.push_str(&source[cursor..start]);
            cursor = end;
        }
    }
    out.push_str(&source[cursor..]);
    out
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-wasm-ssr-cli-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn enable_ssr_cli_compile_wasm_emits_stream_swap_manifest_preloads_and_strict_csp() {
    let out = unique_temp_dir("compile-wasm");
    let output = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "wodget --enable-ssr compile-wasm failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Zero app.js / zero ses.js
    assert!(!out.join("app.js").exists(), "app.js must never be emitted");
    assert!(!out.join("ses.js").exists(), "ses.js must never be emitted");

    // stream-swap.mjs is emitted and matches manifest SHA-256 & runtime ref
    let swap_path = out.join("stream-swap.mjs");
    assert!(swap_path.is_file(), "stream-swap.mjs must be emitted");
    let swap_bytes = fs::read(&swap_path).unwrap();
    let swap_src = String::from_utf8(swap_bytes.clone()).unwrap();
    let swap_code = strip_js_comments(&swap_src);
    assert!(swap_code.contains("__WODGET_FLUSH_SWAPS__"));
    assert!(swap_code.contains("__WODGET_STOP_STREAM_SWAP__"));
    assert!(swap_code.contains("__WODGET_PREHYDRATE_JOURNAL__"));
    assert!(
        !swap_code.contains("innerHTML")
            && !swap_code.contains("eval(")
            && !swap_code.contains("Function("),
        "stream-swap.mjs must not use innerHTML, eval, or Function"
    );

    let manifest_raw = fs::read_to_string(out.join("manifest.json")).unwrap();
    let manifest: WasmManifest = serde_json::from_str(&manifest_raw).unwrap();
    let swap_digest = manifest
        .artifacts
        .get("stream-swap.mjs")
        .expect("stream-swap.mjs digest recorded in manifest.artifacts");
    assert_eq!(swap_digest.bytes, swap_bytes.len());
    assert_eq!(swap_digest.sha256, sha256_hex(&swap_bytes));
    assert_eq!(
        manifest.runtime.stream_swap.as_deref(),
        Some("./stream-swap.mjs")
    );
    assert_eq!(manifest.actor_isolation, Some(ActorIsolationMode::PerActor));
    assert_eq!(manifest.runtime.wir, None);
    assert!(!out.join("app.wir").exists());
    assert!(!manifest.artifacts.contains_key("app.wir"));
    assert!(
        manifest.dom_shell_features.has_hydration,
        "dom_shell_features.has_hydration must be enabled"
    );

    // dom-shell.mjs carries hydration runtime hooks
    let dom_shell = fs::read_to_string(out.join("dom-shell.mjs")).unwrap();
    assert!(dom_shell.contains("HydrationMismatchError"));

    // index.html has modulepreload/preload tags and strict CSP with zero inline scripts
    let index_html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        index_html.contains("<link rel=\"modulepreload\" href=\"/dom-shell.mjs\">"),
        "index.html missing dom-shell.mjs modulepreload"
    );
    assert!(
        !index_html.contains("href=\"/app.wir\""),
        "default per-actor isolated index.html must omit unused /app.wir preload"
    );
    assert!(
        manifest.dom_shell_features.has_per_actor_isolation,
        "default compile-wasm must enable per-actor isolation"
    );
    assert!(
        manifest.runtime.actor_modules.is_some(),
        "default compile-wasm must emit manifest.runtime.actor_modules"
    );
    assert!(
        manifest.relays.is_some(),
        "default compile-wasm must emit manifest.relays"
    );
    assert!(
        index_html.contains("script-src 'self' 'wasm-unsafe-eval'; style-src 'self'"),
        "index.html missing strict CSP"
    );
    assert!(
        !index_html.contains("'unsafe-inline'") && !index_html.contains("'unsafe-eval'"),
        "index.html must not allow unsafe-inline or unsafe-eval"
    );
    assert_eq!(
        index_html.matches("<script").count(),
        1,
        "index.html should contain only the single external dom-shell.mjs script tag"
    );
    assert!(index_html.contains("<script type=\"module\" src=\"/dom-shell.mjs\"></script>"));

    // Verify --enable-ssr works with compile-wasm-embed and --target=wasm compile too
    let embed_out = unique_temp_dir("compile-wasm-embed");
    let embed_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "compile-wasm-embed",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&embed_out)
        .output()
        .unwrap();
    assert!(
        embed_res.status.success(),
        "wodget --enable-ssr compile-wasm-embed failed: {}",
        String::from_utf8_lossy(&embed_res.stderr)
    );
    assert!(!embed_out.join("index.html").exists());
    assert!(embed_out.join("stream-swap.mjs").is_file());
    let embed_manifest: WasmManifest =
        serde_json::from_str(&fs::read_to_string(embed_out.join("manifest.json")).unwrap())
            .unwrap();
    assert!(embed_manifest.dom_shell_features.has_hydration);
    assert_eq!(
        embed_manifest.runtime.stream_swap.as_deref(),
        Some("./stream-swap.mjs")
    );

    let target_flag_out = unique_temp_dir("target-wasm-compile");
    let target_flag_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--target=wasm",
            "--enable-ssr",
            "compile",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&target_flag_out)
        .output()
        .unwrap();
    assert!(
        target_flag_res.status.success(),
        "wodget --target=wasm --enable-ssr compile failed: {}",
        String::from_utf8_lossy(&target_flag_res.stderr)
    );
    assert!(target_flag_out.join("stream-swap.mjs").is_file());

    // Default CSR compile-wasm omits stream-swap.mjs and keeps has_hydration false
    let csr_out = unique_temp_dir("csr-default");
    let csr_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&csr_out)
        .output()
        .unwrap();
    assert!(csr_res.status.success());
    assert!(!csr_out.join("stream-swap.mjs").exists());
    let csr_manifest: WasmManifest =
        serde_json::from_str(&fs::read_to_string(csr_out.join("manifest.json")).unwrap()).unwrap();
    assert!(!csr_manifest.dom_shell_features.has_hydration);
    assert_eq!(csr_manifest.runtime.stream_swap, None);

    fs::remove_dir_all(out).unwrap();
    fs::remove_dir_all(embed_out).unwrap();
    fs::remove_dir_all(target_flag_out).unwrap();
    fs::remove_dir_all(csr_out).unwrap();
}

#[test]
fn enable_ssr_cli_fails_closed_for_non_wasm_targets_and_duplicates() {
    let out = unique_temp_dir("reject-web");

    for args in [
        vec![
            "--enable-ssr",
            "compile-web",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
        vec![
            "--enable-ssr",
            "compile",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
    ] {
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .arg(&out)
            .output()
            .unwrap();
        assert!(
            !res.status.success(),
            "expected failure for args {:?}",
            args
        );
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(
            stderr.contains("--enable-ssr requires a WASM compile target"),
            "unexpected stderr for {:?}: {stderr}",
            args
        );
    }

    let check_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "check",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .output()
        .unwrap();
    assert!(!check_res.status.success());
    assert!(
        String::from_utf8_lossy(&check_res.stderr)
            .contains("--enable-ssr requires a WASM compile target")
    );

    let dup_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "--enable-ssr",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(!dup_res.status.success());
    assert!(
        String::from_utf8_lossy(&dup_res.stderr)
            .contains("--enable-ssr must be supplied at most once")
    );

    // Passing --target=wasm and/or --enable-ssr with `providers-compile --experimental`
    // must fail closed instead of silently falling through to Classic PN2 JS/SES emission.
    for (args, expected_err) in [
        (
            vec![
                "--target=wasm",
                "--enable-ssr",
                "providers-compile",
                "--experimental",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                "missing-pkg.json",
                "missing-approval.json",
                "missing-build.json",
                ".",
            ],
            "--target=wasm is not supported with `providers-compile --experimental`",
        ),
        (
            vec![
                "--target=wasm",
                "providers-compile",
                "--experimental",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                "missing-pkg.json",
                "missing-approval.json",
                "missing-build.json",
                ".",
            ],
            "--target=wasm is not supported with `providers-compile --experimental`",
        ),
        (
            vec![
                "--enable-ssr",
                "providers-compile",
                "--experimental",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                "missing-pkg.json",
                "missing-approval.json",
                "missing-build.json",
                ".",
            ],
            "--enable-ssr requires a WASM compile target",
        ),
    ] {
        let exp_out = unique_temp_dir("reject-exp");
        let exp_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .arg(&exp_out)
            .output()
            .unwrap();
        assert!(
            !exp_res.status.success(),
            "expected failure for args {:?}",
            args
        );
        let stderr = String::from_utf8_lossy(&exp_res.stderr);
        assert!(
            stderr.contains(expected_err),
            "unexpected stderr for {:?}: {stderr}",
            args
        );
        assert!(
            !exp_out.join("app.mjs").exists() && !exp_out.join("ses.js").exists(),
            "rejected experimental command must not emit Classic JS/SES files"
        );
        fs::remove_dir_all(exp_out).unwrap();
    }

    fs::remove_dir_all(out).unwrap();
}

#[test]
fn wasm_manifest_option_b_deserializes_cleanly_when_runtime_wir_is_omitted() {
    let out = unique_temp_dir("option-b-p1");
    let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "--no-per-actor-isolation",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "compile-wasm failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let raw = fs::read_to_string(out.join("manifest.json")).unwrap();
    let mut json_val: Value = serde_json::from_str(&raw).unwrap();
    let runtime_obj = json_val["runtime"]
        .as_object_mut()
        .expect("manifest.runtime object");
    assert_eq!(
        runtime_obj.remove("wir").as_ref().and_then(Value::as_str),
        Some("./app.wir")
    );
    runtime_obj.insert(
        "actor_wasm".to_owned(),
        Value::String("./app.wasm".to_owned()),
    );

    let option_b_json = serde_json::to_string(&json_val).unwrap();
    let parsed: WasmManifest =
        serde_json::from_str(&option_b_json).expect("WasmManifest must deserialize without wir");
    assert_eq!(parsed.runtime.wir, None);
    assert_eq!(parsed.runtime.actor_wasm, "./app.wasm");
    assert_eq!(
        parsed.runtime.stream_swap.as_deref(),
        Some("./stream-swap.mjs")
    );
    assert!(parsed.dom_shell_features.has_hydration);

    let reserialized_runtime: Value = serde_json::to_value(&parsed.runtime).unwrap();
    assert!(
        reserialized_runtime.get("wir").is_none(),
        "omitted runtime.wir must not be re-serialized"
    );

    let minimal_refs: RuntimeRefs = serde_json::from_str(
        r#"{"actor_wasm":"./app.wasm","broker_wasm":"./fetch_broker_wasm.wasm","css":"./app.css","dom_shell":"./dom-shell.mjs"}"#,
    )
    .expect("minimal Option B RuntimeRefs");
    assert_eq!(minimal_refs.wir, None);
    assert_eq!(minimal_refs.stream_swap, None);

    fs::remove_dir_all(out).unwrap();
}

#[test]
fn minify_js_cli_defaults_on_and_supports_explicit_flags_and_rejection() {
    let default_out = unique_temp_dir("minify-default");
    let explicit_out = unique_temp_dir("minify-explicit");
    let unmin_out = unique_temp_dir("minify-off");

    for (args, out_dir) in [
        (
            vec![
                "--enable-ssr",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &default_out,
        ),
        (
            vec![
                "--enable-ssr",
                "--no-minify-js",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &unmin_out,
        ),
    ] {
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .arg(out_dir)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "wodget {:?} failed: {}",
            args,
            String::from_utf8_lossy(&res.stderr)
        );
    }

    let explicit_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--enable-ssr",
            "--minify-js",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&explicit_out)
        .output()
        .unwrap();

    let default_shell = fs::read_to_string(default_out.join("dom-shell.mjs")).unwrap();
    let unmin_shell = fs::read_to_string(unmin_out.join("dom-shell.mjs")).unwrap();
    let default_swap = fs::read_to_string(default_out.join("stream-swap.mjs")).unwrap();
    let unmin_swap = fs::read_to_string(unmin_out.join("stream-swap.mjs")).unwrap();

    #[cfg(feature = "minify-js")]
    {
        assert!(
            explicit_res.status.success(),
            "wodget --minify-js failed: {}",
            String::from_utf8_lossy(&explicit_res.stderr)
        );
        let explicit_shell = fs::read_to_string(explicit_out.join("dom-shell.mjs")).unwrap();
        assert_eq!(
            default_shell, explicit_shell,
            "--minify-js must match default minified dom-shell.mjs"
        );
        assert!(
            default_shell.len() < unmin_shell.len(),
            "default minified dom-shell.mjs ({} B) must be smaller than --no-minify-js ({} B)",
            default_shell.len(),
            unmin_shell.len()
        );
        let explicit_swap = fs::read_to_string(explicit_out.join("stream-swap.mjs")).unwrap();
        assert_eq!(default_swap, explicit_swap);
        assert!(
            default_swap.len() < unmin_swap.len(),
            "default minified stream-swap.mjs ({} B) must be smaller than --no-minify-js ({} B)",
            default_swap.len(),
            unmin_swap.len()
        );
    }

    #[cfg(not(feature = "minify-js"))]
    {
        assert!(
            !explicit_res.status.success(),
            "--minify-js must fail closed when built without the `minify-js` feature"
        );
        let stderr = String::from_utf8_lossy(&explicit_res.stderr);
        assert!(
            stderr.contains("--minify-js requires the `minify-js` Cargo feature"),
            "unexpected stderr for --minify-js without feature: {stderr}"
        );
        assert_eq!(
            default_shell, unmin_shell,
            "default build without `minify-js` feature must match --no-minify-js"
        );
        assert_eq!(default_swap, unmin_swap);
    }

    assert!(default_shell.contains("export async function mount("));
    assert!(default_shell.contains("HydrationMismatchError"));
    assert!(unmin_swap.contains("function flushPendingSwaps("));
    assert!(default_swap.contains("__WODGET_FLUSH_SWAPS__"));

    // Manifest digests must match the emitted bytes in both modes.
    for dir in [&default_out, &unmin_out] {
        let manifest: WasmManifest =
            serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        for rel in ["dom-shell.mjs", "stream-swap.mjs"] {
            let bytes = fs::read(dir.join(rel)).unwrap();
            let entry = manifest.artifacts.get(rel).expect("artifact digest");
            assert_eq!(entry.bytes, bytes.len());
            assert_eq!(entry.sha256, sha256_hex(&bytes));
        }
    }

    // Fail-closed CLI rejections: conflicts, duplicates, and non-WASM targets.
    let bad_out = unique_temp_dir("minify-bad");
    for (args, expected) in [
        (
            vec![
                "--minify-js",
                "--no-minify-js",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--minify-js and --no-minify-js cannot be combined",
        ),
        (
            vec![
                "--minify-js",
                "--minify-js",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--minify-js must be supplied at most once",
        ),
        (
            vec![
                "--no-minify-js",
                "--no-minify-js",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--no-minify-js must be supplied at most once",
        ),
        (
            vec![
                "--minify-js",
                "compile",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--minify-js and --no-minify-js require a WASM compile target",
        ),
        (
            vec![
                "--no-minify-js",
                "check",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            "--minify-js and --no-minify-js require a WASM compile target",
        ),
    ] {
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .output()
            .unwrap();
        assert!(!res.status.success(), "expected failure for {args:?}");
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(
            stderr.contains(expected),
            "unexpected stderr for {args:?}: {stderr}"
        );
    }

    fs::remove_dir_all(default_out).unwrap();
    let _ = fs::remove_dir_all(explicit_out);
    fs::remove_dir_all(unmin_out).unwrap();
    let _ = fs::remove_dir_all(bad_out);
}

#[test]
fn per_actor_isolation_cli_defaults_on_and_supports_explicit_flags_and_rejection() {
    let default_out = unique_temp_dir("isolation-default");
    let explicit_out = unique_temp_dir("isolation-explicit");
    let legacy_out = unique_temp_dir("isolation-legacy");
    let embed_legacy_out = unique_temp_dir("isolation-embed-legacy");
    let target_wasm_legacy_out = unique_temp_dir("isolation-target-wasm-legacy");

    let mut outputs: Vec<(Vec<&str>, String)> = Vec::new();
    for (args, out_dir) in [
        (
            vec![
                "--no-minify-js",
                "compile-wasm",
                "examples/layout-slots/app.wodget",
                "examples/layout-slots/policy.json",
            ],
            &default_out,
        ),
        (
            vec![
                "--no-minify-js",
                "--per-actor-isolation",
                "compile-wasm",
                "examples/layout-slots/app.wodget",
                "examples/layout-slots/policy.json",
            ],
            &explicit_out,
        ),
        (
            vec![
                "--no-minify-js",
                "--no-per-actor-isolation",
                "compile-wasm",
                "examples/layout-slots/app.wodget",
                "examples/layout-slots/policy.json",
            ],
            &legacy_out,
        ),
        (
            vec![
                "--no-per-actor-isolation",
                "compile-wasm-embed",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &embed_legacy_out,
        ),
        (
            vec![
                "--target=wasm",
                "--no-per-actor-isolation",
                "compile",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &target_wasm_legacy_out,
        ),
    ] {
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .arg(out_dir)
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "wodget {:?} failed: {}",
            args,
            String::from_utf8_lossy(&res.stderr)
        );
        outputs.push((args, String::from_utf8_lossy(&res.stdout).into_owned()));
    }
    assert!(
        outputs[0].1.contains("actor_isolation=per_actor"),
        "default compile-wasm summary must report actor_isolation=per_actor: {}",
        outputs[0].1
    );
    assert!(
        !outputs[0].1.contains("WASM_SHARED_ACTOR_VM"),
        "default per-actor compile-wasm must not emit WASM_SHARED_ACTOR_VM warning: {}",
        outputs[0].1
    );
    assert!(
        outputs[2].1.contains("actor_isolation=shared")
            && outputs[2].1.contains("0 slices")
            && outputs[2].1.contains("WASM_SHARED_ACTOR_VM"),
        "--no-per-actor-isolation summary must report shared mode, 0 slices, and WASM_SHARED_ACTOR_VM warning: {}",
        outputs[2].1
    );

    // 1. Default compile-wasm emits per-actor slices, actor_modules, relays, real sha256 pins, and NO app.wir.
    let default_manifest_raw = fs::read_to_string(default_out.join("manifest.json")).unwrap();
    let explicit_manifest_raw = fs::read_to_string(explicit_out.join("manifest.json")).unwrap();
    assert_eq!(
        default_manifest_raw, explicit_manifest_raw,
        "--per-actor-isolation must produce identical manifest.json to default compile-wasm"
    );
    assert!(
        !default_out.join("app.wir").exists(),
        "default per-actor compile-wasm must not write app.wir"
    );
    let default_manifest: WasmManifest = serde_json::from_str(&default_manifest_raw).unwrap();
    assert_eq!(
        default_manifest.actor_isolation,
        Some(ActorIsolationMode::PerActor)
    );
    assert_eq!(default_manifest.runtime.wir, None);
    assert!(!default_manifest.artifacts.contains_key("app.wir"));
    assert!(default_manifest.dom_shell_features.has_per_actor_isolation);
    let actor_modules = default_manifest
        .runtime
        .actor_modules
        .as_ref()
        .expect("default compile-wasm must emit runtime.actor_modules");
    assert_eq!(actor_modules.len(), default_manifest.actor_count);
    assert!(
        actor_modules.len() >= 2,
        "layout-slots example should exercise multiple isolated actors"
    );
    for (idx, m) in actor_modules.iter().enumerate() {
        assert_eq!(
            m.sha256.len(),
            64,
            "actor_modules[{idx}].sha256 must be a valid 64-hex catalog digest, never empty"
        );
        let wir_name = format!("actor-{idx}.wir");
        let wir_path = default_out.join(&wir_name);
        assert!(
            wir_path.is_file(),
            "missing emitted per-actor slice {wir_name}"
        );
        assert_eq!(m.wir.as_deref(), Some(format!("./{wir_name}").as_str()));
        let bytes = fs::read(&wir_path).unwrap();
        let digest_entry = default_manifest
            .artifacts
            .get(&wir_name)
            .expect("per-actor slice digest in manifest.artifacts");
        assert_eq!(digest_entry.bytes, bytes.len());
        assert_eq!(digest_entry.sha256, sha256_hex(&bytes));
    }
    assert!(
        default_manifest.relays.is_some(),
        "default compile-wasm must emit manifest.relays"
    );
    let default_shell = fs::read_to_string(default_out.join("dom-shell.mjs")).unwrap();
    let explicit_shell = fs::read_to_string(explicit_out.join("dom-shell.mjs")).unwrap();
    assert_eq!(default_shell, explicit_shell);
    assert_eq!(default_manifest.host_abi_version, Some(1));
    // Both loaders inspect the export. Only the staged bridge calls it.
    assert!(default_shell.contains(".broker_host_step("));
    assert!(!default_shell.contains("broker_begin_relay_drain"));
    let default_html = fs::read_to_string(default_out.join("index.html")).unwrap();
    assert!(!default_html.contains("href=\"/app.wir\""));

    // 2. `--no-per-actor-isolation` emits legacy shared-VM bundle without actor_modules/relays/slices.
    assert!(legacy_out.join("app.wir").is_file());
    let legacy_manifest_raw = fs::read_to_string(legacy_out.join("manifest.json")).unwrap();
    let legacy_manifest: WasmManifest = serde_json::from_str(&legacy_manifest_raw).unwrap();
    assert_eq!(
        legacy_manifest.actor_isolation,
        Some(ActorIsolationMode::Shared)
    );
    assert_eq!(legacy_manifest.runtime.wir.as_deref(), Some("./app.wir"));
    assert!(!legacy_manifest.dom_shell_features.has_per_actor_isolation);
    assert_eq!(legacy_manifest.runtime.actor_modules, None);
    assert_eq!(legacy_manifest.relays, None);
    assert_eq!(legacy_manifest.host_abi_version, None);
    assert!(!legacy_manifest_raw.contains("\"actor_modules\""));
    assert!(!legacy_manifest_raw.contains("\"relays\""));
    assert!(!legacy_out.join("actor-0.wir").exists());
    let legacy_shell = fs::read_to_string(legacy_out.join("dom-shell.mjs")).unwrap();
    assert!(!legacy_shell.contains(".broker_host_step("));
    assert!(!legacy_shell.contains("drainRelayQueue"));
    assert!(!legacy_shell.contains("broker_begin_relay_drain"));
    let legacy_html = fs::read_to_string(legacy_out.join("index.html")).unwrap();
    assert!(
        legacy_html.contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
    );

    for dir in [&embed_legacy_out, &target_wasm_legacy_out] {
        let m: WasmManifest =
            serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        assert!(!m.dom_shell_features.has_per_actor_isolation);
        assert_eq!(m.runtime.actor_modules, None);
        assert_eq!(m.relays, None);
        assert!(!dir.join("actor-0.wir").exists());
    }

    // 3. Fail-closed CLI rejections: conflicts, duplicates, and non-WASM targets.
    let bad_out = unique_temp_dir("isolation-bad");
    for (args, expected) in [
        (
            vec![
                "--per-actor-isolation",
                "--no-per-actor-isolation",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--per-actor-isolation and --no-per-actor-isolation cannot be combined",
        ),
        (
            vec![
                "--per-actor-isolation",
                "--per-actor-isolation",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--per-actor-isolation must be supplied at most once",
        ),
        (
            vec![
                "--no-per-actor-isolation",
                "--no-per-actor-isolation",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--no-per-actor-isolation must be supplied at most once",
        ),
        (
            vec![
                "--per-actor-isolation",
                "compile",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target",
        ),
        (
            vec![
                "--no-per-actor-isolation",
                "check",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target",
        ),
        (
            vec![
                "--per-actor-isolation=true",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--per-actor-isolation does not accept a value",
        ),
        (
            vec![
                "--no-per-actor-isolation=false",
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                bad_out.to_str().unwrap(),
            ],
            "--no-per-actor-isolation does not accept a value",
        ),
        (
            vec![
                "--per-actor-isolation",
                "serve",
                bad_out.to_str().unwrap(),
                "0",
            ],
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target",
        ),
        (
            vec![
                "--no-per-actor-isolation",
                "serve",
                bad_out.to_str().unwrap(),
                "0",
            ],
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target",
        ),
        (
            vec![
                "--per-actor-isolation",
                "providers-compile",
                "--experimental",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
                "missing-pkg.json",
                "missing-approval.json",
                "missing-build.json",
                ".",
                bad_out.to_str().unwrap(),
            ],
            "--per-actor-isolation and --no-per-actor-isolation require a WASM compile target",
        ),
    ] {
        let res = Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(&args)
            .output()
            .unwrap();
        assert!(!res.status.success(), "expected failure for {args:?}");
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(
            stderr.contains(expected),
            "unexpected stderr for {args:?}: {stderr}"
        );
    }

    fs::remove_dir_all(default_out).unwrap();
    fs::remove_dir_all(explicit_out).unwrap();
    fs::remove_dir_all(legacy_out).unwrap();
    fs::remove_dir_all(embed_legacy_out).unwrap();
    fs::remove_dir_all(target_wasm_legacy_out).unwrap();
    let _ = fs::remove_dir_all(bad_out);
}

#[test]
fn cli_compile_wasm_preserves_user_actor_01_wir_and_prunes_only_manifest_owned_wir() {
    let out = unique_temp_dir("finding3-cli-publish");
    let user_actor_01 = out.join("actor-01.wir");
    fs::write(&user_actor_01, b"USER_OWNED_ACTOR_01_WIR").unwrap();

    // 1. Multi-actor isolated build (layout-slots) writes actor-0.wir, actor-1.wir, ...
    let res_multi = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "compile-wasm",
            "examples/layout-slots/app.wodget",
            "examples/layout-slots/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        res_multi.status.success(),
        "layout-slots compile-wasm failed: {}",
        String::from_utf8_lossy(&res_multi.stderr)
    );
    assert!(out.join("actor-0.wir").is_file());
    assert!(out.join("actor-1.wir").is_file());
    assert!(out.join("actor-2.wir").is_file());
    assert_eq!(
        fs::read(&user_actor_01).unwrap(),
        b"USER_OWNED_ACTOR_01_WIR"
    );

    // 2. Shrinking rebuild (hello-world, 2 actors) prunes compiler-owned actor-2.wir
    //    while preserving unrelated user file actor-01.wir.
    let res_two = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        res_two.status.success(),
        "hello-world compile-wasm failed: {}",
        String::from_utf8_lossy(&res_two.stderr)
    );
    assert!(out.join("actor-0.wir").is_file());
    assert!(out.join("actor-1.wir").is_file());
    assert!(
        !out.join("actor-2.wir").exists(),
        "stale compiler-owned actor-2.wir must be pruned"
    );
    assert_eq!(
        fs::read(&user_actor_01).unwrap(),
        b"USER_OWNED_ACTOR_01_WIR",
        "unrelated user file actor-01.wir must never be pruned by filename pattern"
    );

    // 3. Switching to shared mode prunes compiler-owned actor-0.wir and actor-1.wir,
    //    writes app.wir, and preserves actor-01.wir.
    let res_shared = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "--no-per-actor-isolation",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        res_shared.status.success(),
        "shared compile-wasm failed: {}",
        String::from_utf8_lossy(&res_shared.stderr)
    );
    assert!(out.join("app.wir").is_file());
    assert!(!out.join("actor-0.wir").exists());
    assert!(!out.join("actor-1.wir").exists());
    assert_eq!(
        fs::read(&user_actor_01).unwrap(),
        b"USER_OWNED_ACTOR_01_WIR"
    );

    fs::remove_dir_all(out).unwrap();
}

#[test]
fn cli_compile_wasm_runtime_dir_rejects_malformed_wasm_without_touching_live_bundle() {
    let out = unique_temp_dir("finding4-cli-rt");
    let bad_rt = unique_temp_dir("finding4-cli-bad-rt");

    // Seed a valid live bundle first.
    let seed = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(seed.status.success());
    let prior_manifest = fs::read(out.join("manifest.json")).unwrap();
    let prior_wir = fs::read(out.join("actor-0.wir")).unwrap();

    // Provide malformed (header-only) WASM binaries in --runtime-dir.
    fs::write(bad_rt.join("actor_wasm_runtime.wasm"), b"\0asm\x01\0\0\0").unwrap();
    fs::write(bad_rt.join("fetch_broker_wasm.wasm"), b"\0asm\x01\0\0\0").unwrap();

    let bad_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            &format!("--runtime-dir={}", bad_rt.display()),
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        !bad_res.status.success(),
        "header-only WASM without required exports must fail closed"
    );
    let stderr = String::from_utf8_lossy(&bad_res.stderr);
    assert!(
        stderr.contains("WASM_RUNTIME_INVALID"),
        "expected WASM_RUNTIME_INVALID in stderr, got: {stderr}"
    );
    // Live bundle must remain bit-for-bit intact!
    assert_eq!(fs::read(out.join("manifest.json")).unwrap(), prior_manifest);
    assert_eq!(fs::read(out.join("actor-0.wir")).unwrap(), prior_wir);

    // First build into a non-existent destination must leave zero partial files.
    let fresh_out = out.join("never-created");
    let fresh_res = Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args([
            &format!("--runtime-dir={}", bad_rt.display()),
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ])
        .arg(&fresh_out)
        .output()
        .unwrap();
    assert!(!fresh_res.status.success());
    assert!(
        !fresh_out.exists(),
        "failed compile-wasm with invalid --runtime-dir must leave zero partial output"
    );

    fs::remove_dir_all(out).unwrap();
    fs::remove_dir_all(bad_rt).unwrap();
}

#[cfg(windows)]
#[test]
fn f4_cli_windows_contention_warns_persists_pending_cleanup_and_retries_safely() {
    use std::os::windows::fs::OpenOptionsExt;

    let run_cli = |args: &[&str], out_dir: &PathBuf| {
        Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(args)
            .arg(out_dir)
            .output()
            .unwrap()
    };

    // Case 1: Shared -> Isolated while `app.wir` is held with FILE_SHARE_READ only (no delete share)
    // -> exit 0, visible stderr warning naming `app.wir` & recovery instructions, new isolated
    // generation active, `state.json` records pending cleanup -> release lock -> identical unchanged
    // rebuild in a fresh CLI process deletes root `app.wir` while preserving retained shared snapshot!
    let out1 = unique_temp_dir("f4-win-retry");
    let seed = run_cli(
        &[
            "--no-per-actor-isolation",
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
        &out1,
    );
    assert!(
        seed.status.success(),
        "initial shared compile-wasm failed: {}",
        String::from_utf8_lossy(&seed.stderr)
    );
    let shared_state = read_generation_state(&out1).unwrap().unwrap();
    let shared_gen_id = shared_state.active_generation.clone();
    let app_wir_path = out1.join("app.wir");
    let orig_app_wir = fs::read(&app_wir_path).unwrap();
    let orig_app_wir_sha = sha256_hex(&orig_app_wir);

    {
        let _lock_app_wir = fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ only (forbids delete)
            .open(&app_wir_path)
            .unwrap();

        let switch_iso = run_cli(
            &[
                "compile-wasm",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &out1,
        );
        assert!(
            switch_iso.status.success(),
            "post-commit cleanup contention must still exit 0: {}",
            String::from_utf8_lossy(&switch_iso.stderr)
        );
        let stderr = String::from_utf8_lossy(&switch_iso.stderr);
        assert!(
            stderr.contains("app.wir"),
            "CLI stderr must warn about locked stale `app.wir`: {stderr}"
        );
        assert!(
            stderr.contains("recovery:"),
            "CLI stderr must include recovery instructions: {stderr}"
        );
        let live_manifest: WasmManifest =
            serde_json::from_str(&fs::read_to_string(out1.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(
            live_manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(out1.join("actor-0.wir").is_file());
        assert!(app_wir_path.is_file());

        let pending_state = read_generation_state(&out1).unwrap().unwrap();
        assert_eq!(pending_state.pending_cleanup.len(), 1);
        assert_eq!(pending_state.pending_cleanup[0].path, "app.wir");
        assert_eq!(pending_state.pending_cleanup[0].sha256, orig_app_wir_sha);
        assert_eq!(pending_state.pending_cleanup[0].bytes, orig_app_wir.len());
    }

    // Lock released: identical unchanged rebuild in a fresh CLI process must prune root `app.wir`!
    let unchanged_retry = run_cli(
        &[
            "compile-wasm",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
        &out1,
    );
    assert!(unchanged_retry.status.success());
    let retry_stderr = String::from_utf8_lossy(&unchanged_retry.stderr);
    assert!(
        !retry_stderr.contains("app.wir"),
        "clean retry should emit zero app.wir cleanup warnings: {retry_stderr}"
    );
    assert!(
        !app_wir_path.exists(),
        "fresh unchanged CLI rebuild must finish pruning stale root app.wir"
    );
    let cleaned_state = read_generation_state(&out1).unwrap().unwrap();
    assert!(cleaned_state.pending_cleanup.is_empty());
    assert!(
        wodget::wasm::read_generation_entry(&out1, &shared_gen_id, "app.wir", 4 * 1024 * 1024)
            .unwrap()
            .is_some(),
        "older retained shared generation snapshot must keep its own immutable app.wir"
    );

    // Case 2: User replaces stale `app.wir` before retry -> fresh unchanged rebuild MUST preserve it!
    let out2 = unique_temp_dir("f4-win-user-replace");
    assert!(
        run_cli(
            &[
                "--no-per-actor-isolation",
                "compile-wasm-embed",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &out2,
        )
        .status
        .success()
    );
    {
        let _lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(out2.join("app.wir"))
            .unwrap();
        let res = run_cli(
            &[
                "compile-wasm-embed",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &out2,
        );
        assert!(res.status.success());
        assert!(String::from_utf8_lossy(&res.stderr).contains("app.wir"));
    }
    fs::write(out2.join("app.wir"), b"USER_CUSTOM_REPLACEMENT_BYTES").unwrap();
    let retry_user = run_cli(
        &[
            "compile-wasm-embed",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
        &out2,
    );
    assert!(retry_user.status.success());
    assert_eq!(
        fs::read(out2.join("app.wir")).unwrap(),
        b"USER_CUSTOM_REPLACEMENT_BYTES",
        "user-replaced app.wir must be preserved on unchanged CLI rebuild"
    );
    assert!(
        read_generation_state(&out2)
            .unwrap()
            .unwrap()
            .pending_cleanup
            .is_empty()
    );

    // Case 3: Newly referenced `app.wir` (switching back to shared) MUST be preserved!
    let out3 = unique_temp_dir("f4-win-re-ref");
    assert!(
        run_cli(
            &[
                "--target=wasm",
                "--no-per-actor-isolation",
                "compile",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &out3,
        )
        .status
        .success()
    );
    {
        let _lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(out3.join("app.wir"))
            .unwrap();
        let res = run_cli(
            &[
                "--target=wasm",
                "compile",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ],
            &out3,
        );
        assert!(res.status.success());
        assert!(String::from_utf8_lossy(&res.stderr).contains("app.wir"));
    }
    let back_shared = run_cli(
        &[
            "--target=wasm",
            "--no-per-actor-isolation",
            "compile",
            "examples/hello-world/app.wodget",
            "examples/hello-world/policy.json",
        ],
        &out3,
    );
    assert!(back_shared.status.success());
    assert!(
        out3.join("app.wir").is_file(),
        "app.wir must be preserved when switching back to shared mode"
    );
    assert!(
        read_generation_state(&out3)
            .unwrap()
            .unwrap()
            .pending_cleanup
            .is_empty()
    );

    let _ = fs::remove_dir_all(out1);
    let _ = fs::remove_dir_all(out2);
    let _ = fs::remove_dir_all(out3);
}

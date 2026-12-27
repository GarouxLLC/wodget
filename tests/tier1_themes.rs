use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use wodget::{check::Policy, language::modules, wasm::WIR_MAGIC, web::profile::Profile};

const THEME_SOURCES: &[&str] = &[
    "libraries/themes/fonts.wodget",
    "libraries/themes/tokens.wodget",
    "libraries/themes/corollary.wodget",
    "libraries/themes/monolith.wodget",
    "libraries/themes/atelier.wodget",
    "libraries/themes/obsidian.wodget",
    "libraries/themes/uswds.wodget",
    "libraries/themes/motion.wodget",
    "examples/tier1-themes/app.wodget",
];

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-tier1-themes-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_wodget(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args(args)
        .output()
        .expect("run wodget binary")
}

#[test]
fn theme_and_showcase_sources_pass_wodget_fmt_check() {
    let mut args = vec!["fmt", "--check"];
    args.extend_from_slice(THEME_SOURCES);
    let output = run_wodget(&args);
    assert!(
        output.status.success(),
        "wodget fmt --check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn tier1_themes_showcase_checks_cleanly_under_web_uix_1() {
    let output = run_wodget(&[
        "--root",
        ".",
        "--target-profile=web-uix-1",
        "check",
        "examples/tier1-themes/app.wodget",
        "examples/tier1-themes/policy.json",
    ]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "check failed under web-uix-1:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("Admitted program"),
        "expected admission message, got: {stdout}"
    );
    assert!(
        stderr.trim().is_empty(),
        "expected zero diagnostics on stderr, got: {stderr}"
    );
}

#[test]
fn tier1_themes_showcase_compiles_to_zero_js_wasm_bundle_with_themes_fonts_and_motion() {
    let out_dir = unique_temp_dir("wasm-bundle");
    let out_str = out_dir.to_string_lossy().into_owned();
    let output = run_wodget(&[
        "--root",
        ".",
        "--target-profile=web-uix-1",
        "compile-wasm",
        "examples/tier1-themes/app.wodget",
        "examples/tier1-themes/policy.json",
        &out_str,
    ]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "compile-wasm failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("0 B app.js, 0 B ses.js"),
        "expected zero-JS WASM summary, got: {stdout}"
    );

    for required in [
        "manifest.json",
        "actor-0.wir",
        "app.css",
        "dom-shell.mjs",
        "index.html",
    ] {
        let path = out_dir.join(required);
        assert!(
            path.is_file(),
            "missing required WASM bundle artifact {}",
            path.display()
        );
    }
    assert!(
        !out_dir.join("app.wir").exists(),
        "default per-actor isolated bundle must not emit aggregate app.wir"
    );
    assert!(
        !out_dir.join("app.js").exists(),
        "WASM bundle must not emit app.js"
    );
    assert!(
        !out_dir.join("ses.js").exists(),
        "WASM bundle must not emit ses.js"
    );

    let actor_wir = fs::read(out_dir.join("actor-0.wir")).expect("read actor-0.wir");
    assert!(
        actor_wir.starts_with(WIR_MAGIC),
        "actor-0.wir must begin with WIR magic header"
    );

    let manifest_raw = fs::read_to_string(out_dir.join("manifest.json")).expect("read manifest");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_raw).expect("parse manifest.json");
    let assets = manifest["assets"]
        .as_object()
        .expect("manifest.assets object");
    assert!(
        assets.len() >= 3,
        "expected bundled Outfit font assets in manifest.json, got {}",
        assets.len()
    );
    assert!(
        assets.keys().any(|k| k.contains("outfit_regular"))
            && assets.keys().any(|k| k.contains("outfit_medium"))
            && assets.keys().any(|k| k.contains("outfit_semibold")),
        "expected Outfit regular/medium/semibold assets in manifest.json: {:?}",
        assets.keys().collect::<Vec<_>>()
    );

    let html = fs::read_to_string(out_dir.join("index.html")).expect("read index.html");
    assert!(
        html.contains("font-src 'self'"),
        "expected self-hosted font CSP directive in index.html"
    );
    assert!(
        html.contains("rel=\"preload\" as=\"font\""),
        "expected font preload tags in index.html"
    );

    let css = fs::read_to_string(out_dir.join("app.css")).expect("read app.css");
    for expected in [
        "@font-face{font-family:ifc-font-",
        ".theme-corollary",
        ".theme-monolith",
        ".theme-atelier",
        ".theme-obsidian",
        ".theme-uswds",
        "--w-primary:#005ea2",
        "--w-rail:#162e51",
        "--w-ground:#f4f6f4",
        "--w-ink:#262b26",
        "--w-accent:#12786a",
        "--w-violet:#5a2fd0",
        "--w-warn:#9a7325",
        "@media (prefers-color-scheme: dark)",
        "@media (prefers-reduced-motion: reduce)",
        "@keyframes ifc-animation-w-kf-enter-fade",
        "@keyframes ifc-animation-w-kf-enter-rise",
        "@keyframes ifc-animation-w-kf-pop-reveal",
        "@keyframes ifc-animation-w-kf-badge-pop",
        "@keyframes ifc-animation-w-kf-shake-error",
        "@keyframes ifc-animation-w-kf-pulse-ok",
        "@keyframes ifc-animation-w-kf-shimmer",
        ".w-enter-fade",
        ".w-enter-rise",
        ".w-pop-reveal",
        ".w-badge-pop",
        ".w-shake-error",
        ".w-pulse-ok",
        ".w-lift-card",
        ".w-shimmer",
        "cubic-bezier(0.34, 1.56, 0.64, 1)",
        ".ui-tabs",
        ".ui-combobox",
        ".ui-menu-panel",
        ".ui-listbox",
        ".ui-notice-success",
        ".ui-disclosure-trigger",
        ".ui-field-input",
        ".ui-split-pane",
        ".ui-comment-composer",
        ".ui-selection-toolbar",
        ".ui-document-outline",
        ".ui-anchored-popover",
    ] {
        assert!(
            css.contains(expected),
            "app.css missing expected rule/token `{expected}`"
        );
    }

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn pure_css_themes_check_independently_with_tokens_and_motion_under_web_uix_1() {
    let policy: Policy = serde_json::from_str(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .expect("minimal policy");

    let tokens =
        fs::read_to_string(Path::new("libraries/themes/tokens.wodget")).expect("tokens.ifc");
    let motion =
        fs::read_to_string(Path::new("libraries/themes/motion.wodget")).expect("motion.ifc");

    for (theme_name, theme_path) in [
        ("monolith", "libraries/themes/monolith.wodget"),
        ("atelier", "libraries/themes/atelier.wodget"),
        ("obsidian", "libraries/themes/obsidian.wodget"),
        ("uswds", "libraries/themes/uswds.wodget"),
    ] {
        let theme_src = fs::read_to_string(Path::new(theme_path)).expect("read theme module");
        let app_src = format!(
            r#"app "Single Theme" {{
  import "../../libraries/themes/tokens.wodget";
  import "../../{theme_path}";
  import "../../libraries/themes/motion.wodget";
  layout stage;
  actor main {{
    view {{
      <div class="w-theme theme-{theme_name}">
        <div class="w-card w-enter-rise">
          <p>Hello</p>
        </div>
      </div>
    }}
  }}
}}"#
        );
        let sources = BTreeMap::from([
            ("examples/single-theme/app.wodget".to_owned(), app_src),
            ("libraries/themes/tokens.wodget".to_owned(), tokens.clone()),
            (theme_path.to_owned(), theme_src),
            ("libraries/themes/motion.wodget".to_owned(), motion.clone()),
        ]);
        let linked = modules::link("examples/single-theme/app.wodget", &sources)
            .unwrap_or_else(|e| panic!("theme {theme_name} link failed: {e}"));
        linked
            .check_profile(&policy, Profile::Uix1)
            .unwrap_or_else(|e| panic!("theme {theme_name} failed web-uix-1 check: {e}"));
    }
}

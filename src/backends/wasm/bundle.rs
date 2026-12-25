//! Deterministic WebAssembly bundle emission (`WasmBundle`) for both standalone
//! (`compile-wasm`) and embeddable (`compile-wasm-embed`) targets.
//!
//! Emits ZERO `app.js` and ZERO `ses.js`.

use crate::{
    Diagnostic,
    artifacts::{Artifacts, digest, portable_path},
    backends::{
        wasm::{
            dom_shell::{self, DomShellFeatures},
            ir_encode,
            manifest::{
                ArtifactDigest, RuntimeRefs, WasmManifest, build_manifest_checked,
                derive_broker_with_neutral, wir_version_from_bytes,
            },
        },
        web::{ApplicationBase, html, styles::animations},
    },
    boundary::admission as boundary,
    check::{Checked, Policy},
    providers::neutral::{admission::ProviderChecked, plans::CheckedPlan},
};
use fetch_boundary_checked::{dispatch::Plan as BrokerPlan, effect_plan::Policy as BrokerPolicy};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Options controlling WASM target emission.
#[derive(Clone, Debug)]
pub struct WasmEmitOptions {
    /// Explicit application value policy. Omission inherits the admitted build or defaults to bounded.
    pub value_profile: Option<super::ValueProfile>,
    /// Application base URL path (default `"/"`).
    pub base: ApplicationBase,
    /// When `true`, emit an embeddable module bundle (`app.wir`, `app.css`,
    /// `dom-shell.mjs`, `manifest.json`) without `index.html`.
    pub embed: bool,
    /// Optional directory containing prebuilt `actor_wasm_runtime.wasm` and
    /// `fetch_broker_wasm.wasm` to copy into the output bundle.
    pub runtime_dir: Option<PathBuf>,
    /// URL/path recorded in `manifest.json` for `actor_wasm_runtime.wasm`.
    pub actor_wasm_url: String,
    /// URL/path recorded in `manifest.json` for `fetch_broker_wasm.wasm`.
    pub broker_wasm_url: String,
    /// Optional approved provider-neutral transport plans keyed by `plan_digest`
    /// for lowering exact `Transport::Neutral` routes into `fetch-boundary-checked`.
    pub neutral_plans: BTreeMap<String, CheckedPlan>,
    /// Optional explicit source-pin inventory JSON override for `fetch_profile`
    /// classification (defaults to the built-in `verification/actor-fetch/runtime-sources.json`).
    pub source_pins: Option<String>,
    /// When `true`, enable SSR hydration support in `dom-shell.mjs` and emit
    /// the standalone CSP-safe streaming swapper (`stream-swap.mjs`).
    pub enable_ssr: bool,
    /// When `true` (default when compiled with the `minify-js` Cargo feature),
    /// minify emitted WASM shell JavaScript (`dom-shell.mjs` and
    /// `stream-swap.mjs`) with Oxc. Explicitly requesting `true` when the
    /// `minify-js` feature is disabled fails closed.
    pub minify_js: bool,
}

impl Default for WasmEmitOptions {
    fn default() -> Self {
        Self {
            base: ApplicationBase::default(),
            value_profile: None,
            embed: false,
            runtime_dir: None,
            actor_wasm_url: "./actor_wasm_runtime.wasm".to_owned(),
            broker_wasm_url: "./fetch_broker_wasm.wasm".to_owned(),
            neutral_plans: BTreeMap::new(),
            source_pins: None,
            enable_ssr: false,
            minify_js: dom_shell::JS_MINIFICATION_AVAILABLE,
        }
    }
}

impl WasmEmitOptions {
    /// Options for an embeddable module bundle (`compile-wasm-embed`).
    pub fn embed() -> Self {
        Self {
            embed: true,
            ..Self::default()
        }
    }
}

/// Complete deterministic output of compiling a checked Wodget program to
/// WebAssembly.
pub struct WasmBundle {
    pub app_wir: Vec<u8>,
    pub app_css: String,
    pub dom_shell_mjs: String,
    pub index_html: Option<String>,
    pub manifest: WasmManifest,
    pub manifest_json: String,
    pub binary_files: BTreeMap<String, Vec<u8>>,
    pub extra_text_files: BTreeMap<String, String>,
    pub broker_policy: BrokerPolicy,
    pub broker_plans: Vec<BrokerPlan>,
    pub warnings: Vec<Diagnostic>,
}

impl WasmBundle {
    /// Writes the complete deterministic WASM bundle into `out_dir`.
    /// Never emits `app.js` or `ses.js`.
    pub fn write_to(&self, out_dir: &Path) -> io::Result<()> {
        fs::create_dir_all(out_dir)?;
        fs::write(out_dir.join("app.wir"), &self.app_wir)?;
        fs::write(out_dir.join("app.css"), &self.app_css)?;
        fs::write(out_dir.join("dom-shell.mjs"), &self.dom_shell_mjs)?;
        fs::write(out_dir.join("manifest.json"), &self.manifest_json)?;
        if let Some(html) = &self.index_html {
            fs::write(out_dir.join("index.html"), html)?;
        }
        for (rel, text) in &self.extra_text_files {
            write_portable_file(out_dir, rel, text.as_bytes())?;
        }
        for (rel, bytes) in &self.binary_files {
            write_portable_file(out_dir, rel, bytes)?;
        }
        Ok(())
    }

    /// Attaches prebuilt actor runtime (`actor_wasm_runtime_core.wasm` for `"core"`
    /// bundles when available, otherwise `actor_wasm_runtime.wasm`) and
    /// `fetch_broker_wasm.wasm` from `runtime_dir` (if present) and updates
    /// `manifest.json` digests.
    pub fn attach_runtime_dir(&mut self, runtime_dir: &Path) -> io::Result<()> {
        let actor_filename = if !self.manifest.needs_doc_engine
            && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file()
        {
            self.manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
            "actor_wasm_runtime_core.wasm"
        } else {
            "actor_wasm_runtime.wasm"
        };
        for filename in [actor_filename, "fetch_broker_wasm.wasm"] {
            let src = runtime_dir.join(filename);
            if src.is_file() {
                let bytes = fs::read(&src)?;
                self.manifest.artifacts.insert(
                    filename.to_owned(),
                    ArtifactDigest {
                        bytes: bytes.len(),
                        sha256: digest(&bytes),
                    },
                );
                self.binary_files.insert(filename.to_owned(), bytes);
            }
        }
        self.manifest_json = serde_json::to_string_pretty(&self.manifest)
            .map_err(|e| io::Error::other(format!("manifest serialization failed: {e}")))?;
        Ok(())
    }
}

fn write_portable_file(root: &Path, rel: &str, bytes: &[u8]) -> io::Result<()> {
    if !portable_path(rel) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("non-portable artifact path `{rel}`"),
        ));
    }
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)
}

/// Emits compiled CSS matching `crate::backends::web::css::emit(checked, "")`
/// without invoking JS or SES emitters.
pub fn emit_css(checked: &Checked<'_>) -> String {
    let mut css = String::from(
        "*{box-sizing:border-box}body{margin:0}input,textarea,button{font:inherit}button:focus-visible,input:focus-visible,textarea:focus-visible{outline:3px solid #6d73ff;outline-offset:3px}[data-compartment]{min-width:0}\n",
    );
    css.push_str("[data-drag-source]{touch-action:none;user-select:none}[data-dragging=true]{opacity:.45}[data-drag-over=true]{outline:2px solid #1961ed;outline-offset:-2px}.lab-drag-overlay{position:fixed!important;z-index:2147483647!important;pointer-events:none!important;opacity:.9;box-shadow:0 8px 24px #0003}.lab-drag-layer{display:contents}.lab-drag-insertion{position:fixed;height:3px;background:#1961ed;z-index:2147483647;pointer-events:none}.lab-drag-fallback{background:#fff;color:#222;padding:8px;border:1px solid #888}.lab-drag-status{position:fixed;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}\n");
    for font in &checked.program.fonts {
        let declaration = checked
            .program
            .assets
            .iter()
            .find(|asset| asset.name == font.regular)
            .expect("checked font reference");
        let symbol = crate::assets::source::symbol(&checked.program, declaration);
        let asset = checked
            .assets
            .manifest
            .assets
            .iter()
            .find(|asset| asset.symbol == symbol)
            .expect("checked font payload");
        css.push_str(&format!(
            "@font-face{{font-family:{};src:url(\"{}\");font-weight:{};font-style:{};font-display:{};}}\n",
            crate::assets::source::font_family(&font.name),
            asset.path,
            font.weight,
            font.style,
            font.display
        ));
    }
    let mut styles = checked.program.styles.iter().peekable();
    while let Some(style) = styles.next() {
        if let Some(p) = &style.parameter {
            css.push_str(&format!(":root{{{}:{}{};}}\n", p.name, p.initial, p.unit));
            continue;
        }
        for condition in &style.media {
            css.push_str("@media ");
            css.push_str(condition);
            css.push('{');
        }
        if let Some(name) = &style.keyframes {
            css.push_str("@keyframes ");
            css.push_str(&animations::emitted_name(name));
            css.push('{');
        }
        css.push_str(&style.selector);
        css.push('{');
        for (key, value) in &style.properties {
            css.push_str(key);
            css.push(':');
            css.push_str(&animations::emitted_value(key, value));
            css.push(';');
        }
        css.push_str("}\n");
        if style.keyframes.is_some() {
            while styles.peek().is_some_and(|next| {
                next.keyframes == style.keyframes
                    && next.media == style.media
                    && next.span == style.span
            }) {
                let next = styles.next().unwrap();
                css.push_str(&next.selector);
                css.push('{');
                for (key, value) in &next.properties {
                    css.push_str(key);
                    css.push(':');
                    css.push_str(value);
                    css.push(';');
                }
                css.push_str("}\n");
            }
            css.push('}');
        }
        for _ in &style.media {
            css.push('}');
        }
    }
    css
}

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` for HTML
/// streaming (minified by default).
pub fn emit_stream_swap_mjs() -> String {
    dom_shell::emit_stream_swap_mjs()
}

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` for HTML
/// streaming, optionally minified.
pub fn emit_stream_swap_mjs_with_options(minify: bool) -> String {
    dom_shell::emit_stream_swap_mjs_with_options(minify)
}

/// Escapes serialized JSON for safe embedding inside a
/// `<script type="application/json">` element (preventing `</script>` breakout,
/// HTML comment parsing, and JS line separator hazards while remaining valid
/// RFC 8259 JSON for `JSON.parse()`).
pub fn escape_json_for_html_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Emits the standalone HTML shell with strict CSP (`script-src 'self' 'wasm-unsafe-eval'`),
/// zero inline scripts, zero `app.js`, and zero `ses.js`.
pub fn emit_index_html(checked: &Checked<'_>, base: &ApplicationBase) -> String {
    emit_index_html_with_origins(
        checked,
        base,
        &BTreeMap::new(),
        &BTreeSet::new(),
        Some("app.wir"),
    )
}

fn emit_index_html_with_origins(
    checked: &Checked<'_>,
    base: &ApplicationBase,
    origins: &BTreeMap<String, usize>,
    img_origins: &BTreeSet<String>,
    wir_rel: Option<&str>,
) -> String {
    let base_str = base.as_str();
    let connect_src = if origins.is_empty() {
        "'self'".to_owned()
    } else {
        let mut s = String::from("'self'");
        for orig in origins.keys() {
            s.push(' ');
            s.push_str(orig);
        }
        s
    };
    let img_src = if img_origins.is_empty() {
        "'self'".to_owned()
    } else {
        let mut s = String::from("'self'");
        for orig in img_origins {
            s.push(' ');
            s.push_str(orig);
        }
        s
    };
    let font_policy = if checked
        .assets
        .manifest
        .assets
        .iter()
        .any(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
    {
        "'self'"
    } else {
        "'none'"
    };
    let fonts: String = checked
        .assets
        .manifest
        .assets
        .iter()
        .filter(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
        .map(|asset| (&asset.path, &asset.mime))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|(path, mime)| {
            format!(
                "<link rel=\"preload\" as=\"font\" href=\"{base_str}{path}\" type=\"{mime}\" crossorigin>"
            )
        })
        .collect();
    let wir_preload = wir_rel
        .map(|rel| rel.trim_start_matches("./"))
        .filter(|rel| !rel.is_empty())
        .map(|rel| {
            format!("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"{base_str}{rel}\">")
        })
        .unwrap_or_default();
    format!(
        r#"<!doctype html>
<html lang="en" data-wodget-autostart="true" data-wodget-manifest="{base}manifest.json" data-app-base="{base}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src {connect_src}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>{title}</title>{fonts}<link rel="modulepreload" href="{base}dom-shell.mjs">{wir_preload}<link rel="stylesheet" href="{base}app.css">
</head>
<body>
<main id="app" class="{layout}"></main>
<script type="module" src="{base}dom-shell.mjs"></script>
</body>
</html>
"#,
        base = base_str,
        connect_src = connect_src,
        img_src = img_src,
        font_policy = font_policy,
        title = html::escape(&checked.program.title),
        fonts = fonts,
        wir_preload = wir_preload,
        layout = html::escape(&checked.program.layout),
    )
}

/// Emits a complete deterministic [`WasmBundle`] from a checker-issued [`Checked`] program.
pub fn emit_bundle(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_approval(checked, policy, None, options)
}

/// Emits a complete deterministic [`WasmBundle`] from a checker-issued [`Checked`]
/// program and optional independent provider-neutral operator [`boundary::Policy`].
pub fn emit_bundle_with_approval(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_provider_checked(None, checked, policy, approval, options)
}

pub(crate) fn emit_bundle_with_provider_checked(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    checked
        .limits
        .run(|| emit_bundle_scoped(provider_checked, checked, policy, approval, options))
}

fn emit_bundle_scoped(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    if options.embed {
        crate::backends::web::embed::admit_shared_document(checked)?;
    }
    if options.minify_js && !dom_shell::JS_MINIFICATION_AVAILABLE {
        return Err(Diagnostic::new(
            "WASM_MINIFY_UNAVAILABLE",
            "JS minification was requested, but this compiler was built without the `minify-js` Cargo feature",
            0,
            0,
        ));
    }
    let derived = derive_broker_with_neutral(checked, policy, approval, &options.neutral_plans)?;
    let mut dom_shell_features = DomShellFeatures::from_checked(checked, &derived);
    if options.enable_ssr {
        dom_shell_features.has_hydration = true;
    }
    let profile = options
        .value_profile
        .or_else(|| checked.neutral.as_ref().map(|n| n.value_profile))
        .unwrap_or_default();
    let app_wir = ir_encode::encode_with_profile(checked, profile)?;
    let app_css = emit_css(checked);
    let dom_shell_mjs = dom_shell::emit_for_with_options(dom_shell_features, options.minify_js);
    let index_html = (!options.embed).then(|| {
        emit_index_html_with_origins(
            checked,
            &options.base,
            &derived.origins,
            &derived.img_origins,
            Some("app.wir"),
        )
    });

    let mut artifacts_map = BTreeMap::new();
    artifacts_map.insert(
        "app.wir".to_owned(),
        ArtifactDigest {
            bytes: app_wir.len(),
            sha256: digest(&app_wir),
        },
    );
    artifacts_map.insert(
        "app.css".to_owned(),
        ArtifactDigest {
            bytes: app_css.len(),
            sha256: digest(app_css.as_bytes()),
        },
    );
    artifacts_map.insert(
        "dom-shell.mjs".to_owned(),
        ArtifactDigest {
            bytes: dom_shell_mjs.len(),
            sha256: digest(dom_shell_mjs.as_bytes()),
        },
    );
    if let Some(html) = &index_html {
        artifacts_map.insert(
            "index.html".to_owned(),
            ArtifactDigest {
                bytes: html.len(),
                sha256: digest(html.as_bytes()),
            },
        );
    }

    let mut binary_files = BTreeMap::new();
    let mut extra_text_files = BTreeMap::new();

    if !checked.assets.manifest.assets.is_empty() {
        let mut tmp = Artifacts {
            limits: checked.limits.clone(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        checked.assets.clone().insert_into(&mut tmp)?;
        for (path, text) in tmp.files {
            artifacts_map.insert(
                path.clone(),
                ArtifactDigest {
                    bytes: text.len(),
                    sha256: digest(text.as_bytes()),
                },
            );
            extra_text_files.insert(path, text);
        }
        for (path, bin) in tmp.binary_files {
            let bytes = bin.bytes().to_vec();
            artifacts_map.insert(
                path.clone(),
                ArtifactDigest {
                    bytes: bytes.len(),
                    sha256: digest(&bytes),
                },
            );
            binary_files.insert(path, bytes);
        }
    }

    // Record flow-contract.evidence.json alongside manifest.json for parity with web target.
    let status = checked
        .flow_contract()
        .status
        .expect("checked program has a flow contract status");
    let evidence_json = serde_json::json!({
        "schema_version": 2,
        "contract_identity": checked.flow_contract_identity(),
        "status": status.name(),
    })
    .to_string();
    artifacts_map.insert(
        "flow-contract.evidence.json".to_owned(),
        ArtifactDigest {
            bytes: evidence_json.len(),
            sha256: digest(evidence_json.as_bytes()),
        },
    );
    extra_text_files.insert("flow-contract.evidence.json".to_owned(), evidence_json);

    let stream_swap = if options.enable_ssr {
        let swap_mjs = emit_stream_swap_mjs_with_options(options.minify_js);
        artifacts_map.insert(
            "stream-swap.mjs".to_owned(),
            ArtifactDigest {
                bytes: swap_mjs.len(),
                sha256: digest(swap_mjs.as_bytes()),
            },
        );
        extra_text_files.insert("stream-swap.mjs".to_owned(), swap_mjs);
        Some("./stream-swap.mjs".to_owned())
    } else {
        None
    };

    let runtime = RuntimeRefs {
        actor_wasm: options.actor_wasm_url.clone(),
        broker_wasm: options.broker_wasm_url.clone(),
        wir: Some("./app.wir".to_owned()),
        css: "./app.css".to_owned(),
        dom_shell: "./dom-shell.mjs".to_owned(),
        stream_swap,
        actor_modules: None,
    };

    let wir_version = wir_version_from_bytes(&app_wir);
    let manifest = build_manifest_checked(
        provider_checked,
        checked,
        &derived,
        dom_shell_features,
        artifacts_map,
        runtime,
        &options.base,
        options.embed,
        profile,
        wir_version,
        options.source_pins.as_deref(),
    );
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0))?;

    let mut bundle = WasmBundle {
        app_wir,
        app_css,
        dom_shell_mjs,
        index_html,
        manifest,
        manifest_json,
        binary_files,
        extra_text_files,
        broker_policy: derived.policy,
        broker_plans: derived.plans,
        warnings: checked.warnings.clone(),
    };

    if let Some(runtime_dir) = &options.runtime_dir {
        bundle.attach_runtime_dir(runtime_dir).map_err(|e| {
            Diagnostic::new(
                "WASM_RUNTIME_COPY",
                format!(
                    "failed to copy WASM runtimes from {}: {e}",
                    runtime_dir.display()
                ),
                0,
                0,
            )
        })?;
    }

    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backends::{
            wasm::{
                ValueProfile,
                ir_encode::{WIR_CONV_VERSION, WIR_MAGIC, WIR_PROFILE_VERSION, WIR_VERSION},
                manifest::build_manifest,
            },
            web::profile::Profile,
        },
        check::{ActorPolicy, POLICY_SCHEMA_VERSION, check_profile},
        parser,
    };

    fn minimal_policy(program: &crate::ast::Program) -> Policy {
        let mut actors = BTreeMap::new();
        for actor in &program.actors {
            actors.insert(
                actor.name.clone(),
                ActorPolicy {
                    reads: actor.reads.clone(),
                    uses: actor.uses.clone(),
                },
            );
        }
        Policy {
            formatting: None,
            scalars: program.scalars.clone(),
            unions: BTreeMap::new(),
            schema_version: POLICY_SCHEMA_VERSION,
            data: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            actors,
            operations: BTreeMap::new(),
            records: BTreeMap::new(),
            providers: BTreeMap::new(),
        }
    }

    #[test]
    fn wir_v9_bundle_manifest_and_dom_shell_align_for_bounded_and_complete_profiles() {
        let source = r#"
app "WirV9Alignment" {
  layout workspace;
  type Payload = json;
  actor main {
    state raw: Payload = "\"ok\"";
    derive decoded: option<text> = decode_json::<text>(raw);
    view { <p>{value_or(decoded, "")}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse WIR v9 program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        for (profile, expected_tag) in [(ValueProfile::Bounded, 0u8), (ValueProfile::Complete, 1u8)]
        {
            let opts = WasmEmitOptions {
                value_profile: Some(profile),
                ..WasmEmitOptions::default()
            };
            let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
            assert!(
                bundle.app_wir.len() >= 9,
                "WIR v9 must include profile byte"
            );
            assert_eq!(&bundle.app_wir[0..4], WIR_MAGIC);
            let header_version = u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap());
            assert_eq!(header_version, WIR_CONV_VERSION);
            assert_eq!(bundle.app_wir[8], expected_tag);
            assert_eq!(bundle.manifest.wir_version, WIR_CONV_VERSION);
            assert_eq!(bundle.manifest.value_profile, profile);
            assert!(
                dom_shell::emit_for_unminified(bundle.manifest.dom_shell_features)
                    .contains("wirVersion === 9"),
                "DOM shell must recognize WIR v9 profile byte"
            );
        }

        // Standalone `build_manifest` also derives `wir_version == 9` for a WIR v9 program.
        let derived = derive_broker_with_neutral(&checked, Some(&policy), None, &BTreeMap::new())
            .expect("derive broker");
        let features = DomShellFeatures::from_checked(&checked, &derived);
        let standalone_manifest = build_manifest(
            &checked,
            &derived,
            features,
            BTreeMap::new(),
            RuntimeRefs {
                actor_wasm: "./actor_wasm_runtime.wasm".to_owned(),
                broker_wasm: "./fetch_broker_wasm.wasm".to_owned(),
                wir: Some("./app.wir".to_owned()),
                css: "./app.css".to_owned(),
                dom_shell: "./dom-shell.mjs".to_owned(),
                stream_swap: None,
                actor_modules: None,
            },
            &ApplicationBase::default(),
            false,
        );
        assert_eq!(standalone_manifest.wir_version, WIR_CONV_VERSION);
    }

    #[test]
    fn non_v9_bundle_manifest_preserves_wir_v7_and_v8_versions() {
        let source = r#"
app "WirLegacyVersions" {
  layout workspace;
  actor main {
    state label: text = "hi";
    view { <p>{label}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse plain program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        for (profile, expected_version) in [
            (ValueProfile::Bounded, WIR_VERSION),
            (ValueProfile::Complete, WIR_PROFILE_VERSION),
        ] {
            let opts = WasmEmitOptions {
                value_profile: Some(profile),
                ..WasmEmitOptions::default()
            };
            let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
            let header_version = u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap());
            assert_eq!(header_version, expected_version);
            assert_eq!(bundle.manifest.wir_version, expected_version);
        }
    }

    #[test]
    fn enable_ssr_emits_stream_swap_artifact_hydration_shell_and_preloads() {
        let source = r#"
app "SsrBundleTest" {
  layout workspace;
  actor main {
    state label: text = "hello";
    view { <p>{label}</p> }
  }
}
"#;
        let program = parser::parse(source).expect("parse program");
        let policy = minimal_policy(&program);
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check program");

        // CSR default omits stream-swap.mjs and keeps has_hydration false.
        let csr = emit_bundle(&checked, Some(&policy), &WasmEmitOptions::default())
            .expect("emit CSR bundle");
        assert!(!csr.manifest.dom_shell_features.has_hydration);
        assert_eq!(csr.manifest.runtime.wir.as_deref(), Some("./app.wir"));
        assert_eq!(csr.manifest.runtime.stream_swap, None);
        assert!(!csr.extra_text_files.contains_key("stream-swap.mjs"));
        assert!(!csr.manifest.artifacts.contains_key("stream-swap.mjs"));
        let csr_html = csr.index_html.as_deref().expect("index.html");
        assert!(csr_html.contains("<link rel=\"modulepreload\" href=\"/dom-shell.mjs\">"));
        assert!(
            csr_html.contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
        );

        // SSR-enabled bundle emits stream-swap.mjs, digest, runtime ref, and hydration shell.
        let ssr = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit SSR bundle");
        assert!(ssr.manifest.dom_shell_features.has_hydration);
        assert_eq!(ssr.manifest.runtime.wir.as_deref(), Some("./app.wir"));
        assert_eq!(
            ssr.manifest.runtime.stream_swap.as_deref(),
            Some("./stream-swap.mjs")
        );
        let swap_src = ssr
            .extra_text_files
            .get("stream-swap.mjs")
            .expect("stream-swap.mjs in extra_text_files");
        let swap_digest = ssr
            .manifest
            .artifacts
            .get("stream-swap.mjs")
            .expect("stream-swap.mjs digest in manifest.artifacts");
        assert_eq!(swap_digest.bytes, swap_src.len());
        assert_eq!(swap_digest.sha256, digest(swap_src.as_bytes()));
        assert!(ssr.dom_shell_mjs.contains("HydrationMismatchError"));

        // Option B Precaution P1: RuntimeRefs deserializes cleanly when `wir` is omitted.
        let opt_b_json = r#"{"actor_wasm":"./app.wasm","broker_wasm":"./fetch_broker_wasm.wasm","css":"./app.css","dom_shell":"./dom-shell.mjs"}"#;
        let opt_b_refs: RuntimeRefs =
            serde_json::from_str(opt_b_json).expect("deserialize Option B RuntimeRefs");
        assert_eq!(opt_b_refs.wir, None);
        assert_eq!(opt_b_refs.stream_swap, None);
        let reserialized = serde_json::to_string(&opt_b_refs).expect("serialize RuntimeRefs");
        assert!(!reserialized.contains("\"wir\""));
        assert!(!reserialized.contains("\"stream_swap\""));
    }

    #[test]
    fn escape_json_for_html_script_neutralizes_script_breakout_and_preserves_json() {
        let raw = serde_json::json!({
            "html": "</script><script>alert(1)</script><!--&-->",
            "sep": "\u{2028}\u{2029}"
        })
        .to_string();
        let escaped = escape_json_for_html_script(&raw);
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('&'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        let reparsed: serde_json::Value =
            serde_json::from_str(&escaped).expect("escaped JSON must remain valid RFC 8259 JSON");
        assert_eq!(
            reparsed["html"],
            "</script><script>alert(1)</script><!--&-->"
        );
        assert_eq!(reparsed["sep"], "\u{2028}\u{2029}");
    }
}

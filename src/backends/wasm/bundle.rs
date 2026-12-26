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
                ActorModuleRef, ArtifactDigest, MAX_RELAY_TABLE_LEN, RuntimeRefs, WasmManifest,
                actor_needs_doc_engine, build_manifest_checked, derive_broker_with_neutral,
                derive_relay_manifest_with_lowered, validate_relay_manifest_budget,
                verify_relay_ai06_coverage, wir_version_from_bytes,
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
    /// Stage 4.5 per-actor isolation (enabled by default): emits per-actor sliced
    /// `actor-{i}.wir` binaries, `manifest.runtime.actor_modules`, and
    /// `manifest.relays` for the unified broker (`AI-05`/`AI-06`). Set to `false`
    /// (or pass `--no-per-actor-isolation`) for backwards-compatible legacy
    /// shared-VM bundles.
    pub per_actor_isolation: bool,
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
            per_actor_isolation: true,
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
    ///
    /// When `manifest.runtime.actor_modules` is populated (per-actor isolation),
    /// attaches every distinct actor runtime `.wasm` referenced across all actor
    /// modules (falling back from `actor_wasm_runtime_core.wasm` to
    /// `actor_wasm_runtime.wasm` if the core binary is absent in `runtime_dir`)
    /// and stamps the exact SHA-256 hex digest onto each [`ActorModuleRef`].
    pub fn attach_runtime_dir(&mut self, runtime_dir: &Path) -> io::Result<()> {
        let actor_filename = if !self.manifest.needs_doc_engine
            && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file()
        {
            self.manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
            "actor_wasm_runtime_core.wasm"
        } else {
            "actor_wasm_runtime.wasm"
        };

        let mut filenames: BTreeSet<String> = BTreeSet::new();
        filenames.insert(actor_filename.to_owned());
        filenames.insert("fetch_broker_wasm.wasm".to_owned());

        if let Some(modules) = self.manifest.runtime.actor_modules.as_mut() {
            for mod_ref in modules.iter_mut() {
                let mut fname = mod_ref.wasm.trim_start_matches("./").to_owned();
                if fname == "actor_wasm_runtime_core.wasm"
                    && !runtime_dir.join(&fname).is_file()
                    && runtime_dir.join("actor_wasm_runtime.wasm").is_file()
                {
                    mod_ref.wasm = "./actor_wasm_runtime.wasm".to_owned();
                    fname = "actor_wasm_runtime.wasm".to_owned();
                }
                if !fname.is_empty() && !fname.contains('/') && !fname.contains('\\') {
                    filenames.insert(fname);
                }
            }
        }

        let mut digests: BTreeMap<String, String> = BTreeMap::new();
        for filename in filenames {
            let src = runtime_dir.join(&filename);
            if src.is_file() {
                let bytes = fs::read(&src)?;
                let sha256 = digest(&bytes);
                self.manifest.artifacts.insert(
                    filename.clone(),
                    ArtifactDigest {
                        bytes: bytes.len(),
                        sha256: sha256.clone(),
                    },
                );
                self.binary_files.insert(filename.clone(), bytes);
                digests.insert(filename, sha256);
            }
        }

        if let Some(modules) = self.manifest.runtime.actor_modules.as_mut() {
            for mod_ref in modules.iter_mut() {
                let fname = mod_ref.wasm.trim_start_matches("./");
                if let Some(sha) = digests.get(fname) {
                    mod_ref.sha256 = sha.clone();
                } else if let Some(art) = self.manifest.artifacts.get(fname) {
                    mod_ref.sha256 = art.sha256.clone();
                }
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

#[cfg(test)]
thread_local! {
    static LAST_ACTOR_SLICE_ENCODE_COUNT: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

pub(crate) fn emit_bundle_with_provider_checked(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    emit_bundle_with_provider_checked_and_lowered(
        provider_checked,
        checked,
        policy,
        approval,
        None,
        options,
    )
}

pub(crate) fn emit_bundle_with_provider_checked_and_lowered(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    checked.limits.run(|| {
        emit_bundle_scoped(
            provider_checked,
            checked,
            policy,
            approval,
            prelowered,
            options,
        )
    })
}

fn emit_bundle_scoped(
    provider_checked: Option<&ProviderChecked<'_>>,
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    approval: Option<&boundary::Policy>,
    prelowered: Option<&crate::flow_contract::lower::Lowered>,
    options: &WasmEmitOptions,
) -> Result<WasmBundle, Diagnostic> {
    #[cfg(test)]
    LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.set(0));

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

    // Admit per-actor relay tables (incremental table-length & wire-byte budget
    // plus independent `AI-06` flow-graph coverage) BEFORE emitting `app.wir`
    // or slicing/encoding any per-actor WIR binaries so rejected apps fail fast.
    let relays = if options.per_actor_isolation && !checked.ir.actors.is_empty() {
        if checked.ir.actors.len() > MAX_RELAY_TABLE_LEN {
            return Err(Diagnostic::new(
                "WASM_RELAY_BUDGET",
                format!(
                    "program has {} actors, exceeding MAX_RELAY_TABLE_LEN ({MAX_RELAY_TABLE_LEN})",
                    checked.ir.actors.len()
                ),
                0,
                0,
            ));
        }
        let relays = derive_relay_manifest_with_lowered(checked, policy, prelowered)?;
        validate_relay_manifest_budget(&relays)?;
        verify_relay_ai06_coverage(&relays)?;
        Some(relays)
    } else {
        None
    };
    let mut dom_shell_features = DomShellFeatures::from_checked(checked, &derived);
    if options.enable_ssr {
        dom_shell_features.has_hydration = true;
    }
    dom_shell_features.has_per_actor_isolation = options.per_actor_isolation;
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
            (!options.per_actor_isolation).then_some("app.wir"),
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

    let actor_modules = if relays.is_some() {
        let slice_index = ir_encode::ProgramIndex::new(&checked.program, &checked.ir);
        let mut modules = Vec::with_capacity(checked.ir.actors.len());
        for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
            #[cfg(test)]
            LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.set(c.get() + 1));

            let slice_wir = ir_encode::encode_actor_slice_with_index(
                checked,
                policy,
                profile,
                actor_idx,
                &slice_index,
            )?;
            let wir_filename = format!("actor-{actor_idx}.wir");
            artifacts_map.insert(
                wir_filename.clone(),
                ArtifactDigest {
                    bytes: slice_wir.len(),
                    sha256: digest(&slice_wir),
                },
            );
            binary_files.insert(wir_filename.clone(), slice_wir);

            let needs_doc = actor_needs_doc_engine(checked, &derived, actor_idx);
            let wasm = if !needs_doc && options.actor_wasm_url == "./actor_wasm_runtime.wasm" {
                if let Some(dir) = &options.runtime_dir {
                    if dir.join("actor_wasm_runtime_core.wasm").is_file() {
                        "./actor_wasm_runtime_core.wasm".to_owned()
                    } else {
                        "./actor_wasm_runtime.wasm".to_owned()
                    }
                } else {
                    "./actor_wasm_runtime_core.wasm".to_owned()
                }
            } else {
                options.actor_wasm_url.clone()
            };

            modules.push(ActorModuleRef {
                actor_idx,
                actor_name: actor.name.clone(),
                wasm,
                sha256: String::new(),
                needs_wir: true,
                wir: Some(format!("./{wir_filename}")),
                headless: actor.headless,
            });
        }
        Some(modules)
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
        actor_modules,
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
        relays,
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

        for per_actor_isolation in [false, true] {
            for (profile, expected_version) in [
                (ValueProfile::Bounded, WIR_VERSION),
                (ValueProfile::Complete, WIR_PROFILE_VERSION),
            ] {
                let opts = WasmEmitOptions {
                    value_profile: Some(profile),
                    per_actor_isolation,
                    ..WasmEmitOptions::default()
                };
                let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
                let header_version = u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap());
                assert_eq!(header_version, expected_version);
                assert_eq!(bundle.manifest.wir_version, expected_version);
            }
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

        // CSR default omits stream-swap.mjs, keeps has_hydration false, and enables
        // per-actor isolation (omitting the unused monolithic /app.wir preload).
        let csr = emit_bundle(&checked, Some(&policy), &WasmEmitOptions::default())
            .expect("emit CSR bundle");
        assert!(!csr.manifest.dom_shell_features.has_hydration);
        assert!(csr.manifest.dom_shell_features.has_per_actor_isolation);
        assert!(csr.manifest.runtime.actor_modules.is_some());
        assert_eq!(csr.manifest.runtime.wir.as_deref(), Some("./app.wir"));
        assert_eq!(csr.manifest.runtime.stream_swap, None);
        assert!(!csr.extra_text_files.contains_key("stream-swap.mjs"));
        assert!(!csr.manifest.artifacts.contains_key("stream-swap.mjs"));
        let csr_html = csr.index_html.as_deref().expect("index.html");
        assert!(csr_html.contains("<link rel=\"modulepreload\" href=\"/dom-shell.mjs\">"));
        assert!(
            !csr_html.contains("href=\"/app.wir\""),
            "per-actor default index.html must omit unused /app.wir preload"
        );

        // Legacy shared-VM CSR (`per_actor_isolation: false`) preloads /app.wir.
        let legacy_csr = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit legacy CSR bundle");
        let legacy_csr_html = legacy_csr.index_html.as_deref().expect("legacy index.html");
        assert!(
            legacy_csr_html
                .contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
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

    #[test]
    fn per_actor_isolation_default_enabled_and_opt_out_omits_slices_modules_and_relays() {
        let source = r#"
app "PerActorIsolationBundle" {
  layout workspace {
    <div class="shell">
      <actor-slot name="doc_pane" />
      <actor-slot name="list_pane" />
    </div>
  }
  type Format = enum { values: ["markdown", "plain"]; };
  type ErrorCode = enum {
    values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"];
  };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };
  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record ExportInput { document: document; format: Format; }
  record Exported { text: doc_text; }
  union ExportReply { Ok(Exported); Error(Problem); }

  data Shared {
    filter: text = "all";
  }
  capability write_filter writes Shared.filter;
  capability export_doc query(ExportInput) -> ExportReply host document_export;
  capability mutate_items mutation(text) -> text invalidates query_items;
  capability query_items query(text) -> text;

  actor doc_writer {
    uses write_filter;
    uses export_doc;
    uses mutate_items;
    state doc_secret: text = "DOC_ACTOR_PRIVATE_STATE";
    action publish() {
      invoke write_filter("published");
      let _r = await mutate_items("go");
    }
    view in doc_pane { <button on:click={publish()}>{doc_secret}</button> }
  }

  actor list_reader {
    reads Shared;
    uses query_items;
    state list_secret: text = "LIST_ACTOR_PRIVATE_STATE";
    resource items: text = query_items(Shared.filter);
    view in list_pane { <p>{list_secret}</p> }
  }

  headless actor bg_worker {
    reads Shared;
    state worker_secret: text = "WORKER_ACTOR_PRIVATE_STATE";
    derive seen_filter: text = Shared.filter;
  }
}
"#;
        let policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "scalars": {
    "Format": { "kind": "enum", "values": ["markdown", "plain"] },
    "ErrorCode": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
    "Retry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
    "Message": { "kind": "text", "max_utf8_bytes": 512 }
  },
  "records": {
    "Problem": { "code": { "record": "ErrorCode" }, "retry": { "record": "Retry" }, "message": { "record": "Message" } },
    "ExportInput": { "document": "document", "format": { "record": "Format" } },
    "Exported": { "text": "doc_text" }
  },
  "unions": {
    "ExportReply": { "Ok": { "record": "Exported" }, "Error": { "record": "Problem" } }
  },
  "data": {
    "Shared": { "fields": { "filter": "text" } }
  },
  "capabilities": {
    "write_filter": { "store": "Shared", "field": "filter" }
  },
  "operations": {
    "export_doc": {
      "kind": "query",
      "input": { "record": "ExportInput" },
      "output": { "record": "ExportReply" },
      "binding": "export"
    },
    "mutate_items": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api",
      "invalidates": [{ "queries": ["query_items"] }]
    },
    "query_items": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "api"
    }
  },
  "providers": {
    "export": { "transport": "host", "adapter": "document_export" },
    "api": { "transport": "json", "path": "/api/items" }
  },
  "actors": {
    "doc_writer": { "reads": [], "uses": ["write_filter", "export_doc", "mutate_items"] },
    "list_reader": { "reads": ["Shared"], "uses": ["query_items"] },
    "bg_worker": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = check_profile(&program, &policy, Profile::Uix1).expect("check program");

        // 1. Explicit opt-out (`per_actor_isolation: false`) leaves actor_modules and relays None,
        // omits JSON keys, tree-shakes Option B shell code, and keeps /app.wir preload.
        let legacy_opts = WasmEmitOptions {
            per_actor_isolation: false,
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        let legacy = emit_bundle(&checked, Some(&policy), &legacy_opts).expect("emit legacy");
        assert!(!legacy.manifest.dom_shell_features.has_per_actor_isolation);
        assert!(!legacy.dom_shell_mjs.contains("drainRelayQueue"));
        assert!(!legacy.dom_shell_mjs.contains("hydrateSsrPerActor"));
        assert!(!legacy.dom_shell_mjs.contains("broker_begin_relay_drain"));
        assert_eq!(legacy.manifest.runtime.actor_modules, None);
        assert_eq!(legacy.manifest.relays, None);
        assert!(!legacy.manifest_json.contains("\"actor_modules\""));
        assert!(!legacy.manifest_json.contains("\"relays\""));
        assert!(!legacy.binary_files.contains_key("actor-0.wir"));
        assert!(
            legacy
                .index_html
                .as_deref()
                .expect("legacy index.html")
                .contains("<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/app.wir\">")
        );

        // 2. Default (`WasmEmitOptions::default().per_actor_isolation == true`) emits slices,
        // actor_modules, relays, and Option B shell hooks.
        let default_opts = WasmEmitOptions {
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        assert!(default_opts.per_actor_isolation);
        let mut isolated =
            emit_bundle(&checked, Some(&policy), &default_opts).expect("emit isolated");
        assert!(isolated.manifest.dom_shell_features.has_per_actor_isolation);
        assert!(isolated.dom_shell_mjs.contains("broker_begin_relay_drain"));
        assert!(
            isolated
                .dom_shell_mjs
                .contains("actor_deliver_store_update_batch")
        );
        assert!(
            !isolated
                .index_html
                .as_deref()
                .expect("isolated index.html")
                .contains("href=\"/app.wir\"")
        );

        for i in 0..3 {
            let key = format!("actor-{i}.wir");
            let bytes = isolated
                .binary_files
                .get(&key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(&bytes[0..4], WIR_MAGIC);
            assert_eq!(
                u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            let art = isolated
                .manifest
                .artifacts
                .get(&key)
                .unwrap_or_else(|| panic!("missing artifact digest for {key}"));
            assert_eq!(art.bytes, bytes.len());
            assert_eq!(art.sha256, digest(bytes));
        }

        // Neither slice leaks peer actor names or private state strings.
        let s0 = String::from_utf8_lossy(&isolated.binary_files["actor-0.wir"]);
        let s1 = String::from_utf8_lossy(&isolated.binary_files["actor-1.wir"]);
        let s2 = String::from_utf8_lossy(&isolated.binary_files["actor-2.wir"]);
        assert!(s0.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s0.contains("list_reader"));
        assert!(!s0.contains("bg_worker"));

        assert!(s1.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s1.contains("doc_writer"));
        assert!(!s1.contains("bg_worker"));

        assert!(s2.contains("WORKER_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("DOC_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("LIST_ACTOR_PRIVATE_STATE"));
        assert!(!s2.contains("doc_writer"));
        assert!(!s2.contains("list_reader"));

        let mods = isolated
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules present");
        assert_eq!(mods.len(), 3);
        assert_eq!(mods[0].actor_idx, 0);
        assert_eq!(mods[0].actor_name, "doc_writer");
        assert_eq!(mods[0].wasm, "./actor_wasm_runtime.wasm");
        assert!(mods[0].needs_wir);
        assert_eq!(mods[0].wir.as_deref(), Some("./actor-0.wir"));
        assert!(!mods[0].headless);

        assert_eq!(mods[1].actor_idx, 1);
        assert_eq!(mods[1].actor_name, "list_reader");
        assert_eq!(mods[1].wasm, "./actor_wasm_runtime_core.wasm");
        assert!(mods[1].needs_wir);
        assert_eq!(mods[1].wir.as_deref(), Some("./actor-1.wir"));
        assert!(!mods[1].headless);

        assert_eq!(mods[2].actor_idx, 2);
        assert_eq!(mods[2].actor_name, "bg_worker");
        assert_eq!(mods[2].wasm, "./actor_wasm_runtime_core.wasm");
        assert!(mods[2].needs_wir);
        assert_eq!(mods[2].wir.as_deref(), Some("./actor-2.wir"));
        assert!(mods[2].headless);

        let relays = isolated.manifest.relays.as_ref().expect("relays present");
        assert_eq!(relays.declared_writes.len(), 1);
        assert_eq!(relays.approved_writes, relays.declared_writes);
        assert_eq!(relays.approved_reads.len(), 2); // actors 1 and 2 read Shared
        assert_eq!(relays.declared_invalidations.len(), 1); // actor 0 -> actor 1
        assert_eq!(relays.approved_invalidations, relays.declared_invalidations);
        assert_eq!(relays.flow_graph_relays.len(), 3); // 2 store edges (0->1, 0->2) + 1 inv edge (0->1)

        // 3. `attach_runtime_dir` attaches BOTH full and core runtimes + broker and stamps exact sha256.
        let tmp_dir =
            std::env::temp_dir().join(format!("wodget_s4_rt_both_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("create tmp runtime dir");
        let full_bytes = b"\0asm\x01\0\0\0FULL_RUNTIME_STUB";
        let core_bytes = b"\0asm\x01\0\0\0CORE_RUNTIME_STUB";
        let broker_bytes = b"\0asm\x01\0\0\0BROKER_RUNTIME_STUB";
        fs::write(tmp_dir.join("actor_wasm_runtime.wasm"), full_bytes).unwrap();
        fs::write(tmp_dir.join("actor_wasm_runtime_core.wasm"), core_bytes).unwrap();
        fs::write(tmp_dir.join("fetch_broker_wasm.wasm"), broker_bytes).unwrap();

        isolated
            .attach_runtime_dir(&tmp_dir)
            .expect("attach both runtimes");
        let _ = fs::remove_dir_all(&tmp_dir);

        assert!(
            isolated
                .binary_files
                .contains_key("actor_wasm_runtime.wasm")
        );
        assert!(
            isolated
                .binary_files
                .contains_key("actor_wasm_runtime_core.wasm")
        );
        assert!(isolated.binary_files.contains_key("fetch_broker_wasm.wasm"));
        let mods_after = isolated
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules after attach");
        assert_eq!(mods_after[0].sha256, digest(full_bytes));
        assert_eq!(mods_after[1].sha256, digest(core_bytes));
        assert_eq!(mods_after[2].sha256, digest(core_bytes));
        assert_eq!(mods_after[0].sha256.len(), 64);
        assert_eq!(mods_after[1].sha256.len(), 64);

        // 4. `attach_runtime_dir` falls back from core to full if core wasm is absent.
        let tmp_full_only =
            std::env::temp_dir().join(format!("wodget_s4_rt_full_only_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_full_only);
        fs::create_dir_all(&tmp_full_only).expect("create tmp full-only dir");
        fs::write(tmp_full_only.join("actor_wasm_runtime.wasm"), full_bytes).unwrap();
        fs::write(tmp_full_only.join("fetch_broker_wasm.wasm"), broker_bytes).unwrap();

        let fallback_bundle = emit_bundle(
            &checked,
            Some(&policy),
            &WasmEmitOptions {
                per_actor_isolation: true,
                runtime_dir: Some(tmp_full_only.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit fallback bundle");
        let _ = fs::remove_dir_all(&tmp_full_only);
        let fallback_mods = fallback_bundle
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("fallback actor_modules");
        for m in fallback_mods {
            assert_eq!(m.wasm, "./actor_wasm_runtime.wasm");
            assert_eq!(m.sha256, digest(full_bytes));
        }
    }

    #[test]
    fn verify_relay_ai06_coverage_rejects_uncovered_store_and_invalidation_edges() {
        use crate::backends::wasm::manifest::{
            RELAY_KIND_INVALIDATION, RELAY_KIND_STORE, RelayFlowEdge, RelayInvalidationEdge,
            RelayManifest, RelayStoreReadGrant, RelayStoreWriteGrant,
        };
        let store_write = RelayStoreWriteGrant {
            writer_actor: 0,
            cap_id: 1,
            store_id: 2,
            field_id: 3,
        };
        let store_read = RelayStoreReadGrant {
            reader_actor: 1,
            store_id: 2,
        };
        let inv_edge = RelayInvalidationEdge {
            writer_actor: 0,
            op_id: 4,
            when_tag: 0,
            reader_actor: 1,
            query_id: 5,
            late_allowed: false,
        };
        let covered = RelayManifest {
            max_relay_passes: 8,
            cap_ids: BTreeMap::new(),
            store_ids: BTreeMap::new(),
            field_ids: BTreeMap::new(),
            op_ids: BTreeMap::new(),
            when_tag_ids: BTreeMap::new(),
            query_ids: BTreeMap::new(),
            declared_writes: vec![store_write.clone()],
            approved_writes: vec![store_write],
            approved_reads: vec![store_read],
            declared_invalidations: vec![inv_edge.clone()],
            approved_invalidations: vec![inv_edge],
            flow_graph_relays: vec![
                RelayFlowEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 2,
                    sub_id: 3,
                },
                RelayFlowEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 4,
                    sub_id: 5,
                },
            ],
        };
        verify_relay_ai06_coverage(&covered).expect("fully covered relays must pass");

        let mut missing_store = covered.clone();
        missing_store
            .flow_graph_relays
            .retain(|e| e.kind != RELAY_KIND_STORE);
        let err = verify_relay_ai06_coverage(&missing_store)
            .expect_err("missing store flow edge must fail closed");
        assert_eq!(err.code, "WASM_RELAY_AI06");
        assert!(err.message.contains("AI-06"));

        let mut missing_inv = covered;
        missing_inv
            .flow_graph_relays
            .retain(|e| e.kind != RELAY_KIND_INVALIDATION);
        let err = verify_relay_ai06_coverage(&missing_inv)
            .expect_err("missing invalidation flow edge must fail closed");
        assert_eq!(err.code, "WASM_RELAY_AI06");
        assert!(err.message.contains("AI-06"));
    }

    #[test]
    fn per_actor_isolation_rejects_over_budget_relays_before_actor_slice_encoding() {
        let writers = 65usize;
        let readers = 64usize;
        let mut src = String::from("app \"OverBudgetBeforeSlicing\" {\n  layout workspace;\n");
        src.push_str("  data Shared { v: text = \"init\"; }\n");
        src.push_str("  capability write_shared writes Shared.v;\n");
        let mut actors_json = serde_json::Map::new();
        for i in 0..writers {
            let is_reader = i < readers;
            src.push_str(&format!("  actor a{i} {{\n"));
            let mut reads = Vec::new();
            if is_reader {
                src.push_str("    reads Shared;\n");
                reads.push(serde_json::Value::String("Shared".to_owned()));
            }
            src.push_str("    uses write_shared;\n");
            src.push_str("    action run() { invoke write_shared(\"v\"); }\n");
            if is_reader {
                src.push_str("    view { <button on:click={run()}>{Shared.v}</button> }\n");
            } else {
                src.push_str("    view { <button on:click={run()}>{\"w\"}</button> }\n");
            }
            src.push_str("  }\n");
            actors_json.insert(
                format!("a{i}"),
                serde_json::json!({ "reads": reads, "uses": ["write_shared"] }),
            );
        }
        src.push_str("}\n");

        let policy = Policy::from_json(
            &serde_json::json!({
                "schema_version": 3,
                "data": { "Shared": { "fields": { "v": "text" } } },
                "capabilities": { "write_shared": { "store": "Shared", "field": "v" } },
                "operations": {},
                "providers": {},
                "actors": actors_json,
            })
            .to_string(),
        )
        .expect("parse over-budget policy");
        let program = parser::parse(&src).expect("parse 65-actor app");
        let checked = check_profile(&program, &policy, Profile::Legacy).expect("check 65-actor");

        let opts = WasmEmitOptions {
            per_actor_isolation: true,
            minify_js: false,
            ..WasmEmitOptions::default()
        };
        let err = match emit_bundle(&checked, Some(&policy), &opts) {
            Ok(_) => panic!("65x64 = 4,160 fan-out must fail closed with WASM_RELAY_BUDGET"),
            Err(err) => err,
        };
        assert_eq!(err.code, "WASM_RELAY_BUDGET");
        assert!(err.message.contains("flow_graph_relays"));
        assert!(err.message.contains("MAX_RELAY_TABLE_LEN"));
        assert_eq!(
            LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.get()),
            0,
            "over-budget relay admission must reject BEFORE encoding any actor WIR slice"
        );

        // Verify a valid pre-lowered bundle path still encodes every actor slice.
        let ok_src = r#"
app "PreloweredOk" {
  layout workspace;
  data Shared { v: text = "init"; }
  capability write_shared writes Shared.v;
  actor writer {
    uses write_shared;
    action run() { invoke write_shared("ok"); }
    view { <button on:click={run()}>{"go"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.v}</p> }
  }
}
"#;
        let ok_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "v": "text" } } },
  "capabilities": { "write_shared": { "store": "Shared", "field": "v" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_shared"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse ok policy");
        let ok_program = parser::parse(ok_src).expect("parse ok program");
        let ok_checked = check_profile(&ok_program, &ok_policy, Profile::Legacy).expect("check ok");
        let prelowered =
            crate::backends::wasm::manifest::lower_flow_graph_for_relays(&ok_checked, &ok_policy);
        let bundle = emit_bundle_with_provider_checked_and_lowered(
            None,
            &ok_checked,
            Some(&ok_policy),
            None,
            Some(&prelowered),
            &opts,
        )
        .expect("emit bundle with prelowered flow graph");
        assert_eq!(LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.get()), 2);
        assert_eq!(
            bundle
                .manifest
                .relays
                .as_ref()
                .expect("relays")
                .flow_graph_relays
                .len(),
            1
        );
    }
}

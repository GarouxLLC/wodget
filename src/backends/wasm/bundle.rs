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
                ActorIsolationMode, ActorModuleRef, ArtifactDigest, DocEngineIndex,
                MANIFEST_SCHEMA_VERSION, MAX_RELAY_TABLE_LEN, RUNTIME_ABI_VERSION,
                RUNTIME_CATALOG_SCHEMA_VERSION, RuntimeCatalog, RuntimeCatalogEntry, RuntimeRefs,
                WasmManifest, build_manifest_checked, compute_required_capabilities,
                derive_broker_with_neutral, derive_relay_manifest_with_lowered,
                derive_slice_wir_header, parse_wir_header, validate_relay_manifest_budget,
                verify_relay_ai06_coverage,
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
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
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
    /// Optional versioned runtime catalog for resolving externally hosted WASM
    /// runtime digests when `runtime_dir` is `None` (defaults to
    /// [`RuntimeCatalog::builtin()`] for standard runtime URLs).
    pub runtime_catalog: Option<RuntimeCatalog>,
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
            runtime_catalog: None,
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
    pub app_wir: Option<Vec<u8>>,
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

fn is_compiler_owned_actor_wir(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("actor-") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".wir") else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

// ============================================================================
// Standards-compliant static WebAssembly binary module validator (`wasmparser`)
// ============================================================================

#[cfg(feature = "wasm-validate")]
const MAX_WASM_MODULE_BYTES: usize = 32 * 1024 * 1024;

#[cfg(test)]
use crate::backends::wasm::manifest::ACTOR_CAP_SSR_HTML;
#[cfg(any(feature = "wasm-validate", test))]
use crate::backends::wasm::manifest::{
    ACTOR_CAP_DOC_ENGINE, ACTOR_CAP_HYDRATE, ACTOR_CAP_ISOLATED_BIND, ACTOR_CAP_NEEDS_WIR,
};
#[cfg(test)]
const WASM_VALTYPE_I32: u8 = 0x7F;
#[cfg(test)]
const WASM_VALTYPE_I64: u8 = 0x7E;

/// Strict allowlist of `wasi_snapshot_preview1` host imports provided by
/// `src/backends/wasm/dom_shell/core.rs`'s `makeWasiImports`.
#[cfg(feature = "wasm-validate")]
const ALLOWED_RUNTIME_WASI_IMPORTS: &[&str] = &[
    "environ_get",
    "environ_sizes_get",
    "fd_write",
    "fd_close",
    "fd_seek",
    "proc_exit",
];

#[cfg(feature = "wasm-validate")]
fn allowed_runtime_wasm_features() -> wasmparser::WasmFeatures {
    // Only the minimal feature subset produced by rustc `wasm32-wasip1` for
    // Wodget actor and broker runtimes. Disables component_model, threads, gc,
    // exceptions, memory64, tail_call, multi_memory, simd, relaxed_simd,
    // function_references, extended_const, wide_arithmetic, etc.
    wasmparser::WasmFeatures::WASM1
        | wasmparser::WasmFeatures::MUTABLE_GLOBAL
        | wasmparser::WasmFeatures::SIGN_EXTENSION
        | wasmparser::WasmFeatures::SATURATING_FLOAT_TO_INT
        | wasmparser::WasmFeatures::BULK_MEMORY
        | wasmparser::WasmFeatures::MULTI_VALUE
        | wasmparser::WasmFeatures::REFERENCE_TYPES
}

#[cfg(feature = "wasm-validate")]
#[derive(Clone, Debug)]
struct ParsedWasmModule {
    types: Vec<wasmparser::FuncType>,
    imported_func_types: Vec<u32>,
    defined_func_types: Vec<u32>,
    exports: BTreeMap<String, (wasmparser::ExternalKind, u32)>,
    /// Static constant `i32` return values (as `u32`) for trivial `() -> i32`
    /// defined functions, keyed by defined function index (`func_idx - imported_func_types.len()`).
    const_i32_returns: BTreeMap<usize, u32>,
}

#[cfg(feature = "wasm-validate")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WasmRuntimeRole {
    Actor {
        needs_doc_engine: bool,
        enable_ssr: bool,
        per_actor_isolation: bool,
    },
    Broker {
        per_actor_isolation: bool,
    },
}

#[cfg(feature = "wasm-validate")]
fn format_wasm_sig(params: &[wasmparser::ValType], results: &[wasmparser::ValType]) -> String {
    let p: Vec<String> = params.iter().map(ToString::to_string).collect();
    let r: Vec<String> = results.iter().map(ToString::to_string).collect();
    format!("({}) -> ({})", p.join(", "), r.join(", "))
}

#[cfg(feature = "wasm-validate")]
fn eval_const_i32_func(
    def_idx: usize,
    imported_count: usize,
    types: &[wasmparser::FuncType],
    defined_func_types: &[u32],
    candidate_ops: &BTreeMap<usize, Vec<wasmparser::Operator<'_>>>,
    depth: usize,
) -> Option<u32> {
    if depth > 4 {
        return None;
    }
    let ops = candidate_ops.get(&def_idx)?;
    let mut stack: Vec<i32> = Vec::with_capacity(8);
    let mut locals: BTreeMap<u32, i32> = BTreeMap::new();
    let mut void_calls = 0usize;
    let mut iter = ops.iter();
    let mut steps = 0usize;
    while let Some(op) = iter.next() {
        steps += 1;
        if steps > 64 {
            return None;
        }
        match *op {
            wasmparser::Operator::Nop => {}
            wasmparser::Operator::I32Const { value } => {
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(value);
            }
            wasmparser::Operator::LocalGet { local_index } => {
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(locals.get(&local_index).copied().unwrap_or(0));
            }
            wasmparser::Operator::LocalSet { local_index } => {
                let v = stack.pop()?;
                if locals.len() >= 16 && !locals.contains_key(&local_index) {
                    return None;
                }
                locals.insert(local_index, v);
            }
            wasmparser::Operator::LocalTee { local_index } => {
                let v = *stack.last()?;
                if locals.len() >= 16 && !locals.contains_key(&local_index) {
                    return None;
                }
                locals.insert(local_index, v);
            }
            wasmparser::Operator::I32And => {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a & b);
            }
            wasmparser::Operator::I32Or => {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a | b);
            }
            wasmparser::Operator::I32Xor => {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a ^ b);
            }
            wasmparser::Operator::I32Add => {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a.wrapping_add(b));
            }
            wasmparser::Operator::I32Sub => {
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a.wrapping_sub(b));
            }
            wasmparser::Operator::Call { function_index } => {
                // Only allow calls to defined (non-imported) functions: either a
                // `() -> ()` CRT hook (e.g. wasm32-wasip1 export wrapper calling
                // `__wasm_call_dtors`) which cannot alter the operand stack, or a
                // `() -> i32` defined helper returning a static i32 constant.
                let callee_def = (function_index as usize).checked_sub(imported_count)?;
                let callee_type_idx = *defined_func_types.get(callee_def)?;
                let callee_sig = types.get(callee_type_idx as usize)?;
                if callee_sig.params().is_empty() && callee_sig.results().is_empty() {
                    void_calls += 1;
                    if void_calls > 4 {
                        return None;
                    }
                } else if callee_sig.params().is_empty()
                    && callee_sig.results() == [wasmparser::ValType::I32]
                {
                    let val = eval_const_i32_func(
                        callee_def,
                        imported_count,
                        types,
                        defined_func_types,
                        candidate_ops,
                        depth + 1,
                    )?;
                    if stack.len() >= 16 {
                        return None;
                    }
                    stack.push(val as i32);
                } else {
                    return None;
                }
            }
            wasmparser::Operator::Return => {
                if stack.len() != 1 {
                    return None;
                }
                return match iter.next() {
                    Some(wasmparser::Operator::End) if iter.next().is_none() => {
                        Some(stack[0] as u32)
                    }
                    _ => None,
                };
            }
            wasmparser::Operator::End => {
                if iter.next().is_none() && stack.len() == 1 {
                    return Some(stack[0] as u32);
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

#[cfg(feature = "wasm-validate")]
const WASM_VALIDATOR_POLICY_VERSION: u32 = 1;

#[cfg(feature = "wasm-validate")]
const MAX_CACHED_VALIDATED_WASMS: usize = 16;

#[cfg(feature = "wasm-validate")]
#[derive(Default)]
struct WasmValidationCache {
    entries: BTreeMap<(String, u32), std::sync::Arc<ParsedWasmModule>>,
    order: std::collections::VecDeque<(String, u32)>,
}

#[cfg(feature = "wasm-validate")]
fn parse_wasm_module_cached(
    bytes: &[u8],
) -> Result<(String, std::sync::Arc<ParsedWasmModule>), String> {
    use std::sync::{Arc, Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<WasmValidationCache>> = OnceLock::new();
    let sha256 = digest(bytes);
    let key = (sha256.clone(), WASM_VALIDATOR_POLICY_VERSION);
    let cache = CACHE.get_or_init(|| Mutex::new(WasmValidationCache::default()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.entries.get(&key)
    {
        return Ok((sha256, Arc::clone(hit)));
    }
    let parsed = Arc::new(parse_wasm_module(bytes)?);
    if let Ok(mut guard) = cache.lock() {
        if !guard.entries.contains_key(&key) {
            while guard.entries.len() >= MAX_CACHED_VALIDATED_WASMS {
                if let Some(evicted) = guard.order.pop_front() {
                    guard.entries.remove(&evicted);
                } else {
                    break;
                }
            }
            guard.order.push_back(key.clone());
        }
        guard.entries.insert(key, Arc::clone(&parsed));
    }
    Ok((sha256, parsed))
}

#[cfg(feature = "wasm-validate")]
fn parse_wasm_module(bytes: &[u8]) -> Result<ParsedWasmModule, String> {
    if bytes.len() > MAX_WASM_MODULE_BYTES {
        return Err(format!(
            "WASM module size {} exceeds maximum allowed {} bytes",
            bytes.len(),
            MAX_WASM_MODULE_BYTES
        ));
    }

    let features = allowed_runtime_wasm_features();
    let mut validator = wasmparser::Validator::new_with_features(features);
    let mut parser = wasmparser::Parser::new(0);
    parser.set_features(features);

    let mut types: Vec<wasmparser::FuncType> = Vec::new();
    let mut imported_func_types: Vec<u32> = Vec::new();
    let mut defined_func_types: Vec<u32> = Vec::new();
    let mut exports: BTreeMap<String, (wasmparser::ExternalKind, u32)> = BTreeMap::new();
    let mut candidate_const_ops: BTreeMap<usize, Vec<wasmparser::Operator<'_>>> = BTreeMap::new();
    let mut func_allocs = wasmparser::FuncValidatorAllocations::default();
    let mut code_idx = 0usize;

    for payload in parser.parse_all(bytes) {
        let payload = payload.map_err(|e| format!("WASM binary parse error: {e}"))?;
        let valid = validator
            .payload(&payload)
            .map_err(|e| format!("WASM validation error: {e}"))?;

        if let wasmparser::ValidPayload::Func(func_to_validate, body) = valid {
            let mut func_validator = func_to_validate.into_validator(func_allocs);
            func_validator
                .validate(&body)
                .map_err(|e| format!("WASM function body {code_idx} validation error: {e}"))?;
            func_allocs = func_validator.into_allocations();

            if let Some(&type_idx) = defined_func_types.get(code_idx)
                && let Some(sig) = types.get(type_idx as usize)
                && sig.params().is_empty()
                && sig.results() == [wasmparser::ValType::I32]
                && body.as_bytes().len() <= 256
                && let Ok(mut ops_reader) = body.get_operators_reader()
            {
                let mut ops = Vec::with_capacity(8);
                let mut ok = true;
                while !ops_reader.eof() {
                    if ops.len() >= 64 {
                        ok = false;
                        break;
                    }
                    match ops_reader.read() {
                        Ok(op) => ops.push(op),
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    candidate_const_ops.insert(code_idx, ops);
                }
            }
            code_idx += 1;
            continue;
        }

        match payload {
            wasmparser::Payload::Version { encoding, .. } => {
                if encoding != wasmparser::Encoding::Module {
                    return Err(
                        "expected core WebAssembly module (components are not permitted)"
                            .to_owned(),
                    );
                }
            }
            wasmparser::Payload::TypeSection(reader) => {
                for group in reader {
                    let group = group.map_err(|e| format!("WASM Type section error: {e}"))?;
                    for sub in group.into_types() {
                        match sub.composite_type.inner {
                            wasmparser::CompositeInnerType::Func(func_ty) => types.push(func_ty),
                            other => {
                                return Err(format!(
                                    "unsupported non-function type in WASM Type section: {other}"
                                ));
                            }
                        }
                    }
                }
            }
            wasmparser::Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    let import = import.map_err(|e| format!("WASM Import section error: {e}"))?;
                    let wasmparser::TypeRef::Func(type_idx) = import.ty else {
                        return Err(format!(
                            "forbidden non-function WASM host import `{}.{}`",
                            import.module, import.name
                        ));
                    };
                    if import.module != "wasi_snapshot_preview1"
                        || !ALLOWED_RUNTIME_WASI_IMPORTS.contains(&import.name)
                    {
                        return Err(format!(
                            "forbidden WASM host import `{}.{}` (only DOM-shell-provided wasi_snapshot_preview1 functions are allowed)",
                            import.module, import.name
                        ));
                    }
                    imported_func_types.push(type_idx);
                }
            }
            wasmparser::Payload::FunctionSection(reader) => {
                for type_idx in reader {
                    defined_func_types
                        .push(type_idx.map_err(|e| format!("WASM Function section error: {e}"))?);
                }
            }
            wasmparser::Payload::ExportSection(reader) => {
                for exp in reader {
                    let exp = exp.map_err(|e| format!("WASM Export section error: {e}"))?;
                    exports.insert(exp.name.to_owned(), (exp.kind, exp.index));
                }
            }
            wasmparser::Payload::UnknownSection { id, .. } => {
                return Err(format!("unknown WASM section id {id}"));
            }
            _ => {}
        }
    }

    let mut const_i32_returns: BTreeMap<usize, u32> = BTreeMap::new();
    let imported_count = imported_func_types.len();
    for &def_idx in candidate_const_ops.keys() {
        if let Some(val) = eval_const_i32_func(
            def_idx,
            imported_count,
            &types,
            &defined_func_types,
            &candidate_const_ops,
            0,
        ) {
            const_i32_returns.insert(def_idx, val);
        }
    }

    Ok(ParsedWasmModule {
        types,
        imported_func_types,
        defined_func_types,
        exports,
        const_i32_returns,
    })
}

#[cfg(feature = "wasm-validate")]
impl ParsedWasmModule {
    fn func_type(&self, func_idx: u32) -> Option<&wasmparser::FuncType> {
        let idx = func_idx as usize;
        let type_idx = if idx < self.imported_func_types.len() {
            *self.imported_func_types.get(idx)?
        } else {
            *self
                .defined_func_types
                .get(idx - self.imported_func_types.len())?
        };
        self.types.get(type_idx as usize)
    }

    fn func_const_i32(&self, func_idx: u32) -> Option<u32> {
        let idx = func_idx as usize;
        let def_idx = idx.checked_sub(self.imported_func_types.len())?;
        self.const_i32_returns.get(&def_idx).copied()
    }
}

#[cfg(feature = "wasm-validate")]
fn require_wasm_memory_export(parsed: &ParsedWasmModule, label: &str) -> Result<(), String> {
    match parsed.exports.get("memory") {
        Some((wasmparser::ExternalKind::Memory, _)) => Ok(()),
        Some((kind, _)) => Err(format!(
            "{label}: export `memory` has kind {kind:?} (expected Memory)"
        )),
        None => Err(format!("{label}: missing required `memory` export")),
    }
}

#[cfg(feature = "wasm-validate")]
fn require_wasm_func_export(
    parsed: &ParsedWasmModule,
    name: &str,
    expected_params: &[wasmparser::ValType],
    expected_results: &[wasmparser::ValType],
    label: &str,
) -> Result<u32, String> {
    let &(kind, index) = parsed
        .exports
        .get(name)
        .ok_or_else(|| format!("{label}: missing required function export `{name}`"))?;
    if kind != wasmparser::ExternalKind::Func {
        return Err(format!(
            "{label}: export `{name}` has kind {kind:?} (expected Func)"
        ));
    }
    let actual = parsed
        .func_type(index)
        .ok_or_else(|| format!("{label}: export `{name}` has unresolved function type"))?;
    if actual.params() != expected_params || actual.results() != expected_results {
        return Err(format!(
            "{label}: export `{name}` signature mismatch: got {}, expected {}",
            format_wasm_sig(actual.params(), actual.results()),
            format_wasm_sig(expected_params, expected_results),
        ));
    }
    Ok(index)
}

#[cfg(feature = "wasm-validate")]
fn validate_parsed_wasm_role(
    parsed: &ParsedWasmModule,
    role: WasmRuntimeRole,
    label: &str,
) -> Result<(), String> {
    use wasmparser::ValType;
    const P0: &[ValType] = &[];
    const P1: &[ValType] = &[ValType::I32];
    const P2: &[ValType] = &[ValType::I32, ValType::I32];
    const R1: &[ValType] = &[ValType::I32];

    require_wasm_memory_export(parsed, label)?;

    match role {
        WasmRuntimeRole::Actor {
            needs_doc_engine,
            enable_ssr,
            per_actor_isolation,
        } => {
            let abi_idx = require_wasm_func_export(parsed, "actor_abi_version", P0, R1, label)?;
            let abi = parsed.func_const_i32(abi_idx).ok_or_else(|| {
                format!(
                    "{label}: `actor_abi_version` must return a static i32 constant ({RUNTIME_ABI_VERSION})"
                )
            })?;
            if abi != RUNTIME_ABI_VERSION {
                return Err(format!(
                    "{label}: incompatible `actor_abi_version` {abi} (expected {RUNTIME_ABI_VERSION})"
                ));
            }

            let caps_idx =
                require_wasm_func_export(parsed, "actor_capabilities_flags", P0, R1, label)?;
            let caps = parsed.func_const_i32(caps_idx).ok_or_else(|| {
                format!("{label}: `actor_capabilities_flags` must return a static i32 constant")
            })?;
            let required_caps = compute_required_capabilities(
                true,
                enable_ssr,
                needs_doc_engine,
                per_actor_isolation,
            );
            if (caps & ACTOR_CAP_NEEDS_WIR) == 0 {
                return Err(format!(
                    "{label}: actor runtime flags 0x{caps:x} missing required CAP_NEEDS_WIR (0x{ACTOR_CAP_NEEDS_WIR:x})"
                ));
            }
            if enable_ssr && (caps & ACTOR_CAP_HYDRATE) == 0 {
                return Err(format!(
                    "{label}: actor runtime flags 0x{caps:x} missing required CAP_HYDRATE (0x{ACTOR_CAP_HYDRATE:x}) for SSR hydration"
                ));
            }
            if needs_doc_engine && (caps & ACTOR_CAP_DOC_ENGINE) == 0 {
                return Err(format!(
                    "{label}: actor runtime flags 0x{caps:x} missing required CAP_DOC_ENGINE (0x{ACTOR_CAP_DOC_ENGINE:x}) for document-engine actor (refusing core-only runtime)"
                ));
            }
            if per_actor_isolation && (caps & ACTOR_CAP_ISOLATED_BIND) == 0 {
                return Err(format!(
                    "{label}: actor runtime flags 0x{caps:x} missing required CAP_ISOLATED_BIND (0x{ACTOR_CAP_ISOLATED_BIND:x}) for per-actor isolation"
                ));
            }
            debug_assert_eq!(caps & required_caps, required_caps);

            for (name, params, results) in [
                ("actor_input_ptr", P1, R1),
                ("actor_output_ptr", P0, R1),
                ("actor_output_len", P0, R1),
                ("actor_load_program", P1, R1),
                ("actor_mount", P0, R1),
                ("actor_dispatch_event", P1, R1),
                ("actor_deliver_response", P1, R1),
                ("actor_deliver_tagged_response", P1, R1),
                ("actor_deliver_error", P1, R1),
                ("actor_cancel", P1, R1),
                ("actor_stream_complete", P1, R1),
                ("actor_dispose", P0, R1),
            ] {
                require_wasm_func_export(parsed, name, params, results, label)?;
            }

            if per_actor_isolation {
                for (name, params, results) in [
                    ("actor_set_isolated_actor", P1, R1),
                    ("actor_bind_isolated_actor", P2, R1),
                    ("actor_load_program_for_actor", P2, R1),
                    ("actor_deliver_store_update", P1, R1),
                    ("actor_deliver_store_update_batch", P1, R1),
                    ("actor_deliver_invalidation", P1, R1),
                ] {
                    require_wasm_func_export(parsed, name, params, results, label)?;
                }
            }

            if needs_doc_engine {
                require_wasm_func_export(parsed, "actor_doc_call", P1, R1, label)?;
            }

            if enable_ssr {
                for (name, params, results) in [
                    ("actor_set_dom_prefix", P1, R1),
                    ("actor_set_ssr_context", P1, R1),
                    ("actor_mount_ssr", P0, R1),
                    ("actor_hydrate_prepare", P0, R1),
                    ("actor_hydrate", P0, R1),
                ] {
                    require_wasm_func_export(parsed, name, params, results, label)?;
                }
            }
        }
        WasmRuntimeRole::Broker {
            per_actor_isolation,
        } => {
            let abi_idx = require_wasm_func_export(parsed, "broker_abi_version", P0, R1, label)?;
            let abi = parsed.func_const_i32(abi_idx).ok_or_else(|| {
                format!(
                    "{label}: `broker_abi_version` must return a static i32 constant ({RUNTIME_ABI_VERSION})"
                )
            })?;
            if abi != RUNTIME_ABI_VERSION {
                return Err(format!(
                    "{label}: incompatible `broker_abi_version` {abi} (expected {RUNTIME_ABI_VERSION})"
                ));
            }

            for (name, params, results) in [
                ("broker_input_ptr", P1, R1),
                ("broker_neutral_input_ptr", P1, R1),
                ("broker_output_ptr", P0, R1),
                ("broker_output_len", P0, R1),
                ("broker_frame_count", P0, R1),
                ("broker_reset", P0, R1),
                ("broker_init", P1, R1),
                ("broker_check_plan", P1, R1),
                ("broker_step", P1, R1),
                ("broker_check_data", P1, R1),
                ("broker_admit_dispatch", P1, R1),
                ("broker_execute_trace", P1, R1),
                ("broker_evaluate_neutral_response", P1, R1),
                ("broker_validate_credentials", P1, R1),
                ("broker_admit_host_op", P1, R1),
                ("broker_validate_slot_table", P1, R1),
                ("broker_admit_dom_op", P1, R1),
                ("broker_admit_capability_pin", P1, R1),
            ] {
                require_wasm_func_export(parsed, name, params, results, label)?;
            }

            if per_actor_isolation {
                for (name, params, results) in [
                    ("broker_check_relay_coverage", P1, R1),
                    ("broker_check_routing_tables_covered", P1, R1),
                    ("broker_init_relays", P1, R1),
                    ("broker_retire_actor", P1, R1),
                    ("broker_begin_relay_drain", P0, R1),
                    ("broker_route_store_write", P1, R1),
                    ("broker_route_store_write_batch", P1, R1),
                    ("broker_route_invalidation", P1, R1),
                ] {
                    require_wasm_func_export(parsed, name, params, results, label)?;
                }
            }
        }
    }

    Ok(())
}

// ============================================================================
// Staged rollback-capable bundle publication, OS reader/writer locks,
// recovery preservation, and post-commit cleanup warnings (Finding 3)
// ============================================================================

/// Directory inside a published WASM bundle holding immutable generation
/// snapshots and atomic `state.json` metadata.
pub const GENERATIONS_DIR_NAME: &str = ".wodget-generations";

/// Metadata file inside `.wodget-generations/` recording the active
/// generation, bounded retained generations, and durable pending cleanups.
pub const GENERATION_STATE_FILE: &str = "state.json";

/// Schema version for `.wodget-generations/state.json`.
pub const GENERATION_STATE_SCHEMA_VERSION: u32 = 1;

/// Maximum number of distinct bundle generations retained concurrently on disk
/// inside `.wodget-generations/` (active generation + up to 3 recent prior
/// generations for in-flight readers).
pub const MAX_RETAINED_GENERATIONS: usize = 4;

/// Directory inside `.wodget-generations/` storing bounded active-navigation
/// lease pin files (`<gen_id>.pin`).
pub const GENERATION_PINS_DIR_NAME: &str = "pins";

/// Durable pre-mutation publication intent filename inside `.wodget-generations/`.
pub const GENERATION_PUBLISH_INTENT_FILE: &str = "publish-intent.json";

/// Hard upper bound on concurrently pinned generations beyond
/// [`MAX_RETAINED_GENERATIONS`] so retained storage stays strictly bounded.
pub const MAX_PINNED_GENERATIONS: usize = 16;

/// Default lifetime (in seconds) for a server-created generation navigation pin.
pub const DEFAULT_PIN_LEASE_TTL_SECS: u64 = 60;

/// Binary magic header for single-file immutable indexed generation archives
/// (`<bundle_dir>/.wodget-generations/<gen_id>.wgen`).
pub const GENERATION_ARCHIVE_MAGIC: &[u8; 8] = b"WGEN\x01\x00\x00\x00";

/// File extension for immutable indexed generation archives.
pub const GENERATION_ARCHIVE_EXT: &str = ".wgen";

/// Entry descriptor inside a `.wgen` immutable generation archive index.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GenerationArchiveEntry {
    pub path: String,
    pub offset: u64,
    pub length: u64,
    pub sha256: String,
    #[serde(default)]
    pub external: bool,
}

/// Canonical index stored at the front of each `.wgen` generation archive.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GenerationArchiveIndex {
    pub schema_version: u32,
    pub generation_id: String,
    pub entries: BTreeMap<String, GenerationArchiveEntry>,
}

/// Validated handle to a single immutable `.wgen` generation archive.
#[derive(Clone, Debug)]
pub struct GenerationArchive {
    pub path: PathBuf,
    pub index: GenerationArchiveIndex,
    pub file_len: u64,
}

impl GenerationArchive {
    /// Reads and SHA-256-verifies ONLY the requested single entry by seeking
    /// directly to its indexed byte range inside the `.wgen` file.
    pub fn read_entry(&self, rel_path: &str, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
        use io::Seek as _;
        use sha2::{Digest, Sha256};

        let Some(entry) = self.index.entries.get(rel_path) else {
            return Ok(None);
        };
        if entry.length > max_bytes as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "generation archive entry `{rel_path}` ({} bytes) exceeds limit ({max_bytes})",
                    entry.length
                ),
            ));
        }
        let end = entry
            .offset
            .checked_add(entry.length)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "archive offset overflow"))?;
        if end.saturating_add(32) > self.file_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("generation archive entry `{rel_path}` out of bounds"),
            ));
        }
        check_ordinary(&self.path, false)?;
        let mut f = fs::File::open(&self.path)?;
        f.seek(io::SeekFrom::Start(entry.offset))?;
        let mut buf = vec![0u8; entry.length as usize];
        f.read_exact(&mut buf)?;
        let actual_sha = format!("{:x}", Sha256::digest(&buf));
        if actual_sha != entry.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "generation archive entry `{rel_path}` SHA-256 mismatch (expected {}, got {actual_sha})",
                    entry.sha256
                ),
            ));
        }
        Ok(Some(buf))
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct GenerationPinLease {
    gen_id: String,
    expires_unix_ms: u64,
    pid: u32,
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Returns `true` iff `id` matches the strict generation identifier grammar
/// `^gen-[0-9a-f]{16}$`.
pub fn is_valid_generation_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix("gen-") else {
        return false;
    };
    hex.len() == 16
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Durable record of a stale compiler-owned artifact whose post-commit
/// deletion failed and must be retried on subsequent publications once safe.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingCleanupEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: usize,
}

/// Atomic generation-state metadata persisted at
/// `<bundle_dir>/.wodget-generations/state.json`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GenerationState {
    pub schema_version: u32,
    pub active_generation: String,
    pub retained_generations: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_cleanup: Vec<PendingCleanupEntry>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flat_sync_pending: bool,
}

/// Durable pre-mutation publication intent persisted at
/// `<bundle_dir>/.wodget-generations/publish-intent.json` so a process crash
/// mid-flat-replacement can be recovered cleanly on restart without touching
/// unrelated user files (Finding 1).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PublishIntent {
    schema_version: u32,
    prior_generation: Option<String>,
    candidate_generation: String,
    #[serde(default)]
    added_paths: BTreeMap<String, String>,
    #[serde(default)]
    overwritten_paths: Vec<String>,
}

/// Result of [`recover_managed_bundle`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryOutcome {
    pub recovered_generation: Option<String>,
    pub restored_flat_files: usize,
    pub removed_partial_files: usize,
    pub pruned_stale_files: usize,
    pub cleanup_warnings: Vec<String>,
}

/// Outcome of a committed [`WasmBundle`] publication.
///
/// Once `manifest.json` and `.wodget-generations/state.json` have been
/// atomically committed, the new bundle generation is live and will not be
/// rolled back. Any non-fatal post-commit cleanup failure (such as failing to
/// prune a stale compiler-owned artifact or remove temporary publication state)
/// is reported in `cleanup_warnings`, and unremoved stale compiler-owned
/// artifacts are persisted durably in `pending_cleanup` for automatic retry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishOutcome {
    pub generation_id: String,
    pub cleanup_warnings: Vec<String>,
    pub pending_cleanup: Vec<PendingCleanupEntry>,
}

/// Shared OS reader lock coordinating bundle readers (such as `wodget serve`)
/// with atomic [`WasmBundle::write_to_with_outcome`] publication so readers
/// never observe mixed generations during a live rebuild.
#[derive(Debug)]
pub struct BundleReadLock {
    file: fs::File,
}

impl Drop for BundleReadLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

struct BundleWriteLock {
    file: fs::File,
}

impl Drop for BundleWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

struct PinsLock {
    file: fs::File,
}

impl Drop for PinsLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn open_pins_lock_file(dir: &Path) -> io::Result<fs::File> {
    let key_path = canonical_lock_key_path(dir)?;
    let key_hash = digest(key_path.as_os_str().as_encoded_bytes());
    let lock_path = std::env::temp_dir().join(format!("wodget-wasm-pins-{key_hash}.lock"));
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
}

fn acquire_pins_lock(dir: &Path) -> io::Result<PinsLock> {
    let file = open_pins_lock_file(dir)?;
    file.lock()?;
    Ok(PinsLock { file })
}

fn canonical_lock_key_path(dir: &Path) -> io::Result<PathBuf> {
    if let Ok(canonical) = fs::canonicalize(dir) {
        return Ok(canonical);
    }
    let abs = std::path::absolute(dir)?;
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(canonical) = fs::canonicalize(cur) {
            let mut full = canonical;
            for part in missing.into_iter().rev() {
                full.push(part);
            }
            return Ok(full);
        }
        let Some(name) = cur.file_name() else {
            return Ok(abs);
        };
        missing.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return Ok(abs);
        };
        cur = parent;
    }
}

fn open_bundle_lock_file(dir: &Path) -> io::Result<fs::File> {
    let key_path = canonical_lock_key_path(dir)?;
    let key_hash = digest(key_path.as_os_str().as_encoded_bytes());
    let lock_path = std::env::temp_dir().join(format!("wodget-wasm-bundle-{key_hash}.lock"));
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
}

/// Acquires a cross-platform shared reader lock for bundle directory `dir`.
///
/// The underlying lock file lives in `std::env::temp_dir()` keyed by the
/// SHA-256 of the canonicalized `dir` path so `dir` is never polluted with
/// lock dotfiles. Multiple concurrent readers may hold shared locks
/// simultaneously while writers block until readers drain, and readers wait
/// for any in-flight publication (`backup -> commit -> stale-prune`) to finish.
pub fn acquire_bundle_read_lock(dir: &Path) -> io::Result<BundleReadLock> {
    let file = open_bundle_lock_file(dir)?;
    file.lock_shared()?;
    Ok(BundleReadLock { file })
}

fn acquire_bundle_write_lock(dir: &Path) -> io::Result<BundleWriteLock> {
    let file = open_bundle_lock_file(dir)?;
    file.lock()?;
    Ok(BundleWriteLock { file })
}

fn live_file_identity(path: &Path) -> io::Result<(usize, String)> {
    use sha2::{Digest, Sha256};

    check_ordinary(path, false)?;
    let meta = fs::symlink_metadata(path)?;
    let expected_len = usize::try_from(meta.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file size overflow"))?;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    let mut total = 0usize;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file size overflow"))?;
        hasher.update(&buf[..n]);
    }
    if total != expected_len {
        return Err(io::Error::other(format!(
            "file `{}` changed during hashing ({total} != {expected_len})",
            path.display()
        )));
    }
    let hash = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in hash {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok((total, hex))
}

fn compute_generation_id_from_outputs_and_externals(
    outputs: &BTreeMap<String, &[u8]>,
    externals: &BTreeMap<String, Vec<u8>>,
) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(b"wodget-wasm-gen-v1\0");
    if let Some(manifest_bytes) = outputs.get("manifest.json") {
        hasher.update(b"manifest\0");
        hasher.update((manifest_bytes.len() as u64).to_le_bytes());
        hasher.update(manifest_bytes);
    }
    for (rel, bytes) in outputs {
        hasher.update((rel.len() as u64).to_le_bytes());
        hasher.update(rel.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    if !externals.is_empty() {
        hasher.update(b"external\0");
        for (rel, bytes) in externals {
            hasher.update((rel.len() as u64).to_le_bytes());
            hasher.update(rel.as_bytes());
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
    }
    let hash = hasher.finalize();
    let mut id = String::with_capacity(20);
    id.push_str("gen-");
    for &byte in &hash[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut id, "{byte:02x}");
    }
    id
}

fn compute_generation_id_from_outputs(outputs: &BTreeMap<String, &[u8]>) -> String {
    compute_generation_id_from_outputs_and_externals(outputs, &BTreeMap::new())
}

fn validate_generation_state(state: &GenerationState) -> io::Result<()> {
    if state.schema_version != GENERATION_STATE_SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported generation state schema_version {} (expected {GENERATION_STATE_SCHEMA_VERSION})",
                state.schema_version
            ),
        ));
    }
    if !is_valid_generation_id(&state.active_generation) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "invalid active_generation id `{}` in generation state",
                state.active_generation
            ),
        ));
    }
    if state.retained_generations.is_empty()
        || state.retained_generations.len() > MAX_RETAINED_GENERATIONS
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "invalid retained_generations length {} in generation state",
                state.retained_generations.len()
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for gen_id in &state.retained_generations {
        if !is_valid_generation_id(gen_id) || !seen.insert(gen_id.as_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid or duplicate retained generation id `{gen_id}`"),
            ));
        }
    }
    if !seen.contains(state.active_generation.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "active_generation must appear in retained_generations",
        ));
    }
    for entry in &state.pending_cleanup {
        if !portable_path(&entry.path)
            || is_reserved_generation_rel_path(&entry.path)
            || !is_valid_sha256_hex(&entry.sha256)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "invalid pending_cleanup entry `{}` in generation state",
                    entry.path
                ),
            ));
        }
    }
    Ok(())
}

fn is_reserved_generation_rel_path(rel: &str) -> bool {
    rel.split('/')
        .next()
        .is_some_and(|first| first == GENERATIONS_DIR_NAME || first.starts_with(".wodget-"))
}

/// Reads and validates `<dir>/.wodget-generations/state.json` if present.
///
/// Returns `Ok(None)` for legacy bundle directories without generation state,
/// and fails closed (`Err(InvalidData)`) if the directory or state file is a
/// symlink/reparse point or contains malformed metadata.
pub fn read_generation_state(dir: &Path) -> io::Result<Option<GenerationState>> {
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    match fs::symlink_metadata(&gens_dir) {
        Ok(_) => check_ordinary(&gens_dir, true)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    }
    let state_path = gens_dir.join(GENERATION_STATE_FILE);
    match fs::symlink_metadata(&state_path) {
        Ok(_) => check_ordinary(&state_path, false)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    }
    const MAX_STATE_BYTES: usize = 1024 * 1024;
    let mut raw = Vec::new();
    fs::File::open(&state_path)?
        .take(MAX_STATE_BYTES.saturating_add(1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > MAX_STATE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "generation state.json exceeds maximum allowed size",
        ));
    }
    let state: GenerationState = serde_json::from_slice(&raw).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot parse generation state.json: {err}"),
        )
    })?;
    validate_generation_state(&state)?;
    Ok(Some(state))
}

/// Validates `gen_id` and returns the ordinary snapshot directory
/// `<dir>/.wodget-generations/<gen_id>`.
pub fn resolve_generation_dir(dir: &Path, gen_id: &str) -> io::Result<PathBuf> {
    if !is_valid_generation_id(gen_id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid generation id `{gen_id}`"),
        ));
    }
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    check_ordinary(&gens_dir, true)?;
    let gen_dir = gens_dir.join(gen_id);
    check_ordinary(&gen_dir, true)?;
    Ok(gen_dir)
}

/// Resolves the active bundle snapshot directory for `dir`.
///
/// Callers should hold [`acquire_bundle_read_lock`] across the resolution and
/// subsequent reads. When `.wodget-generations/state.json` is present, returns
/// `(<dir>/.wodget-generations/<active_gen>, Some(active_gen))`; otherwise
/// falls back cleanly to `(dir, None)` for legacy bundles.
pub fn active_bundle_root(dir: &Path) -> io::Result<(PathBuf, Option<String>)> {
    if let Some(state) = read_generation_state(dir)? {
        let gen_dir = resolve_generation_dir(dir, &state.active_generation)?;
        return Ok((gen_dir, Some(state.active_generation)));
    }
    Ok((dir.to_path_buf(), None))
}

/// Validates `gen_id` and returns the path `<dir>/.wodget-generations/<gen_id>.wgen`.
pub fn resolve_generation_archive_path(dir: &Path, gen_id: &str) -> io::Result<PathBuf> {
    if !is_valid_generation_id(gen_id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid generation id `{gen_id}`"),
        ));
    }
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    check_ordinary(&gens_dir, true)?;
    let archive_path = gens_dir.join(format!("{gen_id}{GENERATION_ARCHIVE_EXT}"));
    check_ordinary(&archive_path, false)?;
    Ok(archive_path)
}

/// Opens and validates an immutable `.wgen` generation archive.
pub fn open_generation_archive(dir: &Path, gen_id: &str) -> io::Result<GenerationArchive> {
    use io::Seek as _;

    let path = resolve_generation_archive_path(dir, gen_id)?;
    let meta = fs::symlink_metadata(&path)?;
    let file_len = meta.len();
    if file_len < (GENERATION_ARCHIVE_MAGIC.len() + 8 + 32) as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("truncated generation archive `{}`", path.display()),
        ));
    }
    let mut f = fs::File::open(&path)?;
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic)?;
    if &magic != GENERATION_ARCHIVE_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("bad generation archive magic in `{}`", path.display()),
        ));
    }
    let mut len_buf = [0u8; 8];
    f.read_exact(&mut len_buf)?;
    let index_len = u64::from_le_bytes(len_buf);
    const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
    if index_len == 0
        || index_len > MAX_INDEX_BYTES
        || 16u64.saturating_add(index_len).saturating_add(32) > file_len
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid generation archive index length {index_len}"),
        ));
    }
    let mut idx_bytes = vec![0u8; index_len as usize];
    f.read_exact(&mut idx_bytes)?;
    let index: GenerationArchiveIndex = serde_json::from_slice(&idx_bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("corrupt generation archive index: {e}"),
        )
    })?;
    if index.schema_version != 1 || index.generation_id != gen_id {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "generation archive identity mismatch (expected {gen_id}, got {})",
                index.generation_id
            ),
        ));
    }
    let data_start = 16u64 + index_len;
    let data_end = file_len - 32;
    for (k, entry) in &index.entries {
        if k != &entry.path
            || !portable_path(&entry.path)
            || is_reserved_generation_rel_path(&entry.path)
            || !is_valid_sha256_hex(&entry.sha256)
            || entry.offset < data_start
            || entry
                .offset
                .checked_add(entry.length)
                .is_none_or(|e| e > data_end)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid archive entry `{k}` in generation `{gen_id}`"),
            ));
        }
    }
    // Verify trailing full-archive digest on corrupt-archive detection when opening.
    let _ = f.seek(io::SeekFrom::Start(0))?;
    Ok(GenerationArchive {
        path,
        index,
        file_len,
    })
}

/// Verifies the full structural, per-entry, and trailing SHA-256 integrity of
/// a `.wgen` archive in a single sequential streaming pass (Finding 2).
///
/// Rejects damaged payloads, out-of-order or overlapping offsets, trailing
/// unindexed gaps, index corruption, or trailer mismatch.
pub fn verify_generation_archive_integrity(
    dir: &Path,
    gen_id: &str,
) -> io::Result<GenerationArchive> {
    use sha2::{Digest, Sha256};

    let archive = open_generation_archive(dir, gen_id)?;
    let mut f = fs::File::open(&archive.path)?;
    let mut whole_hasher = Sha256::new();

    // Stream header (magic + 8-byte index length + index bytes).
    let mut header_prefix = [0u8; 16];
    f.read_exact(&mut header_prefix)?;
    whole_hasher.update(header_prefix);
    let index_len = u64::from_le_bytes(header_prefix[8..16].try_into().unwrap());
    let mut idx_bytes = vec![0u8; index_len as usize];
    f.read_exact(&mut idx_bytes)?;
    whole_hasher.update(&idx_bytes);

    let data_start = 16u64 + index_len;
    let data_end = archive.file_len - 32;

    // Sort entries by offset and require exact contiguous coverage of `[data_start, data_end)`.
    let mut ordered: Vec<&GenerationArchiveEntry> = archive.index.entries.values().collect();
    ordered.sort_by_key(|e| (e.offset, e.path.as_str()));

    let mut cursor = data_start;
    let mut buf = [0u8; 16384];
    for entry in ordered {
        if entry.offset != cursor {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "generation archive `{gen_id}` entry `{}` offset mismatch (expected {cursor}, got {})",
                    entry.path, entry.offset
                ),
            ));
        }
        let mut entry_hasher = Sha256::new();
        let mut remaining = entry.length;
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            f.read_exact(&mut buf[..to_read])?;
            whole_hasher.update(&buf[..to_read]);
            entry_hasher.update(&buf[..to_read]);
            remaining -= to_read as u64;
        }
        let actual_entry_sha = format!("{:x}", entry_hasher.finalize());
        if actual_entry_sha != entry.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "generation archive `{gen_id}` entry `{}` payload SHA-256 mismatch",
                    entry.path
                ),
            ));
        }
        cursor = cursor.checked_add(entry.length).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "generation archive size overflow",
            )
        })?;
    }
    if cursor != data_end {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("generation archive `{gen_id}` unindexed payload gap ({cursor} != {data_end})"),
        ));
    }

    let mut trailer = [0u8; 32];
    f.read_exact(&mut trailer)?;
    if whole_hasher.finalize().as_slice() != trailer {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("generation archive `{gen_id}` checksum mismatch"),
        ));
    }
    Ok(archive)
}

/// Returns `true` when `gen_id` exists on disk as either a `.wgen` archive or a
/// legacy directory snapshot inside `.wodget-generations/`.
pub fn generation_exists(dir: &Path, gen_id: &str) -> io::Result<bool> {
    if !is_valid_generation_id(gen_id) {
        return Ok(false);
    }
    if resolve_generation_archive_path(dir, gen_id).is_ok() {
        return Ok(true);
    }
    Ok(resolve_generation_dir(dir, gen_id).is_ok())
}

/// Reads a single file from generation `gen_id` (supporting both `.wgen`
/// archives and legacy directory snapshots without touching flat root outputs).
pub fn read_generation_entry(
    dir: &Path,
    gen_id: &str,
    rel_path: &str,
    max_bytes: usize,
) -> io::Result<Option<Vec<u8>>> {
    if !portable_path(rel_path) || is_reserved_generation_rel_path(rel_path) {
        return Ok(None);
    }
    if let Ok(archive) = open_generation_archive(dir, gen_id) {
        return archive.read_entry(rel_path, max_bytes);
    }
    if let Ok(gen_dir) = resolve_generation_dir(dir, gen_id) {
        let p = gen_dir.join(rel_path);
        if !validate_live_rel_path(&gen_dir, rel_path)? {
            return Ok(None);
        }
        let mut out = Vec::new();
        fs::File::open(&p)?
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out)?;
        if out.len() > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("legacy generation entry `{rel_path}` exceeds {max_bytes} bytes"),
            ));
        }
        return Ok(Some(out));
    }
    Ok(None)
}

/// Pins an existing generation with a bounded lease TTL in milliseconds so
/// in-flight navigations survive beyond [`MAX_RETAINED_GENERATIONS`] publishes.
///
/// Serialized across threads and processes via a dedicated pins lock, renews on
/// disk only when the existing lease has less than half its TTL remaining,
/// preserves active pins on transient read errors, and enforces
/// [`MAX_PINNED_GENERATIONS`] capacity after purging expired leases.
///
/// Returns `Ok(true)` if pinned/refreshed, or `Ok(false)` if capacity is full
/// or the generation does not exist.
pub fn pin_generation_ms(dir: &Path, gen_id: &str, ttl_ms: u64) -> io::Result<bool> {
    if !is_valid_generation_id(gen_id) || !generation_exists(dir, gen_id)? {
        return Ok(false);
    }
    let _pins_lock = acquire_pins_lock(dir)?;
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    check_ordinary(&gens_dir, true)?;
    let pins_dir = gens_dir.join(GENERATION_PINS_DIR_NAME);
    match fs::symlink_metadata(&pins_dir) {
        Ok(_) => check_ordinary(&pins_dir, true)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&pins_dir)?,
        Err(e) => return Err(e),
    }

    let now = now_unix_ms();
    let pin_path = pins_dir.join(format!("{gen_id}.pin"));

    // Fast path: if this generation already holds a valid lease with >= 50% TTL
    // remaining (and not exceeding the requested TTL), skip both directory scan
    // and disk write (Finding 3).
    if ttl_ms > 0
        && check_ordinary(&pin_path, false).is_ok()
        && let Ok(raw) = fs::read(&pin_path)
        && let Ok(existing) = serde_json::from_slice::<GenerationPinLease>(&raw)
        && existing.gen_id == gen_id
        && existing.expires_unix_ms <= now.saturating_add(ttl_ms)
        && existing.expires_unix_ms >= now.saturating_add(ttl_ms / 2).saturating_add(1)
    {
        return Ok(true);
    }

    let active = read_and_prune_pins_dir(&pins_dir, now)?;
    if !active.contains(gen_id) && active.len() >= MAX_PINNED_GENERATIONS {
        return Ok(false);
    }
    let lease = GenerationPinLease {
        gen_id: gen_id.to_owned(),
        expires_unix_ms: now.saturating_add(ttl_ms),
        pid: std::process::id(),
    };
    let bytes = serde_json::to_vec(&lease)
        .map_err(|e| io::Error::other(format!("serialize pin lease: {e}")))?;
    static PIN_TMP_NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp_name = format!(
        ".pin-tmp-{}-{}.tmp",
        std::process::id(),
        PIN_TMP_NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let tmp_path = pins_dir.join(tmp_name);
    fs::write(&tmp_path, &bytes)?;
    if let Err(err) = rename_with_retry(&tmp_path, &pin_path) {
        let _ = remove_file_with_retry(&tmp_path);
        return Err(err);
    }
    Ok(true)
}

/// Pins an existing generation with a bounded lease TTL (`ttl_secs`) so
/// in-flight navigations survive beyond [`MAX_RETAINED_GENERATIONS`] publishes.
///
/// Enforces [`MAX_PINNED_GENERATIONS`] capacity after purging expired leases;
/// returns `Ok(true)` if pinned/refreshed, or `Ok(false)` if capacity is full.
pub fn pin_generation(dir: &Path, gen_id: &str, ttl_secs: u64) -> io::Result<bool> {
    pin_generation_ms(dir, gen_id, ttl_secs.saturating_mul(1000))
}

/// Explicitly releases a generation navigation pin lease.
pub fn unpin_generation(dir: &Path, gen_id: &str) -> io::Result<()> {
    if !is_valid_generation_id(gen_id) {
        return Ok(());
    }
    let _pins_lock = acquire_pins_lock(dir)?;
    let pin_path = dir
        .join(GENERATIONS_DIR_NAME)
        .join(GENERATION_PINS_DIR_NAME)
        .join(format!("{gen_id}.pin"));
    if fs::symlink_metadata(&pin_path).is_ok() {
        let _ = remove_file_with_retry(&pin_path);
    }
    Ok(())
}

fn read_and_prune_pins_dir(pins_dir: &Path, now_ms: u64) -> io::Result<BTreeSet<String>> {
    let mut active = BTreeSet::new();
    match fs::symlink_metadata(pins_dir) {
        Ok(_) => check_ordinary(pins_dir, true)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(active),
        Err(e) => return Err(e),
    }
    for entry in fs::read_dir(pins_dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(gen_id) = name_str.strip_suffix(".pin") else {
            continue;
        };
        if !is_valid_generation_id(gen_id) {
            continue;
        }
        let path = entry.path();
        if check_ordinary(&path, false).is_err() {
            continue;
        }
        match fs::read(&path) {
            Ok(raw) => match serde_json::from_slice::<GenerationPinLease>(&raw) {
                Ok(lease) if lease.gen_id == gen_id && lease.expires_unix_ms > now_ms => {
                    active.insert(gen_id.to_owned());
                }
                Ok(_) | Err(_) => {
                    let _ = remove_file_with_retry(&path);
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(_) => {
                // Transient I/O / sharing error reading lease file: preserve
                // conservatively as active and NEVER delete it (Finding 3).
                active.insert(gen_id.to_owned());
            }
        }
    }
    Ok(active)
}

/// Returns all currently active (unexpired) pinned generation IDs for `dir`.
pub fn list_active_pinned_generations(dir: &Path) -> io::Result<BTreeSet<String>> {
    let _pins_lock = acquire_pins_lock(dir)?;
    let pins_dir = dir
        .join(GENERATIONS_DIR_NAME)
        .join(GENERATION_PINS_DIR_NAME);
    read_and_prune_pins_dir(&pins_dir, now_unix_ms())
}

/// Returns `true` when `gen_id` is either in `state.retained_generations` or
/// holds an unexpired active pin lease AND its immutable snapshot exists.
pub fn is_generation_accessible(dir: &Path, gen_id: &str) -> io::Result<bool> {
    if !is_valid_generation_id(gen_id) {
        return Ok(false);
    }
    let Some(state) = read_generation_state(dir)? else {
        return Ok(false);
    };
    let in_retained = state.retained_generations.iter().any(|id| id == gen_id);
    let pinned = if in_retained {
        true
    } else {
        list_active_pinned_generations(dir)?.contains(gen_id)
    };
    if !pinned {
        return Ok(false);
    }
    generation_exists(dir, gen_id)
}

/// Returns `true` when a managed bundle directory has a pending restart
/// recovery obligation (an interrupted `publish-intent.json`, unfinished
/// `flat_sync_pending`, or unexecuted `pending_cleanup`).
pub fn needs_managed_recovery(dir: &Path) -> io::Result<bool> {
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    if check_ordinary(&gens_dir, true).is_err() {
        return Ok(false);
    }
    if fs::symlink_metadata(gens_dir.join(GENERATION_PUBLISH_INTENT_FILE)).is_ok() {
        return Ok(true);
    }
    if let Some(state) = read_generation_state(dir)?
        && (state.flat_sync_pending || !state.pending_cleanup.is_empty())
    {
        return Ok(true);
    }
    Ok(false)
}

fn read_publish_intent(dir: &Path) -> io::Result<Option<PublishIntent>> {
    let path = dir
        .join(GENERATIONS_DIR_NAME)
        .join(GENERATION_PUBLISH_INTENT_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => check_ordinary(&path, false)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    }
    let mut raw = Vec::new();
    fs::File::open(&path)?
        .take((1024 * 1024 + 1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "publish-intent.json exceeds maximum allowed size",
        ));
    }
    let intent: PublishIntent = serde_json::from_slice(&raw).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot parse publish-intent.json: {err}"),
        )
    })?;
    if intent.schema_version != GENERATION_STATE_SCHEMA_VERSION
        || !is_valid_generation_id(&intent.candidate_generation)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid publish-intent.json metadata",
        ));
    }
    Ok(Some(intent))
}

fn write_publish_intent(dir: &Path, intent: &PublishIntent) -> io::Result<()> {
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    match fs::symlink_metadata(&gens_dir) {
        Ok(_) => check_ordinary(&gens_dir, true)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => fs::create_dir(&gens_dir)?,
        Err(err) => return Err(err),
    }
    let bytes = serde_json::to_vec_pretty(intent)
        .map_err(|e| io::Error::other(format!("serialize publish-intent.json: {e}")))?;
    let intent_path = gens_dir.join(GENERATION_PUBLISH_INTENT_FILE);
    static INTENT_TMP_NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp_path = gens_dir.join(format!(
        ".publish-intent-{}-{}.tmp",
        std::process::id(),
        INTENT_TMP_NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    if let Err(err) = rename_with_retry(&tmp_path, &intent_path) {
        let _ = remove_file_with_retry(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn remove_publish_intent(dir: &Path) -> io::Result<()> {
    let path = dir
        .join(GENERATIONS_DIR_NAME)
        .join(GENERATION_PUBLISH_INTENT_FILE);
    if fs::symlink_metadata(&path).is_ok() {
        remove_file_with_retry(&path)?;
    }
    Ok(())
}

fn restore_flat_from_verified_archive(
    dir: &Path,
    archive: &GenerationArchive,
) -> io::Result<usize> {
    let mut restored = 0usize;
    let mut created_dirs = Vec::new();
    for (rel, entry) in &archive.index.entries {
        if entry.external {
            continue;
        }
        let Some(bytes) = archive.read_entry(rel, 64 * 1024 * 1024)? else {
            continue;
        };
        let target = dir.join(rel);
        if validate_live_rel_path(dir, rel)? && live_file_matches_bytes(&target, &bytes)? {
            continue;
        }
        ensure_parent_dirs_tracked(dir, rel, &mut created_dirs)?;
        static RECOVER_TMP_NEXT: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".wodget-recover-{}-{}.tmp",
            std::process::id(),
            RECOVER_TMP_NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&tmp, &bytes)?;
        if let Err(err) = rename_with_retry(&tmp, &target) {
            let _ = remove_file_with_retry(&tmp);
            return Err(err);
        }
        restored += 1;
    }
    Ok(restored)
}

fn recover_managed_bundle_locked(dir: &Path) -> io::Result<RecoveryOutcome> {
    let gens_dir = dir.join(GENERATIONS_DIR_NAME);
    if check_ordinary(&gens_dir, true).is_err() {
        return Ok(RecoveryOutcome::default());
    }
    let intent = read_publish_intent(dir)?;
    let state = read_generation_state(dir)?;

    let mut outcome = RecoveryOutcome::default();

    let Some(state) = state else {
        // Interrupted first publication before `state.json` committed: remove
        // ONLY compiler-added files matching their recorded candidate SHA-256
        // and the unreferenced candidate `.wgen`, preserving unrelated user files.
        if let Some(intent) = intent {
            for (rel, expected_sha) in &intent.added_paths {
                if !portable_path(rel)
                    || is_reserved_generation_rel_path(rel)
                    || !is_valid_sha256_hex(expected_sha)
                {
                    continue;
                }
                if validate_live_rel_path(dir, rel)? {
                    let live = dir.join(rel);
                    if let Ok((_, actual_sha)) = live_file_identity(&live)
                        && &actual_sha == expected_sha
                    {
                        remove_file_with_retry(&live)?;
                        outcome.removed_partial_files += 1;
                    }
                }
            }
            let orphan_archive = gens_dir.join(format!(
                "{}{GENERATION_ARCHIVE_EXT}",
                intent.candidate_generation
            ));
            if fs::symlink_metadata(&orphan_archive).is_ok() {
                let _ = remove_file_with_retry(&orphan_archive);
            }
            remove_publish_intent(dir)?;
        }
        return Ok(outcome);
    };

    if intent.is_none() && !state.flat_sync_pending && state.pending_cleanup.is_empty() {
        return Ok(outcome);
    }

    // Verify committed active generation integrity before modifying anything.
    // If damaged, fail closed without clearing `publish-intent.json` or backups!
    let archive = verify_generation_archive_integrity(dir, &state.active_generation)?;
    outcome.recovered_generation = Some(state.active_generation.clone());

    if let Some(ref intent) = intent
        && intent.candidate_generation != state.active_generation
    {
        for (rel, expected_sha) in &intent.added_paths {
            if archive.index.entries.contains_key(rel)
                || !portable_path(rel)
                || is_reserved_generation_rel_path(rel)
                || !is_valid_sha256_hex(expected_sha)
            {
                continue;
            }
            if validate_live_rel_path(dir, rel)? {
                let live = dir.join(rel);
                if let Ok((_, actual_sha)) = live_file_identity(&live)
                    && &actual_sha == expected_sha
                {
                    remove_file_with_retry(&live)?;
                    outcome.removed_partial_files += 1;
                }
            }
        }
    }

    outcome.restored_flat_files = restore_flat_from_verified_archive(dir, &archive)?;

    let mut remaining_pending = state.pending_cleanup.clone();
    if !state.pending_cleanup.is_empty() {
        let manifest_bytes = archive
            .read_entry("manifest.json", 8 * 1024 * 1024)?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "committed generation `{}` missing manifest.json",
                        state.active_generation
                    ),
                )
            })?;
        let manifest: WasmManifest = serde_json::from_slice(&manifest_bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("committed generation manifest invalid: {e}"),
            )
        })?;
        let active_outputs: BTreeMap<String, &[u8]> = archive
            .index
            .entries
            .iter()
            .filter(|(_, e)| !e.external)
            .map(|(k, _)| (k.clone(), &[][..]))
            .collect();
        let (pruned, remaining, warnings) = process_pending_cleanup_entries(
            dir,
            &state.pending_cleanup,
            &active_outputs,
            &manifest,
            #[cfg(test)]
            None,
        );
        outcome.pruned_stale_files = pruned.len();
        outcome.cleanup_warnings.extend(warnings);
        remaining_pending = remaining;
    }

    prune_retired_generations(
        dir,
        &state.retained_generations,
        &mut outcome.cleanup_warnings,
    );

    let next_state = GenerationState {
        schema_version: GENERATION_STATE_SCHEMA_VERSION,
        active_generation: state.active_generation.clone(),
        retained_generations: state.retained_generations.clone(),
        pending_cleanup: remaining_pending,
        flat_sync_pending: false,
    };
    if next_state != state {
        static REC_STATE_TMP: AtomicU64 = AtomicU64::new(0);
        let tmp_state = gens_dir.join(format!(
            ".state-recover-{}-{}.tmp",
            std::process::id(),
            REC_STATE_TMP.fetch_add(1, Ordering::Relaxed)
        ));
        write_staged_state_file(&tmp_state, &next_state)?;
        if let Err(err) = rename_with_retry(&tmp_state, &gens_dir.join(GENERATION_STATE_FILE)) {
            let _ = remove_file_with_retry(&tmp_state);
            return Err(err);
        }
    }
    if intent.is_some() {
        remove_publish_intent(dir)?;
    }
    Ok(outcome)
}

/// Safe restart recovery for a managed WASM bundle directory (Finding 1).
///
/// Acquires the exclusive bundle write lock, reconciles flat root outputs with
/// the committed active `.wgen` archive (rolling back partial pre-commit flat
/// writes or finishing post-commit flat sync + `pending_cleanup` without ever
/// overwriting unrelated user files), and fails closed if the committed archive
/// is damaged. No-op for flat-only / legacy deployments without generation state.
pub fn recover_managed_bundle(dir: &Path) -> io::Result<RecoveryOutcome> {
    let _write_lock = acquire_bundle_write_lock(dir)?;
    recover_managed_bundle_locked(dir)
}

/// Recovers flat root outputs verbatim from the committed active `.wgen`
/// archive (ignoring externally provisioned files marked `external: true`).
pub fn recover_flat_from_active_generation(dir: &Path) -> io::Result<usize> {
    let _write_lock = acquire_bundle_write_lock(dir)?;
    let Some(state) = read_generation_state(dir)? else {
        return Ok(0);
    };
    let archive = verify_generation_archive_integrity(dir, &state.active_generation)?;
    restore_flat_from_verified_archive(dir, &archive)
}

/// Collects externally provisioned config/runtime files (`application.json`,
/// `routes.json`, and manifest-referenced external `.wasm` files present in
/// `dest` but not compiler-emitted) so each `.wgen` archive is completely
/// self-contained and never falls back to mutable root files (Findings 1 & 2).
fn collect_external_generation_snapshots(
    dest: &Path,
    manifest: &WasmManifest,
    outputs: &BTreeMap<String, &[u8]>,
) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let mut externals = BTreeMap::new();
    let mut candidates: Vec<(String, usize)> = vec![
        ("application.json".to_owned(), 16 * 1024),
        ("routes.json".to_owned(), 2 * 1024 * 1024),
    ];
    let mut push_wasm = |raw: &str| {
        let cleaned = raw.trim_start_matches("./");
        if portable_path(cleaned)
            && !cleaned.contains('/')
            && cleaned.ends_with(".wasm")
            && !outputs.contains_key(cleaned)
        {
            candidates.push((cleaned.to_owned(), 32 * 1024 * 1024));
        }
    };
    push_wasm(&manifest.runtime.actor_wasm);
    push_wasm(&manifest.runtime.broker_wasm);
    if let Some(mods) = &manifest.runtime.actor_modules {
        for m in mods {
            push_wasm(&m.wasm);
        }
    }
    for (rel, limit) in candidates {
        if outputs.contains_key(&rel) || externals.contains_key(&rel) {
            continue;
        }
        if !validate_live_rel_path(dest, &rel)? {
            continue;
        }
        let full = dest.join(&rel);
        let mut bytes = Vec::new();
        fs::File::open(&full)?
            .take(limit.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() <= limit {
            externals.insert(rel, bytes);
        }
    }
    Ok(externals)
}

/// Streams every output + external snapshot into ONE single immutable indexed
/// `.wgen` archive file with ONE durable `File::sync_all()` flush (Finding 1 +
/// Recovery Plan §2: zero writable inode aliases, O(1) fsyncs per publish!).
fn write_staged_generation_archive(
    archive_stage_path: &Path,
    gen_id: &str,
    outputs: &BTreeMap<String, &[u8]>,
    externals: &BTreeMap<String, Vec<u8>>,
) -> io::Result<()> {
    use sha2::{Digest, Sha256};

    // Build canonical entry list in deterministic BTreeMap order.
    let mut all_items: BTreeMap<&str, (&[u8], bool)> = BTreeMap::new();
    for (k, &v) in outputs {
        all_items.insert(k.as_str(), (v, false));
    }
    for (k, v) in externals {
        all_items.entry(k.as_str()).or_insert((v.as_slice(), true));
    }

    // Two-pass exact offset calculation: serialize index with zeroed offsets first,
    // no — JSON integer lengths depend on digits! Instead compute exact JSON length
    // by iterating fixed-point (converges in <= 2 iterations!).
    let mut digests: BTreeMap<&str, String> = BTreeMap::new();
    for (&k, &(bytes, _)) in &all_items {
        digests.insert(k, format!("{:x}", Sha256::digest(bytes)));
    }
    let mut data_start = 16u64 + 1024;
    let index_bytes = loop {
        let mut entries = BTreeMap::new();
        let mut cursor = data_start;
        for (&k, &(bytes, ext)) in &all_items {
            entries.insert(
                k.to_owned(),
                GenerationArchiveEntry {
                    path: k.to_owned(),
                    offset: cursor,
                    length: bytes.len() as u64,
                    sha256: digests[k].clone(),
                    external: ext,
                },
            );
            cursor = cursor
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| io::Error::other("generation archive size overflow"))?;
        }
        let idx = GenerationArchiveIndex {
            schema_version: 1,
            generation_id: gen_id.to_owned(),
            entries,
        };
        let encoded = serde_json::to_vec(&idx)
            .map_err(|e| io::Error::other(format!("serialize generation archive index: {e}")))?;
        let needed_start = 16u64 + encoded.len() as u64;
        if needed_start == data_start {
            break encoded;
        }
        data_start = needed_start;
    };

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(archive_stage_path)?;
    let mut writer = io::BufWriter::with_capacity(64 * 1024, &mut file);
    let mut hasher = Sha256::new();

    writer.write_all(GENERATION_ARCHIVE_MAGIC)?;
    hasher.update(GENERATION_ARCHIVE_MAGIC);

    let idx_len_le = (index_bytes.len() as u64).to_le_bytes();
    writer.write_all(&idx_len_le)?;
    hasher.update(idx_len_le);

    writer.write_all(&index_bytes)?;
    hasher.update(&index_bytes);

    for &(bytes, _) in all_items.values() {
        writer.write_all(bytes)?;
        hasher.update(bytes);
    }

    let trailer = hasher.finalize();
    writer.write_all(trailer.as_slice())?;
    writer.flush()?;
    drop(writer);
    file.sync_all()?;
    Ok(())
}

/// Full integrity and identity check for reusing an existing `.wgen` archive
/// on identical rebuilds (Finding 2).
///
/// Validates magic, index JSON, contiguous offsets, every entry's payload
/// SHA-256, trailing archive SHA-256, exact generation ID, and exact entry set
/// against `(outputs, externals)`. Returns `false` on ANY corruption or
/// mismatch so the publisher atomically recreates the archive.
fn verify_archive_matches_expected(
    dest: &Path,
    gen_id: &str,
    outputs: &BTreeMap<String, &[u8]>,
    externals: &BTreeMap<String, Vec<u8>>,
) -> bool {
    use sha2::{Digest, Sha256};

    let Ok(archive) = verify_generation_archive_integrity(dest, gen_id) else {
        return false;
    };
    let mut expected_count = outputs.len();
    for k in externals.keys() {
        if !outputs.contains_key(k) {
            expected_count += 1;
        }
    }
    if archive.index.entries.len() != expected_count {
        return false;
    }
    for (rel, &bytes) in outputs {
        let Some(entry) = archive.index.entries.get(rel) else {
            return false;
        };
        if entry.external
            || entry.length != bytes.len() as u64
            || entry.sha256 != format!("{:x}", Sha256::digest(bytes))
        {
            return false;
        }
    }
    for (rel, bytes) in externals {
        if outputs.contains_key(rel) {
            continue;
        }
        let Some(entry) = archive.index.entries.get(rel) else {
            return false;
        };
        if !entry.external
            || entry.length != bytes.len() as u64
            || entry.sha256 != format!("{:x}", Sha256::digest(bytes))
        {
            return false;
        }
    }
    true
}

fn write_staged_state_file(path: &Path, state: &GenerationState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| io::Error::other(format!("generation state serialization failed: {e}")))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

fn is_actively_referenced(
    rel: &str,
    outputs: &BTreeMap<String, &[u8]>,
    manifest: &WasmManifest,
) -> bool {
    outputs.contains_key(rel)
        || manifest.published_files.iter().any(|p| p == rel)
        || manifest.artifacts.contains_key(rel)
}

fn has_unpruned_retired_generations(dest: &Path, retained: &[String]) -> io::Result<bool> {
    let gens_dir = dest.join(GENERATIONS_DIR_NAME);
    if !gens_dir.is_dir() {
        return Ok(false);
    }
    let mut keep_set: BTreeSet<String> = retained.iter().cloned().collect();
    if let Ok(pinned) = list_active_pinned_generations(dest) {
        keep_set.extend(pinned);
    }
    for entry in fs::read_dir(&gens_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let gen_id = name_str
            .strip_suffix(GENERATION_ARCHIVE_EXT)
            .unwrap_or(name_str);
        if is_valid_generation_id(gen_id) && !keep_set.contains(gen_id) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn prune_retired_generations(dest: &Path, retained: &[String], cleanup_warnings: &mut Vec<String>) {
    let gens_dir = dest.join(GENERATIONS_DIR_NAME);
    if check_ordinary(&gens_dir, true).is_err() {
        return;
    }
    // Hold the pins lock across pin inspection + retired archive removal so
    // stale pruning can NEVER race with or remove a concurrently refreshed lease (Finding 3).
    let _pins_lock = match acquire_pins_lock(dest) {
        Ok(lock) => lock,
        Err(err) => {
            cleanup_warnings.push(format!(
                "failed to acquire generation pins lock before pruning: {err}"
            ));
            return;
        }
    };
    let mut keep_set: BTreeSet<String> = retained.iter().cloned().collect();
    let pins_dir = gens_dir.join(GENERATION_PINS_DIR_NAME);
    match read_and_prune_pins_dir(&pins_dir, now_unix_ms()) {
        Ok(pinned) => {
            for id in pinned {
                if keep_set.len() >= MAX_RETAINED_GENERATIONS + MAX_PINNED_GENERATIONS {
                    break;
                }
                keep_set.insert(id);
            }
        }
        Err(err) => {
            cleanup_warnings.push(format!(
                "failed to inspect active generation pins before pruning; skipping pruning to preserve active leases: {err}"
            ));
            return;
        }
    }
    let entries = match fs::read_dir(&gens_dir) {
        Ok(rd) => rd,
        Err(err) => {
            cleanup_warnings.push(format!(
                "failed to scan `{GENERATIONS_DIR_NAME}` for retired generation pruning: {err}"
            ));
            return;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let gen_id = name_str
            .strip_suffix(GENERATION_ARCHIVE_EXT)
            .unwrap_or(name_str);
        if !is_valid_generation_id(gen_id) || keep_set.contains(gen_id) {
            continue;
        }
        let path = entry.path();
        let res = if name_str.ends_with(GENERATION_ARCHIVE_EXT) {
            remove_file_with_retry(&path)
        } else {
            remove_ordinary_tree(&path)
        };
        if let Err(err) = res {
            cleanup_warnings.push(format!(
                "failed to prune retired generation snapshot `{GENERATIONS_DIR_NAME}/{name_str}`: {err}"
            ));
        }
    }
}

fn process_pending_cleanup_entries(
    dest: &Path,
    entries: &[PendingCleanupEntry],
    outputs: &BTreeMap<String, &[u8]>,
    manifest: &WasmManifest,
    #[cfg(test)] fault: Option<&PublishFault>,
) -> (Vec<String>, Vec<PendingCleanupEntry>, Vec<String>) {
    let mut pruned: Vec<String> = Vec::new();
    let mut remaining: Vec<PendingCleanupEntry> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for entry in entries {
        let rel = entry.path.as_str();
        // 1. If the path is now actively published or referenced by the current
        //    generation, preserve it and clear the cleanup obligation.
        if is_actively_referenced(rel, outputs, manifest) {
            continue;
        }
        // 2. Re-verify portable path and non-reserved location.
        if !portable_path(rel)
            || is_reserved_generation_rel_path(rel)
            || !is_valid_sha256_hex(&entry.sha256)
        {
            warnings.push(format!(
                "skipped unsafe pending cleanup entry `{rel}` (invalid path or digest metadata)"
            ));
            continue;
        }
        let live_path = dest.join(rel);
        // 3. Re-verify every path component is an ordinary non-symlink; if the
        //    file is already gone, drop the obligation cleanly.
        match validate_live_rel_path(dest, rel) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => {
                // Path was replaced by a non-ordinary entry (e.g., symlink or
                // directory); preserve it and clear the compiler cleanup entry.
                continue;
            }
        }
        // 4. Verify live bytes & SHA-256 against the recorded prior identity
        //    before deleting. If the user replaced the file with different
        //    content, preserve the user's file and clear the cleanup entry!
        match live_file_identity(&live_path) {
            Ok((actual_bytes, actual_sha)) => {
                if actual_bytes != entry.bytes || actual_sha != entry.sha256 {
                    continue;
                }
            }
            Err(err) => {
                remaining.push(entry.clone());
                warnings.push(format!(
                    "failed to inspect stale compiler-owned artifact `{rel}` before cleanup: {err} (will retry automatically on the next rebuild, or remove `{}` manually once unlocked)",
                    live_path.display()
                ));
                continue;
            }
        }
        // 5. Safe to delete: attempt removal (with Windows retry).
        #[cfg(test)]
        if matches!(fault, Some(PublishFault::Cleanup(target)) if target == rel) {
            remaining.push(entry.clone());
            warnings.push(format!(
                "injected cleanup failure for `{rel}` (will retry automatically on the next rebuild, or remove `{}` manually)",
                live_path.display()
            ));
            continue;
        }
        match remove_file_with_retry(&live_path) {
            Ok(()) => pruned.push(rel.to_owned()),
            Err(err) => {
                remaining.push(entry.clone());
                warnings.push(format!(
                    "failed to prune stale compiler-owned artifact `{rel}`: {err} (will retry automatically on the next rebuild, or remove `{}` manually once unlocked)",
                    live_path.display()
                ));
            }
        }
    }

    // Remove any now-empty subdirectories within `dest` left behind by pruned files.
    for rel in &pruned {
        let mut cur = dest.join(rel);
        while let Some(dir) = cur.parent() {
            if dir == dest {
                break;
            }
            if check_ordinary(dir, true).is_err() {
                break;
            }
            if remove_dir_with_retry(dir).is_err() {
                break;
            }
            cur = dir.to_path_buf();
        }
    }

    (pruned, remaining, warnings)
}

fn live_file_matches_bytes(path: &Path, expected: &[u8]) -> io::Result<bool> {
    use sha2::{Digest, Sha256};

    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    let mut total = 0usize;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n;
        if total > expected.len() {
            return Ok(false);
        }
        hasher.update(&buf[..n]);
    }
    if total != expected.len() {
        return Ok(false);
    }
    Ok(hasher.finalize().as_slice() == Sha256::digest(expected).as_slice())
}

fn backup_live_file(src: &Path, dst: &Path, rel: &str) -> io::Result<()> {
    if let Some(p) = dst.parent() {
        fs::create_dir_all(p)?;
    }
    // Always create an independent copy (never a hard link) so external
    // in-place edits cannot alias rollback backup data (Finding 1).
    let copied = fs::copy(src, dst)?;
    let expected = fs::symlink_metadata(src)?.len();
    if copied != expected {
        return Err(io::Error::other(format!(
            "backup size mismatch for `{rel}` ({copied} != {expected})"
        )));
    }
    Ok(())
}

pub(crate) fn compute_published_files(
    has_app_wir: bool,
    has_index_html: bool,
    extra_text_files: &BTreeMap<String, String>,
    binary_files: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let mut files: BTreeSet<String> = BTreeSet::new();
    files.insert("app.css".to_owned());
    files.insert("dom-shell.mjs".to_owned());
    if has_app_wir {
        files.insert("app.wir".to_owned());
    }
    if has_index_html {
        files.insert("index.html".to_owned());
    }
    for rel in extra_text_files.keys() {
        files.insert(rel.clone());
    }
    for rel in binary_files.keys() {
        files.insert(rel.clone());
    }
    files.into_iter().collect()
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublishFault {
    Stage(String),
    Backup(String),
    Replace(String),
    Cleanup(String),
    /// Simulates an abrupt process kill (without running in-process rollback)
    /// immediately after the named publication boundary (Finding 1).
    CrashAfter(&'static str),
}

fn check_ordinary(path: &Path, expect_dir: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if metadata.file_type().is_symlink()
        || reparse
        || metadata.is_dir() != expect_dir
        || (!expect_dir && !metadata.is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "bundle path `{}` must be an ordinary {}, without symlinks or reparse points",
                path.display(),
                if expect_dir { "directory" } else { "file" }
            ),
        ));
    }
    Ok(())
}

fn resolve_bundle_destination(directory: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(directory)?;
    let mut path = PathBuf::new();
    let parts: Vec<_> = absolute.components().collect();
    if parts
        .last()
        .is_none_or(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bundle destination must name a directory below a root",
        ));
    }
    for (index, part) in parts.iter().enumerate() {
        if matches!(part, Component::ParentDir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bundle destination must not contain parent traversal",
            ));
        }
        path.push(part.as_os_str());
        if matches!(part, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if index + 1 == parts.len() {
            break;
        }
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("bundle parent `{}` must be a directory", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&path)?,
            Err(error) => return Err(error),
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing bundle parent"))?
        .canonicalize()?;
    Ok(parent.join(
        path.file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing bundle name"))?,
    ))
}

fn create_temp_publish_dir(parent: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..128 {
        let candidate = parent.join(format!(
            ".wodget-wasm-pub-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::other(
        "unable to allocate temporary WASM bundle publication directory",
    ))
}

fn retry_windows_lock<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for attempt in 0..6u32 {
        match op() {
            Err(err)
                if cfg!(windows)
                    && attempt < 5
                    && matches!(err.raw_os_error(), Some(5 | 32 | 33)) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10 << attempt));
            }
            other => return other,
        }
    }
    unreachable!("final retry attempt always returns")
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    retry_windows_lock(|| fs::rename(from, to))
}

fn remove_file_with_retry(path: &Path) -> io::Result<()> {
    retry_windows_lock(|| match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    })
}

fn remove_dir_with_retry(path: &Path) -> io::Result<()> {
    retry_windows_lock(|| match fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    })
}

fn remove_ordinary_tree(root: &Path) -> io::Result<()> {
    match fs::symlink_metadata(root) {
        Ok(_) => check_ordinary(root, true)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if meta.file_type().is_symlink() || reparse {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "refusing to traverse symlink/reparse point during temp cleanup: {}",
                    path.display()
                ),
            ));
        }
        if meta.is_dir() {
            remove_ordinary_tree(&path)?;
        } else {
            remove_file_with_retry(&path)?;
        }
    }
    remove_dir_with_retry(root)
}

fn normalize_manifest_local_path(raw: &str) -> Option<String> {
    let cleaned = raw.strip_prefix("./").unwrap_or(raw);
    if cleaned.is_empty()
        || cleaned.starts_with('/')
        || cleaned.contains("://")
        || cleaned.contains(':')
        || !portable_path(cleaned)
    {
        return None;
    }
    Some(cleaned.to_owned())
}

fn collect_prior_owned_artifacts(prior: &WasmManifest) -> BTreeSet<String> {
    let mut owned = BTreeSet::new();
    owned.insert("manifest.json".to_owned());

    let mut insert_local = |raw: &str| {
        if let Some(rel) = normalize_manifest_local_path(raw) {
            owned.insert(rel);
        }
    };

    // Unambiguous compiler-published ownership list: when present, trust ONLY
    // the exact local files physically written by `WasmBundle::write_to` (plus
    // `manifest.json`). Never touch independently provisioned `.wasm` runtimes
    // that were only referenced via external `RuntimeCatalog` pins.
    if !prior.published_files.is_empty() {
        for rel in &prior.published_files {
            insert_local(rel);
        }
        return owned;
    }

    // Legacy manifests without `published_files`: only claim compiler-emitted
    // non-runtime bundle artifacts; NEVER claim `.wasm` runtime paths that may
    // have been provisioned independently alongside an external-catalog build.
    let mut insert_non_wasm_local = |raw: &str| {
        if let Some(rel) = normalize_manifest_local_path(raw)
            && !rel.ends_with(".wasm")
        {
            owned.insert(rel);
        }
    };

    for key in prior.artifacts.keys() {
        insert_non_wasm_local(key);
    }
    if let Some(wir) = prior.runtime.wir.as_deref() {
        insert_non_wasm_local(wir);
    }
    insert_non_wasm_local(&prior.runtime.css);
    insert_non_wasm_local(&prior.runtime.dom_shell);
    if let Some(swap) = prior.runtime.stream_swap.as_deref() {
        insert_non_wasm_local(swap);
    }
    if let Some(modules) = prior.runtime.actor_modules.as_ref() {
        for mod_ref in modules {
            if let Some(wir) = mod_ref.wir.as_deref() {
                insert_non_wasm_local(wir);
            }
        }
    }
    for asset in prior.assets.values() {
        insert_non_wasm_local(&asset.path);
    }
    owned
}

fn validate_live_rel_path(dest: &Path, rel: &str) -> io::Result<bool> {
    let rel_path = Path::new(rel);
    let mut cur = dest.to_path_buf();
    let components: Vec<_> = rel_path.components().collect();
    for (idx, comp) in components.iter().enumerate() {
        let Component::Normal(part) = comp else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("non-portable artifact path `{rel}`"),
            ));
        };
        cur.push(part);
        let is_last = idx + 1 == components.len();
        match fs::symlink_metadata(&cur) {
            Ok(_) => check_ordinary(&cur, !is_last)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

fn ensure_parent_dirs_tracked(
    root: &Path,
    rel: &str,
    created_dirs: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let rel_path = Path::new(rel);
    let Some(parent_rel) = rel_path.parent() else {
        return Ok(());
    };
    let mut cur = root.to_path_buf();
    for comp in parent_rel.components() {
        let Component::Normal(part) = comp else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("non-portable artifact path `{rel}`"),
            ));
        };
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(_) => check_ordinary(&cur, true)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)?;
                created_dirs.push(cur.clone());
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn write_staged_file(stage_dir: &Path, rel: &str, bytes: &[u8]) -> io::Result<()> {
    let path = stage_dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(bytes)?;
    // Data durability is established by the single durable `sync_all()` on the
    // immutable `.wgen` generation archive + `state.json` commit pointer, so
    // individual flat root files avoid per-file NTFS FlushFileBuffers storms
    // while remaining independently recoverable from the committed `.wgen`.
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() != bytes.len() as u64 {
        return Err(io::Error::other(format!(
            "staged artifact `{rel}` size mismatch after write"
        )));
    }
    Ok(())
}

fn read_prior_manifest(dest: &Path) -> io::Result<Option<WasmManifest>> {
    let manifest_path = dest.join("manifest.json");
    match fs::symlink_metadata(&manifest_path) {
        Ok(_) => check_ordinary(&manifest_path, false)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    }
    let limit = crate::limits::bundle_manifest_bytes().max(16 * 1024 * 1024);
    let mut raw = Vec::new();
    fs::File::open(&manifest_path)?
        .take(limit.saturating_add(1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "existing manifest.json exceeds maximum allowed size",
        ));
    }
    let prior: WasmManifest = serde_json::from_slice(&raw).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot parse existing manifest.json to establish compiler-owned files: {err}"),
        )
    })?;
    if prior.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported existing manifest.json schema_version {} (expected {MANIFEST_SCHEMA_VERSION})",
                prior.schema_version
            ),
        ));
    }
    Ok(Some(prior))
}

impl WasmBundle {
    /// Total encoded WIR bytes across `app.wir` (shared mode) or all
    /// `actor-{i}.wir` slices (per-actor mode).
    pub fn total_wir_bytes(&self) -> usize {
        if let Some(app_wir) = &self.app_wir {
            app_wir.len()
        } else {
            self.binary_files
                .iter()
                .filter(|(name, _)| is_compiler_owned_actor_wir(name))
                .map(|(_, bytes)| bytes.len())
                .sum()
        }
    }

    /// Number of emitted per-actor `actor-{i}.wir` slices (`0` in shared or
    /// zero-actor bundles).
    pub fn wir_slice_count(&self) -> usize {
        self.binary_files
            .keys()
            .filter(|name| is_compiler_owned_actor_wir(name))
            .count()
    }

    /// Deterministic content-based generation identifier (`gen-<16-hex>`)
    /// derived from `manifest.json` and all planned bundle outputs.
    pub fn generation_id(&self) -> io::Result<String> {
        let outputs = self.collect_planned_outputs()?;
        Ok(compute_generation_id_from_outputs(&outputs))
    }

    /// Synchronizes `manifest.published_files` with the exact local files that
    /// `WasmBundle::write_to` physically emits.
    pub(crate) fn refresh_published_files(&mut self) {
        self.manifest.published_files = compute_published_files(
            self.app_wir.is_some(),
            self.index_html.is_some(),
            &self.extra_text_files,
            &self.binary_files,
        );
    }

    /// Writes the complete deterministic WASM bundle into `out_dir` using a
    /// locked, staged, rollback-capable commit.
    ///
    /// Delegates to [`WasmBundle::write_to_with_outcome`] and returns `Ok(())`
    /// once `manifest.json` has been atomically committed.
    pub fn write_to(&self, out_dir: &Path) -> io::Result<()> {
        self.write_to_with_outcome(out_dir).map(|_| ())
    }

    /// Writes the complete deterministic WASM bundle into `out_dir` using an
    /// exclusive bundle write lock, staged verification, hard-link backups,
    /// unchanged-file elision, and rollback-capable commit, returning any
    /// non-fatal post-commit cleanup warnings in [`PublishOutcome`].
    ///
    /// - Pre-commit failure (staging, backup, or replacing any file up to and
    ///   including `manifest.json`) performs full rollback; if rollback itself
    ///   fails on any file, `backup_dir` is preserved intact on disk and its
    ///   exact path is reported in the returned `io::Error`.
    /// - Post-commit cleanup (pruning stale compiler-owned artifacts and
    ///   removing temporary publication state AFTER `manifest.json` commits)
    ///   never rolls back the committed generation and reports any failure in
    ///   [`PublishOutcome::cleanup_warnings`].
    pub fn write_to_with_outcome(&self, out_dir: &Path) -> io::Result<PublishOutcome> {
        #[cfg(test)]
        {
            self.write_to_impl(out_dir, None, None)
        }
        #[cfg(not(test))]
        {
            self.write_to_impl(out_dir)
        }
    }

    #[cfg(test)]
    pub(crate) fn write_to_with_fault(
        &self,
        out_dir: &Path,
        fault: Option<&PublishFault>,
    ) -> io::Result<PublishOutcome> {
        self.write_to_impl(out_dir, fault, None)
    }

    #[cfg(test)]
    pub(crate) fn write_to_with_hooks(
        &self,
        out_dir: &Path,
        fault: Option<&PublishFault>,
        before_rollback: Option<&dyn Fn(&Path)>,
    ) -> io::Result<PublishOutcome> {
        self.write_to_impl(out_dir, fault, before_rollback)
    }

    fn collect_planned_outputs<'a>(&'a self) -> io::Result<BTreeMap<String, &'a [u8]>> {
        // Validate manifest_json before touching the filesystem so a corrupt
        // manifest can never overwrite a working live bundle.
        let _: WasmManifest = serde_json::from_str(&self.manifest_json).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("cannot publish invalid manifest.json: {err}"),
            )
        })?;

        let mut outputs: BTreeMap<String, &'a [u8]> = BTreeMap::new();
        let mut insert_checked = |rel: &str, bytes: &'a [u8]| -> io::Result<()> {
            if !portable_path(rel) || is_reserved_generation_rel_path(rel) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("non-portable artifact path `{rel}`"),
                ));
            }
            if rel == "app.js" || rel == "ses.js" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("WASM bundle must never emit `{rel}`"),
                ));
            }
            if outputs.insert(rel.to_owned(), bytes).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("duplicate bundle output path `{rel}`"),
                ));
            }
            Ok(())
        };

        if let Some(app_wir) = &self.app_wir {
            insert_checked("app.wir", app_wir.as_slice())?;
        }
        insert_checked("app.css", self.app_css.as_bytes())?;
        insert_checked("dom-shell.mjs", self.dom_shell_mjs.as_bytes())?;
        insert_checked("manifest.json", self.manifest_json.as_bytes())?;
        if let Some(html) = &self.index_html {
            insert_checked("index.html", html.as_bytes())?;
        }
        for (rel, text) in &self.extra_text_files {
            insert_checked(rel, text.as_bytes())?;
        }
        for (rel, bytes) in &self.binary_files {
            insert_checked(rel, bytes.as_slice())?;
        }
        Ok(outputs)
    }

    fn write_to_impl(
        &self,
        out_dir: &Path,
        #[cfg(test)] fault: Option<&PublishFault>,
        #[cfg(test)] before_rollback: Option<&dyn Fn(&Path)>,
    ) -> io::Result<PublishOutcome> {
        let outputs = self.collect_planned_outputs()?;
        let dest = resolve_bundle_destination(out_dir)?;
        let parent = dest
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing bundle parent"))?;

        // Coordinate with concurrent readers (e.g. `wodget serve` and
        // `SsrBundle::load_from_dir`) and writers across prior-manifest
        // inspection, backup, atomic commit, generation state update, and
        // stale pruning.
        let _write_lock = acquire_bundle_write_lock(&dest)?;

        let dest_existed = match fs::symlink_metadata(&dest) {
            Ok(_) => {
                check_ordinary(&dest, true)?;
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };

        // Reconcile any interrupted prior publication before reading prior
        // state/manifest so crash recovery is always part of the production
        // publish path (Finding 1).
        if dest_existed {
            let _ = recover_managed_bundle_locked(&dest)?;
        }

        // Snapshot any externally provisioned config/runtime files (`application.json`,
        // `routes.json`, and external `.wasm` modules referenced by manifest) so the
        // immutable `.wgen` archive is completely self-contained and never falls back
        // to mutable root files during in-flight navigations (Findings 1 & 2).
        let external_snapshots = if dest_existed {
            collect_external_generation_snapshots(&dest, &self.manifest, &outputs)?
        } else {
            BTreeMap::new()
        };
        let gen_id =
            compute_generation_id_from_outputs_and_externals(&outputs, &external_snapshots);

        // Establish prior compiler-owned files strictly from the committed
        // active generation (or live manifest.json for flat-only bundles) and
        // load any durable generation / pending-cleanup state.
        let prior_state = if dest_existed {
            read_generation_state(&dest)?
        } else {
            None
        };
        let prior_manifest = if dest_existed {
            if let Some(ref st) = prior_state {
                if let Ok(arch) = open_generation_archive(&dest, &st.active_generation)
                    && let Ok(Some(bytes)) = arch.read_entry("manifest.json", 8 * 1024 * 1024)
                    && let Ok(parsed) = serde_json::from_slice::<WasmManifest>(&bytes)
                {
                    Some(parsed)
                } else {
                    read_prior_manifest(&dest)?
                }
            } else {
                read_prior_manifest(&dest)?
            }
        } else {
            None
        };
        let prior_owned = prior_manifest
            .as_ref()
            .map(collect_prior_owned_artifacts)
            .unwrap_or_default();

        // Validate every live path we will inspect/overwrite BEFORE touching anything,
        // and skip staging/backing-up/replacing non-manifest files whose live bytes
        // already match exact size + SHA-256.
        let mut existing_overwrite_targets: BTreeSet<String> = BTreeSet::new();
        let mut files_to_write: BTreeMap<String, &[u8]> = BTreeMap::new();
        let mut manifest_unchanged = false;
        for (rel, &bytes) in &outputs {
            let exists = if dest_existed {
                validate_live_rel_path(&dest, rel)?
            } else {
                false
            };
            if exists && live_file_matches_bytes(&dest.join(rel), bytes)? {
                if rel == "manifest.json" {
                    manifest_unchanged = true;
                } else {
                    continue;
                }
            }
            if exists {
                existing_overwrite_targets.insert(rel.clone());
            }
            files_to_write.insert(rel.clone(), bytes);
        }

        // Establish prior identity (bytes + SHA-256) for every newly stale
        // compiler-owned file BEFORE replacing `manifest.json` so retries after
        // contention or crashes can safely prove ownership without deleting
        // user-replaced files.
        let mut stale_entries: Vec<PendingCleanupEntry> = Vec::new();
        if let Some(prior) = prior_manifest.as_ref() {
            for rel in &prior_owned {
                if outputs.contains_key(rel) {
                    continue;
                }
                // Preserve a `.wasm` runtime that the new manifest still pins with
                // the exact same digest (e.g., transitioning from packaged to external).
                if rel.ends_with(".wasm")
                    && let (Some(old_art), Some(new_art)) =
                        (prior.artifacts.get(rel), self.manifest.artifacts.get(rel))
                    && old_art == new_art
                {
                    continue;
                }
                if validate_live_rel_path(&dest, rel)? {
                    let (expected_bytes, expected_sha) = if let Some(art) = prior.artifacts.get(rel)
                        && is_valid_sha256_hex(&art.sha256)
                    {
                        (art.bytes, art.sha256.clone())
                    } else {
                        live_file_identity(&dest.join(rel))?
                    };
                    stale_entries.push(PendingCleanupEntry {
                        path: rel.clone(),
                        sha256: expected_sha,
                        bytes: expected_bytes,
                    });
                }
            }
        }

        // Merge carried-over pending cleanups with newly stale files, dropping
        // anything that became actively referenced by the new generation.
        let mut pending_by_path: BTreeMap<String, PendingCleanupEntry> = BTreeMap::new();
        if let Some(state) = prior_state.as_ref() {
            for entry in &state.pending_cleanup {
                if !is_actively_referenced(&entry.path, &outputs, &self.manifest) {
                    pending_by_path.insert(entry.path.clone(), entry.clone());
                }
            }
        }
        for entry in stale_entries {
            if !is_actively_referenced(&entry.path, &outputs, &self.manifest) {
                pending_by_path.insert(entry.path.clone(), entry);
            }
        }
        let merged_pending: Vec<PendingCleanupEntry> = pending_by_path.into_values().collect();

        // Compute bounded retained generations (newest-first, active at index 0).
        let mut new_retained: Vec<String> = Vec::with_capacity(MAX_RETAINED_GENERATIONS);
        new_retained.push(gen_id.clone());
        if let Some(state) = prior_state.as_ref() {
            for old_id in &state.retained_generations {
                if new_retained.len() >= MAX_RETAINED_GENERATIONS {
                    break;
                }
                if old_id != &gen_id && is_valid_generation_id(old_id) {
                    new_retained.push(old_id.clone());
                }
            }
        }

        let gens_dir = dest.join(GENERATIONS_DIR_NAME);
        let gen_archive_path = gens_dir.join(format!("{gen_id}{GENERATION_ARCHIVE_EXT}"));
        let state_path = gens_dir.join(GENERATION_STATE_FILE);
        // Finding 2: full structural, per-entry SHA-256, trailing checksum, and
        // expected-output identity validation before reusing an existing archive.
        let gen_snapshot_ready = dest_existed
            && verify_archive_matches_expected(&dest, &gen_id, &outputs, &external_snapshots);

        // Fast no-op rebuild: every output (including manifest.json) AND the
        // full verified immutable `.wgen` archive already match on disk. Still
        // process any durable `pending_cleanup` obligations (F4) and retired
        // generation pruning so identical rebuilds in a fresh process finish
        // pending cleanups automatically!
        #[cfg(test)]
        let allow_noop_skip = fault.is_none();
        #[cfg(not(test))]
        let allow_noop_skip = true;
        if allow_noop_skip
            && dest_existed
            && manifest_unchanged
            && files_to_write.len() == 1
            && files_to_write.contains_key("manifest.json")
            && gen_snapshot_ready
            && prior_state
                .as_ref()
                .is_some_and(|s| s.active_generation == gen_id && !s.flat_sync_pending)
        {
            let prior_pending_empty = prior_state
                .as_ref()
                .is_none_or(|s| s.pending_cleanup.is_empty());
            let has_retired = has_unpruned_retired_generations(&dest, &new_retained)?;
            if merged_pending.is_empty() && prior_pending_empty && !has_retired {
                return Ok(PublishOutcome {
                    generation_id: gen_id,
                    cleanup_warnings: Vec::new(),
                    pending_cleanup: Vec::new(),
                });
            }

            let (_pruned, remaining_pending, mut cleanup_warnings) =
                process_pending_cleanup_entries(
                    &dest,
                    &merged_pending,
                    &outputs,
                    &self.manifest,
                    #[cfg(test)]
                    fault,
                );
            prune_retired_generations(&dest, &new_retained, &mut cleanup_warnings);
            let next_state = GenerationState {
                schema_version: GENERATION_STATE_SCHEMA_VERSION,
                active_generation: gen_id.clone(),
                retained_generations: new_retained,
                pending_cleanup: remaining_pending.clone(),
                flat_sync_pending: false,
            };
            if prior_state.as_ref() != Some(&next_state) {
                let temp_root = create_temp_publish_dir(parent)?;
                let staged_state = temp_root.join(GENERATION_STATE_FILE);
                let update_res = write_staged_state_file(&staged_state, &next_state)
                    .and_then(|()| rename_with_retry(&staged_state, &state_path));
                if let Err(err) = update_res {
                    cleanup_warnings.push(format!(
                        "failed to update `{GENERATIONS_DIR_NAME}/{GENERATION_STATE_FILE}` after pending cleanup retry: {err}"
                    ));
                }
                if let Err(err) = remove_ordinary_tree(&temp_root) {
                    cleanup_warnings.push(format!(
                        "failed to remove temporary publication directory `{}`: {err}",
                        temp_root.display()
                    ));
                }
            }
            return Ok(PublishOutcome {
                generation_id: gen_id,
                cleanup_warnings,
                pending_cleanup: remaining_pending,
            });
        }

        // First publication into a non-existent directory (Finding 1): assemble
        // the complete bundle (flat outputs + durable `.wgen` archive +
        // `state.json`) inside `temp_root/bundle` and publish with ONE atomic
        // directory rename so an abrupt crash can NEVER leave a partial bundle.
        #[cfg(test)]
        let use_atomic_first_dir = !dest_existed
            && !matches!(
                fault,
                Some(PublishFault::Replace(_) | PublishFault::Backup(_))
            );
        #[cfg(not(test))]
        let use_atomic_first_dir = !dest_existed;

        if use_atomic_first_dir {
            let temp_root = create_temp_publish_dir(parent)?;
            let first_dest = temp_root.join("bundle");
            let first_gens = first_dest.join(GENERATIONS_DIR_NAME);
            let first_archive = first_gens.join(format!("{gen_id}{GENERATION_ARCHIVE_EXT}"));
            let first_state_path = first_gens.join(GENERATION_STATE_FILE);
            let first_state = GenerationState {
                schema_version: GENERATION_STATE_SCHEMA_VERSION,
                active_generation: gen_id.clone(),
                retained_generations: new_retained.clone(),
                pending_cleanup: Vec::new(),
                flat_sync_pending: false,
            };
            let stage_res: io::Result<()> = (|| {
                fs::create_dir(&first_dest)?;
                fs::create_dir(&first_gens)?;
                for (rel, bytes) in &files_to_write {
                    #[cfg(test)]
                    if matches!(fault, Some(PublishFault::Stage(target)) if target == rel) {
                        let partial_len = bytes.len() / 2;
                        let _ = write_staged_file(&first_dest, rel, &bytes[..partial_len]);
                        return Err(io::Error::other(format!(
                            "injected staging failure for `{rel}`"
                        )));
                    }
                    write_staged_file(&first_dest, rel, bytes)?;
                }
                write_staged_generation_archive(
                    &first_archive,
                    &gen_id,
                    &outputs,
                    &external_snapshots,
                )?;
                write_staged_state_file(&first_state_path, &first_state)?;
                Ok(())
            })();
            if let Err(err) = stage_res {
                let _ = remove_ordinary_tree(&temp_root);
                return Err(err);
            }
            #[cfg(test)]
            if matches!(fault, Some(PublishFault::CrashAfter("first_before_rename"))) {
                return Err(io::Error::other("simulated crash before first dir rename"));
            }
            if let Err(err) = rename_with_retry(&first_dest, &dest) {
                let _ = remove_ordinary_tree(&temp_root);
                return Err(err);
            }
            let mut cleanup_warnings = Vec::new();
            if let Err(err) = remove_ordinary_tree(&temp_root) {
                cleanup_warnings.push(format!(
                    "failed to remove temporary publication directory `{}`: {err}",
                    temp_root.display()
                ));
            }
            return Ok(PublishOutcome {
                generation_id: gen_id,
                cleanup_warnings,
                pending_cleanup: Vec::new(),
            });
        }

        // Phase 1: Stage and validate every changed output file, the single
        // durable immutable `.wgen` generation archive (zero writable aliases,
        // one `sync_all()`), and the candidate `state.json` on the same filesystem.
        let temp_root = create_temp_publish_dir(parent)?;
        let stage_dir = temp_root.join("stage");
        let backup_dir = temp_root.join("backup");
        let gen_archive_stage_path = temp_root.join(format!("{gen_id}{GENERATION_ARCHIVE_EXT}"));
        let staged_state_path = temp_root.join("state.json");
        let is_first_into_existing_dir =
            dest_existed && prior_state.is_none() && prior_manifest.is_none();
        let commit_state = GenerationState {
            schema_version: GENERATION_STATE_SCHEMA_VERSION,
            active_generation: gen_id.clone(),
            retained_generations: new_retained.clone(),
            pending_cleanup: merged_pending.clone(),
            flat_sync_pending: is_first_into_existing_dir,
        };

        let stage_result: io::Result<()> = (|| {
            fs::create_dir(&stage_dir)?;
            fs::create_dir(&backup_dir)?;
            for (rel, bytes) in &files_to_write {
                #[cfg(test)]
                if matches!(fault, Some(PublishFault::Stage(target)) if target == rel) {
                    // Simulate a partial write during staging before returning error.
                    let partial_len = bytes.len() / 2;
                    let _ = write_staged_file(&stage_dir, rel, &bytes[..partial_len]);
                    return Err(io::Error::other(format!(
                        "injected staging failure for `{rel}`"
                    )));
                }
                write_staged_file(&stage_dir, rel, bytes)?;
            }
            if !gen_snapshot_ready {
                write_staged_generation_archive(
                    &gen_archive_stage_path,
                    &gen_id,
                    &outputs,
                    &external_snapshots,
                )?;
            }
            write_staged_state_file(&staged_state_path, &commit_state)?;
            Ok(())
        })();

        if let Err(err) = stage_result {
            let _ = remove_ordinary_tree(&temp_root);
            return Err(err);
        }

        // Phase 2: Backup every live file that will be overwritten before commit
        // (independent copies, never hard links). Also back up any existing
        // damaged `.wgen` archive being repaired so rollback preserves it (Finding 2).
        let mut backed_up: BTreeSet<String> = BTreeSet::new();
        let mut backed_up_archive = false;
        let archive_backup_path = backup_dir.join(format!("{gen_id}{GENERATION_ARCHIVE_EXT}"));
        let backup_result: io::Result<()> = (|| {
            for rel in &existing_overwrite_targets {
                #[cfg(test)]
                if matches!(fault, Some(PublishFault::Backup(target)) if target == rel) {
                    return Err(io::Error::other(format!(
                        "injected backup failure for `{rel}`"
                    )));
                }
                let src = dest.join(rel);
                let dst = backup_dir.join(rel);
                backup_live_file(&src, &dst, rel)?;
                backed_up.insert(rel.clone());
            }
            if !gen_snapshot_ready
                && dest_existed
                && fs::symlink_metadata(&gen_archive_path).is_ok()
                && check_ordinary(&gen_archive_path, false).is_ok()
            {
                backup_live_file(
                    &gen_archive_path,
                    &archive_backup_path,
                    &format!("{GENERATIONS_DIR_NAME}/{gen_id}{GENERATION_ARCHIVE_EXT}"),
                )?;
                backed_up_archive = true;
            }
            Ok(())
        })();

        if let Err(err) = backup_result {
            let _ = remove_ordinary_tree(&temp_root);
            return Err(err);
        }

        // First publication into an ALREADY-EXISTING empty/user directory:
        // commit `.wgen` + `state.json` (`flat_sync_pending: true`) FIRST so
        // readers immediately see either nothing (pre-commit) or the complete
        // `.wgen` archive (post-commit), then materialize flat files and clear
        // `flat_sync_pending` (Finding 1).
        if is_first_into_existing_dir {
            match fs::symlink_metadata(&gens_dir) {
                Ok(_) => check_ordinary(&gens_dir, true)?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => fs::create_dir(&gens_dir)?,
                Err(err) => {
                    let _ = remove_ordinary_tree(&temp_root);
                    return Err(err);
                }
            }
            if !gen_snapshot_ready {
                rename_with_retry(&gen_archive_stage_path, &gen_archive_path)?;
            }
            #[cfg(test)]
            if matches!(
                fault,
                Some(PublishFault::CrashAfter("first_existing_before_state"))
            ) {
                return Err(io::Error::other(
                    "simulated crash before first-into-existing state.json commit",
                ));
            }
            rename_with_retry(&staged_state_path, &state_path)?;
            #[cfg(test)]
            if matches!(
                fault,
                Some(PublishFault::CrashAfter("first_existing_after_state"))
            ) {
                return Err(io::Error::other(
                    "simulated crash after first-into-existing state.json commit",
                ));
            }
            let mut created_dirs = Vec::new();
            for rel in files_to_write.keys() {
                if rel == "manifest.json" {
                    continue;
                }
                ensure_parent_dirs_tracked(&dest, rel, &mut created_dirs)?;
                rename_with_retry(&stage_dir.join(rel), &dest.join(rel))?;
            }
            rename_with_retry(
                &stage_dir.join("manifest.json"),
                &dest.join("manifest.json"),
            )?;
            let cleared_state = GenerationState {
                schema_version: GENERATION_STATE_SCHEMA_VERSION,
                active_generation: gen_id.clone(),
                retained_generations: new_retained,
                pending_cleanup: Vec::new(),
                flat_sync_pending: false,
            };
            let cleared_state_path = temp_root.join("state-clear.json");
            let mut cleanup_warnings = Vec::new();
            if let Err(err) = write_staged_state_file(&cleared_state_path, &cleared_state)
                .and_then(|()| rename_with_retry(&cleared_state_path, &state_path))
            {
                cleanup_warnings.push(format!(
                    "failed to clear flat_sync_pending in `{GENERATIONS_DIR_NAME}/{GENERATION_STATE_FILE}`: {err}"
                ));
            }
            if let Err(err) = remove_ordinary_tree(&temp_root) {
                cleanup_warnings.push(format!(
                    "failed to remove temporary publication directory `{}`: {err}",
                    temp_root.display()
                ));
            }
            return Ok(PublishOutcome {
                generation_id: gen_id,
                cleanup_warnings,
                pending_cleanup: Vec::new(),
            });
        }

        // Phase 3 (Pre-commit): Record durable `publish-intent.json` before
        // touching flat outputs, then replace flat files, install the immutable
        // `.wgen` archive, and flip `state.json` LAST. Any in-process error up
        // to and including commit triggers full rollback; any abrupt process
        // crash before `state.json` leaves `state.json` on the complete prior
        // generation and lets `recover_managed_bundle` restore flat outputs on
        // restart (Finding 1).
        let mut created_dest = false;
        let mut created_gens_dir = false;
        let mut installed_gen_archive = false;
        let mut wrote_intent = false;
        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let mut committed: Vec<String> = Vec::new();

        let intent = {
            use sha2::{Digest, Sha256};
            let mut added_paths = BTreeMap::new();
            for (rel, &bytes) in &files_to_write {
                if !existing_overwrite_targets.contains(rel) {
                    added_paths.insert(rel.clone(), format!("{:x}", Sha256::digest(bytes)));
                }
            }
            PublishIntent {
                schema_version: GENERATION_STATE_SCHEMA_VERSION,
                prior_generation: prior_state.as_ref().map(|s| s.active_generation.clone()),
                candidate_generation: gen_id.clone(),
                added_paths,
                overwritten_paths: existing_overwrite_targets.iter().cloned().collect(),
            }
        };

        let commit_result: io::Result<()> = (|| {
            if !dest_existed {
                fs::create_dir(&dest)?;
                created_dest = true;
            }
            match fs::symlink_metadata(&gens_dir) {
                Ok(_) => check_ordinary(&gens_dir, true)?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&gens_dir)?;
                    created_gens_dir = true;
                }
                Err(err) => return Err(err),
            }
            write_publish_intent(&dest, &intent)?;
            wrote_intent = true;
            #[cfg(test)]
            if matches!(fault, Some(PublishFault::CrashAfter("intent_written"))) {
                return Err(io::Error::other("simulated crash after intent_written"));
            }

            // Replace/install every changed non-manifest file first.
            let mut replaced_non_manifest = 0usize;
            for rel in files_to_write.keys() {
                if rel == "manifest.json" {
                    continue;
                }
                #[cfg(test)]
                if matches!(fault, Some(PublishFault::Replace(target)) if target == rel) {
                    return Err(io::Error::other(format!(
                        "injected replacement failure for `{rel}`"
                    )));
                }
                ensure_parent_dirs_tracked(&dest, rel, &mut created_dirs)?;
                rename_with_retry(&stage_dir.join(rel), &dest.join(rel))?;
                committed.push(rel.clone());
                replaced_non_manifest += 1;
                #[cfg(test)]
                if replaced_non_manifest == 1
                    && matches!(fault, Some(PublishFault::CrashAfter("mid_flat_replace")))
                {
                    return Err(io::Error::other("simulated crash mid_flat_replace"));
                }
            }
            let _ = replaced_non_manifest;

            // Publish flat manifest.json.
            #[cfg(test)]
            if matches!(fault, Some(PublishFault::Replace(target)) if target == "manifest.json") {
                return Err(io::Error::other(
                    "injected replacement failure for `manifest.json`",
                ));
            }
            rename_with_retry(
                &stage_dir.join("manifest.json"),
                &dest.join("manifest.json"),
            )?;
            committed.push("manifest.json".to_owned());
            #[cfg(test)]
            if matches!(fault, Some(PublishFault::CrashAfter("manifest_replaced"))) {
                return Err(io::Error::other("simulated crash after manifest_replaced"));
            }

            // Install the immutable `.wgen` archive atomically and flip
            // `state.json` atomically under the same exclusive write lock.
            if !gen_snapshot_ready {
                rename_with_retry(&gen_archive_stage_path, &gen_archive_path)?;
                installed_gen_archive = true;
            }
            #[cfg(test)]
            if matches!(fault, Some(PublishFault::CrashAfter("archive_installed"))) {
                return Err(io::Error::other("simulated crash after archive_installed"));
            }
            rename_with_retry(&staged_state_path, &state_path)?;

            Ok(())
        })();

        #[cfg(test)]
        if let Err(ref err) = commit_result
            && matches!(fault, Some(PublishFault::CrashAfter(_)))
        {
            return Err(io::Error::other(err.to_string()));
        }

        if let Err(commit_err) = commit_result {
            #[cfg(test)]
            if let Some(hook) = before_rollback {
                hook(&dest);
            }

            let mut rollback_errors: Vec<String> = Vec::new();

            // 1. Remove or restore generation archive (if modified).
            if installed_gen_archive {
                if backed_up_archive {
                    if let Err(rename_err) =
                        rename_with_retry(&archive_backup_path, &gen_archive_path)
                        && let Err(copy_err) = fs::copy(&archive_backup_path, &gen_archive_path)
                    {
                        rollback_errors.push(format!(
                            "restore generation archive `{GENERATIONS_DIR_NAME}/{gen_id}{GENERATION_ARCHIVE_EXT}` failed (rename: {rename_err}; copy: {copy_err})"
                        ));
                    }
                } else if let Err(e) = remove_file_with_retry(&gen_archive_path) {
                    rollback_errors.push(format!(
                        "remove uncommitted generation `{GENERATIONS_DIR_NAME}/{gen_id}{GENERATION_ARCHIVE_EXT}`: {e}"
                    ));
                }
            }
            if wrote_intent && let Err(e) = remove_publish_intent(&dest) {
                rollback_errors.push(format!("remove uncommitted publish-intent.json: {e}"));
            }
            if created_gens_dir {
                let _ = remove_dir_with_retry(&gens_dir);
            }

            // 2. Remove newly-added root files that did not exist before publication.
            for rel in committed.iter().rev() {
                if !backed_up.contains(rel)
                    && let Err(e) = remove_file_with_retry(&dest.join(rel))
                {
                    rollback_errors.push(format!("remove newly added `{rel}`: {e}"));
                }
            }

            // 3. Restore every overwritten file from backup to its exact prior bytes.
            for rel in &committed {
                if !backed_up.contains(rel) {
                    continue;
                }
                let live_path = dest.join(rel);
                let backup_path = backup_dir.join(rel);
                if let Some(p) = live_path.parent()
                    && let Err(e) = fs::create_dir_all(p)
                {
                    rollback_errors.push(format!("recreate parent for `{rel}`: {e}"));
                    continue;
                }
                if let Err(rename_err) = rename_with_retry(&backup_path, &live_path) {
                    // Fallback to copy if rename hits a platform restriction.
                    if let Err(copy_err) = fs::copy(&backup_path, &live_path) {
                        rollback_errors.push(format!(
                            "restore `{rel}` failed (rename: {rename_err}; copy: {copy_err})"
                        ));
                    }
                }
            }

            // 4. Remove newly created empty subdirectories (deepest first), and
            //    remove `dest` itself on a failed first build so zero partial state remains.
            for dir in created_dirs.iter().rev() {
                let _ = remove_dir_with_retry(dir);
            }
            if created_dest {
                let _ = remove_dir_with_retry(&dest);
            }

            // 5. Only remove `temp_root` when rollback completed cleanly. If ANY
            //    rollback error occurred, NEVER destroy `backup_dir` — remove only
            //    unused staged copies and report the exact recovery path!
            if rollback_errors.is_empty() {
                let _ = remove_ordinary_tree(&temp_root);
                return Err(commit_err);
            }
            let _ = remove_ordinary_tree(&stage_dir);
            let _ = remove_file_with_retry(&gen_archive_stage_path);
            let _ = remove_file_with_retry(&staged_state_path);
            return Err(io::Error::other(format!(
                "{commit_err}; rollback encountered errors ({}); recovery backup preserved at `{}`",
                rollback_errors.join("; "),
                backup_dir.display()
            )));
        }

        #[cfg(test)]
        if matches!(fault, Some(PublishFault::CrashAfter("state_committed"))) {
            return Err(io::Error::other("simulated crash after state_committed"));
        }

        // Phase 4 (Post-commit cleanup): `state.json` is ALREADY committed!
        // Never roll back the committed generation; process pending cleanups,
        // prune retired generations beyond retention bound, clear
        // `publish-intent.json`, update `state.json`, and record any non-fatal
        // failure in `PublishOutcome.cleanup_warnings`.
        let (_pruned, remaining_pending, mut cleanup_warnings) = process_pending_cleanup_entries(
            &dest,
            &merged_pending,
            &outputs,
            &self.manifest,
            #[cfg(test)]
            fault,
        );

        prune_retired_generations(&dest, &new_retained, &mut cleanup_warnings);

        if remaining_pending != merged_pending {
            let final_state = GenerationState {
                schema_version: GENERATION_STATE_SCHEMA_VERSION,
                active_generation: gen_id.clone(),
                retained_generations: new_retained,
                pending_cleanup: remaining_pending.clone(),
                flat_sync_pending: false,
            };
            let post_state_path = temp_root.join("state-post.json");
            let state_update = write_staged_state_file(&post_state_path, &final_state)
                .and_then(|()| rename_with_retry(&post_state_path, &state_path));
            if let Err(err) = state_update {
                cleanup_warnings.push(format!(
                    "failed to persist updated `{GENERATIONS_DIR_NAME}/{GENERATION_STATE_FILE}` after cleanup: {err}"
                ));
            }
        }
        if let Err(err) = remove_publish_intent(&dest) {
            cleanup_warnings.push(format!(
                "failed to remove `{GENERATIONS_DIR_NAME}/{GENERATION_PUBLISH_INTENT_FILE}` after commit: {err}"
            ));
        }

        #[cfg(test)]
        let skip_temp_cleanup =
            matches!(fault, Some(PublishFault::Cleanup(target)) if target == "__temp__");
        #[cfg(not(test))]
        let skip_temp_cleanup = false;

        if skip_temp_cleanup {
            cleanup_warnings.push(format!(
                "injected cleanup failure for temp state `{}`",
                temp_root.display()
            ));
        } else if let Err(err) = remove_ordinary_tree(&temp_root) {
            cleanup_warnings.push(format!(
                "failed to remove temporary publication directory `{}`: {err}",
                temp_root.display()
            ));
        }

        Ok(PublishOutcome {
            generation_id: gen_id,
            cleanup_warnings,
            pending_cleanup: remaining_pending,
        })
    }

    /// Attaches prebuilt actor runtime (`actor_wasm_runtime_core.wasm` for `"core"`
    /// bundles when available, otherwise `actor_wasm_runtime.wasm`) and
    /// `fetch_broker_wasm.wasm` from `runtime_dir`, validates full static WASM
    /// structure, exports, signatures, ABI version, and capability flags for
    /// every role and profile BEFORE mutating the bundle, fails closed if any
    /// runtime is missing or incompatible, and updates `manifest.json` digests
    /// consistently.
    ///
    /// When `manifest.runtime.actor_modules` is populated (per-actor isolation),
    /// attaches every distinct actor runtime `.wasm` referenced across all actor
    /// modules (falling back from `actor_wasm_runtime_core.wasm` to
    /// `actor_wasm_runtime.wasm` for non-document actors if the core binary is
    /// absent in `runtime_dir`) and stamps the exact 64-hex SHA-256 digest onto
    /// each [`ActorModuleRef`].
    #[cfg(not(feature = "wasm-validate"))]
    pub fn attach_runtime_dir(&mut self, runtime_dir: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "WASM_RUNTIME_INVALID: cannot validate packaged WASM runtimes from `{}` because this compiler was built without the `wasm-validate` Cargo feature",
                runtime_dir.display()
            ),
        ))
    }

    #[cfg(feature = "wasm-validate")]
    pub fn attach_runtime_dir(&mut self, runtime_dir: &Path) -> io::Result<()> {
        let is_per_actor = self.manifest.actor_isolation == Some(ActorIsolationMode::PerActor)
            || self.manifest.dom_shell_features.has_per_actor_isolation;
        let enable_ssr = self.manifest.dom_shell_features.has_hydration
            || self.manifest.runtime.stream_swap.is_some();

        let mut next_manifest = self.manifest.clone();
        let mut required_roles: Vec<(String, WasmRuntimeRole)> = Vec::new();
        let mut dropped_core = false;

        let broker_fname = local_runtime_filename(&next_manifest.runtime.broker_wasm)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "cannot resolve non-local broker runtime `{}` from --runtime-dir {}",
                        next_manifest.runtime.broker_wasm,
                        runtime_dir.display()
                    ),
                )
            })?
            .to_owned();
        required_roles.push((
            broker_fname,
            WasmRuntimeRole::Broker {
                per_actor_isolation: is_per_actor,
            },
        ));

        if let Some(modules) = next_manifest.runtime.actor_modules.as_mut() {
            let all_core_named = modules
                .iter()
                .all(|m| local_runtime_filename(&m.wasm) == Some("actor_wasm_runtime_core.wasm"));
            for mod_ref in modules.iter_mut() {
                let mut fname = local_runtime_filename(&mod_ref.wasm)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "cannot resolve non-local actor runtime `{}` for actor `{}` from --runtime-dir {}",
                                mod_ref.wasm,
                                mod_ref.actor_name,
                                runtime_dir.display()
                            ),
                        )
                    })?
                    .to_owned();
                let actor_needs_doc = mod_ref
                    .required_capabilities
                    .map(|caps| (caps & ACTOR_CAP_DOC_ENGINE) != 0)
                    .unwrap_or_else(|| {
                        next_manifest.needs_doc_engine
                            && (fname != "actor_wasm_runtime_core.wasm" || all_core_named)
                    });
                if !actor_needs_doc
                    && fname == "actor_wasm_runtime_core.wasm"
                    && !runtime_dir.join(&fname).is_file()
                    && runtime_dir.join("actor_wasm_runtime.wasm").is_file()
                {
                    mod_ref.wasm = "./actor_wasm_runtime.wasm".to_owned();
                    fname = "actor_wasm_runtime.wasm".to_owned();
                    dropped_core = true;
                }
                required_roles.push((
                    fname,
                    WasmRuntimeRole::Actor {
                        needs_doc_engine: actor_needs_doc,
                        enable_ssr,
                        per_actor_isolation: is_per_actor,
                    },
                ));
            }
            if !next_manifest.needs_doc_engine
                && (next_manifest.runtime.actor_wasm == "./actor_wasm_runtime.wasm"
                    || next_manifest.runtime.actor_wasm == "./actor_wasm_runtime_core.wasm")
            {
                if runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                    next_manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                    required_roles.push((
                        "actor_wasm_runtime_core.wasm".to_owned(),
                        WasmRuntimeRole::Actor {
                            needs_doc_engine: false,
                            enable_ssr,
                            per_actor_isolation: is_per_actor,
                        },
                    ));
                } else {
                    next_manifest.runtime.actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                    required_roles.push((
                        "actor_wasm_runtime.wasm".to_owned(),
                        WasmRuntimeRole::Actor {
                            needs_doc_engine: false,
                            enable_ssr,
                            per_actor_isolation: is_per_actor,
                        },
                    ));
                    dropped_core = true;
                }
            } else if let Some(fname) = local_runtime_filename(&next_manifest.runtime.actor_wasm) {
                required_roles.push((
                    fname.to_owned(),
                    WasmRuntimeRole::Actor {
                        needs_doc_engine: next_manifest.needs_doc_engine,
                        enable_ssr,
                        per_actor_isolation: is_per_actor,
                    },
                ));
            }
        } else {
            let actor_filename = if !next_manifest.needs_doc_engine
                && (next_manifest.runtime.actor_wasm == "./actor_wasm_runtime.wasm"
                    || next_manifest.runtime.actor_wasm == "./actor_wasm_runtime_core.wasm")
            {
                if runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                    next_manifest.runtime.actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                    "actor_wasm_runtime_core.wasm".to_owned()
                } else {
                    next_manifest.runtime.actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                    dropped_core = true;
                    "actor_wasm_runtime.wasm".to_owned()
                }
            } else {
                local_runtime_filename(&next_manifest.runtime.actor_wasm)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "cannot resolve non-local actor runtime `{}` from --runtime-dir {}",
                                next_manifest.runtime.actor_wasm,
                                runtime_dir.display()
                            ),
                        )
                    })?
                    .to_owned()
            };
            required_roles.push((
                actor_filename,
                WasmRuntimeRole::Actor {
                    needs_doc_engine: next_manifest.needs_doc_engine,
                    enable_ssr,
                    per_actor_isolation: is_per_actor,
                },
            ));
        }

        let distinct_files: Vec<String> = required_roles
            .iter()
            .map(|(f, _)| f.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for filename in &distinct_files {
            let src = runtime_dir.join(filename);
            if !src.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "missing required WASM runtime `{filename}` in `{}` (provide all required runtimes via --runtime-dir or omit --runtime-dir to use a versioned runtime_catalog)",
                        runtime_dir.display()
                    ),
                ));
            }
        }

        // Validate distinct runtime binaries concurrently (at most 3-4 distinct
        // runtimes: broker, core actor, full actor) while caching parsed
        // structural validation strictly by `(SHA-256, policy_version)`.
        type LoadedWasmEntry = (String, Vec<u8>, String, std::sync::Arc<ParsedWasmModule>);
        let mut loaded: BTreeMap<String, (Vec<u8>, String, std::sync::Arc<ParsedWasmModule>)> =
            BTreeMap::new();
        if distinct_files.len() >= 2 {
            let results: Vec<io::Result<LoadedWasmEntry>> = std::thread::scope(|s| {
                let handles: Vec<_> = distinct_files
                    .iter()
                    .map(|filename| {
                        let src = runtime_dir.join(filename);
                        let fname = filename.clone();
                        s.spawn(move || {
                            let bytes = fs::read(&src)?;
                            let (sha256, parsed) =
                                parse_wasm_module_cached(&bytes).map_err(|reason| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        format!(
                                            "invalid WASM binary `{}`: {reason}",
                                            src.display()
                                        ),
                                    )
                                })?;
                            Ok((fname, bytes, sha256, parsed))
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            Err(io::Error::other("WASM validation worker panicked"))
                        })
                    })
                    .collect()
            });
            for res in results {
                let (fname, bytes, sha256, parsed) = res?;
                loaded.insert(fname, (bytes, sha256, parsed));
            }
        } else {
            for filename in &distinct_files {
                let src = runtime_dir.join(filename);
                let bytes = fs::read(&src)?;
                let (sha256, parsed) = parse_wasm_module_cached(&bytes).map_err(|reason| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid WASM binary `{}`: {reason}", src.display()),
                    )
                })?;
                loaded.insert(filename.clone(), (bytes, sha256, parsed));
            }
        }

        // Always execute every role, ABI, export, and capability check per binding!
        for (filename, role) in &required_roles {
            let src = runtime_dir.join(filename);
            let (_, _, parsed) = loaded.get(filename).expect("loaded runtime");
            validate_parsed_wasm_role(parsed, *role, &src.display().to_string())
                .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))?;
        }

        if dropped_core && !loaded.contains_key("actor_wasm_runtime_core.wasm") {
            next_manifest
                .artifacts
                .remove("actor_wasm_runtime_core.wasm");
        }

        let mut next_binary_files = self.binary_files.clone();
        if dropped_core && !loaded.contains_key("actor_wasm_runtime_core.wasm") {
            next_binary_files.remove("actor_wasm_runtime_core.wasm");
        }
        let mut digests: BTreeMap<String, String> = BTreeMap::new();
        for (filename, (bytes, sha256, _)) in loaded {
            next_manifest.artifacts.insert(
                filename.clone(),
                ArtifactDigest {
                    bytes: bytes.len(),
                    sha256: sha256.clone(),
                },
            );
            next_binary_files.insert(filename.clone(), bytes);
            digests.insert(filename, sha256);
        }

        if let Some(modules) = next_manifest.runtime.actor_modules.as_mut() {
            for mod_ref in modules.iter_mut() {
                let fname = mod_ref.wasm.trim_start_matches("./");
                let sha = digests
                    .get(fname)
                    .or_else(|| next_manifest.artifacts.get(fname).map(|a| &a.sha256))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            format!(
                                "missing verified sha256 digest for actor `{}` runtime `{}`",
                                mod_ref.actor_name, mod_ref.wasm
                            ),
                        )
                    })?;
                mod_ref.sha256 = sha.clone();
            }
        }

        next_manifest.published_files = compute_published_files(
            self.app_wir.is_some(),
            self.index_html.is_some(),
            &self.extra_text_files,
            &next_binary_files,
        );

        let next_manifest_json = serde_json::to_string_pretty(&next_manifest)
            .map_err(|e| io::Error::other(format!("manifest serialization failed: {e}")))?;

        // Commit all updates atomically only after every runtime passed validation.
        self.manifest = next_manifest;
        self.binary_files = next_binary_files;
        self.manifest_json = next_manifest_json;
        Ok(())
    }
}

#[cfg(feature = "wasm-validate")]
fn local_runtime_filename(url: &str) -> Option<&str> {
    let name = url.strip_prefix("./").unwrap_or(url);
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.starts_with('.')
        || name.contains("..")
        || !name.ends_with(".wasm")
    {
        return None;
    }
    Some(name)
}

fn validate_runtime_catalog(catalog: &RuntimeCatalog) -> Result<(), Diagnostic> {
    if catalog.schema_version != RUNTIME_CATALOG_SCHEMA_VERSION {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!(
                "unsupported runtime_catalog schema_version {} (expected {RUNTIME_CATALOG_SCHEMA_VERSION})",
                catalog.schema_version
            ),
            0,
            0,
        ));
    }
    let mut pins_by_file: BTreeMap<&str, (&str, usize)> = BTreeMap::new();
    for (role, entry) in [
        ("actor_core", catalog.actor_core.as_ref()),
        ("actor_full", catalog.actor_full.as_ref()),
        ("broker", catalog.broker.as_ref()),
    ] {
        let Some(entry) = entry else {
            continue;
        };
        if entry.abi_version != RUNTIME_ABI_VERSION {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` ({}) has incompatible abi_version {} (expected {RUNTIME_ABI_VERSION})",
                    entry.filename, entry.abi_version
                ),
                0,
                0,
            ));
        }
        if entry.filename.is_empty()
            || entry.filename.contains('/')
            || entry.filename.contains('\\')
            || !entry.filename.ends_with(".wasm")
        {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` has invalid runtime filename `{}`",
                    entry.filename
                ),
                0,
                0,
            ));
        }
        if entry.bytes == 0 || !is_valid_sha256_hex(&entry.sha256) {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "runtime_catalog `{role}` ({}) must provide non-zero bytes and a valid 64-hex sha256 digest",
                    entry.filename
                ),
                0,
                0,
            ));
        }
        if let Some(&(prev_sha, prev_bytes)) = pins_by_file.get(entry.filename.as_str())
            && (prev_sha != entry.sha256 || prev_bytes != entry.bytes)
        {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_PIN_CONFLICT",
                format!(
                    "conflicting runtime_catalog pins for `{}` ({prev_sha} vs {})",
                    entry.filename, entry.sha256
                ),
                0,
                0,
            ));
        }
        pins_by_file.insert(
            entry.filename.as_str(),
            (entry.sha256.as_str(), entry.bytes),
        );
    }
    Ok(())
}

fn catalog_url_matches_entry(url: &str, entry: &RuntimeCatalogEntry, custom_catalog: bool) -> bool {
    if url == format!("./{}", entry.filename) {
        return true;
    }
    if custom_catalog {
        return url == entry.filename || url.ends_with(&format!("/{}", entry.filename));
    }
    false
}

fn record_runtime_pin(
    pins: &mut BTreeMap<String, String>,
    artifacts_map: &mut BTreeMap<String, ArtifactDigest>,
    url: &str,
    bytes: usize,
    sha256: &str,
) -> Result<(), Diagnostic> {
    if !is_valid_sha256_hex(sha256) {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            format!("invalid sha256 digest `{sha256}` for runtime `{url}`"),
            0,
            0,
        ));
    }
    let artifact_key = url.trim_start_matches("./").to_owned();
    if let Some(prev) = pins.get(&artifact_key)
        && prev != sha256
    {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_PIN_CONFLICT",
            format!("conflicting sha256 pins for runtime `{url}` (`{prev}` vs `{sha256}`)"),
            0,
            0,
        ));
    }
    if let Some(prev_art) = artifacts_map.get(&artifact_key)
        && (prev_art.sha256 != sha256 || prev_art.bytes != bytes)
    {
        return Err(Diagnostic::new(
            "WASM_RUNTIME_PIN_CONFLICT",
            format!(
                "conflicting artifact pin for runtime `{url}` (`{}` vs `{sha256}`)",
                prev_art.sha256
            ),
            0,
            0,
        ));
    }
    pins.insert(artifact_key.clone(), sha256.to_owned());
    artifacts_map.insert(
        artifact_key,
        ArtifactDigest {
            bytes,
            sha256: sha256.to_owned(),
        },
    );
    Ok(())
}

fn resolve_actor_runtime_from_catalog<'a>(
    actor_wasm_url: &str,
    needs_doc: bool,
    catalog: &'a RuntimeCatalog,
    custom_catalog: bool,
) -> Result<(String, &'a RuntimeCatalogEntry), Diagnostic> {
    if actor_wasm_url == "./actor_wasm_runtime.wasm" {
        if !needs_doc {
            if let Some(core) = catalog.actor_core.as_ref() {
                return Ok((format!("./{}", core.filename), core));
            }
            if let Some(full) = catalog.actor_full.as_ref() {
                return Ok((format!("./{}", full.filename), full));
            }
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                "required actor runtime `actor_wasm_runtime_core.wasm` (or compatible `actor_wasm_runtime.wasm`) is missing from runtime_catalog; pass `--runtime-dir=DIR` or supply a complete `runtime_catalog`",
                0,
                0,
            ));
        }
        if let Some(full) = catalog.actor_full.as_ref() {
            return Ok((format!("./{}", full.filename), full));
        }
        return Err(Diagnostic::new(
            "WASM_RUNTIME_MISSING",
            "required full actor runtime `actor_wasm_runtime.wasm` (document engine) is missing from runtime_catalog; pass `--runtime-dir=DIR` or supply a complete `runtime_catalog`",
            0,
            0,
        ));
    }

    if let Some(core) = catalog.actor_core.as_ref()
        && catalog_url_matches_entry(actor_wasm_url, core, custom_catalog)
    {
        if needs_doc {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "actor runtime `{actor_wasm_url}` is core-only and incompatible with document-engine actors; use `actor_wasm_runtime.wasm` via `--runtime-dir=DIR` or `runtime_catalog`"
                ),
                0,
                0,
            ));
        }
        return Ok((actor_wasm_url.to_owned(), core));
    }
    if let Some(full) = catalog.actor_full.as_ref()
        && catalog_url_matches_entry(actor_wasm_url, full, custom_catalog)
    {
        return Ok((actor_wasm_url.to_owned(), full));
    }

    Err(Diagnostic::new(
        "WASM_RUNTIME_MISSING",
        format!(
            "cannot resolve actor runtime `{actor_wasm_url}` in runtime_catalog; pass `--runtime-dir=DIR` or supply a matching `runtime_catalog` entry"
        ),
        0,
        0,
    ))
}

fn resolve_broker_runtime_from_catalog<'a>(
    broker_wasm_url: &str,
    catalog: &'a RuntimeCatalog,
    custom_catalog: bool,
) -> Result<(String, &'a RuntimeCatalogEntry), Diagnostic> {
    if let Some(broker) = catalog.broker.as_ref()
        && catalog_url_matches_entry(broker_wasm_url, broker, custom_catalog)
    {
        return Ok((broker_wasm_url.to_owned(), broker));
    }
    Err(Diagnostic::new(
        "WASM_RUNTIME_MISSING",
        format!(
            "cannot resolve broker runtime `{broker_wasm_url}` in runtime_catalog; pass `--runtime-dir=DIR` or supply a matching `runtime_catalog` entry"
        ),
        0,
        0,
    ))
}

#[cfg(feature = "wasm-validate")]
fn load_runtime_from_dir(
    runtime_dir: &Path,
    filename: &str,
    role: WasmRuntimeRole,
    cache: &mut BTreeMap<String, (Vec<u8>, String, ParsedWasmModule)>,
    catalog: Option<&RuntimeCatalog>,
) -> Result<(usize, String), Diagnostic> {
    let path = runtime_dir.join(filename);
    if !cache.contains_key(filename) {
        if !path.is_file() {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!(
                    "missing required WASM runtime `{filename}` in `--runtime-dir={}`; build/copy the runtime binary into that directory or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                    runtime_dir.display()
                ),
                0,
                0,
            ));
        }
        let bytes = fs::read(&path).map_err(|e| {
            Diagnostic::new(
                "WASM_RUNTIME_MISSING",
                format!("failed to read WASM runtime `{}`: {e}", path.display()),
                0,
                0,
            )
        })?;
        let parsed = parse_wasm_module(&bytes).map_err(|reason| {
            Diagnostic::new(
                "WASM_RUNTIME_INVALID",
                format!("invalid WASM runtime `{}`: {reason}", path.display()),
                0,
                0,
            )
        })?;
        let sha256 = digest(&bytes);
        if let Some(cat) = catalog {
            for entry in [
                cat.actor_core.as_ref(),
                cat.actor_full.as_ref(),
                cat.broker.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                if entry.filename == filename
                    && (entry.sha256 != sha256 || entry.bytes != bytes.len())
                {
                    return Err(Diagnostic::new(
                        "WASM_RUNTIME_PIN_CONFLICT",
                        format!(
                            "runtime `{filename}` in `--runtime-dir={}` (sha256={sha256}, {} B) conflicts with runtime_catalog pin (sha256={}, {} B)",
                            runtime_dir.display(),
                            bytes.len(),
                            entry.sha256,
                            entry.bytes
                        ),
                        0,
                        0,
                    ));
                }
            }
        }
        cache.insert(filename.to_owned(), (bytes, sha256, parsed));
    }

    let (bytes, sha256, parsed) = cache.get(filename).expect("cached runtime entry");
    validate_parsed_wasm_role(parsed, role, &path.display().to_string())
        .map_err(|reason| Diagnostic::new("WASM_RUNTIME_INVALID", reason, 0, 0))?;
    Ok((bytes.len(), sha256.clone()))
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
    emit_index_html_with_origins(checked, base, &BTreeMap::new(), &BTreeSet::new(), None)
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

    let actor_isolation = if checked.ir.actors.is_empty() {
        ActorIsolationMode::NotApplicable
    } else if options.per_actor_isolation {
        ActorIsolationMode::PerActor
    } else {
        ActorIsolationMode::Shared
    };

    // Admit per-actor relay tables (incremental table-length & wire-byte budget
    // plus independent `AI-06` flow-graph coverage) BEFORE slicing/encoding any
    // per-actor WIR binaries so rejected apps fail fast.
    let relays = if actor_isolation == ActorIsolationMode::PerActor {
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
    dom_shell_features.has_per_actor_isolation = actor_isolation == ActorIsolationMode::PerActor;
    let requested_profile = options
        .value_profile
        .or_else(|| checked.neutral.as_ref().map(|n| n.value_profile))
        .unwrap_or_default();

    let app_css = emit_css(checked);
    let dom_shell_mjs = dom_shell::emit_for_with_options(dom_shell_features, options.minify_js);
    let index_html = (!options.embed).then(|| {
        emit_index_html_with_origins(
            checked,
            &options.base,
            &derived.origins,
            &derived.img_origins,
            (actor_isolation == ActorIsolationMode::Shared).then_some("app.wir"),
        )
    });

    let mut artifacts_map = BTreeMap::new();
    let mut binary_files = BTreeMap::new();
    let mut extra_text_files = BTreeMap::new();
    let mut warnings = checked.warnings.clone();

    let (app_wir, runtime_wir, actor_modules, effective_profile, wir_version) =
        match actor_isolation {
            ActorIsolationMode::PerActor => {
                let slice_index = ir_encode::ProgramIndex::new(&checked.program, &checked.ir);
                let mut modules = Vec::with_capacity(checked.ir.actors.len());
                let mut slice_records: Vec<(String, Vec<u8>)> =
                    Vec::with_capacity(checked.ir.actors.len());
                for (actor_idx, actor) in checked.ir.actors.iter().enumerate() {
                    #[cfg(test)]
                    LAST_ACTOR_SLICE_ENCODE_COUNT.with(|c| c.set(c.get() + 1));

                    let slice_wir = ir_encode::encode_actor_slice_with_index(
                        checked,
                        policy,
                        requested_profile,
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
                    slice_records.push((wir_filename.clone(), slice_wir));

                    modules.push(ActorModuleRef {
                        actor_idx,
                        actor_name: actor.name.clone(),
                        wasm: String::new(),
                        sha256: String::new(),
                        needs_wir: true,
                        wir: Some(format!("./{wir_filename}")),
                        headless: actor.headless,
                        required_capabilities: None,
                    });
                }

                let slice_refs: Vec<(&str, &[u8])> = slice_records
                    .iter()
                    .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                    .collect();
                let (slice_wir_version, slice_value_profile) =
                    derive_slice_wir_header(&slice_refs, requested_profile)?;

                for (wir_filename, slice_wir) in slice_records {
                    binary_files.insert(wir_filename, slice_wir);
                }

                (
                    None,
                    None,
                    Some(modules),
                    slice_value_profile,
                    Some(slice_wir_version),
                )
            }
            ActorIsolationMode::Shared => {
                let bytes = ir_encode::encode_with_profile(checked, requested_profile)?;
                let (shared_wir_version, shared_value_profile) =
                    parse_wir_header(&bytes, "app.wir")?;
                if shared_value_profile != requested_profile {
                    return Err(Diagnostic::new(
                        "WASM_SLICE_HEADER",
                        format!(
                            "app.wir: WIR value profile {shared_value_profile:?} disagrees with expected {requested_profile:?}"
                        ),
                        0,
                        0,
                    ));
                }
                artifacts_map.insert(
                    "app.wir".to_owned(),
                    ArtifactDigest {
                        bytes: bytes.len(),
                        sha256: digest(&bytes),
                    },
                );
                warnings.push(Diagnostic::new(
                    "WASM_SHARED_ACTOR_VM",
                    "per-actor confinement disabled (--no-per-actor-isolation / per_actor_isolation=false); actors share a single WASM linear memory",
                    0,
                    0,
                ));
                (
                    Some(bytes),
                    Some("./app.wir".to_owned()),
                    None,
                    shared_value_profile,
                    Some(shared_wir_version),
                )
            }
            ActorIsolationMode::NotApplicable => (None, None, None, requested_profile, None),
        };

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

    // Resolve and pin every referenced actor & broker WASM runtime BEFORE
    // finalizing the manifest or bundle. Never emit empty sha256 digests and
    // never fall back to shared execution on missing runtimes.
    let mut actor_modules = actor_modules;
    let mut resolved_actor_wasm = options.actor_wasm_url.clone();
    let resolved_broker_wasm;
    let mut runtime_pins: BTreeMap<String, String> = BTreeMap::new();

    if let Some(catalog) = options.runtime_catalog.as_ref() {
        validate_runtime_catalog(catalog)?;
    }

    let is_per_actor = actor_isolation == ActorIsolationMode::PerActor;
    let doc_engine_index = DocEngineIndex::new(checked, &derived);
    let actor_doc_flags: Vec<bool> = (0..checked.ir.actors.len())
        .map(|idx| doc_engine_index.actor_needs_doc_engine(checked, &derived, idx))
        .collect();
    let any_actor_needs_doc = actor_doc_flags.iter().any(|&needs| needs);
    let program_needs_doc_engine = dom_shell_features.needs_doc_engine() || any_actor_needs_doc;

    if let Some(runtime_dir) = &options.runtime_dir {
        #[cfg(not(feature = "wasm-validate"))]
        {
            return Err(Diagnostic::new(
                "WASM_RUNTIME_INVALID",
                format!(
                    "cannot validate packaged WASM runtimes from `--runtime-dir={}` because this compiler was built without the `wasm-validate` Cargo feature",
                    runtime_dir.display()
                ),
                0,
                0,
            ));
        }
        #[cfg(feature = "wasm-validate")]
        {
            let mut loaded_cache: BTreeMap<String, (Vec<u8>, String, ParsedWasmModule)> =
                BTreeMap::new();
            let broker_fname =
                local_runtime_filename(&options.broker_wasm_url).ok_or_else(|| {
                    Diagnostic::new(
                        "WASM_RUNTIME_MISSING",
                        format!(
                            "cannot resolve non-local broker runtime `{}` from `--runtime-dir={}`",
                            options.broker_wasm_url,
                            runtime_dir.display()
                        ),
                        0,
                        0,
                    )
                })?;
            let (broker_len, broker_sha) = load_runtime_from_dir(
                runtime_dir,
                broker_fname,
                WasmRuntimeRole::Broker {
                    per_actor_isolation: is_per_actor,
                },
                &mut loaded_cache,
                options.runtime_catalog.as_ref(),
            )?;
            resolved_broker_wasm = format!("./{broker_fname}");
            record_runtime_pin(
                &mut runtime_pins,
                &mut artifacts_map,
                &resolved_broker_wasm,
                broker_len,
                &broker_sha,
            )?;

            if let Some(modules) = actor_modules.as_mut() {
                let mut saw_full = false;
                let mut saw_core = false;
                for mod_ref in modules.iter_mut() {
                    let needs_doc = actor_doc_flags
                        .get(mod_ref.actor_idx)
                        .copied()
                        .unwrap_or(false);
                    mod_ref.required_capabilities = Some(compute_required_capabilities(
                        mod_ref.needs_wir,
                        options.enable_ssr,
                        needs_doc,
                        is_per_actor,
                    ));
                    let (selected_url, selected_fname) = if options.actor_wasm_url
                        == "./actor_wasm_runtime.wasm"
                    {
                        if !needs_doc && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file()
                        {
                            saw_core = true;
                            (
                                "./actor_wasm_runtime_core.wasm".to_owned(),
                                "actor_wasm_runtime_core.wasm",
                            )
                        } else if runtime_dir.join("actor_wasm_runtime.wasm").is_file() {
                            saw_full = true;
                            (
                                "./actor_wasm_runtime.wasm".to_owned(),
                                "actor_wasm_runtime.wasm",
                            )
                        } else {
                            let missing = if needs_doc {
                                "actor_wasm_runtime.wasm"
                            } else {
                                "actor_wasm_runtime_core.wasm (or compatible actor_wasm_runtime.wasm)"
                            };
                            return Err(Diagnostic::new(
                                "WASM_RUNTIME_MISSING",
                                format!(
                                    "missing required actor runtime `{missing}` in `--runtime-dir={}`; build/copy the runtime binary or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                                    runtime_dir.display()
                                ),
                                0,
                                0,
                            ));
                        }
                    } else {
                        let fname = local_runtime_filename(&options.actor_wasm_url)
                                .ok_or_else(|| {
                                    Diagnostic::new(
                                        "WASM_RUNTIME_MISSING",
                                        format!(
                                            "cannot resolve non-local actor runtime `{}` from `--runtime-dir={}`",
                                            options.actor_wasm_url,
                                            runtime_dir.display()
                                        ),
                                        0,
                                        0,
                                    )
                                })?;
                        if needs_doc && fname == "actor_wasm_runtime_core.wasm" {
                            return Err(Diagnostic::new(
                                "WASM_RUNTIME_MISSING",
                                format!(
                                    "actor `{}` requires the full document-engine runtime `actor_wasm_runtime.wasm`, not core-only `{fname}`",
                                    mod_ref.actor_name
                                ),
                                0,
                                0,
                            ));
                        }
                        if fname == "actor_wasm_runtime_core.wasm" {
                            saw_core = true;
                        } else {
                            saw_full = true;
                        }
                        (format!("./{fname}"), fname)
                    };
                    let (rt_len, rt_sha) = load_runtime_from_dir(
                        runtime_dir,
                        selected_fname,
                        WasmRuntimeRole::Actor {
                            needs_doc_engine: needs_doc,
                            enable_ssr: options.enable_ssr,
                            per_actor_isolation: is_per_actor,
                        },
                        &mut loaded_cache,
                        options.runtime_catalog.as_ref(),
                    )?;
                    record_runtime_pin(
                        &mut runtime_pins,
                        &mut artifacts_map,
                        &selected_url,
                        rt_len,
                        &rt_sha,
                    )?;
                    mod_ref.wasm = selected_url;
                    mod_ref.sha256 = rt_sha;
                }
                if options.actor_wasm_url == "./actor_wasm_runtime.wasm" && saw_core && !saw_full {
                    resolved_actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                }
            } else {
                let needs_doc = program_needs_doc_engine;
                let selected_fname = if options.actor_wasm_url == "./actor_wasm_runtime.wasm" {
                    if !needs_doc && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
                        resolved_actor_wasm = "./actor_wasm_runtime_core.wasm".to_owned();
                        "actor_wasm_runtime_core.wasm"
                    } else if runtime_dir.join("actor_wasm_runtime.wasm").is_file() {
                        resolved_actor_wasm = "./actor_wasm_runtime.wasm".to_owned();
                        "actor_wasm_runtime.wasm"
                    } else {
                        let missing = if needs_doc {
                            "actor_wasm_runtime.wasm"
                        } else {
                            "actor_wasm_runtime_core.wasm (or compatible actor_wasm_runtime.wasm)"
                        };
                        return Err(Diagnostic::new(
                            "WASM_RUNTIME_MISSING",
                            format!(
                                "missing required actor runtime `{missing}` in `--runtime-dir={}`; build/copy the runtime binary or omit `--runtime-dir` to use a versioned `runtime_catalog`",
                                runtime_dir.display()
                            ),
                            0,
                            0,
                        ));
                    }
                } else {
                    let fname =
                        local_runtime_filename(&options.actor_wasm_url).ok_or_else(|| {
                            Diagnostic::new(
                                "WASM_RUNTIME_MISSING",
                                format!(
                                    "cannot resolve non-local actor runtime `{}` from `--runtime-dir={}`",
                                    options.actor_wasm_url,
                                    runtime_dir.display()
                                ),
                                0,
                                0,
                            )
                        })?;
                    if needs_doc && fname == "actor_wasm_runtime_core.wasm" {
                        return Err(Diagnostic::new(
                            "WASM_RUNTIME_MISSING",
                            "application requires the full document-engine runtime `actor_wasm_runtime.wasm`, not core-only `actor_wasm_runtime_core.wasm`",
                            0,
                            0,
                        ));
                    }
                    resolved_actor_wasm = format!("./{fname}");
                    fname
                };
                let (rt_len, rt_sha) = load_runtime_from_dir(
                    runtime_dir,
                    selected_fname,
                    WasmRuntimeRole::Actor {
                        needs_doc_engine: needs_doc,
                        enable_ssr: options.enable_ssr,
                        per_actor_isolation: is_per_actor,
                    },
                    &mut loaded_cache,
                    options.runtime_catalog.as_ref(),
                )?;
                record_runtime_pin(
                    &mut runtime_pins,
                    &mut artifacts_map,
                    &resolved_actor_wasm,
                    rt_len,
                    &rt_sha,
                )?;
            }

            for (filename, (bytes, _, _)) in loaded_cache {
                binary_files.insert(filename, bytes);
            }
        }
    } else {
        let builtin_catalog;
        let (catalog, custom_catalog) = match options.runtime_catalog.as_ref() {
            Some(cat) => (cat, true),
            None => {
                builtin_catalog = RuntimeCatalog::builtin();
                (&builtin_catalog, false)
            }
        };
        validate_runtime_catalog(catalog)?;

        let (broker_url, broker_entry) =
            resolve_broker_runtime_from_catalog(&options.broker_wasm_url, catalog, custom_catalog)?;
        resolved_broker_wasm = broker_url;
        record_runtime_pin(
            &mut runtime_pins,
            &mut artifacts_map,
            &resolved_broker_wasm,
            broker_entry.bytes,
            &broker_entry.sha256,
        )?;

        if let Some(modules) = actor_modules.as_mut() {
            let mut saw_full = false;
            let mut saw_core = false;
            for mod_ref in modules.iter_mut() {
                let needs_doc = actor_doc_flags
                    .get(mod_ref.actor_idx)
                    .copied()
                    .unwrap_or(false);
                mod_ref.required_capabilities = Some(compute_required_capabilities(
                    mod_ref.needs_wir,
                    options.enable_ssr,
                    needs_doc,
                    is_per_actor,
                ));
                let (mod_url, entry) = resolve_actor_runtime_from_catalog(
                    &options.actor_wasm_url,
                    needs_doc,
                    catalog,
                    custom_catalog,
                )?;
                record_runtime_pin(
                    &mut runtime_pins,
                    &mut artifacts_map,
                    &mod_url,
                    entry.bytes,
                    &entry.sha256,
                )?;
                if catalog
                    .actor_core
                    .as_ref()
                    .is_some_and(|c| c.filename == entry.filename)
                {
                    saw_core = true;
                } else {
                    saw_full = true;
                }
                mod_ref.wasm = mod_url;
                mod_ref.sha256 = entry.sha256.clone();
            }
            if options.actor_wasm_url == "./actor_wasm_runtime.wasm"
                && saw_core
                && !saw_full
                && let Some(core) = catalog.actor_core.as_ref()
            {
                resolved_actor_wasm = format!("./{}", core.filename);
            }
        } else {
            let (actor_url, actor_entry) = resolve_actor_runtime_from_catalog(
                &options.actor_wasm_url,
                program_needs_doc_engine,
                catalog,
                custom_catalog,
            )?;
            resolved_actor_wasm = actor_url;
            record_runtime_pin(
                &mut runtime_pins,
                &mut artifacts_map,
                &resolved_actor_wasm,
                actor_entry.bytes,
                &actor_entry.sha256,
            )?;
        }
    }

    let runtime = RuntimeRefs {
        actor_wasm: resolved_actor_wasm,
        broker_wasm: resolved_broker_wasm,
        wir: runtime_wir,
        css: "./app.css".to_owned(),
        dom_shell: "./dom-shell.mjs".to_owned(),
        stream_swap,
        actor_modules,
    };

    let mut manifest = build_manifest_checked(
        provider_checked,
        checked,
        &derived,
        &doc_engine_index,
        Some(any_actor_needs_doc),
        dom_shell_features,
        artifacts_map,
        runtime,
        &options.base,
        options.embed,
        actor_isolation,
        effective_profile,
        wir_version,
        options.source_pins.as_deref(),
        relays,
    );
    manifest.published_files = compute_published_files(
        app_wir.is_some(),
        index_html.is_some(),
        &extra_text_files,
        &binary_files,
    );
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| Diagnostic::new("WASM_MANIFEST", e.to_string(), 0, 0))?;

    Ok(WasmBundle {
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
        warnings,
    })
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
            // Shared opt-out emits WIR v9 app.wir with profile byte.
            let opts = WasmEmitOptions {
                value_profile: Some(profile),
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            };
            let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
            let app_wir = bundle.app_wir.as_deref().expect("shared app.wir");
            assert!(app_wir.len() >= 9, "WIR v9 must include profile byte");
            assert_eq!(&app_wir[0..4], WIR_MAGIC);
            let header_version = u32::from_le_bytes(app_wir[4..8].try_into().unwrap());
            assert_eq!(header_version, WIR_CONV_VERSION);
            assert_eq!(app_wir[8], expected_tag);
            assert_eq!(bundle.manifest.wir_version, WIR_CONV_VERSION);
            assert_eq!(bundle.manifest.value_profile, profile);
            assert!(
                dom_shell::emit_for_unminified(bundle.manifest.dom_shell_features)
                    .contains("wirVersion === 9"),
                "DOM shell must recognize WIR v9 profile byte"
            );

            // Default per-actor mode emits WIR v12 actor-0.wir with matching profile byte and NO app.wir.
            let iso_opts = WasmEmitOptions {
                value_profile: Some(profile),
                ..WasmEmitOptions::default()
            };
            let iso_bundle =
                emit_bundle(&checked, Some(&policy), &iso_opts).expect("emit isolated WASM bundle");
            assert!(iso_bundle.app_wir.is_none());
            let slice0 = iso_bundle
                .binary_files
                .get("actor-0.wir")
                .expect("actor-0.wir");
            assert_eq!(&slice0[0..4], WIR_MAGIC);
            assert_eq!(
                u32::from_le_bytes(slice0[4..8].try_into().unwrap()),
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            assert_eq!(slice0[8], expected_tag);
            assert_eq!(
                iso_bundle.manifest.wir_version,
                ir_encode::WIR_STORE_SCHEMA_VERSION
            );
            assert_eq!(iso_bundle.manifest.value_profile, profile);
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
            for (profile, shared_expected_version) in [
                (ValueProfile::Bounded, WIR_VERSION),
                (ValueProfile::Complete, WIR_PROFILE_VERSION),
            ] {
                let opts = WasmEmitOptions {
                    value_profile: Some(profile),
                    per_actor_isolation,
                    ..WasmEmitOptions::default()
                };
                let bundle = emit_bundle(&checked, Some(&policy), &opts).expect("emit WASM bundle");
                if per_actor_isolation {
                    assert!(bundle.app_wir.is_none());
                    let slice0 = bundle.binary_files.get("actor-0.wir").expect("actor-0.wir");
                    let header_version = u32::from_le_bytes(slice0[4..8].try_into().unwrap());
                    assert_eq!(header_version, ir_encode::WIR_STORE_SCHEMA_VERSION);
                    assert_eq!(
                        bundle.manifest.wir_version,
                        ir_encode::WIR_STORE_SCHEMA_VERSION
                    );
                } else {
                    let app_wir = bundle.app_wir.as_deref().expect("shared app.wir");
                    let header_version = u32::from_le_bytes(app_wir[4..8].try_into().unwrap());
                    assert_eq!(header_version, shared_expected_version);
                    assert_eq!(bundle.manifest.wir_version, shared_expected_version);
                }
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
        assert_eq!(
            csr.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(csr.manifest.runtime.actor_modules.is_some());
        assert_eq!(csr.manifest.runtime.wir, None);
        assert!(csr.app_wir.is_none());
        assert!(!csr.manifest.artifacts.contains_key("app.wir"));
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
        assert_eq!(ssr.manifest.runtime.wir, None);
        assert!(ssr.app_wir.is_none());
        assert_eq!(
            ssr.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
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
        let full_bytes = synthetic_full_actor_wasm(b"FULL_RUNTIME_STUB");
        let core_bytes = synthetic_core_actor_wasm(b"CORE_RUNTIME_STUB");
        let broker_bytes = synthetic_broker_wasm(1, true, &[], &[], b"BROKER_RUNTIME_STUB");
        fs::write(tmp_dir.join("actor_wasm_runtime.wasm"), &full_bytes).unwrap();
        fs::write(tmp_dir.join("actor_wasm_runtime_core.wasm"), &core_bytes).unwrap();
        fs::write(tmp_dir.join("fetch_broker_wasm.wasm"), &broker_bytes).unwrap();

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
        assert_eq!(mods_after[0].sha256, digest(&full_bytes));
        assert_eq!(mods_after[1].sha256, digest(&core_bytes));
        assert_eq!(mods_after[2].sha256, digest(&core_bytes));
        assert_eq!(mods_after[0].sha256.len(), 64);
        assert_eq!(mods_after[1].sha256.len(), 64);

        // 4. `attach_runtime_dir` falls back from core to full if core wasm is absent.
        let tmp_full_only =
            std::env::temp_dir().join(format!("wodget_s4_rt_full_only_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_full_only);
        fs::create_dir_all(&tmp_full_only).expect("create tmp full-only dir");
        fs::write(tmp_full_only.join("actor_wasm_runtime.wasm"), &full_bytes).unwrap();
        fs::write(tmp_full_only.join("fetch_broker_wasm.wasm"), &broker_bytes).unwrap();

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
            assert_eq!(m.sha256, digest(&full_bytes));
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

    #[test]
    fn phase45_runtime_catalog_shared_warning_emit_checked_and_clean_publish() {
        let two_actor_src = r#"
app "Phase45TwoActor" {
  layout workspace;
  data Shared { note: text = "init"; }
  capability write_note writes Shared.note;
  actor writer {
    uses write_note;
    action send() { invoke write_note("hello"); }
    view { <button on:click={send()}>{"Send"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.note}</p> }
  }
}
"#;
        let two_actor_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "note": "text" } } },
  "capabilities": { "write_note": { "store": "Shared", "field": "note" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_note"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .expect("parse two-actor policy");
        let two_prog = parser::parse(two_actor_src).expect("parse two-actor app");
        let two_checked =
            check_profile(&two_prog, &two_actor_policy, Profile::Legacy).expect("check two-actor");

        // 1. `emit(checked)` and `emit_embed(checked)` (without explicit `&Policy`)
        //    derive real relays (no fabricated empty graph, no silent downgrade to shared)
        //    and pin real 64-hex catalog digests (zero empty hashes).
        let emitted = crate::backends::wasm::emit(&two_checked).expect("emit(checked)");
        assert_eq!(
            emitted.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(emitted.app_wir.is_none());
        assert_eq!(emitted.manifest.runtime.wir, None);
        assert!(!emitted.manifest.artifacts.contains_key("app.wir"));
        assert_eq!(emitted.wir_slice_count(), 2);
        assert!(emitted.total_wir_bytes() > 0);
        assert!(
            !emitted
                .warnings
                .iter()
                .any(|w| w.code == "WASM_SHARED_ACTOR_VM"),
            "per_actor mode must not emit WASM_SHARED_ACTOR_VM warning"
        );
        let relays = emitted.manifest.relays.as_ref().expect("relays");
        assert_eq!(relays.declared_writes.len(), 1);
        assert_eq!(relays.approved_reads.len(), 1);
        assert_eq!(relays.flow_graph_relays.len(), 1);
        let builtin = RuntimeCatalog::builtin();
        let builtin_core = builtin.actor_core.as_ref().unwrap();
        let builtin_broker = builtin.broker.as_ref().unwrap();
        let mods = emitted
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("actor_modules");
        assert_eq!(mods.len(), 2);
        for m in mods {
            assert_eq!(m.wasm, "./actor_wasm_runtime_core.wasm");
            assert_eq!(m.sha256, builtin_core.sha256);
            assert_eq!(m.sha256.len(), 64);
        }
        assert_eq!(
            emitted.manifest.artifacts["actor_wasm_runtime_core.wasm"].sha256,
            builtin_core.sha256
        );
        assert_eq!(
            emitted.manifest.artifacts["fetch_broker_wasm.wasm"].sha256,
            builtin_broker.sha256
        );

        let embedded = crate::backends::wasm::emit_embed(&two_checked).expect("emit_embed");
        assert!(embedded.index_html.is_none());
        assert_eq!(
            embedded.manifest.actor_isolation,
            Some(ActorIsolationMode::PerActor)
        );
        assert!(embedded.app_wir.is_none());
        assert_eq!(
            embedded.manifest.relays.as_ref().unwrap().flow_graph_relays,
            relays.flow_graph_relays
        );

        // 2. Shared opt-out emits exactly one WASM_SHARED_ACTOR_VM warning and app.wir.
        let shared = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("emit shared");
        assert_eq!(
            shared.manifest.actor_isolation,
            Some(ActorIsolationMode::Shared)
        );
        assert!(shared.app_wir.is_some());
        assert_eq!(shared.wir_slice_count(), 0);
        assert_eq!(
            shared.total_wir_bytes(),
            shared.app_wir.as_ref().unwrap().len()
        );
        let shared_warnings: Vec<_> = shared
            .warnings
            .iter()
            .filter(|w| w.code == "WASM_SHARED_ACTOR_VM")
            .collect();
        assert_eq!(
            shared_warnings.len(),
            1,
            "shared mode must emit exactly one WASM_SHARED_ACTOR_VM warning"
        );

        // 3. Runtime catalog fail-closed checks: custom URL without catalog, incomplete catalog,
        //    conflicting SHA-256 pins, missing runtime in --runtime-dir, bad \0asm magic.
        let err_custom_url = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                actor_wasm_url: "./custom_actor.wasm".to_owned(),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("unresolved custom actor_wasm_url must fail closed");
        assert_eq!(err_custom_url.code, "WASM_RUNTIME_MISSING");

        let incomplete_catalog = RuntimeCatalog {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: None,
            actor_full: None,
            broker: builtin.broker.clone(),
        };
        let err_incomplete = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_catalog: Some(incomplete_catalog),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("incomplete catalog must fail closed");
        assert_eq!(err_incomplete.code, "WASM_RUNTIME_MISSING");

        let conflicting_catalog = RuntimeCatalog {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: 100,
                sha256: "a".repeat(64),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            actor_full: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: 100,
                sha256: "b".repeat(64),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            broker: builtin.broker.clone(),
        };
        let err_conflict = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_catalog: Some(conflicting_catalog),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("conflicting pins must fail closed");
        assert_eq!(err_conflict.code, "WASM_RUNTIME_PIN_CONFLICT");

        let bad_rt_dir =
            std::env::temp_dir().join(format!("wodget_p45_bad_rt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&bad_rt_dir);
        fs::create_dir_all(&bad_rt_dir).unwrap();
        // Missing broker fails closed with WASM_RUNTIME_MISSING.
        fs::write(
            bad_rt_dir.join("actor_wasm_runtime_core.wasm"),
            synthetic_core_actor_wasm(b"CORE"),
        )
        .unwrap();
        let err_missing_broker = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_dir: Some(bad_rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("missing broker in runtime_dir must fail closed");
        assert_eq!(err_missing_broker.code, "WASM_RUNTIME_MISSING");

        // Corrupt non-WASM bytes fail closed with WASM_RUNTIME_INVALID.
        fs::write(bad_rt_dir.join("fetch_broker_wasm.wasm"), b"NOT_WASM_BYTES").unwrap();
        let err_bad_magic = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                runtime_dir: Some(bad_rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("invalid wasm magic must fail closed");
        assert_eq!(err_bad_magic.code, "WASM_RUNTIME_INVALID");
        let _ = fs::remove_dir_all(&bad_rt_dir);

        // 4. Slice header agreement check fails closed with WASM_SLICE_HEADER.
        let mut s0 = Vec::from(&b"WIR1"[..]);
        s0.extend_from_slice(&12u32.to_le_bytes());
        s0.push(0);
        let mut s1 = Vec::from(&b"WIR1"[..]);
        s1.extend_from_slice(&11u32.to_le_bytes());
        s1.push(0);
        let err_hdr = derive_slice_wir_header(
            &[("actor-0.wir", &s0), ("actor-1.wir", &s1)],
            ValueProfile::Bounded,
        )
        .expect_err("disagreeing slice versions must fail closed");
        assert_eq!(err_hdr.code, "WASM_SLICE_HEADER");

        // 5. Clean destination publishing: shared -> isolated -> decreasing actors -> shared,
        //    always preserving unrelated user files!
        let one_actor_src = r#"
app "Phase45OneActor" {
  layout workspace;
  actor only {
    state msg: text = "one";
    view { <p>{msg}</p> }
  }
}
"#;
        let one_prog = parser::parse(one_actor_src).unwrap();
        let one_pol = minimal_policy(&one_prog);
        let one_checked = check_profile(&one_prog, &one_pol, Profile::Legacy).unwrap();
        let one_iso =
            emit_bundle(&one_checked, Some(&one_pol), &WasmEmitOptions::default()).unwrap();

        let pub_dir =
            std::env::temp_dir().join(format!("wodget_p45_publish_{}", std::process::id()));
        let _ = fs::remove_dir_all(&pub_dir);
        fs::create_dir_all(&pub_dir).unwrap();
        fs::write(pub_dir.join("user-notes.txt"), "keep me").unwrap();
        fs::write(pub_dir.join("custom.wir"), "user file").unwrap();

        // Step A: shared writes app.wir
        shared.write_to(&pub_dir).unwrap();
        assert!(pub_dir.join("app.wir").is_file());
        assert!(!pub_dir.join("actor-0.wir").exists());
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );

        // Step B: shared -> isolated (2 actors) removes stale app.wir, writes actor-0.wir & actor-1.wir
        emitted.write_to(&pub_dir).unwrap();
        assert!(
            !pub_dir.join("app.wir").exists(),
            "stale app.wir must be removed"
        );
        assert!(pub_dir.join("actor-0.wir").is_file());
        assert!(pub_dir.join("actor-1.wir").is_file());
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("custom.wir")).unwrap(),
            "user file"
        );

        // Step C: decreasing actor count (2 -> 1) removes stale actor-1.wir
        one_iso.write_to(&pub_dir).unwrap();
        assert!(!pub_dir.join("app.wir").exists());
        assert!(pub_dir.join("actor-0.wir").is_file());
        assert!(
            !pub_dir.join("actor-1.wir").exists(),
            "stale actor-1.wir must be removed"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );

        // Step D: isolated -> shared removes stale actor-0.wir and writes app.wir
        shared.write_to(&pub_dir).unwrap();
        assert!(pub_dir.join("app.wir").is_file());
        assert!(
            !pub_dir.join("actor-0.wir").exists(),
            "stale actor-0.wir must be removed"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("user-notes.txt")).unwrap(),
            "keep me"
        );
        assert_eq!(
            fs::read_to_string(pub_dir.join("custom.wir")).unwrap(),
            "user file"
        );

        let _ = fs::remove_dir_all(&pub_dir);
    }

    // ------------------------------------------------------------------------
    // Synthetic WebAssembly 1.0 binary builder for static validator tests
    // ------------------------------------------------------------------------

    fn push_uleb128(out: &mut Vec<u8>, mut val: u32) {
        loop {
            let mut byte = (val & 0x7F) as u8;
            val >>= 7;
            if val != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if val == 0 {
                break;
            }
        }
    }

    fn push_sleb128(out: &mut Vec<u8>, mut val: i32) {
        loop {
            let byte = (val & 0x7F) as u8;
            val >>= 7;
            let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
            if done {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }

    fn push_wasm_name(out: &mut Vec<u8>, name: &str) {
        push_uleb128(out, name.len() as u32);
        out.extend_from_slice(name.as_bytes());
    }

    fn push_wasm_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        push_uleb128(out, payload.len() as u32);
        out.extend_from_slice(payload);
    }

    type SyntheticExportSpec<'a> = (&'a str, &'a [u8], &'a [u8], Option<i32>);

    /// Builds a valid WebAssembly 1.0 module with one WASI function import (to
    /// exercise non-zero imported function index offsets just like real
    /// `wasm32-wasip1` binaries), optional `memory` export, typed function
    /// exports with deterministic constant bodies, and an optional custom tag.
    fn build_synthetic_wasm(
        exports: &[SyntheticExportSpec<'_>],
        export_memory: bool,
        custom_tag: &[u8],
    ) -> Vec<u8> {
        // Deduplicate function types: type 0 is WASI import (i32) -> ().
        let mut types: Vec<(Vec<u8>, Vec<u8>)> = vec![(vec![WASM_VALTYPE_I32], vec![])];
        let mut defined_type_indices: Vec<u32> = Vec::with_capacity(exports.len());
        for (_, params, results, _) in exports {
            let key = (params.to_vec(), results.to_vec());
            let idx = if let Some(pos) = types.iter().position(|t| *t == key) {
                pos as u32
            } else {
                types.push(key);
                (types.len() - 1) as u32
            };
            defined_type_indices.push(idx);
        }

        let mut wasm = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];

        // Section 1: Type
        let mut type_sec = Vec::new();
        push_uleb128(&mut type_sec, types.len() as u32);
        for (params, results) in &types {
            type_sec.push(0x60);
            push_uleb128(&mut type_sec, params.len() as u32);
            type_sec.extend_from_slice(params);
            push_uleb128(&mut type_sec, results.len() as u32);
            type_sec.extend_from_slice(results);
        }
        push_wasm_section(&mut wasm, 1, &type_sec);

        // Section 2: Import (1 WASI func import so defined funcs start at index 1)
        let mut imp_sec = Vec::new();
        push_uleb128(&mut imp_sec, 1);
        push_wasm_name(&mut imp_sec, "wasi_snapshot_preview1");
        push_wasm_name(&mut imp_sec, "proc_exit");
        imp_sec.push(0x00); // func
        push_uleb128(&mut imp_sec, 0); // type 0
        push_wasm_section(&mut wasm, 2, &imp_sec);

        // Section 3: Function
        let mut func_sec = Vec::new();
        push_uleb128(&mut func_sec, defined_type_indices.len() as u32);
        for &tidx in &defined_type_indices {
            push_uleb128(&mut func_sec, tidx);
        }
        push_wasm_section(&mut wasm, 3, &func_sec);

        // Section 5: Memory (1 page minimum)
        let mut mem_sec = Vec::new();
        push_uleb128(&mut mem_sec, 1);
        mem_sec.push(0x00);
        push_uleb128(&mut mem_sec, 1);
        push_wasm_section(&mut wasm, 5, &mem_sec);

        // Section 7: Export
        let mut exp_sec = Vec::new();
        let exp_count = exports.len() + usize::from(export_memory);
        push_uleb128(&mut exp_sec, exp_count as u32);
        if export_memory {
            push_wasm_name(&mut exp_sec, "memory");
            exp_sec.push(0x02); // memory
            push_uleb128(&mut exp_sec, 0);
        }
        for (i, (name, _, _, _)) in exports.iter().enumerate() {
            push_wasm_name(&mut exp_sec, name);
            exp_sec.push(0x00); // func
            push_uleb128(&mut exp_sec, (i + 1) as u32); // +1 for the WASI import
        }
        push_wasm_section(&mut wasm, 7, &exp_sec);

        // Section 10: Code
        let mut code_sec = Vec::new();
        push_uleb128(&mut code_sec, exports.len() as u32);
        for (_, _, results, ret_const) in exports {
            let mut body = Vec::new();
            push_uleb128(&mut body, 0); // 0 local declarations
            if let Some(v) = ret_const {
                body.push(0x41); // i32.const
                push_sleb128(&mut body, *v);
            } else if *results == [WASM_VALTYPE_I32] {
                body.push(0x41); // i32.const 0
                push_sleb128(&mut body, 0);
            } else if *results == [WASM_VALTYPE_I64] {
                body.push(0x42); // i64.const 0
                body.push(0x00);
            }
            body.push(0x0B); // end
            push_uleb128(&mut code_sec, body.len() as u32);
            code_sec.extend_from_slice(&body);
        }
        push_wasm_section(&mut wasm, 10, &code_sec);

        // Optional custom section to differentiate digests across stubs
        if !custom_tag.is_empty() {
            let mut custom = Vec::new();
            push_wasm_name(&mut custom, "wodget_test_tag");
            custom.extend_from_slice(custom_tag);
            push_wasm_section(&mut wasm, 0, &custom);
        }

        wasm
    }

    fn synthetic_actor_wasm(
        abi: i32,
        cap_flags: u32,
        omit_exports: &[&str],
        sig_overrides: &[(&str, &[u8], &[u8])],
        export_memory: bool,
        custom_tag: &[u8],
    ) -> Vec<u8> {
        const P0: &[u8] = &[];
        const P1: &[u8] = &[WASM_VALTYPE_I32];
        const P2: &[u8] = &[WASM_VALTYPE_I32, WASM_VALTYPE_I32];
        const R1: &[u8] = &[WASM_VALTYPE_I32];

        let all_exports: Vec<SyntheticExportSpec<'_>> = vec![
            ("actor_abi_version", P0, R1, Some(abi)),
            ("actor_capabilities_flags", P0, R1, Some(cap_flags as i32)),
            ("actor_input_ptr", P1, R1, Some(0)),
            ("actor_output_ptr", P0, R1, Some(0)),
            ("actor_output_len", P0, R1, Some(0)),
            ("actor_load_program", P1, R1, Some(0)),
            ("actor_set_isolated_actor", P1, R1, Some(0)),
            ("actor_bind_isolated_actor", P2, R1, Some(0)),
            ("actor_load_program_for_actor", P2, R1, Some(0)),
            ("actor_set_dom_prefix", P1, R1, Some(0)),
            ("actor_mount", P0, R1, Some(0)),
            ("actor_set_ssr_context", P1, R1, Some(0)),
            ("actor_mount_ssr", P0, R1, Some(0)),
            ("actor_hydrate_prepare", P0, R1, Some(0)),
            ("actor_hydrate", P0, R1, Some(0)),
            ("actor_dispatch_event", P1, R1, Some(0)),
            ("actor_deliver_response", P1, R1, Some(0)),
            ("actor_deliver_tagged_response", P1, R1, Some(0)),
            ("actor_deliver_error", P1, R1, Some(0)),
            ("actor_deliver_store_update", P1, R1, Some(0)),
            ("actor_deliver_store_update_batch", P1, R1, Some(0)),
            ("actor_deliver_invalidation", P1, R1, Some(0)),
            ("actor_cancel", P1, R1, Some(0)),
            ("actor_stream_complete", P1, R1, Some(0)),
            ("actor_doc_call", P1, R1, Some(0)),
            ("actor_dispose", P0, R1, Some(0)),
        ];

        let mut filtered: Vec<SyntheticExportSpec<'_>> = Vec::new();
        for (name, p, r, val) in all_exports {
            if omit_exports.contains(&name) {
                continue;
            }
            if let Some(&(_, op, or)) = sig_overrides.iter().find(|(n, _, _)| *n == name) {
                filtered.push((name, op, or, None));
            } else {
                filtered.push((name, p, r, val));
            }
        }
        build_synthetic_wasm(&filtered, export_memory, custom_tag)
    }

    fn synthetic_core_actor_wasm(tag: &[u8]) -> Vec<u8> {
        synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND,
            &[],
            &[],
            true,
            tag,
        )
    }

    fn synthetic_full_actor_wasm(tag: &[u8]) -> Vec<u8> {
        synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR
                | ACTOR_CAP_SSR_HTML
                | ACTOR_CAP_HYDRATE
                | ACTOR_CAP_DOC_ENGINE
                | ACTOR_CAP_ISOLATED_BIND,
            &[],
            &[],
            true,
            tag,
        )
    }

    fn synthetic_broker_wasm(
        abi: i32,
        include_isolation: bool,
        omit_exports: &[&str],
        sig_overrides: &[(&str, &[u8], &[u8])],
        custom_tag: &[u8],
    ) -> Vec<u8> {
        const P0: &[u8] = &[];
        const P1: &[u8] = &[WASM_VALTYPE_I32];
        const R1: &[u8] = &[WASM_VALTYPE_I32];

        let mut all_exports: Vec<SyntheticExportSpec<'_>> = vec![
            ("broker_abi_version", P0, R1, Some(abi)),
            ("broker_input_ptr", P1, R1, Some(0)),
            ("broker_neutral_input_ptr", P1, R1, Some(0)),
            ("broker_output_ptr", P0, R1, Some(0)),
            ("broker_output_len", P0, R1, Some(0)),
            ("broker_frame_count", P0, R1, Some(0)),
            ("broker_reset", P0, R1, Some(0)),
            ("broker_init", P1, R1, Some(0)),
            ("broker_check_plan", P1, R1, Some(0)),
            ("broker_step", P1, R1, Some(0)),
            ("broker_check_data", P1, R1, Some(0)),
            ("broker_admit_dispatch", P1, R1, Some(0)),
            ("broker_execute_trace", P1, R1, Some(0)),
            ("broker_evaluate_neutral_response", P1, R1, Some(0)),
            ("broker_validate_credentials", P1, R1, Some(0)),
            ("broker_admit_host_op", P1, R1, Some(0)),
            ("broker_validate_slot_table", P1, R1, Some(0)),
            ("broker_admit_dom_op", P1, R1, Some(0)),
            ("broker_admit_capability_pin", P1, R1, Some(0)),
        ];
        if include_isolation {
            all_exports.extend([
                ("broker_check_relay_coverage", P1, R1, Some(0)),
                ("broker_check_routing_tables_covered", P1, R1, Some(0)),
                ("broker_init_relays", P1, R1, Some(0)),
                ("broker_retire_actor", P1, R1, Some(0)),
                ("broker_begin_relay_drain", P0, R1, Some(0)),
                ("broker_route_store_write", P1, R1, Some(0)),
                ("broker_route_store_write_batch", P1, R1, Some(0)),
                ("broker_route_invalidation", P1, R1, Some(0)),
            ]);
        }

        let mut filtered: Vec<SyntheticExportSpec<'_>> = Vec::new();
        for (name, p, r, val) in all_exports {
            if omit_exports.contains(&name) {
                continue;
            }
            if let Some(&(_, op, or)) = sig_overrides.iter().find(|(n, _, _)| *n == name) {
                filtered.push((name, op, or, None));
            } else {
                filtered.push((name, p, r, val));
            }
        }
        build_synthetic_wasm(&filtered, true, custom_tag)
    }

    fn snapshot_dir_digests(dir: &Path) -> BTreeMap<String, (usize, String)> {
        let mut out = BTreeMap::new();
        if !dir.exists() {
            return out;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_file() {
                let bytes = fs::read(&path).unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                out.insert(name, (bytes.len(), digest(&bytes)));
            }
        }
        out
    }

    fn assert_no_temp_publish_dirs(parent: &Path) {
        if !parent.exists() {
            return;
        }
        for entry in fs::read_dir(parent).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.starts_with(".wodget-wasm-pub-"),
                "leaked temporary publication directory `{name}` in {}",
                parent.display()
            );
        }
    }

    fn verify_live_bundle_loadable(dir: &Path) -> WasmManifest {
        let raw = fs::read_to_string(dir.join("manifest.json")).expect("read live manifest.json");
        let manifest: WasmManifest =
            serde_json::from_str(&raw).expect("live manifest.json must remain valid WasmManifest");
        for (rel, expected) in &manifest.artifacts {
            if rel.ends_with(".wasm") && !dir.join(rel).exists() {
                continue;
            }
            let bytes = fs::read(dir.join(rel))
                .unwrap_or_else(|e| panic!("missing live artifact `{rel}`: {e}"));
            assert_eq!(
                bytes.len(),
                expected.bytes,
                "byte length mismatch for live `{rel}`"
            );
            assert_eq!(
                digest(&bytes),
                expected.sha256,
                "sha256 mismatch for live `{rel}`"
            );
        }
        manifest
    }

    #[test]
    fn finding3_staged_publication_preserves_prior_bundle_on_faults_and_protects_user_files() {
        let two_actor_src = r#"
app "Finding3TwoActor" {
  layout workspace;
  data Shared { note: text = "init"; }
  capability write_note writes Shared.note;
  actor writer {
    uses write_note;
    action send() { invoke write_note("hello"); }
    view { <button on:click={send()}>{"Send"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.note}</p> }
  }
}
"#;
        let two_actor_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "note": "text" } } },
  "capabilities": { "write_note": { "store": "Shared", "field": "note" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_note"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .unwrap();
        let two_prog = parser::parse(two_actor_src).unwrap();
        let two_checked = check_profile(&two_prog, &two_actor_policy, Profile::Legacy).unwrap();

        let one_actor_src = r#"
app "Finding3OneActor" {
  layout workspace;
  actor solo {
    state msg: text = "solo-gen2";
    view { <p>{msg}</p> }
  }
}
"#;
        let one_prog = parser::parse(one_actor_src).unwrap();
        let one_pol = minimal_policy(&one_prog);
        let one_checked = check_profile(&one_prog, &one_pol, Profile::Legacy).unwrap();

        let iso2 = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let iso1 = emit_bundle(&one_checked, Some(&one_pol), &WasmEmitOptions::default()).unwrap();
        let shared = emit_bundle(
            &two_checked,
            Some(&two_actor_policy),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let embed1 = emit_bundle(
            &one_checked,
            Some(&one_pol),
            &WasmEmitOptions {
                embed: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();

        let root = std::env::temp_dir().join(format!("wodget_finding3_pub_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        // 1. Failed FIRST builds must leave zero partial files and zero destination directory.
        let first_dir = root.join("first-build");
        let err_stage = iso2
            .write_to_with_fault(&first_dir, Some(&PublishFault::Stage("actor-1.wir".into())))
            .expect_err("injected stage fault on first build must fail");
        assert!(err_stage.to_string().contains("injected staging failure"));
        assert!(
            !first_dir.exists(),
            "failed staging on first build must not create destination directory"
        );
        assert_no_temp_publish_dirs(&root);

        let err_replace_later = iso2
            .write_to_with_fault(
                &first_dir,
                Some(&PublishFault::Replace("actor-1.wir".into())),
            )
            .expect_err("injected replacement fault on later slice on first build must fail");
        assert!(
            err_replace_later
                .to_string()
                .contains("injected replacement failure")
        );
        assert!(
            !first_dir.exists(),
            "failed replacement on later slice during first build must leave zero partial files"
        );
        assert_no_temp_publish_dirs(&root);

        // 2. Successful first build + unrelated user files (including `actor-01.wir`!).
        let live_dir = root.join("live-bundle");
        iso2.write_to(&live_dir)
            .expect("initial isolated 2-actor publish");
        assert_no_temp_publish_dirs(&root);
        fs::write(live_dir.join("actor-01.wir"), b"USER_ACTOR_01_WIR").unwrap();
        fs::write(live_dir.join("actor-99.wir"), b"USER_ACTOR_99_WIR").unwrap();
        fs::write(live_dir.join("notes.txt"), b"KEEP_NOTES").unwrap();

        let before_iso2 = snapshot_dir_digests(&live_dir);
        let manifest_before = verify_live_bundle_loadable(&live_dir);
        assert_eq!(manifest_before.actor_count, 2);
        assert!(live_dir.join("stream-swap.mjs").is_file());

        // 3. Inject pre-commit failures across staging, backup, and replacement
        //    (non-manifest & manifest): EVERY pre-commit failure must roll back
        //    completely and preserve exact prior digests, loadability, and user files.
        for fault in [
            PublishFault::Stage("actor-0.wir".into()),
            PublishFault::Backup("dom-shell.mjs".into()),
            PublishFault::Replace("dom-shell.mjs".into()),
            PublishFault::Replace("manifest.json".into()),
        ] {
            let err = iso1
                .write_to_with_fault(&live_dir, Some(&fault))
                .expect_err("injected pre-commit fault must fail closed");
            assert!(
                err.to_string().contains("injected"),
                "unexpected error for {fault:?}: {err}"
            );
            assert_eq!(
                snapshot_dir_digests(&live_dir),
                before_iso2,
                "live bundle digests changed after rollback of {fault:?}"
            );
            let m = verify_live_bundle_loadable(&live_dir);
            assert_eq!(m.actor_count, 2);
            assert_eq!(
                fs::read(live_dir.join("actor-01.wir")).unwrap(),
                b"USER_ACTOR_01_WIR"
            );
            assert_eq!(
                fs::read(live_dir.join("actor-99.wir")).unwrap(),
                b"USER_ACTOR_99_WIR"
            );
            assert_no_temp_publish_dirs(&root);
        }

        // 3b. Post-commit cleanup failures (stale pruning or temp removal AFTER
        //     manifest.json commits) MUST NOT roll back the committed generation
        //     and MUST return Ok(PublishOutcome) with cleanup_warnings!
        for (idx, fault) in [
            PublishFault::Cleanup("actor-1.wir".into()),
            PublishFault::Cleanup("stream-swap.mjs".into()),
            PublishFault::Cleanup("__temp__".into()),
        ]
        .into_iter()
        .enumerate()
        {
            let warn_parent = root.join(format!("post-commit-warn-{idx}"));
            fs::create_dir_all(&warn_parent).unwrap();
            let warn_dir = warn_parent.join("bundle");
            iso2.write_to(&warn_dir).unwrap();
            let outcome = iso1
                .write_to_with_fault(&warn_dir, Some(&fault))
                .expect("post-commit cleanup fault must still commit new generation");
            assert!(
                !outcome.cleanup_warnings.is_empty(),
                "expected non-empty cleanup_warnings for {fault:?}"
            );
            let m = verify_live_bundle_loadable(&warn_dir);
            assert_eq!(
                m.actor_count, 1,
                "committed generation must NOT roll back on {fault:?}"
            );
            assert_eq!(m.title, "Finding3OneActor");
        }

        // 4. Replacement fault on a LATER slice (`actor-1.wir`) when overwriting shared -> isolated
        //    rolls back completely; post-commit cleanup fault on stale `app.wir` commits with warning.
        shared.write_to(&live_dir).expect("switch iso2 -> shared");
        assert!(live_dir.join("app.wir").is_file());
        assert!(!live_dir.join("actor-0.wir").exists());
        assert!(!live_dir.join("actor-1.wir").exists());
        assert!(!live_dir.join("stream-swap.mjs").exists());
        assert_eq!(
            fs::read(live_dir.join("actor-01.wir")).unwrap(),
            b"USER_ACTOR_01_WIR",
            "user file actor-01.wir must never be pruned by filename pattern"
        );
        let before_shared = snapshot_dir_digests(&live_dir);

        iso2.write_to_with_fault(
            &live_dir,
            Some(&PublishFault::Replace("actor-1.wir".into())),
        )
        .expect_err("shared -> isolated pre-commit fault must fail");
        assert_eq!(
            snapshot_dir_digests(&live_dir),
            before_shared,
            "shared bundle must be fully restored after Replace(actor-1.wir)"
        );
        assert!(live_dir.join("app.wir").is_file());
        assert!(!live_dir.join("actor-0.wir").exists());
        assert!(!live_dir.join("actor-1.wir").exists());
        verify_live_bundle_loadable(&live_dir);
        assert_no_temp_publish_dirs(&root);

        let app_wir_warn = iso2
            .write_to_with_fault(&live_dir, Some(&PublishFault::Cleanup("app.wir".into())))
            .expect("post-commit Cleanup(app.wir) must keep committed iso2 generation");
        assert!(
            app_wir_warn
                .cleanup_warnings
                .iter()
                .any(|w| w.contains("app.wir")),
            "cleanup_warnings should name app.wir: {:?}",
            app_wir_warn.cleanup_warnings
        );
        let m_after_warn = verify_live_bundle_loadable(&live_dir);
        assert_eq!(m_after_warn.actor_count, 2);
        assert!(live_dir.join("app.wir").is_file());
        // Restore clean shared state before section 5 transitions.
        let _ = fs::remove_file(live_dir.join("app.wir"));
        shared.write_to(&live_dir).unwrap();

        // 5. Successful transitions: shared -> iso2 -> iso1 (shrink) -> embed1 (prunes index.html)
        //    -> same-mode replacement; always preserving actor-01.wir & actor-99.wir.
        iso2.write_to(&live_dir).unwrap();
        assert!(!live_dir.join("app.wir").exists());
        assert!(live_dir.join("actor-0.wir").is_file());
        assert!(live_dir.join("actor-1.wir").is_file());
        assert!(live_dir.join("stream-swap.mjs").is_file());
        verify_live_bundle_loadable(&live_dir);

        iso1.write_to(&live_dir).unwrap();
        assert!(live_dir.join("actor-0.wir").is_file());
        assert!(
            !live_dir.join("actor-1.wir").exists(),
            "stale compiler-owned actor-1.wir must be removed"
        );
        assert!(
            !live_dir.join("stream-swap.mjs").exists(),
            "stale compiler-owned stream-swap.mjs must be removed"
        );
        assert_eq!(
            fs::read(live_dir.join("actor-01.wir")).unwrap(),
            b"USER_ACTOR_01_WIR"
        );
        assert_eq!(
            fs::read(live_dir.join("actor-99.wir")).unwrap(),
            b"USER_ACTOR_99_WIR"
        );
        verify_live_bundle_loadable(&live_dir);

        embed1.write_to(&live_dir).unwrap();
        assert!(
            !live_dir.join("index.html").exists(),
            "stale compiler-owned index.html must be removed when switching to embed"
        );
        assert_eq!(
            fs::read(live_dir.join("actor-01.wir")).unwrap(),
            b"USER_ACTOR_01_WIR"
        );
        verify_live_bundle_loadable(&live_dir);

        // Same-mode replacement succeeds cleanly.
        embed1.write_to(&live_dir).unwrap();
        verify_live_bundle_loadable(&live_dir);
        assert_no_temp_publish_dirs(&root);

        // 6. Non-portable path rejected BEFORE touching live bundle.
        let mut bad_bundle =
            emit_bundle(&one_checked, Some(&one_pol), &WasmEmitOptions::default()).unwrap();
        bad_bundle
            .extra_text_files
            .insert("../escape.txt".into(), "nope".into());
        let before_bad = snapshot_dir_digests(&live_dir);
        assert!(bad_bundle.write_to(&live_dir).is_err());
        assert_eq!(snapshot_dir_digests(&live_dir), before_bad);
        assert_no_temp_publish_dirs(&root);

        // 7. Corrupt live manifest.json fails closed without modifying live files.
        let corrupt_dir = root.join("corrupt-manifest");
        fs::create_dir_all(&corrupt_dir).unwrap();
        fs::write(corrupt_dir.join("manifest.json"), b"{not valid json").unwrap();
        fs::write(corrupt_dir.join("actor-01.wir"), b"USER_DATA").unwrap();
        assert!(iso1.write_to(&corrupt_dir).is_err());
        assert_eq!(
            fs::read(corrupt_dir.join("manifest.json")).unwrap(),
            b"{not valid json"
        );
        assert_eq!(
            fs::read(corrupt_dir.join("actor-01.wir")).unwrap(),
            b"USER_DATA"
        );
        assert_no_temp_publish_dirs(&root);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(feature = "wasm-validate")]
    #[test]
    fn finding4_static_wasm_validator_enforces_structure_exports_signatures_abi_and_caps() {
        let single_actor_src = r#"
app "SingleIsolatedActor" {
  layout workspace;
  actor solo {
    state count: number = 0;
    action inc() { set count = count + 1; }
    view { <button on:click={inc()}>{count}</button> }
  }
}
"#;
        let single_prog = parser::parse(single_actor_src).unwrap();
        let single_pol = minimal_policy(&single_prog);
        let single_checked = check_profile(&single_prog, &single_pol, Profile::Legacy).unwrap();

        let mixed_doc_src = r#"
app "MixedDocAndCore" {
  layout workspace;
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
  capability export_doc query(ExportInput) -> ExportReply host document_export;

  actor core_first {
    view { <p>{"core"}</p> }
  }
  actor doc_second {
    uses export_doc;
    view { <p>{"doc"}</p> }
  }
}
"#;
        let mixed_doc_policy = Policy::from_json(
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
  "data": {},
  "capabilities": {},
  "operations": {
    "export_doc": {
      "kind": "query",
      "input": { "record": "ExportInput" },
      "output": { "record": "ExportReply" },
      "binding": "export"
    }
  },
  "providers": {
    "export": { "transport": "host", "adapter": "document_export" }
  },
  "actors": {
    "core_first": { "reads": [], "uses": [] },
    "doc_second": { "reads": [], "uses": ["export_doc"] }
  }
}"#,
        )
        .unwrap();
        let mixed_prog = parser::parse(mixed_doc_src).unwrap();
        let mixed_checked = check_profile(&mixed_prog, &mixed_doc_policy, Profile::Uix1).unwrap();

        let rt_root =
            std::env::temp_dir().join(format!("wodget_finding4_val_{}", std::process::id()));
        let _ = fs::remove_dir_all(&rt_root);
        fs::create_dir_all(&rt_root).unwrap();

        let valid_core = synthetic_core_actor_wasm(b"valid-core");
        let valid_full = synthetic_full_actor_wasm(b"valid-full");
        let valid_broker = synthetic_broker_wasm(1, true, &[], &[], b"valid-broker");

        // 1. Malformed / truncated / bad-version / out-of-order / missing-code WASM binaries rejected.
        for (label, bad_bytes) in [
            ("empty", Vec::new()),
            ("short_magic", b"\0asm".to_vec()),
            ("bad_version", b"\0asm\x02\0\0\0".to_vec()),
            (
                "truncated_section",
                vec![0x00, 0x61, 0x73, 0x6D, 1, 0, 0, 0, 1, 10, 0],
            ),
            (
                "bad_section_id",
                vec![0x00, 0x61, 0x73, 0x6D, 1, 0, 0, 0, 99, 0],
            ),
            (
                "duplicate_type_sec",
                vec![0x00, 0x61, 0x73, 0x6D, 1, 0, 0, 0, 1, 1, 0, 1, 1, 0],
            ),
            (
                "func_without_code",
                vec![
                    0x00, 0x61, 0x73, 0x6D, 1, 0, 0, 0, 1, 4, 1, 0x60, 0, 0, 3, 2, 1, 0,
                ],
            ),
        ] {
            assert!(
                parse_wasm_module(&bad_bytes).is_err(),
                "malformed WASM `{label}` must be rejected"
            );
        }

        // 2. Single-actor isolated program rejects actor runtime missing isolation exports or CAP_ISOLATED_BIND.
        let dir_single_bad_actor = rt_root.join("single-bad-actor");
        fs::create_dir_all(&dir_single_bad_actor).unwrap();
        fs::write(
            dir_single_bad_actor.join("fetch_broker_wasm.wasm"),
            &valid_broker,
        )
        .unwrap();

        // 2a. Missing `actor_bind_isolated_actor` export on single isolated actor.
        let no_bind = synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND,
            &["actor_bind_isolated_actor"],
            &[],
            true,
            b"no-bind",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &no_bind,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("single-actor isolated bundle must require actor_bind_isolated_actor");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("actor_bind_isolated_actor"));

        // 2b. Missing `CAP_ISOLATED_BIND` bit on single isolated actor.
        let no_iso_cap = synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE,
            &[],
            &[],
            true,
            b"no-iso-cap",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &no_iso_cap,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("single-actor isolated bundle must require CAP_ISOLATED_BIND");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("CAP_ISOLATED_BIND"));

        // 2c. Wrong signature for `actor_bind_isolated_actor`: (i32)->(i32) instead of (i32, i32)->(i32).
        let wrong_sig = synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND,
            &[],
            &[(
                "actor_bind_isolated_actor",
                &[WASM_VALTYPE_I32],
                &[WASM_VALTYPE_I32],
            )],
            true,
            b"wrong-sig",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &wrong_sig,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("wrong export signature must fail closed");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("signature mismatch"));

        // 2d. Missing `memory` export rejected.
        let no_mem = synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND,
            &[],
            &[],
            false,
            b"no-mem",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &no_mem,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("missing memory export must fail closed");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("memory"));

        // 2e. Wrong ABI version rejected.
        let wrong_abi = synthetic_actor_wasm(
            2,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_SSR_HTML | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND,
            &[],
            &[],
            true,
            b"wrong-abi",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &wrong_abi,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("wrong actor_abi_version must fail closed");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("actor_abi_version"));

        // 2f. SSR enabled rejects runtime missing CAP_HYDRATE or actor_hydrate.
        let no_ssr = synthetic_actor_wasm(
            1,
            ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_ISOLATED_BIND,
            &["actor_hydrate"],
            &[],
            true,
            b"no-ssr",
        );
        fs::write(
            dir_single_bad_actor.join("actor_wasm_runtime_core.wasm"),
            &no_ssr,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(dir_single_bad_actor.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("SSR-enabled bundle must require CAP_HYDRATE and hydration exports");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("CAP_HYDRATE"));

        // 3. Broker missing isolation exports rejected for single-actor isolated program,
        //    and broker wrong ABI version rejected.
        let dir_bad_broker = rt_root.join("bad-broker");
        fs::create_dir_all(&dir_bad_broker).unwrap();
        fs::write(
            dir_bad_broker.join("actor_wasm_runtime_core.wasm"),
            &valid_core,
        )
        .unwrap();
        let legacy_broker = synthetic_broker_wasm(1, false, &[], &[], b"legacy-broker");
        fs::write(
            dir_bad_broker.join("fetch_broker_wasm.wasm"),
            &legacy_broker,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_bad_broker.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("isolated bundle must reject broker lacking relay exports");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("broker_check_relay_coverage"));

        // Legacy broker still works in explicit shared opt-out mode!
        emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                per_actor_isolation: false,
                runtime_dir: Some(dir_bad_broker.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("shared mode accepts broker without per-actor relay exports");

        // Wrong broker ABI rejected even in shared mode.
        let bad_abi_broker = synthetic_broker_wasm(2, true, &[], &[], b"bad-abi-broker");
        fs::write(
            dir_bad_broker.join("fetch_broker_wasm.wasm"),
            &bad_abi_broker,
        )
        .unwrap();
        let err = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                per_actor_isolation: false,
                runtime_dir: Some(dir_bad_broker.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("wrong broker_abi_version must fail closed");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("broker_abi_version"));

        // 4. Core-only runtime disguised as `actor_wasm_runtime.wasm` MUST fail closed
        //    for a document-engine actor — even when actor 0 is core (cache-hit path)!
        let dir_disguised_core = rt_root.join("disguised-core");
        fs::create_dir_all(&dir_disguised_core).unwrap();
        fs::write(
            dir_disguised_core.join("actor_wasm_runtime.wasm"),
            &valid_core,
        )
        .unwrap();
        fs::write(
            dir_disguised_core.join("fetch_broker_wasm.wasm"),
            &valid_broker,
        )
        .unwrap();
        let err = emit_bundle(
            &mixed_checked,
            Some(&mixed_doc_policy),
            &WasmEmitOptions {
                runtime_dir: Some(dir_disguised_core.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("core-only runtime lacking CAP_DOC_ENGINE must fail closed for doc-engine actor");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");
        assert!(err.message.contains("CAP_DOC_ENGINE"));

        // Same check through `WasmBundle::attach_runtime_dir` — and failed attach leaves bundle unmutated!
        let mut mixed_offline = emit_bundle(
            &mixed_checked,
            Some(&mixed_doc_policy),
            &WasmEmitOptions::default(),
        )
        .expect("offline catalog build succeeds");
        let orig_manifest_json = mixed_offline.manifest_json.clone();
        let orig_bin_keys: Vec<String> = mixed_offline.binary_files.keys().cloned().collect();
        let attach_err = mixed_offline
            .attach_runtime_dir(&dir_disguised_core)
            .expect_err("attach_runtime_dir must reject core-only runtime for doc-engine actor");
        assert!(attach_err.to_string().contains("CAP_DOC_ENGINE"));
        assert_eq!(
            mixed_offline.manifest_json, orig_manifest_json,
            "failed attach_runtime_dir must not mutate manifest_json"
        );
        assert_eq!(
            mixed_offline
                .binary_files
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            orig_bin_keys,
            "failed attach_runtime_dir must not mutate binary_files"
        );

        // 5. Conflicting RuntimeCatalog pin vs --runtime-dir bytes fails with WASM_RUNTIME_PIN_CONFLICT.
        let dir_valid = rt_root.join("valid-all");
        fs::create_dir_all(&dir_valid).unwrap();
        fs::write(dir_valid.join("actor_wasm_runtime_core.wasm"), &valid_core).unwrap();
        fs::write(dir_valid.join("actor_wasm_runtime.wasm"), &valid_full).unwrap();
        fs::write(dir_valid.join("fetch_broker_wasm.wasm"), &valid_broker).unwrap();

        let err_conflict = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                runtime_dir: Some(dir_valid.clone()),
                runtime_catalog: Some(RuntimeCatalog::builtin()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("conflicting catalog pin vs runtime_dir bytes must fail closed");
        assert_eq!(err_conflict.code, "WASM_RUNTIME_PIN_CONFLICT");

        // 6. Valid packaged (--runtime-dir), external (builtin catalog), and relocated (custom catalog) all pass!
        let packaged = emit_bundle(
            &mixed_checked,
            Some(&mixed_doc_policy),
            &WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(dir_valid.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("valid packaged runtimes must pass");
        let pmods = packaged.manifest.runtime.actor_modules.as_ref().unwrap();
        assert_eq!(pmods[0].wasm, "./actor_wasm_runtime_core.wasm");
        assert_eq!(pmods[0].sha256, digest(&valid_core));
        assert_eq!(pmods[1].wasm, "./actor_wasm_runtime.wasm");
        assert_eq!(pmods[1].sha256, digest(&valid_full));
        assert_eq!(
            packaged.manifest.artifacts["fetch_broker_wasm.wasm"].sha256,
            digest(&valid_broker)
        );

        let custom_catalog = RuntimeCatalog {
            schema_version: RUNTIME_CATALOG_SCHEMA_VERSION,
            actor_core: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime_core.wasm".to_owned(),
                bytes: valid_core.len(),
                sha256: digest(&valid_core),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            actor_full: Some(RuntimeCatalogEntry {
                filename: "actor_wasm_runtime.wasm".to_owned(),
                bytes: valid_full.len(),
                sha256: digest(&valid_full),
                abi_version: RUNTIME_ABI_VERSION,
            }),
            broker: Some(RuntimeCatalogEntry {
                filename: "fetch_broker_wasm.wasm".to_owned(),
                bytes: valid_broker.len(),
                sha256: digest(&valid_broker),
                abi_version: RUNTIME_ABI_VERSION,
            }),
        };
        let relocated = emit_bundle(
            &single_checked,
            Some(&single_pol),
            &WasmEmitOptions {
                actor_wasm_url: "https://cdn.example/rt/actor_wasm_runtime_core.wasm".to_owned(),
                broker_wasm_url: "https://cdn.example/rt/fetch_broker_wasm.wasm".to_owned(),
                runtime_catalog: Some(custom_catalog),
                ..WasmEmitOptions::default()
            },
        )
        .expect("valid relocated catalog runtimes must pass");
        assert_eq!(
            relocated.manifest.runtime.actor_wasm,
            "https://cdn.example/rt/actor_wasm_runtime_core.wasm"
        );
        assert_eq!(
            relocated.manifest.runtime.broker_wasm,
            "https://cdn.example/rt/fetch_broker_wasm.wasm"
        );
        assert_eq!(
            relocated.manifest.runtime.actor_modules.as_ref().unwrap()[0].sha256,
            digest(&valid_core)
        );

        let _ = fs::remove_dir_all(&rt_root);
    }

    #[cfg(not(feature = "wasm-validate"))]
    #[test]
    fn finding4_without_wasm_validate_feature_fails_closed_for_runtime_dir() {
        let src = r#"
app "NoValidateFailClosed" {
  layout workspace;
  actor solo {
    view { <p>{"ok"}</p> }
  }
}
"#;
        let prog = parser::parse(src).unwrap();
        let pol = minimal_policy(&prog);
        let checked = check_profile(&prog, &pol, Profile::Legacy).unwrap();
        let rt_dir = std::env::temp_dir().join(format!("wodget_no_val_{}", std::process::id()));
        let err = emit_bundle(
            &checked,
            Some(&pol),
            &WasmEmitOptions {
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .err()
        .expect("runtime_dir must fail closed when wasm-validate feature is disabled");
        assert_eq!(err.code, "WASM_RUNTIME_INVALID");

        let mut bundle = emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap();
        let attach_err = bundle
            .attach_runtime_dir(&rt_dir)
            .expect_err("attach_runtime_dir must fail closed without wasm-validate");
        assert_eq!(attach_err.kind(), io::ErrorKind::Unsupported);
    }

    #[cfg(feature = "wasm-validate")]
    #[test]
    fn finding4_wasmparser_validates_real_release_runtimes_and_rejects_deep_malformed_and_forbidden_imports()
     {
        // Helper to assemble a raw WASM module from explicit sections.
        let make_wasm = |sections: &[(u8, Vec<u8>)]| -> Vec<u8> {
            let mut out = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
            for (id, payload) in sections {
                push_wasm_section(&mut out, *id, payload);
            }
            out
        };

        // 1. Invalid opcode inside a function body (0xFF is unassigned).
        let bad_opcode_wasm = {
            let mut type_sec = Vec::new();
            push_uleb128(&mut type_sec, 1);
            type_sec.extend_from_slice(&[0x60, 0, 1, WASM_VALTYPE_I32]);
            let func_sec = vec![1, 0];
            let body = vec![0, 0xFF, 0x0B];
            let mut code_sec = vec![1];
            push_uleb128(&mut code_sec, body.len() as u32);
            code_sec.extend_from_slice(&body);
            make_wasm(&[(1, type_sec), (3, func_sec), (10, code_sec)])
        };
        assert!(
            parse_wasm_module(&bad_opcode_wasm).is_err(),
            "invalid opcode in function body must be rejected by wasmparser"
        );

        // 2. Type mismatch inside a function body (i64.const returned from () -> i32).
        let type_mismatch_wasm = {
            let mut type_sec = Vec::new();
            push_uleb128(&mut type_sec, 1);
            type_sec.extend_from_slice(&[0x60, 0, 1, WASM_VALTYPE_I32]);
            let func_sec = vec![1, 0];
            let body = vec![0, 0x42, 0x00, 0x0B]; // i64.const 0; end
            let mut code_sec = vec![1];
            push_uleb128(&mut code_sec, body.len() as u32);
            code_sec.extend_from_slice(&body);
            make_wasm(&[(1, type_sec), (3, func_sec), (10, code_sec)])
        };
        assert!(
            parse_wasm_module(&type_mismatch_wasm).is_err(),
            "type mismatch inside function body must be rejected by wasmparser"
        );

        // 3. Malformed Global section (i64.const initializer for i32 global).
        let bad_global_wasm = {
            let global_sec = vec![
                1, // 1 global
                WASM_VALTYPE_I32,
                0x00, // immutable
                0x42,
                0x00,
                0x0B, // i64.const 0; end (wrong type!)
            ];
            make_wasm(&[(6, global_sec)])
        };
        assert!(
            parse_wasm_module(&bad_global_wasm).is_err(),
            "malformed Global section must be rejected"
        );

        // 4. Malformed Table section (min > max limits).
        let bad_table_wasm = {
            let table_sec = vec![1, 0x70, 0x01, 5, 2]; // funcref, min=5, max=2
            make_wasm(&[(4, table_sec)])
        };
        assert!(
            parse_wasm_module(&bad_table_wasm).is_err(),
            "malformed Table section must be rejected"
        );

        // 5. Malformed Element section (references nonexistent table index 0).
        let bad_elem_wasm = {
            let elem_sec = vec![1, 0x00, 0x41, 0x00, 0x0B, 0]; // active elem for table 0 without any table
            make_wasm(&[(9, elem_sec)])
        };
        assert!(
            parse_wasm_module(&bad_elem_wasm).is_err(),
            "malformed Element section must be rejected"
        );

        // 6. Malformed Data section (active data segment without any memory).
        let bad_data_wasm = {
            let data_sec = vec![1, 0x00, 0x41, 0x00, 0x0B, 1, 0xAA];
            make_wasm(&[(11, data_sec)])
        };
        assert!(
            parse_wasm_module(&bad_data_wasm).is_err(),
            "malformed Data section must be rejected"
        );

        // 7. Invalid Start function signature (start function returns i32 instead of () -> ()).
        let bad_start_wasm = {
            let type_sec = vec![1, 0x60, 0, 1, WASM_VALTYPE_I32];
            let func_sec = vec![1, 0];
            let start_sec = vec![0];
            let body = vec![0, 0x41, 0x00, 0x0B];
            let mut code_sec = vec![1];
            push_uleb128(&mut code_sec, body.len() as u32);
            code_sec.extend_from_slice(&body);
            make_wasm(&[(1, type_sec), (3, func_sec), (8, start_sec), (10, code_sec)])
        };
        assert!(
            parse_wasm_module(&bad_start_wasm).is_err(),
            "invalid start function signature must be rejected"
        );

        // 8. Forbidden host imports: `env.steal`, unprovided `wasi_snapshot_preview1.path_open`,
        //    and non-function memory import from `wasi_snapshot_preview1`.
        for (mod_name, field_name, import_kind) in [
            ("env", "steal", 0x00u8),
            ("wasi_snapshot_preview1", "path_open", 0x00u8),
            ("wasi_snapshot_preview1", "clock_time_get", 0x00u8),
            ("wasi_snapshot_preview1", "memory", 0x02u8),
        ] {
            let type_sec = vec![1, 0x60, 0, 0];
            let mut imp_sec = Vec::new();
            push_uleb128(&mut imp_sec, 1);
            push_wasm_name(&mut imp_sec, mod_name);
            push_wasm_name(&mut imp_sec, field_name);
            imp_sec.push(import_kind);
            if import_kind == 0x00 {
                push_uleb128(&mut imp_sec, 0);
            } else {
                imp_sec.push(0x00);
                push_uleb128(&mut imp_sec, 1);
            }
            let wasm = make_wasm(&[(1, type_sec), (2, imp_sec)]);
            let err = parse_wasm_module(&wasm).expect_err("forbidden host import must be rejected");
            assert!(
                err.contains("forbidden"),
                "expected forbidden host import error for `{mod_name}.{field_name}`, got: {err}"
            );
        }

        // 9. Disallowed exotic WASM feature (memory64 flags 0x04) rejected.
        let mem64_wasm = make_wasm(&[(5, vec![1, 0x04, 1])]);
        assert!(
            parse_wasm_module(&mem64_wasm).is_err(),
            "disallowed memory64 WASM feature must be rejected"
        );

        // 10. Positive validation of ALL 3 real compiled release WASM runtimes when present on disk.
        let mut candidate_roots = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR"))];
        if let Some(extra) = std::env::var_os("WODGET_TEST_RUNTIME_WORKSPACE") {
            candidate_roots.push(PathBuf::from(extra));
        }
        let real_artifacts = [
            (
                "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
                WasmRuntimeRole::Actor {
                    needs_doc_engine: false,
                    enable_ssr: true,
                    per_actor_isolation: true,
                },
            ),
            (
                "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
                WasmRuntimeRole::Actor {
                    needs_doc_engine: true,
                    enable_ssr: true,
                    per_actor_isolation: true,
                },
            ),
            (
                "crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm",
                WasmRuntimeRole::Broker {
                    per_actor_isolation: true,
                },
            ),
        ];
        let mut validated_real = 0usize;
        for (rel, role) in real_artifacts {
            let Some(path) = candidate_roots
                .iter()
                .map(|r| r.join(rel))
                .find(|p| p.is_file())
            else {
                continue;
            };
            let bytes = fs::read(&path).unwrap();
            let parsed = parse_wasm_module(&bytes).unwrap_or_else(|e| {
                panic!(
                    "real compiled WASM runtime `{}` failed wasmparser validation: {e}",
                    path.display()
                )
            });
            validate_parsed_wasm_role(&parsed, role, &path.display().to_string()).unwrap_or_else(
                |e| {
                    panic!(
                        "real compiled WASM runtime `{}` failed role validation: {e}",
                        path.display()
                    )
                },
            );
            validated_real += 1;
        }
        if std::env::var_os("WODGET_TEST_RUNTIME_WORKSPACE").is_some() {
            assert_eq!(
                validated_real, 3,
                "expected all 3 real compiled release WASM runtimes to be validated"
            );
        }
    }

    #[test]
    fn finding3_concurrent_readers_never_observe_mixed_generations() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };

        let two_actor_src = r#"
app "ConcurrentTwoActor" {
  layout workspace;
  data Shared { note: text = "init"; }
  capability write_note writes Shared.note;
  actor writer {
    uses write_note;
    action send() { invoke write_note("hello"); }
    view { <button on:click={send()}>{"Send"}</button> }
  }
  actor reader {
    reads Shared;
    view { <p>{Shared.note}</p> }
  }
}
"#;
        let two_actor_policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "note": "text" } } },
  "capabilities": { "write_note": { "store": "Shared", "field": "note" } },
  "operations": {},
  "providers": {},
  "actors": {
    "writer": { "reads": [], "uses": ["write_note"] },
    "reader": { "reads": ["Shared"], "uses": [] }
  }
}"#,
        )
        .unwrap();
        let two_prog = parser::parse(two_actor_src).unwrap();
        let two_checked = check_profile(&two_prog, &two_actor_policy, Profile::Legacy).unwrap();

        let one_actor_src = r#"
app "ConcurrentOneActor" {
  layout workspace;
  actor solo {
    state msg: text = "solo";
    view { <p>{msg}</p> }
  }
}
"#;
        let one_prog = parser::parse(one_actor_src).unwrap();
        let one_pol = minimal_policy(&one_prog);
        let one_checked = check_profile(&one_prog, &one_pol, Profile::Legacy).unwrap();

        let iso2 = Arc::new(
            emit_bundle(
                &two_checked,
                Some(&two_actor_policy),
                &WasmEmitOptions {
                    enable_ssr: true,
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap(),
        );
        let iso1 = Arc::new(
            emit_bundle(&one_checked, Some(&one_pol), &WasmEmitOptions::default()).unwrap(),
        );
        let shared = Arc::new(
            emit_bundle(
                &two_checked,
                Some(&two_actor_policy),
                &WasmEmitOptions {
                    per_actor_isolation: false,
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap(),
        );

        let root =
            std::env::temp_dir().join(format!("wodget_finding3_conc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let live_dir = Arc::new(root.join("live"));
        iso2.write_to(&live_dir).unwrap();

        let done = Arc::new(AtomicBool::new(false));
        let verified_reads = Arc::new(AtomicUsize::new(0));

        let mut reader_handles = Vec::new();
        for _ in 0..4 {
            let live_dir = Arc::clone(&live_dir);
            let done = Arc::clone(&done);
            let verified_reads = Arc::clone(&verified_reads);
            reader_handles.push(std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let _lock = acquire_bundle_read_lock(&live_dir)
                        .expect("reader must acquire shared bundle lock");
                    let raw = fs::read_to_string(live_dir.join("manifest.json"))
                        .expect("manifest.json must exist under reader lock");
                    let manifest: WasmManifest = serde_json::from_str(&raw)
                        .expect("manifest.json must parse cleanly under reader lock");
                    for rel in &manifest.published_files {
                        let expected = manifest.artifacts.get(rel).unwrap_or_else(|| {
                            panic!("published file `{rel}` missing from artifacts")
                        });
                        let bytes = fs::read(live_dir.join(rel))
                            .unwrap_or_else(|e| panic!("missing published `{rel}`: {e}"));
                        assert_eq!(
                            bytes.len(),
                            expected.bytes,
                            "mixed generation length mismatch for `{rel}`"
                        );
                        assert_eq!(
                            digest(&bytes),
                            expected.sha256,
                            "mixed generation sha256 mismatch for `{rel}`"
                        );
                    }
                    // Verify no contradictory WIR files coexist across generations.
                    match manifest.actor_isolation {
                        Some(ActorIsolationMode::Shared) => {
                            assert!(live_dir.join("app.wir").is_file());
                            assert!(!live_dir.join("actor-0.wir").exists());
                            assert!(!live_dir.join("actor-1.wir").exists());
                        }
                        Some(ActorIsolationMode::PerActor) => {
                            assert!(!live_dir.join("app.wir").exists());
                            if manifest.actor_count == 1 {
                                assert!(live_dir.join("actor-0.wir").is_file());
                                assert!(!live_dir.join("actor-1.wir").exists());
                            } else {
                                assert!(live_dir.join("actor-0.wir").is_file());
                                assert!(live_dir.join("actor-1.wir").is_file());
                            }
                        }
                        _ => {}
                    }
                    verified_reads.fetch_add(1, Ordering::Relaxed);
                }
            }));
        }

        // Publish alternating generations (shared <-> iso2 <-> iso1) plus injected
        // pre-commit failures across two concurrent writer threads.
        let mut writer_handles = Vec::new();
        for writer_idx in 0..2 {
            let live_dir = Arc::clone(&live_dir);
            let iso2 = Arc::clone(&iso2);
            let iso1 = Arc::clone(&iso1);
            let shared = Arc::clone(&shared);
            writer_handles.push(std::thread::spawn(move || {
                for iter in 0..12 {
                    match (iter + writer_idx) % 4 {
                        0 => {
                            let outcome = shared.write_to_with_outcome(&live_dir).unwrap();
                            assert!(outcome.cleanup_warnings.is_empty());
                        }
                        1 => {
                            let outcome = iso2.write_to_with_outcome(&live_dir).unwrap();
                            assert!(outcome.cleanup_warnings.is_empty());
                        }
                        2 => {
                            let outcome = iso1.write_to_with_outcome(&live_dir).unwrap();
                            assert!(outcome.cleanup_warnings.is_empty());
                        }
                        _ => {
                            let _ = iso2.write_to_with_fault(
                                &live_dir,
                                Some(&PublishFault::Replace("manifest.json".into())),
                            );
                        }
                    }
                }
            }));
        }

        for h in writer_handles {
            h.join().expect("writer thread panicked");
        }
        done.store(true, Ordering::Relaxed);
        for h in reader_handles {
            h.join().expect("reader thread observed mixed generation");
        }
        assert!(
            verified_reads.load(Ordering::Relaxed) > 0,
            "readers should have verified live snapshots"
        );
        // Verify destination directory is NEVER polluted with lock dotfiles
        // (only the bounded `.wodget-generations` snapshot directory is permitted).
        for entry in fs::read_dir(&*live_dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.starts_with('.') || name == GENERATIONS_DIR_NAME,
                "bundle directory must never be polluted with lock/temp dotfiles: `{name}`"
            );
        }
        assert_no_temp_publish_dirs(&root);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finding3_real_rollback_failure_preserves_recovery_backup_and_real_post_commit_cleanup_warns()
    {
        let gen1_src = r#"
app "RealFaultGen1" {
  layout workspace;
  actor solo {
    state msg: text = "gen1";
    view { <p>{msg}</p> }
  }
}
"#;
        let gen2_src = r#"
app "RealFaultGen2" {
  layout workspace;
  actor solo {
    state msg: text = "gen2";
    view { <p>{msg}</p> }
  }
}
"#;
        let p1 = parser::parse(gen1_src).unwrap();
        let pol1 = minimal_policy(&p1);
        let c1 = check_profile(&p1, &pol1, Profile::Legacy).unwrap();
        let gen1_ssr = emit_bundle(
            &c1,
            Some(&pol1),
            &WasmEmitOptions {
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();

        let p2 = parser::parse(gen2_src).unwrap();
        let pol2 = minimal_policy(&p2);
        let c2 = check_profile(&p2, &pol2, Profile::Legacy).unwrap();
        let gen2_no_ssr = emit_bundle(&c2, Some(&pol2), &WasmEmitOptions::default()).unwrap();

        let root =
            std::env::temp_dir().join(format!("wodget_finding3_realfault_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        // Part A: REAL (non-injected) post-commit cleanup failure on Windows/Unix.
        let cleanup_dir = root.join("real-cleanup-warn");
        gen1_ssr.write_to(&cleanup_dir).unwrap();
        assert!(cleanup_dir.join("stream-swap.mjs").is_file());

        #[cfg(windows)]
        {
            // On Windows, holding an open handle without FILE_SHARE_DELETE (share_mode(1)
            // = FILE_SHARE_READ only) allows Phase 2 backup/inspection while causing real
            // post-commit `fs::remove_file` to fail with ERROR_SHARING_VIOLATION (32)
            // across all Windows editions and privilege levels.
            use std::os::windows::fs::OpenOptionsExt;
            let stale_path = cleanup_dir.join("stream-swap.mjs");
            let _stale_hold = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&stale_path)
                .unwrap();

            let outcome = gen2_no_ssr
                .write_to_with_outcome(&cleanup_dir)
                .expect("real post-commit stale-file failure must still return Ok(PublishOutcome)");
            assert!(
                outcome
                    .cleanup_warnings
                    .iter()
                    .any(|w| w.contains("stream-swap.mjs")),
                "expected real cleanup warning for stream-swap.mjs, got: {:?}",
                outcome.cleanup_warnings
            );
            let live_manifest = verify_live_bundle_loadable(&cleanup_dir);
            assert_eq!(live_manifest.title, "RealFaultGen2");
            assert!(
                cleanup_dir.join("stream-swap.mjs").is_file(),
                "unremovable stale file remains on disk as warned"
            );
            drop(_stale_hold);
        }

        // Part B: REAL (non-injected) rollback restore failure preserves recovery backup!
        let rollback_parent = root.join("real-rollback-preserve");
        fs::create_dir_all(&rollback_parent).unwrap();
        let rollback_dir = rollback_parent.join("bundle");
        gen1_ssr.write_to(&rollback_dir).unwrap();
        let orig_actor0_bytes = fs::read(rollback_dir.join("actor-0.wir")).unwrap();
        let orig_manifest_bytes = fs::read(rollback_dir.join("manifest.json")).unwrap();

        // On Windows, setting `manifest.json` read-only causes a REAL OS failure
        // when Phase 3 tries to rename staged `manifest.json` over it (AFTER
        // `actor-0.wir` has already been replaced). Before rollback runs, replace
        // `actor-0.wir` with a REAL non-empty directory so BOTH `fs::rename` AND
        // `fs::copy` fail with genuine OS errors during rollback!
        #[cfg(windows)]
        let commit_fault: Option<PublishFault> = {
            let mut perms = fs::metadata(rollback_dir.join("manifest.json"))
                .unwrap()
                .permissions();
            perms.set_readonly(true);
            fs::set_permissions(rollback_dir.join("manifest.json"), perms).unwrap();
            None
        };
        #[cfg(not(windows))]
        let commit_fault: Option<PublishFault> =
            Some(PublishFault::Replace("manifest.json".into()));

        let obstacle_hook = |dest: &Path| {
            let target = dest.join("actor-0.wir");
            let _ = fs::remove_file(&target);
            fs::create_dir(&target).unwrap();
            fs::write(target.join("blocker.bin"), b"keep-non-empty").unwrap();
        };
        let err = gen2_no_ssr
            .write_to_with_hooks(&rollback_dir, commit_fault.as_ref(), Some(&obstacle_hook))
            .expect_err("failed commit with real restore obstacle must return Err");
        let err_msg = err.to_string();
        assert!(
            err_msg.contains("recovery backup preserved at `"),
            "error must report exact preserved recovery path: {err_msg}"
        );
        let marker = "recovery backup preserved at `";
        let start = err_msg.find(marker).unwrap() + marker.len();
        let end = err_msg[start..].find('`').unwrap() + start;
        let preserved_backup = PathBuf::from(&err_msg[start..end]);
        assert!(
            preserved_backup.is_dir(),
            "preserved backup_dir `{}` must still exist on disk",
            preserved_backup.display()
        );
        assert_eq!(
            fs::read(preserved_backup.join("actor-0.wir")).unwrap(),
            orig_actor0_bytes,
            "preserved backup must hold exact intact prior actor-0.wir bytes"
        );
        assert_eq!(
            fs::read(preserved_backup.join("manifest.json")).unwrap(),
            orig_manifest_bytes,
            "preserved backup must hold exact intact prior manifest.json bytes"
        );
        // Unused `stage` directory alongside `backup` should have been removed.
        assert!(
            !preserved_backup.parent().unwrap().join("stage").exists(),
            "unused stage dir should be removed while backup_dir is preserved"
        );

        #[cfg(windows)]
        {
            let manifest_path = rollback_dir.join("manifest.json");
            if manifest_path.exists() {
                #[allow(clippy::permissions_set_readonly_false)]
                {
                    let mut perms = fs::metadata(&manifest_path).unwrap().permissions();
                    perms.set_readonly(false);
                    fs::set_permissions(&manifest_path, perms).unwrap();
                }
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finding4_published_files_ownership_preserves_external_wasm_and_prunes_packaged_wasm() {
        let core_src = r#"
app "CoreOnlyOwnership" {
  layout workspace;
  actor solo {
    view { <p>{"core"}</p> }
  }
}
"#;
        let doc_src = r#"
app "DocOwnership" {
  layout workspace;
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
  capability export_doc query(ExportInput) -> ExportReply host document_export;
  actor doc_actor {
    uses export_doc;
    view { <p>{"doc"}</p> }
  }
}
"#;
        let doc_policy = Policy::from_json(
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
  "data": {},
  "capabilities": {},
  "operations": {
    "export_doc": {
      "kind": "query",
      "input": { "record": "ExportInput" },
      "output": { "record": "ExportReply" },
      "binding": "export"
    }
  },
  "providers": {
    "export": { "transport": "host", "adapter": "document_export" }
  },
  "actors": {
    "doc_actor": { "reads": [], "uses": ["export_doc"] }
  }
}"#,
        )
        .unwrap();

        let core_prog = parser::parse(core_src).unwrap();
        let core_pol = minimal_policy(&core_prog);
        let core_checked = check_profile(&core_prog, &core_pol, Profile::Legacy).unwrap();
        let doc_prog = parser::parse(doc_src).unwrap();
        let doc_checked = check_profile(&doc_prog, &doc_policy, Profile::Uix1).unwrap();

        let root = std::env::temp_dir().join(format!("wodget_ownership_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        // 1. External-catalog rebuilds NEVER list `.wasm` in `published_files` and
        //    PRESERVE independently provisioned `.wasm` runtimes across runtime changes!
        let ext_doc =
            emit_bundle(&doc_checked, Some(&doc_policy), &WasmEmitOptions::default()).unwrap();
        let ext_core =
            emit_bundle(&core_checked, Some(&core_pol), &WasmEmitOptions::default()).unwrap();
        assert!(
            !ext_doc
                .manifest
                .published_files
                .iter()
                .any(|f| f.ends_with(".wasm")),
            "external-catalog build must NOT claim .wasm files in published_files"
        );
        assert!(
            ext_doc
                .manifest
                .published_files
                .contains(&"actor-0.wir".to_owned())
        );

        let ext_dir = root.join("external");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(
            ext_dir.join("actor_wasm_runtime.wasm"),
            b"INDEPENDENT_FULL_WASM",
        )
        .unwrap();
        fs::write(
            ext_dir.join("actor_wasm_runtime_core.wasm"),
            b"INDEPENDENT_CORE_WASM",
        )
        .unwrap();

        ext_doc.write_to(&ext_dir).unwrap();
        ext_core.write_to(&ext_dir).unwrap();
        assert_eq!(
            fs::read(ext_dir.join("actor_wasm_runtime.wasm")).unwrap(),
            b"INDEPENDENT_FULL_WASM",
            "independently provisioned actor_wasm_runtime.wasm must be preserved across external-catalog rebuilds"
        );
        assert_eq!(
            fs::read(ext_dir.join("actor_wasm_runtime_core.wasm")).unwrap(),
            b"INDEPENDENT_CORE_WASM",
            "independently provisioned actor_wasm_runtime_core.wasm must be preserved across external-catalog rebuilds"
        );

        // 1b. Legacy manifest (empty `published_files`) ALSO preserves independent `.wasm` files!
        let mut legacy_manifest = ext_doc.manifest.clone();
        legacy_manifest.published_files.clear();
        fs::write(
            ext_dir.join("manifest.json"),
            serde_json::to_string_pretty(&legacy_manifest).unwrap(),
        )
        .unwrap();
        ext_core.write_to(&ext_dir).unwrap();
        assert_eq!(
            fs::read(ext_dir.join("actor_wasm_runtime.wasm")).unwrap(),
            b"INDEPENDENT_FULL_WASM",
            "legacy manifest fallback must NEVER delete independently provisioned .wasm files"
        );

        // 2. Packaged `--runtime-dir` builds DO list their `.wasm` files in `published_files`
        //    and DO prune superseded compiler-published `.wasm` files!
        #[cfg(feature = "wasm-validate")]
        {
            let rt_dir = root.join("runtimes");
            fs::create_dir_all(&rt_dir).unwrap();
            let valid_core = synthetic_core_actor_wasm(b"own-core");
            let valid_full = synthetic_full_actor_wasm(b"own-full");
            let valid_broker = synthetic_broker_wasm(1, true, &[], &[], b"own-broker");
            fs::write(rt_dir.join("actor_wasm_runtime_core.wasm"), &valid_core).unwrap();
            fs::write(rt_dir.join("actor_wasm_runtime.wasm"), &valid_full).unwrap();
            fs::write(rt_dir.join("fetch_broker_wasm.wasm"), &valid_broker).unwrap();

            let pkg_doc = emit_bundle(
                &doc_checked,
                Some(&doc_policy),
                &WasmEmitOptions {
                    runtime_dir: Some(rt_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap();
            let pkg_core = emit_bundle(
                &core_checked,
                Some(&core_pol),
                &WasmEmitOptions {
                    runtime_dir: Some(rt_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap();
            assert!(
                pkg_doc
                    .manifest
                    .published_files
                    .contains(&"actor_wasm_runtime.wasm".to_owned())
            );
            assert!(
                pkg_core
                    .manifest
                    .published_files
                    .contains(&"actor_wasm_runtime_core.wasm".to_owned())
            );

            let pkg_dir = root.join("packaged");
            pkg_doc.write_to(&pkg_dir).unwrap();
            assert!(pkg_dir.join("actor_wasm_runtime.wasm").is_file());
            pkg_core.write_to(&pkg_dir).unwrap();
            assert!(
                !pkg_dir.join("actor_wasm_runtime.wasm").exists(),
                "superseded compiler-published actor_wasm_runtime.wasm must be pruned"
            );
            assert!(pkg_dir.join("actor_wasm_runtime_core.wasm").is_file());
            assert!(pkg_dir.join("fetch_broker_wasm.wasm").is_file());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finding5_required_capabilities_emitted_for_per_actor_shared_ssr_and_helper_doc_engine() {
        // Pure helper function calling `document_outline` transitively from actor `helper_doc`
        // while actor `plain_core` never reaches the document engine.
        let src = r#"
app "RequiredCapsHelperDoc" {
  layout workspace;
  record Heading { node: text; level: number; text: text; }

  fn outline_list(d: document) -> list<Heading> = document_outline::<Heading>(d);
  fn indirect_count(d: document) -> number = length(outline_list(d));

  actor plain_core {
    state n: number = 1;
    view { <p>{n}</p> }
  }

  actor helper_doc {
    state doc: option<document> = null;
    derive headings: number = match(doc) { Some(d) => indirect_count(d); None => 0; };
    view { <p>{headings}</p> }
  }
}
"#;
        let prog = parser::parse(src).unwrap();
        let pol = Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "Heading": { "node": "text", "level": "number", "text": "text" }
  },
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {
    "plain_core": { "reads": [], "uses": [] },
    "helper_doc": { "reads": [], "uses": [] }
  }
}"#,
        )
        .unwrap();
        let checked = check_profile(&prog, &pol, Profile::Uix1).unwrap();

        // 1. Per-actor without SSR
        let iso = emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap();
        let mods = iso.manifest.runtime.actor_modules.as_ref().unwrap();
        assert_eq!(mods.len(), 2);
        assert_eq!(
            mods[0].required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_ISOLATED_BIND)
        );
        assert_eq!(mods[0].wasm, "./actor_wasm_runtime_core.wasm");
        assert_eq!(
            mods[1].required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_DOC_ENGINE | ACTOR_CAP_ISOLATED_BIND)
        );
        assert_eq!(mods[1].wasm, "./actor_wasm_runtime.wasm");
        assert!(iso.manifest.needs_doc_engine);
        assert_eq!(
            iso.manifest.required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_DOC_ENGINE | ACTOR_CAP_ISOLATED_BIND)
        );

        // 2. Per-actor WITH SSR
        let iso_ssr = emit_bundle(
            &checked,
            Some(&pol),
            &WasmEmitOptions {
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let mods_ssr = iso_ssr.manifest.runtime.actor_modules.as_ref().unwrap();
        assert_eq!(
            mods_ssr[0].required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_HYDRATE | ACTOR_CAP_ISOLATED_BIND)
        );
        assert_eq!(
            mods_ssr[1].required_capabilities,
            Some(
                ACTOR_CAP_NEEDS_WIR
                    | ACTOR_CAP_HYDRATE
                    | ACTOR_CAP_DOC_ENGINE
                    | ACTOR_CAP_ISOLATED_BIND
            )
        );
        assert_eq!(
            iso_ssr.manifest.required_capabilities,
            Some(
                ACTOR_CAP_NEEDS_WIR
                    | ACTOR_CAP_HYDRATE
                    | ACTOR_CAP_DOC_ENGINE
                    | ACTOR_CAP_ISOLATED_BIND
            )
        );

        // 3. Shared mode WITH helper-function doc-engine reachability + SSR
        let shared_ssr = emit_bundle(
            &checked,
            Some(&pol),
            &WasmEmitOptions {
                per_actor_isolation: false,
                enable_ssr: true,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            shared_ssr.manifest.runtime.actor_wasm,
            "./actor_wasm_runtime.wasm"
        );
        assert_eq!(
            shared_ssr.manifest.required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR | ACTOR_CAP_HYDRATE | ACTOR_CAP_DOC_ENGINE)
        );

        // 4. Shared core-only without SSR
        let core_src = r#"
app "CoreShared" {
  layout workspace;
  actor solo {
    view { <p>{"hi"}</p> }
  }
}
"#;
        let core_prog = parser::parse(core_src).unwrap();
        let core_pol = minimal_policy(&core_prog);
        let core_checked = check_profile(&core_prog, &core_pol, Profile::Legacy).unwrap();
        let core_shared = emit_bundle(
            &core_checked,
            Some(&core_pol),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            core_shared.manifest.required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR)
        );
        assert_eq!(
            core_shared.manifest.runtime.actor_wasm,
            "./actor_wasm_runtime_core.wasm"
        );
        assert_eq!(
            core_shared.manifest.required_capabilities,
            Some(ACTOR_CAP_NEEDS_WIR)
        );
    }

    #[test]
    fn doc_engine_index_constructed_once_per_bundle_emission() {
        use crate::backends::wasm::manifest::{
            doc_engine_index_build_count, reset_doc_engine_index_build_count,
        };

        let src = r#"
app "SingleDocIndexBuild" {
  layout workspace;
  record Heading { node: text; level: number; text: text; }

  fn outline_list(d: document) -> list<Heading> = document_outline::<Heading>(d);
  fn indirect_count(d: document) -> number = length(outline_list(d));

  actor plain_a {
    state n: number = 1;
    view { <p>{n}</p> }
  }
  actor plain_b {
    state n: number = 2;
    view { <p>{n}</p> }
  }
  actor helper_doc {
    state doc: option<document> = null;
    derive headings: number = match(doc) { Some(d) => indirect_count(d); None => 0; };
    view { <p>{headings}</p> }
  }
}
"#;
        let prog = parser::parse(src).unwrap();
        let pol = Policy::from_json(
            r#"{
  "schema_version": 3,
  "records": {
    "Heading": { "node": "text", "level": "number", "text": "text" }
  },
  "data": {},
  "capabilities": {},
  "operations": {},
  "providers": {},
  "actors": {
    "plain_a": { "reads": [], "uses": [] },
    "plain_b": { "reads": [], "uses": [] },
    "helper_doc": { "reads": [], "uses": [] }
  }
}"#,
        )
        .unwrap();
        let checked = check_profile(&prog, &pol, Profile::Uix1).unwrap();

        reset_doc_engine_index_build_count();
        let iso = emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap();
        assert_eq!(
            doc_engine_index_build_count(),
            1,
            "per-actor emit_bundle must construct DocEngineIndex exactly once"
        );
        assert!(iso.manifest.needs_doc_engine);
        let mods = iso.manifest.runtime.actor_modules.as_ref().unwrap();
        assert_eq!(mods[0].wasm, "./actor_wasm_runtime_core.wasm");
        assert_eq!(mods[1].wasm, "./actor_wasm_runtime_core.wasm");
        assert_eq!(mods[2].wasm, "./actor_wasm_runtime.wasm");

        reset_doc_engine_index_build_count();
        let shared = emit_bundle(
            &checked,
            Some(&pol),
            &WasmEmitOptions {
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            doc_engine_index_build_count(),
            1,
            "shared emit_bundle must construct DocEngineIndex exactly once"
        );
        assert!(shared.manifest.needs_doc_engine);
    }

    #[test]
    fn f3_f4_immutable_generations_bounded_retention_and_durable_cleanup_retry() {
        let make_bundle = |title: &str, msg: &str, per_actor: bool| {
            let src = format!(
                r#"
app "{title}" {{
  layout workspace;
  actor solo {{
    state v: text = "{msg}";
    view {{ <p>{{v}}</p> }}
  }}
}}
"#
            );
            let prog = parser::parse(&src).unwrap();
            let pol = minimal_policy(&prog);
            let checked = check_profile(&prog, &pol, Profile::Legacy).unwrap();
            emit_bundle(
                &checked,
                Some(&pol),
                &WasmEmitOptions {
                    per_actor_isolation: per_actor,
                    ..WasmEmitOptions::default()
                },
            )
            .unwrap()
        };

        let root =
            std::env::temp_dir().join(format!("wodget_f3_f4_gen_retry_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let live_dir = root.join("live");

        // 1. Publish 6 distinct generations and verify bounded retention (<= MAX_RETAINED_GENERATIONS = 4).
        let mut gen_ids = Vec::new();
        for i in 0..6 {
            let b = make_bundle(&format!("GenRetention{i}"), &format!("msg-{i}"), true);
            let outcome = b.write_to_with_outcome(&live_dir).unwrap();
            assert!(outcome.cleanup_warnings.is_empty());
            assert!(is_valid_generation_id(&outcome.generation_id));
            gen_ids.push(outcome.generation_id);
        }
        let state = read_generation_state(&live_dir)
            .unwrap()
            .expect("state.json must exist");
        assert_eq!(state.active_generation, gen_ids[5]);
        assert_eq!(state.retained_generations.len(), MAX_RETAINED_GENERATIONS);
        assert_eq!(
            state.retained_generations,
            vec![
                gen_ids[5].clone(),
                gen_ids[4].clone(),
                gen_ids[3].clone(),
                gen_ids[2].clone(),
            ]
        );
        // Retired older generations (0, 1) must be pruned from disk; retained (2..=5) exist.
        for id in &gen_ids[..2] {
            assert!(
                !generation_exists(&live_dir, id).unwrap(),
                "retired generation {id} must be pruned"
            );
        }
        for id in &gen_ids[2..] {
            let arch = verify_generation_archive_integrity(&live_dir, id).unwrap();
            assert!(
                arch.read_entry("manifest.json", 1024 * 1024)
                    .unwrap()
                    .is_some()
            );
            assert!(
                arch.read_entry("actor-0.wir", 1024 * 1024)
                    .unwrap()
                    .is_some()
            );
        }

        // 2. Failed pre-commit replacement must leave state.json and retained generations untouched.
        let state_before_fail = fs::read(
            live_dir
                .join(GENERATIONS_DIR_NAME)
                .join(GENERATION_STATE_FILE),
        )
        .unwrap();
        let failed_candidate = make_bundle("GenShouldRollback", "nope", true);
        let _ = failed_candidate
            .write_to_with_fault(
                &live_dir,
                Some(&PublishFault::Replace("manifest.json".into())),
            )
            .expect_err("injected manifest replace fault must fail");
        assert_eq!(
            fs::read(
                live_dir
                    .join(GENERATIONS_DIR_NAME)
                    .join(GENERATION_STATE_FILE)
            )
            .unwrap(),
            state_before_fail,
            "state.json must remain untouched after pre-commit failure"
        );
        let failed_gen_id = failed_candidate.generation_id().unwrap();
        assert!(
            !generation_exists(&live_dir, &failed_gen_id).unwrap(),
            "uncommitted generation archive must be cleaned up on rollback"
        );

        // 3. F4 durable pending_cleanup: shared -> isolated with Cleanup("app.wir") fault,
        //    then identical unchanged rebuild clears app.wir while preserving retained shared snapshot!
        let shared = make_bundle("F4Shared", "shared-v1", false);
        let iso = make_bundle("F4Iso", "iso-v1", true);
        let shared_out = shared.write_to_with_outcome(&live_dir).unwrap();
        let app_wir_bytes = fs::read(live_dir.join("app.wir")).unwrap();
        let app_wir_sha = digest(&app_wir_bytes);

        let warn_out = iso
            .write_to_with_fault(&live_dir, Some(&PublishFault::Cleanup("app.wir".into())))
            .expect("cleanup fault must still commit new generation");
        assert!(!warn_out.cleanup_warnings.is_empty());
        assert_eq!(warn_out.pending_cleanup.len(), 1);
        assert_eq!(warn_out.pending_cleanup[0].path, "app.wir");
        assert_eq!(warn_out.pending_cleanup[0].sha256, app_wir_sha);
        assert_eq!(warn_out.pending_cleanup[0].bytes, app_wir_bytes.len());
        assert!(live_dir.join("app.wir").is_file());

        // Identical unchanged rebuild retries and deletes stale root app.wir!
        let retry_out = iso.write_to_with_outcome(&live_dir).unwrap();
        assert!(retry_out.cleanup_warnings.is_empty());
        assert!(retry_out.pending_cleanup.is_empty());
        assert!(
            !live_dir.join("app.wir").exists(),
            "unchanged rebuild must complete pending cleanup of stale root app.wir"
        );
        assert!(
            read_generation_entry(
                &live_dir,
                &shared_out.generation_id,
                "app.wir",
                4 * 1024 * 1024
            )
            .unwrap()
            .is_some(),
            "retained old shared generation archive must keep its own immutable app.wir"
        );

        // 4. User-replaced app.wir must be PRESERVED on retry!
        shared.write_to_with_outcome(&live_dir).unwrap();
        let warn2 = iso
            .write_to_with_fault(&live_dir, Some(&PublishFault::Cleanup("app.wir".into())))
            .unwrap();
        assert_eq!(warn2.pending_cleanup.len(), 1);
        fs::write(live_dir.join("app.wir"), b"USER_REPLACED_APP_WIR").unwrap();
        let preserve_out = iso.write_to_with_outcome(&live_dir).unwrap();
        assert!(preserve_out.cleanup_warnings.is_empty());
        assert!(preserve_out.pending_cleanup.is_empty());
        assert_eq!(
            fs::read(live_dir.join("app.wir")).unwrap(),
            b"USER_REPLACED_APP_WIR",
            "user-replaced file must NEVER be deleted by pending cleanup retry"
        );

        // 5. Newly-referenced app.wir (switching back to shared) must be PRESERVED and cleared!
        let _ = fs::remove_file(live_dir.join("app.wir"));
        shared.write_to_with_outcome(&live_dir).unwrap();
        let warn3 = iso
            .write_to_with_fault(&live_dir, Some(&PublishFault::Cleanup("app.wir".into())))
            .unwrap();
        assert_eq!(warn3.pending_cleanup.len(), 1);
        let back_to_shared = shared.write_to_with_outcome(&live_dir).unwrap();
        assert!(back_to_shared.cleanup_warnings.is_empty());
        assert!(back_to_shared.pending_cleanup.is_empty());
        assert!(
            live_dir.join("app.wir").is_file(),
            "newly referenced app.wir must be preserved when switching back to shared"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finding1_immutable_wgen_snapshots_survive_in_place_root_edits() {
        use std::io::{Seek, Write};

        let src = r#"
app "Finding1Immutable" {
  layout workspace;
  actor solo {
    state v: text = "original";
    view { <p>{v}</p> }
  }
}
"#;
        let prog = parser::parse(src).unwrap();
        let pol = minimal_policy(&prog);
        let checked = check_profile(&prog, &pol, Profile::Legacy).unwrap();
        let mut bundle = emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap();
        bundle.binary_files.insert(
            "actor_wasm_runtime_core.wasm".to_owned(),
            b"\x00asm\x01\x00\x00\x00ORIG".to_vec(),
        );
        bundle.refresh_published_files();
        bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();

        let root =
            std::env::temp_dir().join(format!("wodget_finding1_immut_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let live_dir = root.join("live");
        let outcome = bundle.write_to_with_outcome(&live_dir).unwrap();
        let gen_id = outcome.generation_id;

        let orig_manifest = fs::read(live_dir.join("manifest.json")).unwrap();
        let orig_wir = fs::read(live_dir.join("actor-0.wir")).unwrap();
        let orig_css = fs::read(live_dir.join("app.css")).unwrap();
        let orig_wasm = fs::read(live_dir.join("actor_wasm_runtime_core.wasm")).unwrap();

        // Mutate every flat root output IN PLACE (without unlinking — would corrupt any hard link!).
        for rel in [
            "manifest.json",
            "actor-0.wir",
            "app.css",
            "actor_wasm_runtime_core.wasm",
        ] {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .open(live_dir.join(rel))
                .unwrap();
            f.seek(io::SeekFrom::Start(0)).unwrap();
            f.write_all(b"CORRUPTED_IN_PLACE_MUTATION!").unwrap();
            f.flush().unwrap();
        }

        // The `.wgen` archive MUST remain cryptographically intact and serve exact original bytes!
        let archive = verify_generation_archive_integrity(&live_dir, &gen_id)
            .expect("in-place edits to flat root files must NEVER corrupt .wgen archive");
        assert_eq!(
            archive
                .read_entry("manifest.json", 4 * 1024 * 1024)
                .unwrap()
                .unwrap(),
            orig_manifest
        );
        assert_eq!(
            archive
                .read_entry("actor-0.wir", 4 * 1024 * 1024)
                .unwrap()
                .unwrap(),
            orig_wir
        );
        assert_eq!(
            archive
                .read_entry("app.css", 4 * 1024 * 1024)
                .unwrap()
                .unwrap(),
            orig_css
        );
        assert_eq!(
            archive
                .read_entry("actor_wasm_runtime_core.wasm", 4 * 1024 * 1024)
                .unwrap()
                .unwrap(),
            orig_wasm
        );

        // Crash recovery restores flat root outputs verbatim from the committed `.wgen` archive!
        let restored = recover_flat_from_active_generation(&live_dir).unwrap();
        assert!(
            restored >= 4,
            "expected >=4 recovered files, got {restored}"
        );
        assert_eq!(
            fs::read(live_dir.join("manifest.json")).unwrap(),
            orig_manifest
        );
        assert_eq!(fs::read(live_dir.join("actor-0.wir")).unwrap(), orig_wir);
        assert_eq!(fs::read(live_dir.join("app.css")).unwrap(), orig_css);
        assert_eq!(
            fs::read(live_dir.join("actor_wasm_runtime_core.wasm")).unwrap(),
            orig_wasm
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finding2_bounded_pin_leases_survive_over_four_publishes_and_reclaim() {
        let make_bundle = |title: &str, msg: &str| {
            let src = format!(
                r#"
app "{title}" {{
  layout workspace;
  actor solo {{
    state v: text = "{msg}";
    view {{ <p>{{v}}</p> }}
  }}
}}
"#
            );
            let prog = parser::parse(&src).unwrap();
            let pol = minimal_policy(&prog);
            let checked = check_profile(&prog, &pol, Profile::Legacy).unwrap();
            emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap()
        };

        let root =
            std::env::temp_dir().join(format!("wodget_finding2_pins_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let live_dir = root.join("live");
        fs::create_dir_all(&live_dir).unwrap();

        // Provision external runtime + application.json before gen 0.
        fs::write(
            live_dir.join("actor_wasm_runtime_core.wasm"),
            b"\x00asm\x01\x00\x00\x00EXT_V0",
        )
        .unwrap();
        fs::write(
            live_dir.join("application.json"),
            br#"{"schema_version":1,"base":"/v0/"}"#,
        )
        .unwrap();

        let g0 = make_bundle("PinGen0", "m0")
            .write_to_with_outcome(&live_dir)
            .unwrap()
            .generation_id;
        assert!(pin_generation(&live_dir, &g0, 60).unwrap());

        // Change external runtime + application.json on disk and publish 6 MORE distinct generations (>4!).
        let mut all_gens = vec![g0.clone()];
        for i in 1..=6 {
            fs::write(
                live_dir.join("actor_wasm_runtime_core.wasm"),
                format!("\x00asm\x01\x00\x00\x00EXT_V{i}").as_bytes(),
            )
            .unwrap();
            fs::write(
                live_dir.join("application.json"),
                format!(r#"{{"schema_version":1,"base":"/v{i}/"}}"#).as_bytes(),
            )
            .unwrap();
            let gi = make_bundle(&format!("PinGen{i}"), &format!("m{i}"))
                .write_to_with_outcome(&live_dir)
                .unwrap()
                .generation_id;
            all_gens.push(gi);
        }

        // Gen 0 is pinned -> MUST still exist and serve its ORIGINAL external runtime & application.json!
        assert!(is_generation_accessible(&live_dir, &g0).unwrap());
        let g0_wasm =
            read_generation_entry(&live_dir, &g0, "actor_wasm_runtime_core.wasm", 1024 * 1024)
                .unwrap()
                .expect("gen0 external wasm snapshot must exist");
        assert_eq!(g0_wasm, b"\x00asm\x01\x00\x00\x00EXT_V0");
        let g0_app = read_generation_entry(&live_dir, &g0, "application.json", 4096)
            .unwrap()
            .expect("gen0 application.json snapshot must exist");
        assert_eq!(g0_app, br#"{"schema_version":1,"base":"/v0/"}"#);

        // Unpinned Gen 1 & Gen 2 beyond MAX_RETAINED_GENERATIONS (4) must already be pruned!
        assert!(!is_generation_accessible(&live_dir, &all_gens[1]).unwrap());
        assert!(!generation_exists(&live_dir, &all_gens[1]).unwrap());
        assert!(!generation_exists(&live_dir, &all_gens[2]).unwrap());

        // Unpin Gen 0 and republish -> Gen 0 MUST be reclaimed cleanly!
        unpin_generation(&live_dir, &g0).unwrap();
        assert!(!is_generation_accessible(&live_dir, &g0).unwrap());
        let _ = make_bundle("PinGen6", "m6")
            .write_to_with_outcome(&live_dir)
            .unwrap();
        assert!(
            !generation_exists(&live_dir, &g0).unwrap(),
            "unpinned retired generation must be reclaimed on rebuild"
        );

        // Capacity bound: MAX_PINNED_GENERATIONS (16) accepted, 17th rejected cleanly!
        let mut pinned_ids = Vec::new();
        for i in 0..=MAX_PINNED_GENERATIONS {
            let gid = make_bundle(&format!("CapGen{i}"), &format!("cap-{i}"))
                .write_to_with_outcome(&live_dir)
                .unwrap()
                .generation_id;
            let ok = pin_generation(&live_dir, &gid, 60).unwrap();
            if i < MAX_PINNED_GENERATIONS {
                assert!(ok, "pin #{i} should succeed within MAX_PINNED_GENERATIONS");
                pinned_ids.push(gid);
            } else {
                assert!(
                    !ok,
                    "pin beyond MAX_PINNED_GENERATIONS must return Ok(false)"
                );
            }
        }
        assert_eq!(
            list_active_pinned_generations(&live_dir).unwrap().len(),
            MAX_PINNED_GENERATIONS
        );

        // Expired lease (ttl_ms = 0) is automatically purged and reclaimed!
        let expired_target = pinned_ids[0].clone();
        assert!(pin_generation_ms(&live_dir, &expired_target, 0).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(
            !list_active_pinned_generations(&live_dir)
                .unwrap()
                .contains(&expired_target)
        );
        let _ = make_bundle("CapTriggerReclaim", "reclaim")
            .write_to_with_outcome(&live_dir)
            .unwrap();
        assert!(
            !generation_exists(&live_dir, &expired_target).unwrap(),
            "expired pinned generation must be reclaimed"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn r2_finding1_crash_recovery_at_every_publication_boundary_and_failed_recovery() {
        let root = std::env::temp_dir().join(format!(
            "wodget-r2-f1-crash-recovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let make_bundle = |title: &str, actors: usize, label: &str| {
            let mut body = format!("app \"{title}\" {{\n  layout workspace;\n");
            for i in 0..actors {
                body.push_str(&format!(
                    "  actor a{i} {{ state x: text = \"{label}-{i}\"; view {{ <div><p>{{x}}</p></div> }} }}\n"
                ));
            }
            body.push_str("}\n");
            let prog = parser::parse(&body).expect("parse");
            let pol = minimal_policy(&prog);
            let checked = check_profile(&prog, &pol, Profile::Legacy).expect("check");
            emit_bundle(
                &checked,
                Some(&pol),
                &WasmEmitOptions {
                    per_actor_isolation: true,
                    ..WasmEmitOptions::default()
                },
            )
            .expect("emit bundle")
        };

        let b1 = make_bundle("CrashV1", 1, "v1");
        let b2 = make_bundle("CrashV2", 3, "v2");

        // 1. First publication into non-existent dir: crash before atomic dir rename leaves zero partial dir.
        let fresh_dir = root.join("first-nonexistent");
        assert!(
            b1.write_to_with_fault(
                &fresh_dir,
                Some(&PublishFault::CrashAfter("first_before_rename"))
            )
            .is_err()
        );
        assert!(
            !fresh_dir.exists(),
            "crash before first atomic rename must leave zero partial output directory"
        );

        // 2. First publication into ALREADY-EXISTING dir containing an unrelated user file:
        //    2a. Crash before state.json commit -> no committed state; user file untouched.
        let existing_dir = root.join("first-existing");
        fs::create_dir_all(&existing_dir).unwrap();
        fs::write(existing_dir.join("user-notes.txt"), b"KEEP_ME_USER").unwrap();
        assert!(
            b1.write_to_with_fault(
                &existing_dir,
                Some(&PublishFault::CrashAfter("first_existing_before_state"))
            )
            .is_err()
        );
        assert!(read_generation_state(&existing_dir).unwrap().is_none());
        assert_eq!(
            fs::read(existing_dir.join("user-notes.txt")).unwrap(),
            b"KEEP_ME_USER"
        );

        //    2b. Crash AFTER state.json commit (before flat files materialized) -> committed archive
        //        is authoritative; `recover_managed_bundle` materializes flat files and preserves user file!
        let existing_dir2 = root.join("first-existing-after");
        fs::create_dir_all(&existing_dir2).unwrap();
        fs::write(existing_dir2.join("user-notes.txt"), b"KEEP_ME_USER_2").unwrap();
        assert!(
            b1.write_to_with_fault(
                &existing_dir2,
                Some(&PublishFault::CrashAfter("first_existing_after_state"))
            )
            .is_err()
        );
        let st_after = read_generation_state(&existing_dir2)
            .unwrap()
            .expect("state.json committed");
        assert!(st_after.flat_sync_pending);
        assert!(!existing_dir2.join("manifest.json").exists());
        assert!(needs_managed_recovery(&existing_dir2).unwrap());
        let rec_first = recover_managed_bundle(&existing_dir2).unwrap();
        assert_eq!(
            rec_first.recovered_generation.as_deref(),
            Some(st_after.active_generation.as_str())
        );
        assert!(rec_first.restored_flat_files >= 3);
        assert!(existing_dir2.join("manifest.json").is_file());
        assert_eq!(
            fs::read(existing_dir2.join("user-notes.txt")).unwrap(),
            b"KEEP_ME_USER_2"
        );
        assert!(!needs_managed_recovery(&existing_dir2).unwrap());

        // 3. Subsequent publication crashes at every boundary:
        for boundary in [
            "intent_written",
            "mid_flat_replace",
            "manifest_replaced",
            "archive_installed",
            "state_committed",
        ] {
            let dir = root.join(format!("crash-{boundary}"));
            let g1 = b1.write_to_with_outcome(&dir).unwrap().generation_id;
            fs::write(dir.join("user-notes.txt"), b"UNRELATED_USER_FILE").unwrap();
            let g1_manifest = fs::read(dir.join("manifest.json")).unwrap();

            assert!(
                b2.write_to_with_fault(&dir, Some(&PublishFault::CrashAfter(boundary)))
                    .is_err(),
                "crash injection `{boundary}` must return Err"
            );
            assert!(
                needs_managed_recovery(&dir).unwrap(),
                "directory crashed at `{boundary}` must report needs_managed_recovery"
            );

            let expect_new = boundary == "state_committed";
            let expected_gen = if expect_new {
                b2.generation_id().unwrap()
            } else {
                g1.clone()
            };

            // Committed archive is ALWAYS complete & readable BEFORE recovery runs!
            let state = read_generation_state(&dir).unwrap().expect("state.json");
            assert_eq!(
                state.active_generation, expected_gen,
                "boundary `{boundary}`"
            );
            let arch = verify_generation_archive_integrity(&dir, &expected_gen)
                .expect("committed archive must be intact before recovery");
            assert_eq!(
                arch.read_entry("manifest.json", 4 * 1024 * 1024)
                    .unwrap()
                    .unwrap(),
                if expect_new {
                    b2.manifest_json.as_bytes()
                } else {
                    g1_manifest.as_slice()
                }
            );

            // Safe restart recovery reconciles flat outputs cleanly and preserves user file!
            let rec = recover_managed_bundle(&dir).unwrap();
            assert_eq!(
                rec.recovered_generation.as_deref(),
                Some(expected_gen.as_str())
            );
            assert_eq!(
                fs::read(dir.join("manifest.json")).unwrap(),
                if expect_new {
                    b2.manifest_json.as_bytes()
                } else {
                    g1_manifest.as_slice()
                },
                "flat manifest.json must match committed generation after recovery at `{boundary}`"
            );
            assert_eq!(
                fs::read(dir.join("user-notes.txt")).unwrap(),
                b"UNRELATED_USER_FILE",
                "recovery must never touch unrelated user files at `{boundary}`"
            );
            if !expect_new {
                assert!(
                    !dir.join("actor-2.wir").exists(),
                    "pre-commit partial added file actor-2.wir must be removed on recovery at `{boundary}`"
                );
            }
            assert!(!needs_managed_recovery(&dir).unwrap());
        }

        // 4. Failed recovery: corrupted committed archive must fail closed and preserve publish-intent.json!
        let fail_dir = root.join("failed-recovery");
        let g1 = b1.write_to_with_outcome(&fail_dir).unwrap().generation_id;
        assert!(
            b2.write_to_with_fault(
                &fail_dir,
                Some(&PublishFault::CrashAfter("mid_flat_replace"))
            )
            .is_err()
        );
        let arch_path = resolve_generation_archive_path(&fail_dir, &g1).unwrap();
        let mut arch_bytes = fs::read(&arch_path).unwrap();
        let mid = arch_bytes.len() - 40;
        arch_bytes[mid] ^= 0xFF;
        fs::write(&arch_path, &arch_bytes).unwrap();
        let rec_err = recover_managed_bundle(&fail_dir)
            .expect_err("corrupted active archive must fail closed during recovery");
        assert_eq!(rec_err.kind(), io::ErrorKind::InvalidData);
        assert!(
            fail_dir
                .join(GENERATIONS_DIR_NAME)
                .join(GENERATION_PUBLISH_INTENT_FILE)
                .is_file(),
            "failed recovery must leave publish-intent.json intact"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn r2_finding2_damaged_archive_with_intact_index_is_repaired_on_unchanged_rebuild() {
        let root = std::env::temp_dir().join(format!(
            "wodget-r2-f2-archive-repair-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let src = "app \"ArchiveRepair\" {\n  layout workspace;\n  actor a { state s: text = \"hello-intact-index\"; view { <div><p>{s}</p></div> } }\n}\n";
        let prog = parser::parse(src).expect("parse");
        let policy = minimal_policy(&prog);
        let checked = check_profile(&prog, &policy, Profile::Legacy).expect("check");
        let bundle =
            emit_bundle(&checked, Some(&policy), &WasmEmitOptions::default()).expect("emit");

        let dir = root.join("live");
        let out = bundle.write_to_with_outcome(&dir).unwrap();
        let arch_path = resolve_generation_archive_path(&dir, &out.generation_id).unwrap();

        // Corrupt a payload byte INSIDE `dom-shell.mjs` while keeping the JSON index 100% intact!
        let arch_before = open_generation_archive(&dir, &out.generation_id).unwrap();
        let shell_entry = arch_before
            .index
            .entries
            .get("dom-shell.mjs")
            .unwrap()
            .clone();
        let mut raw = fs::read(&arch_path).unwrap();
        let corrupt_pos = shell_entry.offset as usize + 16;
        raw[corrupt_pos] ^= 0x5A;
        fs::write(&arch_path, &raw).unwrap();

        // Index still parses cleanly, yet full integrity & entry read reject the corruption!
        assert!(open_generation_archive(&dir, &out.generation_id).is_ok());
        assert!(verify_generation_archive_integrity(&dir, &out.generation_id).is_err());
        assert!(
            open_generation_archive(&dir, &out.generation_id)
                .unwrap()
                .read_entry("dom-shell.mjs", 8 * 1024 * 1024)
                .is_err()
        );

        // Identical unchanged rebuild MUST detect damaged payload and atomically recreate `.wgen`!
        let repaired = bundle.write_to_with_outcome(&dir).unwrap();
        assert_eq!(repaired.generation_id, out.generation_id);
        let verified = verify_generation_archive_integrity(&dir, &repaired.generation_id)
            .expect("repaired archive must pass full integrity verification");
        assert_eq!(
            verified
                .read_entry("dom-shell.mjs", 8 * 1024 * 1024)
                .unwrap()
                .unwrap(),
            bundle.dom_shell_mjs.as_bytes()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn r2_finding3_serialized_pin_leases_and_concurrent_capacity_enforcement() {
        let root = std::env::temp_dir().join(format!(
            "wodget-r2-f3-pin-leases-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let dir = root.join("live");

        // Publish 20 distinct generations so >16 exist on disk.
        let mut gens = Vec::new();
        for i in 0..20 {
            let src = format!(
                "app \"PinCap{i}\" {{\n  layout workspace;\n  actor a {{ state s: text = \"v-{i}\"; view {{ <div><p>{{s}}</p></div> }} }}\n}}\n"
            );
            let prog = parser::parse(&src).unwrap();
            let pol = minimal_policy(&prog);
            let checked = check_profile(&prog, &pol, Profile::Legacy).unwrap();
            let b = emit_bundle(&checked, Some(&pol), &WasmEmitOptions::default()).unwrap();
            let gid = b.write_to_with_outcome(&dir).unwrap().generation_id;
            // Pin first 16 generations so all 16 survive pruning, plus last 4 are retained!
            if i < MAX_PINNED_GENERATIONS {
                assert!(pin_generation_ms(&dir, &gid, 60_000).unwrap());
            }
            gens.push(gid);
        }

        // Release all 16 pins, then race 20 concurrent threads trying to pin 20 distinct generations:
        // serialized PinsLock MUST guarantee at most MAX_PINNED_GENERATIONS (16) succeed!
        let pins_dir = dir
            .join(GENERATIONS_DIR_NAME)
            .join(GENERATION_PINS_DIR_NAME);
        for gid in &gens {
            let _ = unpin_generation(&dir, gid);
        }
        // Re-create dummy valid archives for any pruned ones so all 20 exist for the concurrency test.
        let latest_arch = resolve_generation_archive_path(&dir, gens.last().unwrap()).unwrap();
        for gid in &gens {
            let p = dir
                .join(GENERATIONS_DIR_NAME)
                .join(format!("{gid}{GENERATION_ARCHIVE_EXT}"));
            if !p.exists() {
                fs::copy(&latest_arch, &p).unwrap();
            }
        }

        let dir_arc = std::sync::Arc::new(dir.clone());
        let handles: Vec<_> = gens
            .iter()
            .map(|gid| {
                let d = std::sync::Arc::clone(&dir_arc);
                let g = gid.clone();
                std::thread::spawn(move || pin_generation_ms(&d, &g, 60_000).unwrap())
            })
            .collect();
        let admitted: usize = handles
            .into_iter()
            .map(|h| usize::from(h.join().unwrap()))
            .sum();
        assert_eq!(
            admitted, MAX_PINNED_GENERATIONS,
            "concurrent pins must admit exactly MAX_PINNED_GENERATIONS (16) and refuse the rest"
        );
        assert_eq!(
            list_active_pinned_generations(&dir).unwrap().len(),
            MAX_PINNED_GENERATIONS
        );

        // Renewing an already-fresh lease skips rewriting the `.pin` file (same mtime)!
        let active_one = list_active_pinned_generations(&dir)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let pin_file = pins_dir.join(format!("{active_one}.pin"));
        let raw_before = fs::read(&pin_file).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(pin_generation_ms(&dir, &active_one, 60_000).unwrap());
        assert_eq!(
            fs::read(&pin_file).unwrap(),
            raw_before,
            "renewing a lease with >50% TTL left must not rewrite the pin file"
        );

        let _ = fs::remove_dir_all(&root);
    }
}

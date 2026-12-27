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
                WasmManifest, actor_needs_doc_engine_with_index, build_manifest_checked,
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
// Bounded zero-dependency static WebAssembly binary module validator
// ============================================================================

const MAX_WASM_MODULE_BYTES: usize = 32 * 1024 * 1024;
const MAX_WASM_SECTIONS: usize = 1024;
const MAX_WASM_TYPES: usize = 65_536;
const MAX_WASM_PARAMS_OR_RESULTS: usize = 1024;
const MAX_WASM_IMPORTS: usize = 65_536;
const MAX_WASM_FUNCTIONS: usize = 65_536;
const MAX_WASM_MEMORIES: usize = 1024;
const MAX_WASM_EXPORTS: usize = 65_536;
const MAX_WASM_LOCALS: usize = 65_536;
const MAX_WASM_NAME_BYTES: usize = 65_536;

const WASM_VALTYPE_I32: u8 = 0x7F;
const WASM_VALTYPE_I64: u8 = 0x7E;
const WASM_VALTYPE_F32: u8 = 0x7D;
const WASM_VALTYPE_F64: u8 = 0x7C;
const WASM_VALTYPE_V128: u8 = 0x7B;
const WASM_VALTYPE_FUNCREF: u8 = 0x70;
const WASM_VALTYPE_EXTERNREF: u8 = 0x6F;

/// Actor capability bitflags matching `actor-wasm-runtime/src/ir_bin.rs`.
pub(crate) const ACTOR_CAP_NEEDS_WIR: u32 = 1 << 0;
#[cfg(test)]
pub(crate) const ACTOR_CAP_SSR_HTML: u32 = 1 << 1;
pub(crate) const ACTOR_CAP_HYDRATE: u32 = 1 << 2;
pub(crate) const ACTOR_CAP_DOC_ENGINE: u32 = 1 << 3;
pub(crate) const ACTOR_CAP_ISOLATED_BIND: u32 = 1 << 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct WasmFuncType {
    params: Vec<u8>,
    results: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WasmExportKind {
    Func,
    Table,
    Memory,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WasmExport {
    kind: WasmExportKind,
    index: u32,
}

#[derive(Clone, Debug)]
struct ParsedWasmModule {
    types: Vec<WasmFuncType>,
    imported_func_types: Vec<u32>,
    defined_func_types: Vec<u32>,
    exports: BTreeMap<String, WasmExport>,
    /// Static constant `i32` return values (as `u32`) for trivial `() -> i32`
    /// defined functions, keyed by defined function index (`func_idx - imported_func_types.len()`).
    const_i32_returns: BTreeMap<usize, u32>,
}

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

struct WasmCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> WasmCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn remaining(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        let b = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "unexpected EOF in WASM binary".to_owned())?;
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "WASM length overflow".to_owned())?;
        if end > self.bytes.len() {
            return Err("truncated WASM section or payload".to_owned());
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u32_leb128(&mut self) -> Result<u32, String> {
        let mut result = 0u32;
        for i in 0..5u32 {
            let byte = self.read_u8()?;
            if i == 4 && (byte & 0xF0) != 0 {
                return Err("malformed u32 LEB128 (overflow or overlong)".to_owned());
            }
            result |= u32::from(byte & 0x7F) << (7 * i);
            if (byte & 0x80) == 0 {
                return Ok(result);
            }
        }
        Err("unterminated u32 LEB128".to_owned())
    }

    fn read_i32_leb128(&mut self) -> Result<i32, String> {
        let mut result = 0i32;
        let mut shift = 0u32;
        for i in 0..5u32 {
            let byte = self.read_u8()?;
            if i == 4 {
                if (byte & 0x80) != 0 {
                    return Err("unterminated i32 LEB128".to_owned());
                }
                let sign_bit = byte & 0x08;
                let upper = byte & 0x70;
                if (sign_bit == 0 && upper != 0) || (sign_bit != 0 && upper != 0x70) {
                    return Err("malformed i32 LEB128 sign bits".to_owned());
                }
            }
            result |= i32::from(byte & 0x7F).wrapping_shl(shift);
            shift += 7;
            if (byte & 0x80) == 0 {
                if shift < 32 && (byte & 0x40) != 0 {
                    result |= !0i32 << shift;
                }
                return Ok(result);
            }
        }
        Err("unterminated i32 LEB128".to_owned())
    }

    fn read_name(&mut self) -> Result<&'a str, String> {
        let len = self.read_u32_leb128()? as usize;
        if len > MAX_WASM_NAME_BYTES {
            return Err(format!(
                "WASM identifier length {len} exceeds bound {MAX_WASM_NAME_BYTES}"
            ));
        }
        let raw = self.read_bytes(len)?;
        std::str::from_utf8(raw).map_err(|_| "WASM identifier is not valid UTF-8".to_owned())
    }

    fn read_limits(&mut self) -> Result<(), String> {
        let flags = self.read_u8()?;
        match flags {
            0x00 => {
                let _min = self.read_u32_leb128()?;
                Ok(())
            }
            0x01 | 0x03 => {
                let min = self.read_u32_leb128()?;
                let max = self.read_u32_leb128()?;
                if min > max {
                    return Err(format!("invalid WASM limits: min ({min}) > max ({max})"));
                }
                Ok(())
            }
            _ => Err(format!("invalid WASM limits flags 0x{flags:02x}")),
        }
    }
}

fn is_valid_wasm_valtype(b: u8) -> bool {
    matches!(
        b,
        WASM_VALTYPE_I32
            | WASM_VALTYPE_I64
            | WASM_VALTYPE_F32
            | WASM_VALTYPE_F64
            | WASM_VALTYPE_V128
            | WASM_VALTYPE_FUNCREF
            | WASM_VALTYPE_EXTERNREF
    )
}

fn wasm_valtype_name(b: u8) -> &'static str {
    match b {
        WASM_VALTYPE_I32 => "i32",
        WASM_VALTYPE_I64 => "i64",
        WASM_VALTYPE_F32 => "f32",
        WASM_VALTYPE_F64 => "f64",
        WASM_VALTYPE_V128 => "v128",
        WASM_VALTYPE_FUNCREF => "funcref",
        WASM_VALTYPE_EXTERNREF => "externref",
        _ => "unknown",
    }
}

fn format_wasm_sig(params: &[u8], results: &[u8]) -> String {
    let p: Vec<&str> = params.iter().copied().map(wasm_valtype_name).collect();
    let r: Vec<&str> = results.iter().copied().map(wasm_valtype_name).collect();
    format!("({}) -> ({})", p.join(", "), r.join(", "))
}

fn eval_const_i32_expr(
    expr: &[u8],
    imported_count: usize,
    types: &[WasmFuncType],
    defined_func_types: &[u32],
    candidates: &BTreeMap<usize, Vec<u8>>,
    depth: usize,
) -> Option<u32> {
    if depth > 4 {
        return None;
    }
    let mut cur = WasmCursor::new(expr);
    let mut stack: Vec<i32> = Vec::with_capacity(8);
    let mut locals: BTreeMap<u32, i32> = BTreeMap::new();
    let mut void_calls = 0usize;
    let mut steps = 0usize;
    loop {
        steps += 1;
        if steps > 64 {
            return None;
        }
        let op = cur.read_u8().ok()?;
        match op {
            0x01 => {} // nop
            0x20 => {
                // local.get
                let idx = cur.read_u32_leb128().ok()?;
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(locals.get(&idx).copied().unwrap_or(0));
            }
            0x21 => {
                // local.set
                let idx = cur.read_u32_leb128().ok()?;
                let v = stack.pop()?;
                if locals.len() >= 16 && !locals.contains_key(&idx) {
                    return None;
                }
                locals.insert(idx, v);
            }
            0x22 => {
                // local.tee
                let idx = cur.read_u32_leb128().ok()?;
                let v = *stack.last()?;
                if locals.len() >= 16 && !locals.contains_key(&idx) {
                    return None;
                }
                locals.insert(idx, v);
            }
            0x10 => {
                // call: allow defined () -> () CRT hooks (e.g. wasm32-wasip1 __wasm_call_dtors)
                // or () -> i32 helper thunks returning a static i32 constant.
                let func_idx = cur.read_u32_leb128().ok()? as usize;
                let callee_def = func_idx.checked_sub(imported_count)?;
                let callee_type_idx = *defined_func_types.get(callee_def)?;
                let callee_sig = types.get(callee_type_idx as usize)?;
                if callee_sig.params.is_empty() && callee_sig.results.is_empty() {
                    void_calls += 1;
                    if void_calls > 4 {
                        return None;
                    }
                } else if callee_sig.params.is_empty()
                    && callee_sig.results.as_slice() == [WASM_VALTYPE_I32]
                {
                    let callee_expr = candidates.get(&callee_def)?;
                    let v = eval_const_i32_expr(
                        callee_expr,
                        imported_count,
                        types,
                        defined_func_types,
                        candidates,
                        depth + 1,
                    )?;
                    if stack.len() >= 16 {
                        return None;
                    }
                    stack.push(v as i32);
                } else {
                    return None;
                }
            }
            0x41 => {
                // i32.const
                let v = cur.read_i32_leb128().ok()?;
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(v);
            }
            0x71 => {
                // i32.and
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a & b);
            }
            0x72 => {
                // i32.or
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a | b);
            }
            0x73 => {
                // i32.xor
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a ^ b);
            }
            0x6A => {
                // i32.add
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a.wrapping_add(b));
            }
            0x6B => {
                // i32.sub
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(a.wrapping_sub(b));
            }
            0x0F => {
                // return followed by end
                if stack.len() != 1 {
                    return None;
                }
                if cur.remaining() == [0x0B] {
                    return Some(stack[0] as u32);
                }
                return None;
            }
            0x0B => {
                // end
                if cur.is_empty() && stack.len() == 1 {
                    return Some(stack[0] as u32);
                }
                return None;
            }
            _ => return None,
        }
    }
}

fn parse_wasm_module(bytes: &[u8]) -> Result<ParsedWasmModule, String> {
    if bytes.len() > MAX_WASM_MODULE_BYTES {
        return Err(format!(
            "WASM module size {} exceeds maximum allowed {} bytes",
            bytes.len(),
            MAX_WASM_MODULE_BYTES
        ));
    }
    if bytes.len() < 8 {
        return Err("WASM module truncated: fewer than 8 header bytes".to_owned());
    }
    if &bytes[0..4] != b"\0asm" {
        return Err("missing `\\0asm` WebAssembly magic header".to_owned());
    }
    if bytes[4..8] != [0x01, 0x00, 0x00, 0x00] {
        let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        return Err(format!(
            "unsupported WebAssembly binary version {ver} (expected 1)"
        ));
    }

    let mut cur = WasmCursor::new(&bytes[8..]);
    let mut section_count = 0usize;
    let mut last_std_rank = 0u8;

    let mut types: Vec<WasmFuncType> = Vec::new();
    let mut imported_func_types: Vec<u32> = Vec::new();
    let mut imported_memory_count = 0u32;
    let mut defined_func_types: Vec<u32> = Vec::new();
    let mut defined_memory_count = 0u32;
    let mut exports: BTreeMap<String, WasmExport> = BTreeMap::new();
    let mut start_func: Option<u32> = None;
    let mut saw_code_section = false;
    let mut const_i32_returns: BTreeMap<usize, u32> = BTreeMap::new();
    let mut candidate_const_exprs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();

    while !cur.is_empty() {
        section_count += 1;
        if section_count > MAX_WASM_SECTIONS {
            return Err(format!(
                "WASM module exceeds maximum section count ({MAX_WASM_SECTIONS})"
            ));
        }
        let section_id = cur.read_u8()?;
        let section_len = cur.read_u32_leb128()? as usize;
        let payload = cur.read_bytes(section_len)?;

        if section_id != 0 {
            let rank = match section_id {
                1..=9 => section_id,
                12 => 10, // DataCount precedes Code (10)
                10 => 11, // Code
                11 => 12, // Data
                _ => return Err(format!("invalid WASM section id {section_id}")),
            };
            if rank <= last_std_rank {
                return Err(format!(
                    "duplicate or out-of-order WASM section id {section_id}"
                ));
            }
            last_std_rank = rank;
        }

        let mut sec = WasmCursor::new(payload);
        match section_id {
            0 => {
                // Custom section: must begin with a valid UTF-8 name.
                let _name = sec.read_name()?;
            }
            1 => {
                // Type section
                let count = sec.read_u32_leb128()? as usize;
                if count > MAX_WASM_TYPES {
                    return Err(format!("WASM type count {count} exceeds bound"));
                }
                types.reserve(count.min(1024));
                for _ in 0..count {
                    let form = sec.read_u8()?;
                    if form != 0x60 {
                        return Err(format!("unsupported WASM type form 0x{form:02x}"));
                    }
                    let param_count = sec.read_u32_leb128()? as usize;
                    if param_count > MAX_WASM_PARAMS_OR_RESULTS {
                        return Err(format!(
                            "WASM function param count {param_count} exceeds bound"
                        ));
                    }
                    let params = sec.read_bytes(param_count)?.to_vec();
                    if !params.iter().copied().all(is_valid_wasm_valtype) {
                        return Err("invalid WASM parameter valtype in Type section".to_owned());
                    }
                    let result_count = sec.read_u32_leb128()? as usize;
                    if result_count > MAX_WASM_PARAMS_OR_RESULTS {
                        return Err(format!(
                            "WASM function result count {result_count} exceeds bound"
                        ));
                    }
                    let results = sec.read_bytes(result_count)?.to_vec();
                    if !results.iter().copied().all(is_valid_wasm_valtype) {
                        return Err("invalid WASM result valtype in Type section".to_owned());
                    }
                    types.push(WasmFuncType { params, results });
                }
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Type section".to_owned());
                }
            }
            2 => {
                // Import section
                let count = sec.read_u32_leb128()? as usize;
                if count > MAX_WASM_IMPORTS {
                    return Err(format!("WASM import count {count} exceeds bound"));
                }
                for _ in 0..count {
                    let _module = sec.read_name()?;
                    let _field = sec.read_name()?;
                    let kind = sec.read_u8()?;
                    match kind {
                        0x00 => {
                            let type_idx = sec.read_u32_leb128()?;
                            if (type_idx as usize) >= types.len() {
                                return Err(format!(
                                    "imported function references out-of-bounds type index {type_idx}"
                                ));
                            }
                            imported_func_types.push(type_idx);
                        }
                        0x01 => {
                            let reftype = sec.read_u8()?;
                            if !matches!(reftype, WASM_VALTYPE_FUNCREF | WASM_VALTYPE_EXTERNREF) {
                                return Err(format!(
                                    "invalid table import reftype 0x{reftype:02x}"
                                ));
                            }
                            sec.read_limits()?;
                        }
                        0x02 => {
                            sec.read_limits()?;
                            imported_memory_count = imported_memory_count
                                .checked_add(1)
                                .ok_or_else(|| "WASM imported memory count overflow".to_owned())?;
                        }
                        0x03 => {
                            let vt = sec.read_u8()?;
                            if !is_valid_wasm_valtype(vt) {
                                return Err(format!("invalid global import valtype 0x{vt:02x}"));
                            }
                            let mutability = sec.read_u8()?;
                            if !matches!(mutability, 0x00 | 0x01) {
                                return Err(format!(
                                    "invalid global import mutability 0x{mutability:02x}"
                                ));
                            }
                        }
                        _ => return Err(format!("invalid WASM import kind 0x{kind:02x}")),
                    }
                }
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Import section".to_owned());
                }
            }
            3 => {
                // Function section
                let count = sec.read_u32_leb128()? as usize;
                if count > MAX_WASM_FUNCTIONS {
                    return Err(format!("WASM function count {count} exceeds bound"));
                }
                defined_func_types.reserve(count.min(1024));
                for _ in 0..count {
                    let type_idx = sec.read_u32_leb128()?;
                    if (type_idx as usize) >= types.len() {
                        return Err(format!(
                            "defined function references out-of-bounds type index {type_idx}"
                        ));
                    }
                    defined_func_types.push(type_idx);
                }
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Function section".to_owned());
                }
            }
            5 => {
                // Memory section
                let count = sec.read_u32_leb128()? as usize;
                if count > MAX_WASM_MEMORIES {
                    return Err(format!("WASM memory count {count} exceeds bound"));
                }
                for _ in 0..count {
                    sec.read_limits()?;
                }
                defined_memory_count = count as u32;
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Memory section".to_owned());
                }
            }
            7 => {
                // Export section
                let count = sec.read_u32_leb128()? as usize;
                if count > MAX_WASM_EXPORTS {
                    return Err(format!("WASM export count {count} exceeds bound"));
                }
                for _ in 0..count {
                    let name = sec.read_name()?.to_owned();
                    let kind_byte = sec.read_u8()?;
                    let kind = match kind_byte {
                        0x00 => WasmExportKind::Func,
                        0x01 => WasmExportKind::Table,
                        0x02 => WasmExportKind::Memory,
                        0x03 => WasmExportKind::Global,
                        _ => return Err(format!("invalid WASM export kind 0x{kind_byte:02x}")),
                    };
                    let index = sec.read_u32_leb128()?;
                    if exports
                        .insert(name.clone(), WasmExport { kind, index })
                        .is_some()
                    {
                        return Err(format!("duplicate WASM export `{name}`"));
                    }
                }
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Export section".to_owned());
                }
            }
            8 => {
                // Start section
                start_func = Some(sec.read_u32_leb128()?);
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Start section".to_owned());
                }
            }
            10 => {
                // Code section
                saw_code_section = true;
                let count = sec.read_u32_leb128()? as usize;
                if count != defined_func_types.len() {
                    return Err(format!(
                        "WASM Code section body count ({count}) disagrees with Function section count ({})",
                        defined_func_types.len()
                    ));
                }
                for (def_idx, &type_idx) in defined_func_types.iter().enumerate() {
                    let body_size = sec.read_u32_leb128()? as usize;
                    let body_bytes = sec.read_bytes(body_size)?;
                    let mut body_cur = WasmCursor::new(body_bytes);
                    let local_groups = body_cur.read_u32_leb128()? as usize;
                    let mut total_locals = 0usize;
                    for _ in 0..local_groups {
                        let rep = body_cur.read_u32_leb128()? as usize;
                        let vt = body_cur.read_u8()?;
                        if !is_valid_wasm_valtype(vt) {
                            return Err(format!(
                                "invalid local valtype 0x{vt:02x} in function body {def_idx}"
                            ));
                        }
                        total_locals = total_locals
                            .checked_add(rep)
                            .ok_or_else(|| "WASM local count overflow".to_owned())?;
                        if total_locals > MAX_WASM_LOCALS {
                            return Err(format!(
                                "WASM function body {def_idx} local count exceeds bound"
                            ));
                        }
                    }
                    let expr = body_cur.remaining();
                    if expr.last().copied() != Some(0x0B) {
                        return Err(format!(
                            "WASM function body {def_idx} missing terminating 0x0b end opcode"
                        ));
                    }
                    let sig = &types[type_idx as usize];
                    if sig.params.is_empty() && sig.results.as_slice() == [WASM_VALTYPE_I32] {
                        candidate_const_exprs.insert(def_idx, expr.to_vec());
                    }
                }
                let imported_count = imported_func_types.len();
                for (&def_idx, expr) in &candidate_const_exprs {
                    if let Some(val) = eval_const_i32_expr(
                        expr,
                        imported_count,
                        &types,
                        &defined_func_types,
                        &candidate_const_exprs,
                        0,
                    ) {
                        const_i32_returns.insert(def_idx, val);
                    }
                }
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM Code section".to_owned());
                }
            }
            12 => {
                // DataCount section
                let _count = sec.read_u32_leb128()?;
                if !sec.is_empty() {
                    return Err("trailing bytes in WASM DataCount section".to_owned());
                }
            }
            4 | 6 | 9 | 11 => {
                // Table, Global, Element, Data: section framing & length bounds verified above.
            }
            _ => unreachable!("section_id validated above"),
        }
    }

    if !defined_func_types.is_empty() && !saw_code_section {
        return Err(format!(
            "WASM module declares {} defined functions without a Code section",
            defined_func_types.len()
        ));
    }

    let total_funcs = imported_func_types.len() + defined_func_types.len();
    let total_memories = u64::from(imported_memory_count) + u64::from(defined_memory_count);
    if let Some(sf) = start_func
        && (sf as usize) >= total_funcs
    {
        return Err(format!(
            "WASM Start function index {sf} out of bounds (total functions: {total_funcs})"
        ));
    }
    for (name, exp) in &exports {
        match exp.kind {
            WasmExportKind::Func => {
                if (exp.index as usize) >= total_funcs {
                    return Err(format!(
                        "WASM export `{name}` references out-of-bounds function index {} (total: {total_funcs})",
                        exp.index
                    ));
                }
            }
            WasmExportKind::Memory => {
                if u64::from(exp.index) >= total_memories {
                    return Err(format!(
                        "WASM export `{name}` references out-of-bounds memory index {} (total: {total_memories})",
                        exp.index
                    ));
                }
            }
            WasmExportKind::Table | WasmExportKind::Global => {}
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

impl ParsedWasmModule {
    fn func_type(&self, func_idx: u32) -> Option<&WasmFuncType> {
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

fn require_wasm_memory_export(parsed: &ParsedWasmModule, label: &str) -> Result<(), String> {
    match parsed.exports.get("memory") {
        Some(exp) if exp.kind == WasmExportKind::Memory => Ok(()),
        Some(exp) => Err(format!(
            "{label}: export `memory` has kind {:?} (expected Memory)",
            exp.kind
        )),
        None => Err(format!("{label}: missing required `memory` export")),
    }
}

fn require_wasm_func_export(
    parsed: &ParsedWasmModule,
    name: &str,
    expected_params: &[u8],
    expected_results: &[u8],
    label: &str,
) -> Result<u32, String> {
    let exp = parsed
        .exports
        .get(name)
        .ok_or_else(|| format!("{label}: missing required function export `{name}`"))?;
    if exp.kind != WasmExportKind::Func {
        return Err(format!(
            "{label}: export `{name}` has kind {:?} (expected Func)",
            exp.kind
        ));
    }
    let actual = parsed
        .func_type(exp.index)
        .ok_or_else(|| format!("{label}: export `{name}` has unresolved function type"))?;
    if actual.params.as_slice() != expected_params || actual.results.as_slice() != expected_results
    {
        return Err(format!(
            "{label}: export `{name}` signature mismatch: got {}, expected {}",
            format_wasm_sig(&actual.params, &actual.results),
            format_wasm_sig(expected_params, expected_results),
        ));
    }
    Ok(exp.index)
}

fn validate_parsed_wasm_role(
    parsed: &ParsedWasmModule,
    role: WasmRuntimeRole,
    label: &str,
) -> Result<(), String> {
    const P0: &[u8] = &[];
    const P1: &[u8] = &[WASM_VALTYPE_I32];
    const P2: &[u8] = &[WASM_VALTYPE_I32, WASM_VALTYPE_I32];
    const R1: &[u8] = &[WASM_VALTYPE_I32];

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
// Staged rollback-capable bundle publication (Finding 3)
// ============================================================================

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PublishFault {
    Stage(String),
    Backup(String),
    Replace(String),
    Cleanup(String),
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

    for key in prior.artifacts.keys() {
        insert_local(key);
    }
    if let Some(wir) = prior.runtime.wir.as_deref() {
        insert_local(wir);
    }
    insert_local(&prior.runtime.css);
    insert_local(&prior.runtime.dom_shell);
    if let Some(swap) = prior.runtime.stream_swap.as_deref() {
        insert_local(swap);
    }
    insert_local(&prior.runtime.actor_wasm);
    insert_local(&prior.runtime.broker_wasm);
    if let Some(modules) = prior.runtime.actor_modules.as_ref() {
        for mod_ref in modules {
            insert_local(&mod_ref.wasm);
            if let Some(wir) = mod_ref.wir.as_deref() {
                insert_local(wir);
            }
        }
    }
    for asset in prior.assets.values() {
        insert_local(&asset.path);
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
    file.sync_all()?;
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

    /// Writes the complete deterministic WASM bundle into `out_dir` using a
    /// staged, rollback-capable commit.
    ///
    /// - Validates every output path (`portable_path`), rejects `app.js`/`ses.js`,
    ///   and enforces ordinary-file/directory (non-symlink/reparse-point) checks
    ///   before modifying any live file.
    /// - Inspects any existing live `manifest.json` to establish the exact set
    ///   of prior compiler-owned artifacts — never deleting unrelated user files
    ///   such as `actor-01.wir` based on filename patterns.
    /// - Stages and validates all outputs in a temporary directory on the same
    ///   filesystem, backs up every overwritten or pruned live file, commits
    ///   staged files with `manifest.json` written last, prunes only established
    ///   stale compiler-owned artifacts, and restores every prior file (or leaves
    ///   zero partial files on a first build) if any step fails.
    pub fn write_to(&self, out_dir: &Path) -> io::Result<()> {
        #[cfg(test)]
        {
            self.write_to_impl(out_dir, None)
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
    ) -> io::Result<()> {
        self.write_to_impl(out_dir, fault)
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
            if !portable_path(rel) {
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
    ) -> io::Result<()> {
        let outputs = self.collect_planned_outputs()?;
        let dest = resolve_bundle_destination(out_dir)?;
        let parent = dest
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing bundle parent"))?;

        let dest_existed = match fs::symlink_metadata(&dest) {
            Ok(_) => {
                check_ordinary(&dest, true)?;
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };

        // Establish prior compiler-owned files strictly from the live manifest.json.
        let prior_manifest = if dest_existed {
            read_prior_manifest(&dest)?
        } else {
            None
        };
        let prior_owned = prior_manifest
            .as_ref()
            .map(collect_prior_owned_artifacts)
            .unwrap_or_default();

        // Validate every live path we will overwrite or prune BEFORE touching anything.
        let mut existing_overwrite_targets: BTreeSet<String> = BTreeSet::new();
        if dest_existed {
            for rel in outputs.keys() {
                if validate_live_rel_path(&dest, rel)? {
                    existing_overwrite_targets.insert(rel.clone());
                }
            }
        }

        let mut stale_files: Vec<String> = Vec::new();
        if let Some(prior) = prior_manifest.as_ref() {
            for rel in &prior_owned {
                if outputs.contains_key(rel) {
                    continue;
                }
                // Preserve an external catalog-pinned .wasm file that the new
                // manifest still references with the exact same digest.
                if rel.ends_with(".wasm")
                    && let (Some(old_art), Some(new_art)) =
                        (prior.artifacts.get(rel), self.manifest.artifacts.get(rel))
                    && old_art == new_art
                {
                    continue;
                }
                if validate_live_rel_path(&dest, rel)? {
                    stale_files.push(rel.clone());
                }
            }
        }

        // Phase 1: Stage and validate EVERY output file on the same filesystem.
        let temp_root = create_temp_publish_dir(parent)?;
        let stage_dir = temp_root.join("stage");
        let backup_dir = temp_root.join("backup");

        let stage_result: io::Result<()> = (|| {
            fs::create_dir(&stage_dir)?;
            fs::create_dir(&backup_dir)?;
            for (rel, bytes) in &outputs {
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
            Ok(())
        })();

        if let Err(err) = stage_result {
            let _ = remove_ordinary_tree(&temp_root);
            return Err(err);
        }

        // Phase 2: Backup every live file that will be overwritten or pruned.
        let mut backed_up: BTreeSet<String> = BTreeSet::new();
        let backup_result: io::Result<()> = (|| {
            for rel in existing_overwrite_targets.iter().chain(stale_files.iter()) {
                #[cfg(test)]
                if matches!(fault, Some(PublishFault::Backup(target)) if target == rel) {
                    return Err(io::Error::other(format!(
                        "injected backup failure for `{rel}`"
                    )));
                }
                let src = dest.join(rel);
                let dst = backup_dir.join(rel);
                if let Some(p) = dst.parent() {
                    fs::create_dir_all(p)?;
                }
                let copied = fs::copy(&src, &dst)?;
                let expected = fs::symlink_metadata(&src)?.len();
                if copied != expected {
                    return Err(io::Error::other(format!(
                        "backup size mismatch for `{rel}` ({copied} != {expected})"
                    )));
                }
                backed_up.insert(rel.clone());
            }
            Ok(())
        })();

        if let Err(err) = backup_result {
            let _ = remove_ordinary_tree(&temp_root);
            return Err(err);
        }

        // Phase 3: Commit staged files (with manifest.json LAST), then prune
        // established stale compiler-owned files. Roll back completely on error.
        let mut created_dest = false;
        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let mut committed: Vec<String> = Vec::new();
        let mut pruned: Vec<String> = Vec::new();

        let commit_result: io::Result<()> = (|| {
            if !dest_existed {
                fs::create_dir(&dest)?;
                created_dest = true;
            }

            // Replace/install every non-manifest file first.
            for rel in outputs.keys() {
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
            }

            // Publish manifest.json LAST among bundle outputs.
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

            // Prune ONLY established stale compiler-owned artifacts.
            for rel in &stale_files {
                #[cfg(test)]
                if matches!(fault, Some(PublishFault::Cleanup(target)) if target == rel) {
                    return Err(io::Error::other(format!(
                        "injected cleanup failure for `{rel}`"
                    )));
                }
                let live_path = dest.join(rel);
                check_ordinary(&live_path, false)?;
                remove_file_with_retry(&live_path)?;
                pruned.push(rel.clone());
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

            #[cfg(test)]
            if matches!(fault, Some(PublishFault::Cleanup(target)) if target == "__temp__") {
                return Err(io::Error::other("injected cleanup failure for temp state"));
            }

            Ok(())
        })();

        if let Err(commit_err) = commit_result {
            let mut rollback_errors: Vec<String> = Vec::new();

            // 1. Remove newly-added files that did not exist before publication.
            for rel in committed.iter().rev() {
                if !backed_up.contains(rel)
                    && let Err(e) = remove_file_with_retry(&dest.join(rel))
                {
                    rollback_errors.push(format!("remove newly added `{rel}`: {e}"));
                }
            }

            // 2. Restore every overwritten or pruned file from backup to its exact prior bytes.
            let mut restore_targets: BTreeSet<&str> = BTreeSet::new();
            for rel in &committed {
                if backed_up.contains(rel) {
                    restore_targets.insert(rel.as_str());
                }
            }
            for rel in &pruned {
                if backed_up.contains(rel) {
                    restore_targets.insert(rel.as_str());
                }
            }
            for rel in restore_targets {
                let live_path = dest.join(rel);
                let backup_path = backup_dir.join(rel);
                if let Some(p) = live_path.parent()
                    && let Err(e) = fs::create_dir_all(p)
                {
                    rollback_errors.push(format!("recreate parent for `{rel}`: {e}"));
                    continue;
                }
                if let Err(rename_err) = rename_with_retry(&backup_path, &live_path) {
                    // Fallback to copy if rename hits a transient platform restriction.
                    if let Err(copy_err) = fs::copy(&backup_path, &live_path) {
                        rollback_errors.push(format!(
                            "restore `{rel}` failed (rename: {rename_err}; copy: {copy_err})"
                        ));
                    }
                }
            }

            // 3. Remove newly created empty subdirectories (deepest first), and
            //    remove `dest` itself on a failed first build so zero partial state remains.
            for dir in created_dirs.iter().rev() {
                let _ = remove_dir_with_retry(dir);
            }
            if created_dest {
                let _ = remove_dir_with_retry(&dest);
            }

            // 4. Clean up temporary staging/backup directory.
            let _ = remove_ordinary_tree(&temp_root);

            if rollback_errors.is_empty() {
                return Err(commit_err);
            }
            return Err(io::Error::other(format!(
                "{commit_err}; rollback encountered errors: {}",
                rollback_errors.join("; ")
            )));
        }

        // Phase 4: Clean up temporary staging/backup state after successful commit.
        remove_ordinary_tree(&temp_root)?;
        Ok(())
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
                let actor_needs_doc = next_manifest.needs_doc_engine
                    && (fname != "actor_wasm_runtime_core.wasm" || all_core_named);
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

        let mut loaded: BTreeMap<String, (Vec<u8>, String, ParsedWasmModule)> = BTreeMap::new();
        for (filename, role) in &required_roles {
            let src = runtime_dir.join(filename);
            if !loaded.contains_key(filename) {
                if !src.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!(
                            "missing required WASM runtime `{filename}` in `{}` (provide all required runtimes via --runtime-dir or omit --runtime-dir to use a versioned runtime_catalog)",
                            runtime_dir.display()
                        ),
                    ));
                }
                let bytes = fs::read(&src)?;
                let parsed = parse_wasm_module(&bytes).map_err(|reason| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid WASM binary `{}`: {reason}", src.display()),
                    )
                })?;
                let sha256 = digest(&bytes);
                loaded.insert(filename.clone(), (bytes, sha256, parsed));
            }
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

        let next_manifest_json = serde_json::to_string_pretty(&next_manifest)
            .map_err(|e| io::Error::other(format!("manifest serialization failed: {e}")))?;

        // Commit all updates atomically only after every runtime passed validation.
        self.manifest = next_manifest;
        self.binary_files = next_binary_files;
        self.manifest_json = next_manifest_json;
        Ok(())
    }
}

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
    let doc_engine_index = actor_modules
        .as_ref()
        .map(|_| DocEngineIndex::new(checked, &derived));

    if let Some(runtime_dir) = &options.runtime_dir {
        let mut loaded_cache: BTreeMap<String, (Vec<u8>, String, ParsedWasmModule)> =
            BTreeMap::new();
        let broker_fname = local_runtime_filename(&options.broker_wasm_url).ok_or_else(|| {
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
            let doc_index = doc_engine_index
                .as_ref()
                .expect("doc_engine_index built for per-actor modules");
            let mut saw_full = false;
            let mut saw_core = false;
            for mod_ref in modules.iter_mut() {
                let needs_doc = actor_needs_doc_engine_with_index(
                    checked,
                    &derived,
                    mod_ref.actor_idx,
                    doc_index,
                );
                let (selected_url, selected_fname) = if options.actor_wasm_url
                    == "./actor_wasm_runtime.wasm"
                {
                    if !needs_doc && runtime_dir.join("actor_wasm_runtime_core.wasm").is_file() {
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
            let needs_doc = dom_shell_features.needs_doc_engine();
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
                let fname = local_runtime_filename(&options.actor_wasm_url).ok_or_else(|| {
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
            let doc_index = doc_engine_index
                .as_ref()
                .expect("doc_engine_index built for per-actor modules");
            let mut saw_full = false;
            let mut saw_core = false;
            for mod_ref in modules.iter_mut() {
                let needs_doc = actor_needs_doc_engine_with_index(
                    checked,
                    &derived,
                    mod_ref.actor_idx,
                    doc_index,
                );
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
                dom_shell_features.needs_doc_engine(),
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

    let manifest = build_manifest_checked(
        provider_checked,
        checked,
        &derived,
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

        // 3. Inject failures across staging, backup, replacement (later slice & manifest),
        //    and cleanup (pruning stale actor-1.wir & stream-swap.mjs):
        //    EVERY failure must preserve exact prior digests, loadability, and user files.
        for fault in [
            PublishFault::Stage("actor-0.wir".into()),
            PublishFault::Backup("dom-shell.mjs".into()),
            PublishFault::Replace("dom-shell.mjs".into()),
            PublishFault::Replace("manifest.json".into()),
            PublishFault::Cleanup("actor-1.wir".into()),
            PublishFault::Cleanup("stream-swap.mjs".into()),
            PublishFault::Cleanup("__temp__".into()),
        ] {
            let err = iso1
                .write_to_with_fault(&live_dir, Some(&fault))
                .expect_err("injected fault must fail closed");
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

        // 4. Replacement fault on a LATER slice (`actor-1.wir`) when overwriting shared -> isolated
        //    AND cleanup fault on stale `app.wir`.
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

        for fault in [
            PublishFault::Replace("actor-1.wir".into()),
            PublishFault::Cleanup("app.wir".into()),
        ] {
            iso2.write_to_with_fault(&live_dir, Some(&fault))
                .expect_err("shared -> isolated fault must fail");
            assert_eq!(
                snapshot_dir_digests(&live_dir),
                before_shared,
                "shared bundle must be fully restored after {fault:?}"
            );
            assert!(live_dir.join("app.wir").is_file());
            assert!(!live_dir.join("actor-0.wir").exists());
            assert!(!live_dir.join("actor-1.wir").exists());
            verify_live_bundle_loadable(&live_dir);
            assert_no_temp_publish_dirs(&root);
        }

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
}

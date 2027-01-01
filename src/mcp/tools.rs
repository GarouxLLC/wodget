//! Deterministic MCP tools, flat JSON schemas, and opt-in synthetic browser preview dispatch.
//!
//! Exposes the 13 core deterministic tools (spec Section 4.1) unconditionally
//! and registers `verify_synthetic_preview` (spec Section 4.2) strictly when
//! `--enable-browser-preview` is set.

use crate::{
    ide::{
        CompileTarget, DomVocabContext, FlowEndpointFilter, IdeEngine, IdeError, MAX_OVERLAY_BYTES,
        QuickFixSelector, SymbolQuery, WorkspaceSnapshot, apply_quick_fix_targeted,
        check_flow_contract, compile_summary_with_options as compile_summary, diagnose,
        explain_flow_violation, format_source, list_flow_endpoints, normalize_workspace_path,
        workspace_summary,
    },
    language::source::is_source_path,
    mcp::{
        browser_preview::{PreviewInteraction, PreviewRequest, Viewport, run_synthetic_preview},
        workspace::{
            BatchWriteError, ConfinedWorkspace, PendingWrite, WriteFaultAction, WriteFaultHook,
            WriteFaultPoint, max_file_bytes_for_path,
        },
    },
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Internal tool error carrying optional structured details (e.g. transactional
/// multi-file batch rollback metadata) for `rpc.rs`.
#[derive(Clone, Debug)]
pub(crate) struct ToolError {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl ToolError {
    pub(crate) fn ide(err: IdeError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            details: None,
        }
    }

    pub(crate) fn batch_write(err: BatchWriteError) -> Self {
        let mut details = Map::new();
        details.insert("failed_path".into(), json!(err.failed_path));
        if let Some(path) = &err.failed_path
            && err.actual_bytes.is_some()
        {
            details.insert("path".into(), json!(path));
        }
        if let Some(actual_bytes) = err.actual_bytes {
            details.insert("actual_bytes".into(), json!(actual_bytes));
        }
        if let Some(limit_bytes) = err.limit_bytes {
            details.insert("limit_bytes".into(), json!(limit_bytes));
        }
        details.insert("rolled_back_paths".into(), json!(err.rolled_back_paths));
        details.insert("rollback_conflicts".into(), json!(err.rollback_conflicts));
        details.insert("unrecovered_paths".into(), json!(err.unrecovered_paths));
        Self {
            code: err.code,
            message: err.message,
            details: Some(Value::Object(details)),
        }
    }

    pub(crate) fn post_commit_refresh_failed(
        committed_paths: Vec<String>,
        refresh_err: IdeError,
    ) -> Self {
        let paths_display = committed_paths.join(", ");
        let message = format!(
            "writes ALREADY committed on disk for [{paths_display}], but post-commit workspace refresh failed ({}: {}); retrying would repeat the mutation",
            refresh_err.code, refresh_err.message
        );
        let details = json!({
            "committed": true,
            "committed_paths": committed_paths,
            "refresh_error": {
                "code": refresh_err.code,
                "message": refresh_err.message,
            },
        });
        Self {
            code: "POST_COMMIT_REFRESH_FAILED".to_owned(),
            message,
            details: Some(details),
        }
    }

    pub(crate) fn into_ide_error(self) -> IdeError {
        IdeError::new(self.code, self.message)
    }
}

impl From<IdeError> for ToolError {
    fn from(err: IdeError) -> Self {
        Self::ide(err)
    }
}

/// Tool descriptor returned by `tools/list`.
pub fn tool_definitions(enable_browser_preview: bool) -> Vec<Value> {
    let mut tools = vec![
        // A. Diagnostics & Incremental Checking
        json!({
            "name": "diagnose",
            "description": "Run error-recovering workspace diagnostics across .wodget modules, policy, DOM vocabulary, and flow contracts with optional speculative in-memory overlays. Returns snapshot-bound diagnostic_id on each diagnostic (bound to the workspace files, explicit `entry`, and any transient overlays) plus semantic_checks_run and checks_skipped. Callers diagnosing a non-default entrypoint via `entry` must pass the same `entry` to `apply_quick_fix`. Diagnostics produced with transient overlays (`files_overlay`, `policy_overlay`, `contract_overlay`) are speculative and cannot be applied by disk-backed `apply_quick_fix` (which validates against disk contents and never implicitly persists speculative overlays).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint .wodget/.ifc path. Pass the same `entry` to `apply_quick_fix` when fixing diagnostics for a non-default app." },
                    "files_overlay": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Optional map of workspace-relative file paths to transient UTF-8 source overlays (capped at 4 MiB aggregate). Diagnostics produced under transient overlays are speculative and are not persisted or accepted by `apply_quick_fix`."
                    },
                    "policy_overlay": { "type": "string", "description": "Optional transient policy JSON string (speculative; never persisted by `apply_quick_fix`)." },
                    "contract_overlay": { "type": "string", "description": "Optional transient flow-contract JSON string (speculative; never persisted by `apply_quick_fix`)." },
                    "strict_css": { "type": "boolean", "description": "Check strict CSS restrictions." },
                    "require_wcag_aa": { "type": "boolean", "description": "Treat static accessibility violations as errors." },
                    "a11y_report": { "type": "boolean", "description": "Return the three-tier ledger in memory when analysis succeeds." },
                    "include_warnings": { "type": "boolean", "description": "Include compiler warnings (default: true)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "apply_quick_fix",
            "description": "Apply (or dry-run preview) a compiler-generated quick fix for a specific diagnostic and re-run workspace diagnostics. Requires `fix_index` plus either a nonempty `diagnostic_id` from diagnose (optionally paired with corroborating `file` and/or `diagnostic_code`) or both nonempty `file` and `diagnostic_code` (legacy unambiguous pair). When applying a fix for a non-default entrypoint diagnosed via `diagnose({ entry })`, pass the same `entry` here; selection is request-local and does not change the default entrypoint. Validates against disk-backed workspace contents only: diagnostic_ids produced under transient overlays (`files_overlay`, `policy_overlay`, `contract_overlay`) are rejected as stale (`STALE_DIAGNOSTIC`) and speculative overlays are never implicitly persisted. Rejects incomplete, empty, stale, mismatched, or ambiguous selectors without writing disk. Multi-file writes are staged transactionally; write mode is disabled under --readonly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Optional workspace-relative entrypoint .wodget/.ifc path matching the `entry` passed to `diagnose` for a non-default app. Applied request-locally to selector validation, preview, and post-write diagnostics without mutating the default entrypoint."
                    },
                    "diagnostic_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Nonempty snapshot-bound diagnostic_id returned by diagnose (preferred; uniquely targets one diagnostic and may be accompanied by corroborating `file` and/or `diagnostic_code`)."
                    },
                    "file": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Nonempty workspace-relative file path reported on the diagnostic (validated against `diagnostic_id` when supplied, or required alongside `diagnostic_code` when `diagnostic_id` is omitted)."
                    },
                    "diagnostic_code": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Nonempty stable diagnostic code (e.g. AUTHORITY, TYPE, FLOW_CONTRACT_VIOLATION; validated against `diagnostic_id` when supplied, or required alongside `file` when `diagnostic_id` is omitted)."
                    },
                    "fix_index": { "type": "integer", "minimum": 0, "description": "Zero-based index into the diagnostic's quick_fixes array." },
                    "dry_run": { "type": "boolean", "description": "Preview unified diff without mutating disk (default: false)." }
                },
                "required": ["fix_index"],
                "anyOf": [
                    { "required": ["diagnostic_id"] },
                    { "required": ["file", "diagnostic_code"] }
                ],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "format_source",
            "description": "Format .wodget/.ifc or JSON files canonically. Never mutates disk unless write=true and --readonly is not set.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Workspace-relative file paths to format."
                    },
                    "write": { "type": "boolean", "description": "Atomically write formatted files to disk (default: false; disabled under --readonly)." }
                },
                "required": ["files"],
                "additionalProperties": false
            }
        }),
        // B. Semantic Introspection & Safe Refactoring
        json!({
            "name": "workspace_summary",
            "description": "Return a compact map of workspace modules, actors, layout slots, stores, components, types, policy path, flow-contract path, and compiler profile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint override." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "inspect_symbol",
            "description": "Inspect a symbol by { file, line, column } or { symbol }, returning exact resolved type, declaration span, owning actor, signature, references, and flow-contract rules.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Symbol name or qualified name (e.g. actor.state or capability)." },
                    "file": { "type": "string", "description": "Workspace-relative file path for position lookup." },
                    "line": { "type": "integer", "minimum": 1, "description": "1-based line number for position lookup." },
                    "column": { "type": "integer", "minimum": 1, "description": "1-based column number for position lookup." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "find_references",
            "description": "Find all typed declaration, read, write, call, and capability invocation sites for a symbol by { symbol } or { file, line, column }.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Symbol name or qualified name." },
                    "file": { "type": "string", "description": "Workspace-relative file path for position lookup." },
                    "line": { "type": "integer", "minimum": 1, "description": "1-based line number for position lookup." },
                    "column": { "type": "integer", "minimum": 1, "description": "1-based column number for position lookup." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "rename_symbol",
            "description": "Perform safe workspace-wide symbol rename with unified diffs, flagged policy/contract JSON references, and post-rename diagnostic counts. Write mode is disabled under --readonly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Symbol name or qualified name to rename." },
                    "new_name": { "type": "string", "description": "New valid Wodget identifier." },
                    "dry_run": { "type": "boolean", "description": "Preview diffs without writing disk (default: false)." },
                    "file": { "type": "string", "description": "Optional workspace-relative file path (alternative to symbol)." },
                    "line": { "type": "integer", "minimum": 1, "description": "Optional 1-based line number." },
                    "column": { "type": "integer", "minimum": 1, "description": "Optional 1-based column number." }
                },
                "required": ["new_name"],
                "additionalProperties": false
            }
        }),
        // C. Policy, Capabilities, Closed DOM Vocabulary
        json!({
            "name": "describe_policy",
            "description": "Inspect admitted operations, store capabilities, actor grants, ConfinedWasm bindings, and OP_SYNC_HOST adapters. Compact by default; expands schemas when filtered.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "policy": { "type": "string", "description": "Optional workspace-relative policy JSON path or inline JSON." },
                    "operation": { "type": "string", "description": "Optional operation name filter (expands full input/output schemas)." },
                    "adapter": { "type": "string", "description": "Optional host adapter name filter." },
                    "transfer": {
                        "description": "Review inline Wodget transfer source, policy and plan. Supply approval to check the exact requested grants. No execution.",
                        "type":"object","additionalProperties":false,
                        "properties":{
                            "source":{"type":"string","maxLength":1048576},
                            "policy":{"type":"string","maxLength":1048576},
                            "plan":{"type":"string","maxLength":1048576},
                            "approval":{"type":"string","maxLength":1048576}
                        },"required":["source","policy","plan"]
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "query_dom_vocab",
            "description": "Query the live closed DOM vocabulary directly from wodget-dom-vocab for allowed tags, void status, per-tag attributes, URL rules, reserved data-wodget* rules, and --* style rules.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tag": { "type": "string", "description": "Optional HTML or SVG tag name to inspect." },
                    "attr": { "type": "string", "description": "Optional attribute name to validate." },
                    "value": { "type": "string", "description": "Optional sample attribute value to validate." },
                    "context": {
                        "type": "string",
                        "enum": ["template", "wfrm", "ssr_adopt"],
                        "description": "Validation context (default: template)."
                    }
                },
                "additionalProperties": false
            }
        }),
        // D. Flow-Contract Authoring & Witness Explanation
        json!({
            "name": "list_flow_endpoints",
            "description": "Enumerate all valid schema_version 2 flow-contract sources and sinks with copy-ready canonical JSON node snippets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint override." },
                    "policy": { "type": "string", "description": "Optional workspace-relative policy JSON path or inline JSON." },
                    "kind": {
                        "type": "string",
                        "enum": ["source", "sink", "all"],
                        "description": "Filter by endpoint direction (default: all)."
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "check_flow_contract",
            "description": "Run full schema_version 1/2 flow-contract analysis (forbid and allow_only including grouped from) returning per-rule verdicts and canonical SHA-256 contract identity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint override." },
                    "policy": { "type": "string", "description": "Optional workspace-relative policy JSON path or inline JSON." },
                    "contract_overlay": { "type": "string", "description": "Optional transient flow-contract JSON string." },
                    "require_contract": { "type": "boolean", "description": "Fail if no non-empty flow contract is provided (default: false)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "explain_flow_violation",
            "description": "Extract the exact ordered dependency witness chain (value, control, capability_occurrence, list_structure, store relays) and remediation options for a flow-contract rule.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rule_id": { "type": "string", "description": "Rule ID from the flow contract." },
                    "from": { "type": "string", "description": "Optional source node ID for grouped allow_only rules." },
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint override." },
                    "policy": { "type": "string", "description": "Optional workspace-relative policy JSON path or inline JSON." },
                    "contract_overlay": { "type": "string", "description": "Optional transient flow-contract JSON string." }
                },
                "required": ["rule_id"],
                "additionalProperties": false
            }
        }),
        // E. Deterministic Compilation & Confinement Preview
        json!({
            "name": "compile_summary",
            "description": "Run deterministic in-memory compilation preview returning emitted actors, layout slots, relay edges, bundle byte breakdown, ABI versions, and fetch_profile confinement eligibility (web target reports incomplete with provider_admission_unavailable without provider admission evidence, or ineligible on legacy transport / unmapped host).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint override." },
                    "policy": { "type": "string", "description": "Optional workspace-relative policy JSON path or inline JSON." },
                    "contract": { "type": "string", "description": "Optional workspace-relative flow-contract JSON path or inline JSON." },
                    "target": {
                        "type": "string",
                        "enum": ["wasm", "web"],
                        "description": "Compilation target (default: wasm)."
                    },
                    "strict_css": { "type": "boolean", "description": "Check strict CSS restrictions." },
                    "require_wcag_aa": { "type": "boolean", "description": "Reject static accessibility violations. Use diagnose for the ledger." },
                    "per_actor_isolation": { "type": "boolean", "description": "Enable per-actor WASM isolation slices (default: true)." }
                },
                "additionalProperties": false
            }
        }),
    ];

    if enable_browser_preview {
        tools.push(json!({
            "name": "verify_synthetic_preview",
            "description": "Compile the workspace app in-memory and render it in an isolated local headless browser against synthetic fixture data only (zero external network access).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Workspace-relative entrypoint .wodget/.ifc path." },
                    "policy": { "type": "string", "description": "Workspace-relative policy JSON path." },
                    "fixture_responses": {
                        "type": "object",
                        "description": "Optional map of operation names or route paths to local synthetic JSON responses."
                    },
                    "viewport": {
                        "type": "object",
                        "properties": {
                            "width": { "type": "integer", "minimum": 1 },
                            "height": { "type": "integer", "minimum": 1 }
                        },
                        "required": ["width", "height"]
                    },
                    "interactions": {
                        "type": "array",
                        "items": { "type": "object" },
                        "description": "Optional deterministic UI interactions (click, input, select, wait_ms)."
                    },
                    "include_dom_summary": { "type": "boolean", "description": "Include bounded rendered DOM summary (default: false)." },
                    "target": {
                        "type": "string",
                        "enum": ["web", "wasm"],
                        "description": "Preview bundle target (default: web)."
                    }
                },
                "required": ["entry", "policy"],
                "additionalProperties": false
            }
        }));
    }

    tools
}

/// Returns whether `name` is an enabled tool in the current server configuration.
pub fn is_tool_enabled(name: &str, enable_browser_preview: bool) -> bool {
    match name {
        "diagnose"
        | "apply_quick_fix"
        | "format_source"
        | "workspace_summary"
        | "inspect_symbol"
        | "find_references"
        | "rename_symbol"
        | "describe_policy"
        | "query_dom_vocab"
        | "list_flow_endpoints"
        | "check_flow_contract"
        | "explain_flow_violation"
        | "compile_summary" => true,
        "verify_synthetic_preview" => enable_browser_preview,
        _ => false,
    }
}

/// Refreshes the engine's base [`WorkspaceSnapshot`] coherently from disk while
/// preserving the persistent SHA-256 [`crate::ide::AnalysisCache`], profile,
/// and compiler limits.
pub fn refresh_workspace_snapshot(
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<(), IdeError> {
    let mut fresh = workspace.discover_snapshot()?;
    fresh.set_profile(engine.snapshot().profile());
    fresh.set_limits(engine.snapshot().limits().clone());
    *engine.snapshot_mut() = fresh;
    Ok(())
}

/// Executes a single enabled MCP tool and returns its structured JSON payload.
pub fn call_tool(
    name: &str,
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    enable_browser_preview: bool,
) -> Result<Value, IdeError> {
    call_tool_with_hook(name, args, workspace, engine, enable_browser_preview, None)
        .map_err(ToolError::into_ide_error)
}

pub(crate) fn call_tool_with_hook(
    name: &str,
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    enable_browser_preview: bool,
    fault_hook: Option<&WriteFaultHook>,
) -> Result<Value, ToolError> {
    match name {
        "diagnose" => tool_diagnose(args, workspace, engine).map_err(ToolError::ide),
        "apply_quick_fix" => tool_apply_quick_fix(args, workspace, engine, fault_hook),
        "format_source" => tool_format_source(args, workspace, engine, fault_hook),
        "workspace_summary" => {
            tool_workspace_summary(args, workspace, engine).map_err(ToolError::ide)
        }
        "inspect_symbol" => tool_inspect_symbol(args, workspace, engine).map_err(ToolError::ide),
        "find_references" => tool_find_references(args, workspace, engine).map_err(ToolError::ide),
        "rename_symbol" => tool_rename_symbol(args, workspace, engine, fault_hook),
        "describe_policy" => tool_describe_policy(args, workspace, engine).map_err(ToolError::ide),
        "query_dom_vocab" => tool_query_dom_vocab(args, engine).map_err(ToolError::ide),
        "list_flow_endpoints" => {
            tool_list_flow_endpoints(args, workspace, engine).map_err(ToolError::ide)
        }
        "check_flow_contract" => {
            tool_check_flow_contract(args, workspace, engine).map_err(ToolError::ide)
        }
        "explain_flow_violation" => {
            tool_explain_flow_violation(args, workspace, engine).map_err(ToolError::ide)
        }
        "compile_summary" => tool_compile_summary(args, workspace, engine).map_err(ToolError::ide),
        "verify_synthetic_preview" => {
            if !enable_browser_preview {
                return Err(ToolError::ide(IdeError::new(
                    "TOOL_DISABLED",
                    "verify_synthetic_preview is disabled; launch wodget mcp with --enable-browser-preview",
                )));
            }
            tool_verify_synthetic_preview(args, workspace, engine).map_err(ToolError::ide)
        }
        other => Err(ToolError::ide(IdeError::new(
            "UNKNOWN_TOOL",
            format!("unknown tool `{other}`"),
        ))),
    }
}

fn tool_diagnose(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let entry = optional_str(args, "entry")?;
    let policy_overlay = optional_str(args, "policy_overlay")?;
    let contract_overlay = optional_str(args, "contract_overlay")?;
    let include_warnings = optional_bool(args, "include_warnings")?.unwrap_or(true);
    let options = review_options(args)?;
    let report = optional_bool(args, "a11y_report")?.unwrap_or(false);
    let files_overlay = optional_string_map(args, "files_overlay")?;

    // Check symlink confinement and overlay budget early before refreshing disk.
    if let Some(map) = &files_overlay {
        let mut total = policy_overlay.map_or(0, str::len) + contract_overlay.map_or(0, str::len);
        for (path, content) in map {
            let _norm = workspace.reject_symlink_if_present(path)?;
            total = total.saturating_add(content.len());
            if total > MAX_OVERLAY_BYTES {
                return Err(IdeError::new(
                    "OVERLAY_BUDGET_EXCEEDED",
                    format!("overlay total ({total} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
                ));
            }
        }
    }
    let norm_entry = validate_entry_arg(entry, workspace)?;

    refresh_workspace_snapshot(workspace, engine)?;

    let result = if norm_entry.is_none()
        && files_overlay.is_none()
        && policy_overlay.is_none()
        && contract_overlay.is_none()
    {
        engine.diagnose_with_options(include_warnings, options, report)
    } else {
        // Apply transient entry/overlays strictly to a per-request cloned snapshot
        // so speculative arguments never mutate the server's base snapshot.
        let mut speculative = engine.snapshot().clone();
        if let Some(entry_path) = &norm_entry {
            let in_overlay = files_overlay.as_ref().is_some_and(|m| {
                m.keys()
                    .any(|k| normalize_workspace_path(k).ok().as_deref() == Some(entry_path))
            });
            if in_overlay {
                speculative.set_entry(entry_path)?;
            } else {
                apply_disk_entry(&mut speculative, workspace, entry_path)?;
            }
        }
        if let Some(map) = &files_overlay {
            for (path, content) in map {
                speculative.set_overlay(path, content.clone())?;
            }
        }
        if let Some(policy) = policy_overlay {
            speculative.set_policy_overlay(policy)?;
        }
        if let Some(contract) = contract_overlay {
            speculative.set_flow_contract_overlay(contract)?;
        }
        crate::ide::diagnose_with_options(
            &speculative,
            engine.cache_mut(),
            include_warnings,
            options,
            report,
        )
    };
    to_json(result)
}

fn review_options(args: &Map<String, Value>) -> Result<crate::check::CheckOptions, IdeError> {
    Ok(crate::check::CheckOptions {
        strict_css: optional_bool(args, "strict_css")?.unwrap_or(false),
        require_wcag_aa: optional_bool(args, "require_wcag_aa")?.unwrap_or(false),
    })
}

fn tool_apply_quick_fix(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    fault_hook: Option<&WriteFaultHook>,
) -> Result<Value, ToolError> {
    let entry_raw = optional_str(args, "entry")?;
    let diagnostic_id = optional_str(args, "diagnostic_id")?.map(str::to_owned);
    let file_raw = optional_str(args, "file")?;
    let diagnostic_code = optional_str(args, "diagnostic_code")?.map(str::to_owned);
    let fix_index = required_usize(args, "fix_index")?;
    let dry_run = optional_bool(args, "dry_run")?.unwrap_or(false);

    // Enforce complete, nonempty quick-fix selector before touching disk or IdeEngine:
    // require either nonempty `diagnostic_id` (optionally with nonempty corroborating
    // `file`/`diagnostic_code`) or both nonempty `file` and `diagnostic_code`.
    if let Some(id) = diagnostic_id.as_deref()
        && id.trim().is_empty()
    {
        return Err(ToolError::ide(IdeError::new(
            "INVALID_SELECTOR",
            "`diagnostic_id` must be a non-empty string",
        )));
    }
    if let Some(f) = file_raw
        && f.trim().is_empty()
    {
        return Err(ToolError::ide(IdeError::new(
            "INVALID_SELECTOR",
            "`file` must be a non-empty workspace-relative path",
        )));
    }
    if let Some(code) = diagnostic_code.as_deref()
        && code.trim().is_empty()
    {
        return Err(ToolError::ide(IdeError::new(
            "INVALID_SELECTOR",
            "`diagnostic_code` must be a non-empty string",
        )));
    }
    if diagnostic_id.is_none() && (file_raw.is_none() || diagnostic_code.is_none()) {
        return Err(ToolError::ide(IdeError::new(
            "INVALID_SELECTOR",
            "quick fix selector must provide a non-empty `diagnostic_id` or both `file` and `diagnostic_code`",
        )));
    }

    let norm_entry = validate_entry_arg(entry_raw, workspace)?;
    let norm_file = match file_raw {
        Some(f) => Some(workspace.reject_symlink_if_present(f)?),
        None => None,
    };
    if !dry_run && workspace.is_readonly() {
        return Err(ToolError::ide(IdeError::new(
            "READONLY_WORKSPACE",
            "apply_quick_fix with dry_run=false is disabled in --readonly mode; pass dry_run: true to preview",
        )));
    }

    refresh_workspace_snapshot(workspace, engine)?;

    let selector = QuickFixSelector {
        diagnostic_id,
        file: norm_file,
        diagnostic_code,
    };

    // Always compute the deterministic dry-run preview first so invalid/stale/ambiguous
    // selectors or out-of-range fix_index never touch disk or create temp files.
    // When `entry` is provided, apply it strictly to a request-local cloned snapshot
    // so the server's default entrypoint is never mutated.
    let (preview, originals) = if let Some(entry_path) = norm_entry.as_deref() {
        let mut request_snap = engine.snapshot().clone();
        apply_disk_entry(&mut request_snap, workspace, entry_path)?;
        let preview = apply_quick_fix_targeted(
            &mut request_snap,
            engine.cache_mut(),
            &selector,
            fix_index,
            true,
        )?;
        let originals = snapshot_originals(&request_snap);
        (preview, originals)
    } else {
        let preview = engine.apply_quick_fix_targeted(&selector, fix_index, true)?;
        let originals = snapshot_originals(engine.snapshot());
        (preview, originals)
    };
    if dry_run {
        return to_json(preview).map_err(ToolError::ide);
    }

    let pending = build_pending_writes(&preview.updated_files, &originals)?;
    persist_batch_and_reconcile(workspace, engine, &pending, fault_hook)?;

    let diagnose_after = if let Some(entry_path) = norm_entry.as_deref() {
        let mut post_snap = engine.snapshot().clone();
        if let Err(err) = apply_disk_entry(&mut post_snap, workspace, entry_path) {
            let committed_paths: Vec<String> = pending
                .iter()
                .map(|w| {
                    normalize_workspace_path(&w.rel_path).unwrap_or_else(|_| w.rel_path.clone())
                })
                .collect();
            return Err(ToolError::post_commit_refresh_failed(committed_paths, err));
        }
        diagnose(&post_snap, engine.cache_mut(), true)
    } else {
        engine.diagnose(true)
    };
    let result = crate::ide::ApplyQuickFixResult {
        applied_title: preview.applied_title,
        dry_run: false,
        updated_files: preview.updated_files,
        diffs: preview.diffs,
        diagnose: diagnose_after,
    };
    to_json(result).map_err(ToolError::ide)
}

fn tool_format_source(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    fault_hook: Option<&WriteFaultHook>,
) -> Result<Value, ToolError> {
    let files = required_string_array(args, "files")?;
    let write = optional_bool(args, "write")?.unwrap_or(false);

    if write && workspace.is_readonly() {
        return Err(ToolError::ide(IdeError::new(
            "READONLY_WORKSPACE",
            "format_source with write=true is disabled in --readonly mode; pass write: false to preview",
        )));
    }

    let mut normalized_files = Vec::with_capacity(files.len());
    for raw in &files {
        normalized_files.push(workspace.reject_symlink_if_present(raw)?);
    }

    refresh_workspace_snapshot(workspace, engine)?;

    // Work on a cloned per-request snapshot so formatting extra non-discovered
    // JSON files does not mutate the server's base snapshot on dry runs.
    let mut snap = engine.snapshot().clone();
    let mut originals = snapshot_originals(&snap);
    for norm in &normalized_files {
        if snap.effective_file(norm).is_none() {
            let content = workspace.read_confined_file(norm, max_file_bytes_for_path(norm))?;
            snap.set_file(norm, content.clone())?;
            originals.insert(norm.clone(), content);
        }
    }

    let formatted = format_source(&snap, &normalized_files)?;
    let mut written_count = 0usize;

    if write {
        let mut seen = BTreeSet::new();
        let mut pending = Vec::new();
        for item in &formatted {
            if item.changed && seen.insert(item.file.clone()) {
                let expected = originals.get(&item.file).ok_or_else(|| {
                    IdeError::new(
                        "FILE_NOT_FOUND",
                        format!("original snapshot content missing for `{}`", item.file),
                    )
                })?;
                pending.push(PendingWrite {
                    rel_path: item.file.clone(),
                    expected_original: expected.clone(),
                    new_content: item.formatted.clone(),
                });
            }
        }
        if !pending.is_empty() {
            persist_batch_and_reconcile(workspace, engine, &pending, fault_hook)?;
            written_count = pending.len();
        }
    }

    Ok(json!({
        "write": write,
        "written_count": written_count,
        "files": formatted,
    }))
}

fn tool_workspace_summary(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let entry = optional_str(args, "entry")?;
    if let Some(entry_path) = entry {
        let _ = workspace.reject_symlink_if_present(entry_path)?;
    }
    refresh_workspace_snapshot(workspace, engine)?;
    if let Some(entry_path) = entry {
        let snap =
            build_transient_snapshot(engine.snapshot(), workspace, Some(entry_path), None, None)?;
        let summary = workspace_summary(&snap, engine.cache_mut());
        to_json(summary)
    } else {
        to_json(engine.workspace_summary())
    }
}

fn tool_inspect_symbol(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let query = parse_symbol_query(args, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;
    let inspection = engine.inspect_symbol(&query).ok_or_else(|| {
        IdeError::new(
            "SYMBOL_NOT_FOUND",
            "no symbol found matching the requested name or position",
        )
    })?;
    to_json(inspection)
}

fn tool_find_references(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let query = parse_symbol_query(args, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;
    let references = engine.find_references(&query);
    Ok(json!({
        "count": references.len(),
        "references": references,
    }))
}

fn tool_rename_symbol(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    fault_hook: Option<&WriteFaultHook>,
) -> Result<Value, ToolError> {
    let query = parse_symbol_query(args, workspace)?;
    let new_name = required_str(args, "new_name")?;
    let dry_run = optional_bool(args, "dry_run")?.unwrap_or(false);

    if !dry_run && workspace.is_readonly() {
        return Err(ToolError::ide(IdeError::new(
            "READONLY_WORKSPACE",
            "rename_symbol with dry_run=false is disabled in --readonly mode; pass dry_run: true to preview",
        )));
    }

    refresh_workspace_snapshot(workspace, engine)?;

    // Always dry-run first so invalid targets/collisions never mutate disk or create temp files.
    let preview = engine.rename_symbol(&query, new_name, true)?;
    if dry_run {
        return to_json(preview).map_err(ToolError::ide);
    }

    let originals = snapshot_originals(engine.snapshot());
    let pending = build_pending_writes(&preview.updated_files, &originals)?;
    persist_batch_and_reconcile(workspace, engine, &pending, fault_hook)?;

    let diag_after = engine.diagnose(true);
    let result = crate::ide::RenameResult {
        old_name: preview.old_name,
        new_name: preview.new_name,
        dry_run: false,
        edits: preview.edits,
        diffs: preview.diffs,
        updated_files: preview.updated_files,
        flagged_json_references: preview.flagged_json_references,
        post_rename_error_count: diag_after.error_count,
        post_rename_warning_count: diag_after.warning_count,
    };
    to_json(result).map_err(ToolError::ide)
}

fn tool_describe_policy(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let policy_arg = optional_str(args, "policy")?;
    let operation = optional_str(args, "operation")?;
    let adapter = optional_str(args, "adapter")?;
    if let Some(value) = args.get("transfer") {
        let invalid = || IdeError::new("INVALID_PARAMS", "expected only an inline transfer review");
        let input = value.as_object().ok_or_else(invalid)?;
        if args.len() != 1
            || input.iter().any(|(k, v)| {
                !matches!(k.as_str(), "source" | "policy" | "plan" | "approval")
                    || v.as_str().is_none_or(|s| s.len() > 1_048_576)
            })
        {
            return Err(invalid());
        }
        let src = required_str(input, "source")?;
        let policy = required_str(input, "policy")?;
        let plan = required_str(input, "plan")?;
        let approval = optional_str(input, "approval")?;
        let source = crate::parser::parse(src)
            .map_err(|_| IdeError::new("TRANSFER_SOURCE", "invalid transfer source"))?;
        use crate::language::transfer;
        let report = if let Some(a) = approval {
            transfer::check(&source, policy, plan, a)
        } else {
            transfer::requirements(&source, policy, plan)
        }
        .map_err(|e| IdeError::new("TRANSFER_REVIEW", format!("review rejected ({})", e.code)))?;
        return to_json(report);
    }

    validate_optional_json_arg(policy_arg, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;

    let loaded_policy = match policy_arg {
        Some(raw) => Some(resolve_json_arg(raw, workspace, engine.snapshot())?),
        None => None,
    };
    let desc = engine.describe_policy(loaded_policy.as_deref(), operation, adapter)?;
    to_json(desc)
}

fn tool_query_dom_vocab(args: &Map<String, Value>, engine: &IdeEngine) -> Result<Value, IdeError> {
    let tag = optional_str(args, "tag")?;
    let attr = optional_str(args, "attr")?;
    let value = optional_str(args, "value")?;
    let context = match optional_str(args, "context")? {
        Some(raw) => DomVocabContext::parse(raw)?,
        None => DomVocabContext::Template,
    };
    let report = engine.query_dom_vocab(tag, attr, value, context);
    to_json(report)
}

fn tool_list_flow_endpoints(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let entry = optional_str(args, "entry")?;
    let policy = optional_str(args, "policy")?;
    let filter = match optional_str(args, "kind")? {
        Some(raw) => FlowEndpointFilter::parse(raw)?,
        None => FlowEndpointFilter::All,
    };

    if let Some(entry_path) = entry {
        let _ = workspace.reject_symlink_if_present(entry_path)?;
    }
    validate_optional_json_arg(policy, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;

    let result = if entry.is_none() && policy.is_none() {
        engine.list_flow_endpoints(filter)?
    } else {
        let snap = build_transient_snapshot(engine.snapshot(), workspace, entry, policy, None)?;
        list_flow_endpoints(&snap, engine.cache_mut(), filter)?
    };
    to_json(result)
}

fn tool_check_flow_contract(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let entry = optional_str(args, "entry")?;
    let policy = optional_str(args, "policy")?;
    let contract_overlay = optional_str(args, "contract_overlay")?;
    let require_contract = optional_bool(args, "require_contract")?.unwrap_or(false);

    if let Some(entry_path) = entry {
        let _ = workspace.reject_symlink_if_present(entry_path)?;
    }
    validate_optional_json_arg(policy, workspace)?;
    validate_optional_json_arg(contract_overlay, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;

    let result = if entry.is_none() && policy.is_none() && contract_overlay.is_none() {
        engine.check_flow_contract(require_contract)?
    } else {
        let snap = build_transient_snapshot(
            engine.snapshot(),
            workspace,
            entry,
            policy,
            contract_overlay,
        )?;
        check_flow_contract(&snap, engine.cache_mut(), require_contract)?
    };
    to_json(result)
}

fn tool_explain_flow_violation(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let rule_id = required_str(args, "rule_id")?;
    let from = optional_str(args, "from")?;
    let entry = optional_str(args, "entry")?;
    let policy = optional_str(args, "policy")?;
    let contract_overlay = optional_str(args, "contract_overlay")?;

    if let Some(entry_path) = entry {
        let _ = workspace.reject_symlink_if_present(entry_path)?;
    }
    validate_optional_json_arg(policy, workspace)?;
    validate_optional_json_arg(contract_overlay, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;

    let result = if entry.is_none() && policy.is_none() && contract_overlay.is_none() {
        engine.explain_flow_violation(rule_id, from)?
    } else {
        let snap = build_transient_snapshot(
            engine.snapshot(),
            workspace,
            entry,
            policy,
            contract_overlay,
        )?;
        explain_flow_violation(&snap, engine.cache_mut(), rule_id, from)?
    };
    to_json(result)
}

fn tool_compile_summary(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let entry = optional_str(args, "entry")?;
    let policy = optional_str(args, "policy")?;
    let contract = optional_str(args, "contract")?;
    let target = match optional_str(args, "target")? {
        Some(raw) => CompileTarget::parse(raw)?,
        None => CompileTarget::Wasm,
    };
    let per_actor_isolation = optional_bool(args, "per_actor_isolation")?.unwrap_or(true);
    let options = review_options(args)?;

    if let Some(entry_path) = entry {
        let _ = workspace.reject_symlink_if_present(entry_path)?;
    }
    validate_optional_json_arg(policy, workspace)?;
    validate_optional_json_arg(contract, workspace)?;
    refresh_workspace_snapshot(workspace, engine)?;

    let result = if entry.is_none() && policy.is_none() && contract.is_none() {
        compile_summary(engine.snapshot(), target, per_actor_isolation, options)?
    } else {
        let snap = build_transient_snapshot(engine.snapshot(), workspace, entry, policy, contract)?;
        compile_summary(&snap, target, per_actor_isolation, options)?
    };
    to_json(result)
}

/// Refreshes workspace disk state coherently and builds a confined
/// [`PreviewRequest`] from the current disk sources and policy.
pub fn build_preview_request(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<PreviewRequest, IdeError> {
    let entry_raw = required_str(args, "entry")?;
    let policy_raw = required_str(args, "policy")?;
    let include_dom_summary = optional_bool(args, "include_dom_summary")?.unwrap_or(false);
    let target = optional_str(args, "target")?.map(str::to_owned);

    let entry = workspace.reject_symlink_if_present(entry_raw)?;
    if !is_source_path(&entry) {
        return Err(IdeError::new(
            "INVALID_ENTRY",
            format!("preview entry `{entry}` must end in `.wodget` or `.ifc`"),
        ));
    }

    let policy_norm = workspace.reject_symlink_if_present(policy_raw)?;

    let fixture_responses = match args.get("fixture_responses") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                out.insert(k.clone(), v.clone());
            }
            Some(out)
        }
        Some(_) => {
            return Err(IdeError::new(
                "INVALID_PARAMS",
                "fixture_responses must be a JSON object",
            ));
        }
    };

    let viewport = match args.get("viewport") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value::<Viewport>(v.clone()).map_err(|e| {
            IdeError::new("INVALID_PARAMS", format!("invalid viewport parameter: {e}"))
        })?),
    };

    let interactions = match args.get("interactions") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => serde_json::from_value::<Vec<PreviewInteraction>>(v.clone()).map_err(|e| {
            IdeError::new(
                "INVALID_PARAMS",
                format!("invalid interactions parameter: {e}"),
            )
        })?,
    };

    // Refresh workspace snapshot so sources and policy come from one coherent disk view.
    refresh_workspace_snapshot(workspace, engine)?;

    let mut sources = engine.snapshot().effective_source_files();
    if !sources.contains_key(&entry) {
        let entry_src = workspace.read_confined_file(&entry, max_file_bytes_for_path(&entry))?;
        sources.insert(entry.clone(), entry_src);
    }

    let policy_json = if engine.snapshot().policy_path() == Some(policy_norm.as_str()) {
        match engine.snapshot().effective_policy() {
            Some(p) => p.to_owned(),
            None => {
                workspace.read_confined_file(&policy_norm, max_file_bytes_for_path(&policy_norm))?
            }
        }
    } else {
        workspace.read_confined_file(&policy_norm, max_file_bytes_for_path(&policy_norm))?
    };

    Ok(PreviewRequest {
        entry,
        policy: policy_norm,
        sources,
        policy_json,
        fixture_responses,
        viewport,
        interactions,
        include_dom_summary,
        target,
    })
}

fn tool_verify_synthetic_preview(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let req = build_preview_request(args, workspace, engine)?;
    let report = run_synthetic_preview(&req)
        .map_err(|e| IdeError::new("BROWSER_PREVIEW_ERROR", e.to_string()))?;
    to_json(report)
}

fn build_pending_writes(
    updated_files: &BTreeMap<String, String>,
    originals: &BTreeMap<String, String>,
) -> Result<Vec<PendingWrite>, IdeError> {
    let mut pending = Vec::with_capacity(updated_files.len());
    for (path, new_text) in updated_files {
        let expected = originals.get(path).ok_or_else(|| {
            IdeError::new(
                "FILE_NOT_FOUND",
                format!("original snapshot content missing for `{path}`"),
            )
        })?;
        pending.push(PendingWrite {
            rel_path: path.clone(),
            expected_original: expected.clone(),
            new_content: new_text.clone(),
        });
    }
    Ok(pending)
}

fn persist_batch_and_reconcile(
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    pending: &[PendingWrite],
    fault_hook: Option<&WriteFaultHook>,
) -> Result<(), ToolError> {
    let write_res = workspace.write_batch_transactional_with_hook(pending, fault_hook);
    match write_res {
        Ok(()) => {
            let committed_paths: Vec<String> = pending
                .iter()
                .map(|w| {
                    normalize_workspace_path(&w.rel_path).unwrap_or_else(|_| w.rel_path.clone())
                })
                .collect();
            if let Some(h) = fault_hook {
                let point = WriteFaultPoint::AfterCommitBeforeRefresh {
                    committed_paths: committed_paths.clone(),
                };
                if let WriteFaultAction::Fail { code, message } =
                    h.evaluate(&point, workspace.root())
                {
                    return Err(ToolError::post_commit_refresh_failed(
                        committed_paths,
                        IdeError::new(code, message),
                    ));
                }
            }
            if let Err(refresh_err) = refresh_workspace_snapshot(workspace, engine) {
                return Err(ToolError::post_commit_refresh_failed(
                    committed_paths,
                    refresh_err,
                ));
            }
            Ok(())
        }
        Err(batch_err) => {
            // Reconcile the engine snapshot with actual disk state after failed/partially-rolled-back writes.
            let _ = refresh_workspace_snapshot(workspace, engine);
            Err(ToolError::batch_write(*batch_err))
        }
    }
}

fn validate_entry_arg(
    entry: Option<&str>,
    workspace: &ConfinedWorkspace,
) -> Result<Option<String>, IdeError> {
    match entry {
        Some(entry_path) => {
            let norm = workspace.reject_symlink_if_present(entry_path)?;
            if !is_source_path(&norm) {
                return Err(IdeError::new(
                    "INVALID_ENTRY",
                    format!("entrypoint `{norm}` must end in `.wodget` or `.ifc`"),
                ));
            }
            Ok(Some(norm))
        }
        None => Ok(None),
    }
}

fn apply_disk_entry(
    snapshot: &mut WorkspaceSnapshot,
    workspace: &ConfinedWorkspace,
    norm_entry: &str,
) -> Result<(), IdeError> {
    if snapshot.effective_file(norm_entry).is_none() {
        let content =
            workspace.read_confined_file(norm_entry, max_file_bytes_for_path(norm_entry))?;
        snapshot.set_file(norm_entry, content)?;
    }
    snapshot.set_entry(norm_entry)?;
    Ok(())
}

fn validate_optional_json_arg(
    raw: Option<&str>,
    workspace: &ConfinedWorkspace,
) -> Result<(), IdeError> {
    if let Some(val) = raw
        && !val.trim_start().starts_with('{')
    {
        let _ = workspace.reject_symlink_if_present(val)?;
    }
    Ok(())
}

fn build_transient_snapshot(
    base: &WorkspaceSnapshot,
    workspace: &ConfinedWorkspace,
    entry: Option<&str>,
    policy: Option<&str>,
    contract: Option<&str>,
) -> Result<WorkspaceSnapshot, IdeError> {
    let mut snap = base.clone();

    if let Some(entry_raw) = entry {
        let norm_entry = workspace.reject_symlink_if_present(entry_raw)?;
        if snap.effective_file(&norm_entry).is_none() {
            let content =
                workspace.read_confined_file(&norm_entry, max_file_bytes_for_path(&norm_entry))?;
            snap.set_file(&norm_entry, content)?;
        }
        snap.set_entry(&norm_entry)?;
    }

    if let Some(policy_raw) = policy {
        let json = resolve_json_arg(policy_raw, workspace, base)?;
        snap.set_policy_overlay(json)?;
    }

    if let Some(contract_raw) = contract {
        let json = resolve_json_arg(contract_raw, workspace, base)?;
        snap.set_flow_contract_overlay(json)?;
    }

    Ok(snap)
}

/// Resolves an argument that may be either inline JSON (`{...}`) or a
/// workspace-relative file path (strictly confined to `--workspace`).
fn resolve_json_arg(
    raw: &str,
    workspace: &ConfinedWorkspace,
    snapshot: &WorkspaceSnapshot,
) -> Result<String, IdeError> {
    if raw.trim_start().starts_with('{') {
        if raw.len() > MAX_OVERLAY_BYTES {
            return Err(IdeError::new(
                "OVERLAY_BUDGET_EXCEEDED",
                format!(
                    "inline JSON overlay ({} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap",
                    raw.len()
                ),
            ));
        }
        return Ok(raw.to_owned());
    }
    let norm = workspace.reject_symlink_if_present(raw)?;
    if let Some(in_snap) = snapshot.effective_file(&norm) {
        return Ok(in_snap.to_owned());
    }
    workspace.read_confined_file(&norm, max_file_bytes_for_path(&norm))
}

fn parse_symbol_query(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
) -> Result<SymbolQuery, IdeError> {
    if let Some(symbol) = optional_str(args, "symbol")? {
        if symbol.trim().is_empty() {
            return Err(IdeError::new("INVALID_PARAMS", "symbol must not be empty"));
        }
        return Ok(SymbolQuery::Name {
            symbol: symbol.to_owned(),
        });
    }
    if let Some(file) = optional_str(args, "file")? {
        let norm_file = workspace.reject_symlink_if_present(file)?;
        let line = required_usize(args, "line")?;
        let column = required_usize(args, "column")?;
        if line == 0 || column == 0 {
            return Err(IdeError::new(
                "INVALID_PARAMS",
                "line and column must be 1-based positive integers",
            ));
        }
        return Ok(SymbolQuery::Position {
            file: norm_file,
            line,
            column,
        });
    }
    Err(IdeError::new(
        "INVALID_PARAMS",
        "expected either `symbol` or `{ file, line, column }`",
    ))
}

fn snapshot_originals(snapshot: &WorkspaceSnapshot) -> BTreeMap<String, String> {
    let mut map = snapshot.effective_files();
    if let (Some(p), Some(j)) = (snapshot.policy_path(), snapshot.effective_policy()) {
        map.entry(p.to_owned()).or_insert_with(|| j.to_owned());
    }
    if let (Some(c), Some(j)) = (
        snapshot.flow_contract_path(),
        snapshot.effective_flow_contract(),
    ) {
        map.entry(c.to_owned()).or_insert_with(|| j.to_owned());
    }
    map
}

fn required_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, IdeError> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be a string"),
        )),
        None => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("missing required parameter `{key}`"),
        )),
    }
}

fn optional_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, IdeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be a string"),
        )),
    }
}

fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>, IdeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be a boolean"),
        )),
    }
}

fn required_usize(args: &Map<String, Value>, key: &str) -> Result<usize, IdeError> {
    match args.get(key) {
        Some(Value::Number(n)) => {
            n.as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| {
                    IdeError::new(
                        "INVALID_PARAMS",
                        format!("parameter `{key}` must be a non-negative integer"),
                    )
                })
        }
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be an integer"),
        )),
        None => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("missing required parameter `{key}`"),
        )),
    }
}

fn required_string_array(args: &Map<String, Value>, key: &str) -> Result<Vec<String>, IdeError> {
    match args.get(key) {
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(IdeError::new(
                        "INVALID_PARAMS",
                        format!("every entry in `{key}` must be a string"),
                    ));
                };
                out.push(s.to_owned());
            }
            Ok(out)
        }
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be an array of strings"),
        )),
        None => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("missing required parameter `{key}`"),
        )),
    }
}

fn optional_string_map(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<BTreeMap<String, String>>, IdeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let Some(s) = v.as_str() else {
                    return Err(IdeError::new(
                        "INVALID_PARAMS",
                        format!("overlay value for `{k}` must be a string"),
                    ));
                };
                out.insert(k.clone(), s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(IdeError::new(
            "INVALID_PARAMS",
            format!("parameter `{key}` must be an object mapping file paths to strings"),
        )),
    }
}

fn to_json<T: serde::Serialize>(value: T) -> Result<Value, IdeError> {
    serde_json::to_value(value).map_err(|e| IdeError::new("SERIALIZE_ERROR", e.to_string()))
}

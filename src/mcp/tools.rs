//! Deterministic MCP tools, flat JSON schemas, and opt-in synthetic browser preview dispatch.
//!
//! Exposes the 13 core deterministic tools (spec Section 4.1) unconditionally
//! and registers `verify_synthetic_preview` (spec Section 4.2) strictly when
//! `--enable-browser-preview` is set.

use crate::{
    ide::{
        CompileTarget, DomVocabContext, FlowEndpointFilter, IdeEngine, IdeError, MAX_OVERLAY_BYTES,
        SymbolQuery, WorkspaceSnapshot, check_flow_contract, compile_summary,
        explain_flow_violation, list_flow_endpoints, normalize_workspace_path, workspace_summary,
    },
    language::source::is_source_path,
    mcp::{
        browser_preview::{PreviewInteraction, PreviewRequest, Viewport, run_synthetic_preview},
        workspace::ConfinedWorkspace,
    },
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Tool descriptor returned by `tools/list`.
pub fn tool_definitions(enable_browser_preview: bool) -> Vec<Value> {
    let mut tools = vec![
        // A. Diagnostics & Incremental Checking
        json!({
            "name": "diagnose",
            "description": "Run error-recovering workspace diagnostics across .wodget modules, policy, DOM vocabulary, and flow contracts with optional speculative in-memory overlays.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entry": { "type": "string", "description": "Optional workspace-relative entrypoint .wodget/.ifc path." },
                    "files_overlay": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Optional map of workspace-relative file paths to transient UTF-8 source overlays (capped at 4 MiB aggregate)."
                    },
                    "policy_overlay": { "type": "string", "description": "Optional transient policy JSON string." },
                    "contract_overlay": { "type": "string", "description": "Optional transient flow-contract JSON string." },
                    "include_warnings": { "type": "boolean", "description": "Include compiler warnings (default: true)." }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "apply_quick_fix",
            "description": "Apply (or dry-run preview) a compiler-generated quick fix for a diagnostic and re-run workspace diagnostics. Write mode is disabled under --readonly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "description": "Workspace-relative file path reported on the diagnostic." },
                    "diagnostic_code": { "type": "string", "description": "Stable diagnostic code (e.g. AUTHORITY, TYPE, FLOW_CONTRACT_VIOLATION)." },
                    "fix_index": { "type": "integer", "minimum": 0, "description": "Zero-based index into the diagnostic's quick_fixes array." },
                    "dry_run": { "type": "boolean", "description": "Preview unified diff without mutating disk (default: false)." }
                },
                "required": ["file", "diagnostic_code", "fix_index"],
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
                    "adapter": { "type": "string", "description": "Optional host adapter name filter." }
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
            "description": "Run deterministic in-memory compilation preview returning emitted actors, layout slots, relay edges, bundle byte breakdown, ABI versions, and fetch_profile confinement eligibility.",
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

/// Executes a single enabled MCP tool and returns its structured JSON payload.
pub fn call_tool(
    name: &str,
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
    enable_browser_preview: bool,
) -> Result<Value, IdeError> {
    match name {
        "diagnose" => tool_diagnose(args, workspace, engine),
        "apply_quick_fix" => tool_apply_quick_fix(args, workspace, engine),
        "format_source" => tool_format_source(args, workspace, engine),
        "workspace_summary" => tool_workspace_summary(args, workspace, engine),
        "inspect_symbol" => tool_inspect_symbol(args, workspace, engine),
        "find_references" => tool_find_references(args, workspace, engine),
        "rename_symbol" => tool_rename_symbol(args, workspace, engine),
        "describe_policy" => tool_describe_policy(args, workspace, engine),
        "query_dom_vocab" => tool_query_dom_vocab(args, engine),
        "list_flow_endpoints" => tool_list_flow_endpoints(args, workspace, engine),
        "check_flow_contract" => tool_check_flow_contract(args, workspace, engine),
        "explain_flow_violation" => tool_explain_flow_violation(args, workspace, engine),
        "compile_summary" => tool_compile_summary(args, workspace, engine),
        "verify_synthetic_preview" => {
            if !enable_browser_preview {
                return Err(IdeError::new(
                    "TOOL_DISABLED",
                    "verify_synthetic_preview is disabled; launch wodget mcp with --enable-browser-preview",
                ));
            }
            tool_verify_synthetic_preview(args, workspace, engine)
        }
        other => Err(IdeError::new(
            "UNKNOWN_TOOL",
            format!("unknown tool `{other}`"),
        )),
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
    let files_overlay = optional_string_map(args, "files_overlay")?;

    // Check symlink confinement and overlay budget early.
    if let Some(map) = &files_overlay {
        let mut total = policy_overlay.map_or(0, str::len) + contract_overlay.map_or(0, str::len);
        for (path, content) in map {
            let norm = workspace.reject_symlink_if_present(path)?;
            total = total.saturating_add(content.len());
            if total > MAX_OVERLAY_BYTES {
                return Err(IdeError::new(
                    "OVERLAY_BUDGET_EXCEEDED",
                    format!("overlay total ({total} bytes) exceeds {MAX_OVERLAY_BYTES}-byte cap"),
                ));
            }
            let _ = norm;
        }
    }
    if let Some(entry_path) = entry {
        let norm_entry = workspace.reject_symlink_if_present(entry_path)?;
        let in_overlay = files_overlay.as_ref().is_some_and(|m| {
            m.keys()
                .any(|k| normalize_workspace_path(k).ok().as_deref() == Some(&norm_entry))
        });
        if !in_overlay && engine.snapshot().effective_file(&norm_entry).is_none() {
            // Confirm on-disk existence & confinement (rejects missing/symlink/escaped files).
            let content =
                workspace.read_confined_file(&norm_entry, crate::limits::source_file_bytes())?;
            engine.snapshot_mut().set_file(&norm_entry, content)?;
        }
    }

    let result = if entry.is_none()
        && files_overlay.is_none()
        && policy_overlay.is_none()
        && contract_overlay.is_none()
    {
        engine.diagnose(include_warnings)
    } else {
        engine.diagnose_with_overlays(
            entry,
            files_overlay.as_ref(),
            policy_overlay,
            contract_overlay,
            include_warnings,
        )?
    };
    to_json(result)
}

fn tool_apply_quick_fix(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let file = required_str(args, "file")?;
    let diagnostic_code = required_str(args, "diagnostic_code")?;
    let fix_index = required_usize(args, "fix_index")?;
    let dry_run = optional_bool(args, "dry_run")?.unwrap_or(false);

    let norm_file = workspace.reject_symlink_if_present(file)?;
    if !dry_run && workspace.is_readonly() {
        return Err(IdeError::new(
            "READONLY_WORKSPACE",
            "apply_quick_fix with dry_run=false is disabled in --readonly mode; pass dry_run: true to preview",
        ));
    }

    // Always compute the deterministic dry-run preview first so failures never partially mutate disk.
    let preview = engine.apply_quick_fix(&norm_file, diagnostic_code, fix_index, true)?;
    if dry_run {
        return to_json(preview);
    }

    // Verify all targets are confined and writable before writing any file.
    for path in preview.updated_files.keys() {
        workspace.verify_writable_confined(path)?;
    }
    let originals = snapshot_originals(engine.snapshot());
    for (path, new_text) in &preview.updated_files {
        let expected = originals.get(path).map(String::as_str);
        workspace.write_confined_file(path, expected, new_text)?;
    }

    // Sync persisted workspace snapshot with disk and re-run diagnostics.
    apply_persisted_updates(engine.snapshot_mut(), &preview.updated_files)?;
    let diagnose_after = engine.diagnose(true);
    let result = crate::ide::ApplyQuickFixResult {
        applied_title: preview.applied_title,
        dry_run: false,
        updated_files: preview.updated_files,
        diffs: preview.diffs,
        diagnose: diagnose_after,
    };
    to_json(result)
}

fn tool_format_source(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let files = required_string_array(args, "files")?;
    let write = optional_bool(args, "write")?.unwrap_or(false);

    if write && workspace.is_readonly() {
        return Err(IdeError::new(
            "READONLY_WORKSPACE",
            "format_source with write=true is disabled in --readonly mode; pass write: false to preview",
        ));
    }

    let mut normalized_files = Vec::with_capacity(files.len());
    for raw in &files {
        let norm = workspace.reject_symlink_if_present(raw)?;
        if engine.snapshot().effective_file(&norm).is_none() {
            let max_bytes = if is_source_path(&norm) {
                crate::limits::source_file_bytes()
            } else {
                MAX_OVERLAY_BYTES
            };
            let content = workspace.read_confined_file(&norm, max_bytes)?;
            engine.snapshot_mut().set_file(&norm, content)?;
        }
        normalized_files.push(norm);
    }

    let formatted = engine.format_source(&normalized_files)?;
    let mut written_count = 0usize;

    if write {
        // Validate every changed target before mutating any file.
        for item in &formatted {
            if item.changed {
                workspace.verify_writable_confined(&item.file)?;
            }
        }
        let originals = snapshot_originals(engine.snapshot());
        let mut persisted = BTreeMap::new();
        for item in &formatted {
            if item.changed {
                let expected = originals.get(&item.file).map(String::as_str);
                workspace.write_confined_file(&item.file, expected, &item.formatted)?;
                persisted.insert(item.file.clone(), item.formatted.clone());
                written_count += 1;
            }
        }
        if !persisted.is_empty() {
            apply_persisted_updates(engine.snapshot_mut(), &persisted)?;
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
) -> Result<Value, IdeError> {
    let query = parse_symbol_query(args, workspace)?;
    let new_name = required_str(args, "new_name")?;
    let dry_run = optional_bool(args, "dry_run")?.unwrap_or(false);

    if !dry_run && workspace.is_readonly() {
        return Err(IdeError::new(
            "READONLY_WORKSPACE",
            "rename_symbol with dry_run=false is disabled in --readonly mode; pass dry_run: true to preview",
        ));
    }

    // Always dry-run first so invalid targets/collisions never mutate disk.
    let preview = engine.rename_symbol(&query, new_name, true)?;
    if dry_run {
        return to_json(preview);
    }

    for path in preview.updated_files.keys() {
        workspace.verify_writable_confined(path)?;
    }
    let originals = snapshot_originals(engine.snapshot());
    for (path, new_text) in &preview.updated_files {
        let expected = originals.get(path).map(String::as_str);
        workspace.write_confined_file(path, expected, new_text)?;
    }
    apply_persisted_updates(engine.snapshot_mut(), &preview.updated_files)?;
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
    to_json(result)
}

fn tool_describe_policy(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
    let policy_arg = optional_str(args, "policy")?;
    let operation = optional_str(args, "operation")?;
    let adapter = optional_str(args, "adapter")?;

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

    let result = if entry.is_none() && policy.is_none() && contract.is_none() {
        engine.compile_summary(target, per_actor_isolation)?
    } else {
        let snap = build_transient_snapshot(engine.snapshot(), workspace, entry, policy, contract)?;
        compile_summary(&snap, engine.cache_mut(), target, per_actor_isolation)?
    };
    to_json(result)
}

fn tool_verify_synthetic_preview(
    args: &Map<String, Value>,
    workspace: &ConfinedWorkspace,
    engine: &mut IdeEngine,
) -> Result<Value, IdeError> {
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
    let policy_json = workspace.read_confined_file(&policy_norm, MAX_OVERLAY_BYTES)?;

    // Gather confined workspace source files, ensuring entry is freshly validated.
    let mut sources = engine.snapshot().effective_source_files();
    if !sources.contains_key(&entry) {
        let entry_src = workspace.read_confined_file(&entry, crate::limits::source_file_bytes())?;
        sources.insert(entry.clone(), entry_src);
    }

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

    let req = PreviewRequest {
        entry,
        policy: policy_norm,
        sources,
        policy_json,
        fixture_responses,
        viewport,
        interactions,
        include_dom_summary,
        target,
    };

    let report = run_synthetic_preview(&req)
        .map_err(|e| IdeError::new("BROWSER_PREVIEW_ERROR", e.to_string()))?;
    to_json(report)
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
                workspace.read_confined_file(&norm_entry, crate::limits::source_file_bytes())?;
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
    workspace.read_confined_file(&norm, MAX_OVERLAY_BYTES)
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

fn apply_persisted_updates(
    snapshot: &mut WorkspaceSnapshot,
    updates: &BTreeMap<String, String>,
) -> Result<(), IdeError> {
    for (path, content) in updates {
        if snapshot.policy_path() == Some(path.as_str()) {
            snapshot.set_policy(Some(path), content.clone())?;
            snapshot.clear_policy_overlay();
            let _ = snapshot.clear_overlay(path);
        } else if snapshot.flow_contract_path() == Some(path.as_str()) {
            snapshot.set_flow_contract(Some(path), content.clone())?;
            snapshot.clear_flow_contract_overlay();
            let _ = snapshot.clear_overlay(path);
        } else {
            snapshot.set_file(path, content.clone())?;
            let _ = snapshot.clear_overlay(path);
        }
    }
    Ok(())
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

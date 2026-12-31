//! LSP request and notification handlers implementing all 10 capabilities (Spec Section 3.1).

use crate::{
    ide::{
        CompletionKind, DocumentSymbol, IdeDiagnostic, IdeSeverity, IdeSpan, ReferenceKind,
        SEMANTIC_TOKEN_TYPES, SymbolQuery, build_workspace_index, encode_lsp_delta, is_keyword,
    },
    language::{modules, source::SourceFile},
    lsp::{
        rpc::{RpcError, notification},
        workspace::{
            LspPosition, LspRange, LspWorkspace, TextDocumentContentChangeEvent,
            lsp_position_to_scalar,
        },
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Advertises all 10 Wodget LSP capabilities in the `initialize` response.
pub fn server_capabilities() -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "experimental": { "wodgetAccessibilityReport": true },
            "textDocumentSync": {
                "openClose": true,
                "change": 2,
                "save": {
                    "includeText": true
                }
            },
            "hoverProvider": true,
            "definitionProvider": true,
            "referencesProvider": true,
            "renameProvider": {
                "prepareProvider": true
            },
            "completionProvider": {
                "triggerCharacters": [".", ":", "<", " ", "-"]
            },
            "codeActionProvider": {
                "codeActionKinds": ["quickfix", "source.format"]
            },
            "documentSymbolProvider": true,
            "workspaceSymbolProvider": true,
            "documentFormattingProvider": true,
            "semanticTokensProvider": {
                "legend": {
                    "tokenTypes": SEMANTIC_TOKEN_TYPES,
                    "tokenModifiers": []
                },
                "full": true
            }
        },
        "serverInfo": {
            "name": "wodget-lsp",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

/// Computes `textDocument/publishDiagnostics` notifications across the workspace,
/// merging any on-disk file-size limit errors and emitting empty diagnostic arrays
/// for files whose diagnostics were cleared.
pub fn compute_publish_diagnostics(
    workspace: &mut LspWorkspace,
    touched_file: Option<&str>,
) -> Vec<Value> {
    let result = workspace.engine_mut().diagnose(true);
    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for diag in &result.diagnostics {
        if diag.file.is_empty() {
            continue;
        }
        let lsp_diag = ide_diagnostic_to_lsp(workspace, diag);
        grouped.entry(diag.file.clone()).or_default().push(lsp_diag);
    }
    for (file, err) in workspace.disk_limit_errors() {
        grouped.entry(file.clone()).or_default().push(json!({
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 0 }
            },
            "severity": 1,
            "code": err.code,
            "source": "wodget",
            "message": err.message,
        }));
    }

    let previous = workspace.published_diagnostic_files().clone();
    let mut next_published: BTreeSet<String> = BTreeSet::new();
    let mut files_to_notify: BTreeSet<String> = BTreeSet::new();

    for file in grouped.keys() {
        next_published.insert(file.clone());
        files_to_notify.insert(file.clone());
    }
    for old_file in &previous {
        if !grouped.contains_key(old_file) {
            files_to_notify.insert(old_file.clone());
        }
    }
    if let Some(touched) = touched_file {
        files_to_notify.insert(touched.to_owned());
    }

    let mut notifications = Vec::with_capacity(files_to_notify.len());
    for file in files_to_notify {
        let Ok(uri) = workspace.relative_path_to_uri(&file) else {
            continue;
        };
        let diags = grouped.remove(&file).unwrap_or_default();
        notifications.push(notification(
            "textDocument/publishDiagnostics",
            json!({
                "uri": uri,
                "diagnostics": diags,
            }),
        ));
    }

    workspace.set_published_diagnostic_files(next_published);
    notifications
}

/// Handles the `initialized` notification, publishing initial workspace diagnostics
/// plus visible error alerts for any oversized workspace files rejected on startup.
pub fn handle_initialized(workspace: &mut LspWorkspace) -> Vec<Value> {
    let mut messages = compute_publish_diagnostics(workspace, None);
    let startup_errors: Vec<_> = workspace.disk_limit_errors().values().cloned().collect();
    for err in startup_errors {
        let msg = format!(
            "wodget-lsp workspace discovery skipped oversized file ({}): {}",
            err.code, err.message
        );
        messages.push(show_message_notification(MESSAGE_TYPE_ERROR, msg.clone()));
        messages.push(log_message_notification(MESSAGE_TYPE_ERROR, msg));
    }
    messages
}

#[derive(Deserialize)]
struct TextDocumentIdentifier {
    uri: String,
}

#[derive(Deserialize)]
struct TextDocumentPositionParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    position: LspPosition,
}

#[derive(Deserialize)]
struct DidOpenParams {
    #[serde(rename = "textDocument")]
    text_document: DidOpenItem,
}

#[derive(Deserialize)]
struct DidOpenItem {
    uri: String,
    text: String,
}

#[derive(Deserialize)]
struct DidChangeParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    #[serde(rename = "contentChanges")]
    content_changes: Vec<TextDocumentContentChangeEvent>,
}

#[derive(Deserialize)]
struct DidSaveParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct DidCloseParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
}

#[derive(Deserialize)]
struct ReferenceParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    position: LspPosition,
    #[serde(default)]
    context: ReferenceContext,
}

#[derive(Deserialize)]
struct ReferenceContext {
    #[serde(rename = "includeDeclaration", default = "default_true")]
    include_declaration: bool,
}

impl Default for ReferenceContext {
    fn default() -> Self {
        Self {
            include_declaration: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct RenameParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    position: LspPosition,
    #[serde(rename = "newName")]
    new_name: String,
}

#[derive(Deserialize)]
struct CodeActionParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
    range: LspRange,
    #[serde(default)]
    context: CodeActionContext,
}

#[derive(Default, Deserialize)]
struct CodeActionContext {
    #[serde(default)]
    only: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct DocumentOnlyParams {
    #[serde(rename = "textDocument")]
    text_document: TextDocumentIdentifier,
}

#[derive(Default, Deserialize)]
struct WorkspaceSymbolParams {
    #[serde(default)]
    query: String,
}

/// LSP `MessageType` values for `window/showMessage` and `window/logMessage`.
pub const MESSAGE_TYPE_ERROR: u32 = 1;
pub const MESSAGE_TYPE_WARNING: u32 = 2;

/// Constructs a `window/showMessage` notification.
pub fn show_message_notification(message_type: u32, message: impl Into<String>) -> Value {
    notification(
        "window/showMessage",
        json!({
            "type": message_type,
            "message": message.into(),
        }),
    )
}

/// Constructs a `window/logMessage` notification.
pub fn log_message_notification(message_type: u32, message: impl Into<String>) -> Value {
    notification(
        "window/logMessage",
        json!({
            "type": message_type,
            "message": message.into(),
        }),
    )
}

fn sync_rejection_notifications(
    action: &str,
    err: crate::lsp::workspace::WorkspaceError,
) -> Result<Vec<Value>, RpcError> {
    if matches!(
        err.code,
        "OVERLAY_BUDGET_EXCEEDED"
            | "WORKSPACE_FILE_LIMIT"
            | "INVALID_CHANGE_RANGE"
            | "DOCUMENT_DESYNCED"
            | "OVERLAY_FAILED"
            | "FILE_TOO_LARGE"
            | "FILE_UPDATE_FAILED"
            | "IO_ERROR"
    ) {
        let msg_type = if err.code == "DOCUMENT_DESYNCED" {
            MESSAGE_TYPE_WARNING
        } else {
            MESSAGE_TYPE_ERROR
        };
        let message = if err.code == "DOCUMENT_DESYNCED" {
            format!(
                "wodget-lsp {action} refused ({}): {}",
                err.code, err.message
            )
        } else if action == "didClose" && err.code == "FILE_TOO_LARGE" {
            format!(
                "wodget-lsp {action} cleared unsaved overlay and invalidated stale copy because on-disk file was rejected ({}): {}",
                err.code, err.message
            )
        } else {
            format!(
                "wodget-lsp {action} rejected ({}): {}; document is desynchronized until a full-text sync, save, reopen, or close succeeds",
                err.code, err.message
            )
        };
        Ok(vec![
            show_message_notification(msg_type, message.clone()),
            log_message_notification(msg_type, message),
        ])
    } else {
        Err(RpcError::invalid_params(err.to_string()))
    }
}

/// Handles `textDocument/didOpen`, returning follow-up diagnostic notifications
/// (or visible `window/showMessage` + `window/logMessage` notifications on sync rejection).
pub fn handle_did_open(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Vec<Value>, RpcError> {
    let parsed: DidOpenParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid didOpen params: {err}")))?;
    match workspace.did_open(&parsed.text_document.uri, parsed.text_document.text) {
        Ok(rel) => Ok(compute_publish_diagnostics(workspace, Some(&rel))),
        Err(err) => sync_rejection_notifications("didOpen", err),
    }
}

/// Handles `textDocument/didChange`, returning follow-up diagnostic notifications
/// (or visible `window/showMessage` + `window/logMessage` notifications on sync rejection).
pub fn handle_did_change(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Vec<Value>, RpcError> {
    let parsed: DidChangeParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid didChange params: {err}")))?;
    match workspace.did_change(&parsed.text_document.uri, &parsed.content_changes) {
        Ok(rel) => Ok(compute_publish_diagnostics(workspace, Some(&rel))),
        Err(err) => sync_rejection_notifications("didChange", err),
    }
}

/// Handles `textDocument/didSave`, returning follow-up diagnostic notifications.
pub fn handle_did_save(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Vec<Value>, RpcError> {
    let parsed: DidSaveParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid didSave params: {err}")))?;
    match workspace.did_save(&parsed.text_document.uri, parsed.text) {
        Ok(rel) => Ok(compute_publish_diagnostics(workspace, Some(&rel))),
        Err(err) => {
            let rel = if err.code == "FILE_TOO_LARGE" {
                workspace
                    .uri_to_relative_path(&parsed.text_document.uri)
                    .ok()
                    .filter(|r| workspace.disk_limit_errors().contains_key(r))
            } else {
                None
            };
            let mut notes = sync_rejection_notifications("didSave", err)?;
            if let Some(rel) = rel {
                notes.extend(compute_publish_diagnostics(workspace, Some(&rel)));
            }
            Ok(notes)
        }
    }
}

/// Handles `textDocument/didClose`, returning follow-up diagnostic notifications.
pub fn handle_did_close(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Vec<Value>, RpcError> {
    let parsed: DidCloseParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid didClose params: {err}")))?;
    match workspace.did_close(&parsed.text_document.uri) {
        Ok(rel) => Ok(compute_publish_diagnostics(workspace, Some(&rel))),
        Err(err) => {
            let rel = if err.code == "FILE_TOO_LARGE" {
                workspace
                    .uri_to_relative_path(&parsed.text_document.uri)
                    .ok()
                    .filter(|r| workspace.disk_limit_errors().contains_key(r))
            } else {
                None
            };
            let mut notes = sync_rejection_notifications("didClose", err)?;
            if let Some(rel) = rel {
                notes.extend(compute_publish_diagnostics(workspace, Some(&rel)));
            }
            Ok(notes)
        }
    }
}

/// Handles `textDocument/hover`.
pub fn handle_hover(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: TextDocumentPositionParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid hover params: {err}")))?;
    let (rel, line, col) =
        resolve_document_scalar_position(workspace, &parsed.text_document.uri, parsed.position)?;

    let Some(hov) = workspace.engine_mut().hover(&rel, line, col) else {
        return Ok(Value::Null);
    };

    let mut md = String::new();
    let mut lines = hov.contents.lines();
    if let Some(first_line) = lines.next() {
        md.push_str("```wodget\n");
        md.push_str(first_line);
        md.push_str("\n```");
    }
    let extra: Vec<&str> = lines.collect();
    if !extra.is_empty() {
        md.push_str("\n\n");
        md.push_str(&extra.join("\n\n"));
    }

    if let Some(ty) = &hov.ty {
        md.push_str(&format!("\n\n- **Type:** `{ty}`"));
    }
    if let Some(owner) = &hov.owner {
        if hov.kind == "layout_slot" {
            md.push_str(&format!("\n- **Owner actor:** `{owner}`"));
        } else {
            md.push_str(&format!("\n- **Owner:** `{owner}`"));
        }
    }

    // Enrich with expanded policy I/O schema or host-adapter contract when available.
    if matches!(hov.kind.as_str(), "operation" | "capability")
        && let Ok(desc) = workspace
            .engine()
            .describe_policy(None, Some(&hov.symbol), None)
    {
        let mut op_binding: Option<&str> = None;
        if let Some(op) = desc.operations.iter().find(|o| o.name == hov.symbol) {
            op_binding = Some(op.binding.as_str());
            md.push_str(&format!(
                "\n- **Operation:** `{}` (`{}` -> `{}`), binding `{}`",
                op.kind, op.input, op.output, op.binding
            ));
            if let Some(in_schema) = &op.input_schema
                && !in_schema.is_empty()
                && let Ok(pretty) = serde_json::to_string(in_schema)
            {
                md.push_str(&format!("\n- **Input schema:** `{pretty}`"));
            }
            if let Some(out_schema) = &op.output_schema
                && !out_schema.is_empty()
                && let Ok(pretty) = serde_json::to_string(out_schema)
            {
                md.push_str(&format!("\n- **Output schema:** `{pretty}`"));
            }
        }
        if let Some(adapter) = desc.host_adapters.iter().find(|a| {
            a.name == hov.symbol
                || a.configured_bindings.contains(&hov.symbol)
                || op_binding.is_some_and(|b| a.configured_bindings.iter().any(|cb| cb == b))
        }) {
            md.push_str(&format!(
                "\n- **Host adapter:** `{}` (`{}`), flow effect `{}`",
                adapter.name,
                adapter.boundaries.join(", "),
                adapter.flow_effect
            ));
        }
    }

    if !hov.flow_contract_rules.is_empty() {
        md.push_str(&format!(
            "\n- **Flow-contract rules:** {}",
            hov.flow_contract_rules
                .iter()
                .map(|r| format!("`{r}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    Ok(json!({
        "contents": {
            "kind": "markdown",
            "value": md,
        },
        "range": ide_span_to_lsp_range(hov.span),
    }))
}

/// Handles `textDocument/definition`.
pub fn handle_definition(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: TextDocumentPositionParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid definition params: {err}")))?;
    let (rel, line, col) =
        resolve_document_scalar_position(workspace, &parsed.text_document.uri, parsed.position)?;

    let locations = workspace.engine_mut().goto_definition(&rel, line, col);
    let mut out = Vec::with_capacity(locations.len());
    for loc in locations {
        if let Ok(uri) = workspace.relative_path_to_uri(&loc.file) {
            out.push(json!({
                "uri": uri,
                "range": ide_span_to_lsp_range(loc.span),
            }));
        }
    }
    Ok(Value::Array(out))
}

/// Handles `textDocument/references`.
pub fn handle_references(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: ReferenceParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid references params: {err}")))?;
    let (rel, line, col) =
        resolve_document_scalar_position(workspace, &parsed.text_document.uri, parsed.position)?;

    let refs = workspace
        .engine_mut()
        .find_references(&SymbolQuery::Position {
            file: rel,
            line,
            column: col,
        });
    let mut out = Vec::new();
    for r in refs {
        if !parsed.context.include_declaration && r.kind == ReferenceKind::Declaration {
            continue;
        }
        if let Ok(uri) = workspace.relative_path_to_uri(&r.file) {
            out.push(json!({
                "uri": uri,
                "range": ide_span_to_lsp_range(r.span),
            }));
        }
    }
    Ok(Value::Array(out))
}

/// Handles `textDocument/prepareRename`.
pub fn handle_prepare_rename(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: TextDocumentPositionParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid prepareRename params: {err}")))?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;
    ensure_document_synchronized(workspace, &rel, "textDocument/prepareRename")?;
    ensure_no_unavailable_dependencies(workspace, &rel, "textDocument/prepareRename")?;
    let (line, col) = resolve_relative_scalar_position(workspace, &rel, parsed.position);

    let query = SymbolQuery::Position {
        file: rel.clone(),
        line,
        column: col,
    };
    let Some(insp) = workspace.engine_mut().inspect_symbol(&query) else {
        return Ok(Value::Null);
    };
    ensure_symbol_safe_with_unavailable_sources(workspace, &insp, "textDocument/prepareRename")?;
    if is_keyword(&insp.name) {
        return Ok(Value::Null);
    }

    // Prefer the exact token span under the cursor from references, falling back to declaration span.
    let span = insp
        .references
        .iter()
        .find(|r| r.file == rel && r.span.contains_position(line, col))
        .map(|r| r.span)
        .unwrap_or(insp.declaration.span);

    Ok(json!({
        "range": ide_span_to_lsp_range(span),
        "placeholder": insp.name,
    }))
}

/// Handles `textDocument/rename`.
pub fn handle_rename(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: RenameParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid rename params: {err}")))?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;
    ensure_document_synchronized(workspace, &rel, "textDocument/rename")?;
    ensure_no_unavailable_dependencies(workspace, &rel, "textDocument/rename")?;
    let (line, col) = resolve_relative_scalar_position(workspace, &rel, parsed.position);

    let query = SymbolQuery::Position {
        file: rel,
        line,
        column: col,
    };
    if !workspace.unavailable_sources().is_empty()
        && let Some(insp) = workspace.engine_mut().inspect_symbol(&query)
    {
        ensure_symbol_safe_with_unavailable_sources(workspace, &insp, "textDocument/rename")?;
    }

    // Use `dry_run: true` because LSP clients apply the returned WorkspaceEdit
    // and send `textDocument/didChange` notifications back.
    let result = workspace
        .engine_mut()
        .rename_symbol(&query, &parsed.new_name, true)
        .map_err(|err| RpcError::invalid_params(err.message))?;

    workspace_edit_to_lsp(workspace, &result.edits, "textDocument/rename")
}

/// Handles `textDocument/completion`.
pub fn handle_completion(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: TextDocumentPositionParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid completion params: {err}")))?;
    let (rel, line, col) =
        resolve_document_scalar_position(workspace, &parsed.text_document.uri, parsed.position)?;

    let items = workspace.engine_mut().completions(&rel, line, col);
    let lsp_items: Vec<Value> = items
        .into_iter()
        .map(|item| {
            let mut obj = Map::new();
            obj.insert("label".into(), Value::String(item.label));
            obj.insert("kind".into(), json!(completion_kind_to_lsp(item.kind)));
            if let Some(detail) = item.detail {
                obj.insert("detail".into(), Value::String(detail));
            }
            if let Some(insert_text) = item.insert_text {
                obj.insert("insertText".into(), Value::String(insert_text));
            }
            Value::Object(obj)
        })
        .collect();

    Ok(json!({
        "isIncomplete": false,
        "items": lsp_items,
    }))
}

/// Handles `textDocument/codeAction`.
pub fn handle_code_action(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: CodeActionParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid codeAction params: {err}")))?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;
    ensure_document_synchronized(workspace, &rel, "textDocument/codeAction")?;

    let diag_result = workspace.engine_mut().diagnose(true);
    let mut actions = Vec::new();
    let mut seen: BTreeSet<CodeActionKey> = BTreeSet::new();

    for diag in &diag_result.diagnostics {
        if diag.file != rel || !span_overlaps_lsp_range(diag.span, parsed.range) {
            continue;
        }
        let lsp_diag = ide_diagnostic_to_lsp(workspace, diag);
        for fix in &diag.quick_fixes {
            if !code_action_kind_allowed(&fix.kind, parsed.context.only.as_deref()) {
                continue;
            }
            // Suppress any code action in full if ANY target file is desynchronized or unavailable.
            if !desynced_edit_targets(workspace, &fix.edits).is_empty()
                || !unavailable_edit_targets(workspace, &fix.edits).is_empty()
            {
                continue;
            }
            let key = (
                fix.title.clone(),
                fix.kind.clone(),
                canonical_edits_key(&fix.edits),
            );
            if !seen.insert(key) {
                continue;
            }
            if let Ok(edit) =
                workspace_edit_to_lsp(workspace, &fix.edits, "textDocument/codeAction")
            {
                actions.push(json!({
                    "title": fix.title,
                    "kind": fix.kind,
                    "diagnostics": [lsp_diag],
                    "edit": edit,
                }));
            }
        }
    }

    Ok(Value::Array(actions))
}

type CanonicalTextEdit = (String, usize, usize, usize, usize, usize, usize, String);
type CodeActionKey = (String, String, Vec<CanonicalTextEdit>);

fn canonical_edits_key(edit: &crate::ide::WorkspaceEdit) -> Vec<CanonicalTextEdit> {
    let mut edits: Vec<CanonicalTextEdit> = edit
        .edits
        .iter()
        .map(|e| {
            (
                e.file.clone(),
                e.span.start_byte,
                e.span.end_byte,
                e.span.utf16_start.line,
                e.span.utf16_start.character,
                e.span.utf16_end.line,
                e.span.utf16_end.character,
                e.new_text.clone(),
            )
        })
        .collect();
    edits.sort();
    edits
}

/// Handles `textDocument/documentSymbol`.
pub fn handle_document_symbol(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: DocumentOnlyParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid documentSymbol params: {err}")))?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;

    let symbols = workspace.engine_mut().document_symbols(&rel);
    let out: Vec<Value> = symbols.iter().map(document_symbol_to_lsp).collect();
    Ok(Value::Array(out))
}

/// Handles `workspace/symbol`.
pub fn handle_workspace_symbol(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: WorkspaceSymbolParams = serde_json::from_value(params).unwrap_or_default();
    let symbols = workspace.engine_mut().workspace_symbols(&parsed.query);
    let mut out = Vec::with_capacity(symbols.len());
    for sym in symbols {
        if let Ok(uri) = workspace.relative_path_to_uri(&sym.file) {
            let mut obj = Map::new();
            obj.insert("name".into(), Value::String(sym.name));
            obj.insert("kind".into(), json!(symbol_kind_to_lsp(&sym.kind)));
            obj.insert(
                "location".into(),
                json!({
                    "uri": uri,
                    "range": ide_span_to_lsp_range(sym.span),
                }),
            );
            if let Some(owner) = sym.owner {
                obj.insert("containerName".into(), Value::String(owner));
            }
            out.push(Value::Object(obj));
        }
    }
    Ok(Value::Array(out))
}

/// Handles `textDocument/formatting`.
pub fn handle_formatting(workspace: &mut LspWorkspace, params: Value) -> Result<Value, RpcError> {
    let parsed: DocumentOnlyParams = serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid formatting params: {err}")))?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;
    ensure_document_synchronized(workspace, &rel, "textDocument/formatting")?;

    let original = workspace
        .engine()
        .snapshot()
        .effective_file(&rel)
        .ok_or_else(|| RpcError::request_failed(format!("document `{rel}` is not in workspace")))?
        .to_owned();

    let formatted = workspace
        .engine()
        .format_source(std::slice::from_ref(&rel))
        .map_err(|err| RpcError::request_failed(err.message))?;

    let Some(entry) = formatted.into_iter().next() else {
        return Ok(Value::Array(Vec::new()));
    };
    if !entry.changed {
        return Ok(Value::Array(Vec::new()));
    }

    let sf = SourceFile::new(rel, &original);
    let end_pos =
        sf.utf16_position(sf.len_bytes())
            .unwrap_or(crate::language::source::Utf16Position {
                line: 0,
                character: 0,
            });

    Ok(json!([
        {
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": end_pos.line, "character": end_pos.character }
            },
            "newText": entry.formatted
        }
    ]))
}

/// Handles `textDocument/semanticTokens/full`.
pub fn handle_semantic_tokens_full(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Value, RpcError> {
    let parsed: DocumentOnlyParams = serde_json::from_value(params).map_err(|err| {
        RpcError::invalid_params(format!("invalid semanticTokens/full params: {err}"))
    })?;
    let rel = workspace
        .uri_to_relative_path(&parsed.text_document.uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;

    let tokens = workspace.engine_mut().semantic_tokens(&rel);
    let data = encode_lsp_delta(&tokens);
    Ok(json!({ "data": data }))
}

fn resolve_relative_scalar_position(
    workspace: &LspWorkspace,
    rel: &str,
    pos: LspPosition,
) -> (usize, usize) {
    if let Some(text) = workspace.engine().snapshot().effective_file(rel) {
        let sf = SourceFile::new(rel.to_owned(), text);
        lsp_position_to_scalar(&sf, pos)
    } else {
        (pos.line as usize + 1, pos.character as usize + 1)
    }
}

fn resolve_document_scalar_position(
    workspace: &LspWorkspace,
    uri: &str,
    pos: LspPosition,
) -> Result<(String, usize, usize), RpcError> {
    let rel = workspace
        .uri_to_relative_path(uri)
        .map_err(|err| RpcError::invalid_params(err.to_string()))?;
    let (line, col) = resolve_relative_scalar_position(workspace, &rel, pos);
    Ok((rel, line, col))
}

fn ensure_document_synchronized(
    workspace: &LspWorkspace,
    rel_path: &str,
    action: &str,
) -> Result<(), RpcError> {
    if let Some(err) = workspace.disk_limit_error(rel_path) {
        return Err(RpcError::request_failed(format!(
            "{}: cannot execute `{action}` because `{rel_path}` is unavailable ({}); restore valid content and resynchronize via `textDocument/didOpen`, full-text `textDocument/didChange`, or `textDocument/didSave`",
            err.code, err.message
        )));
    }
    if workspace.is_unavailable_source(rel_path) {
        return Err(RpcError::request_failed(format!(
            "FILE_TOO_LARGE: cannot execute `{action}` because source `{rel_path}` is unavailable; restore valid content and resynchronize via `textDocument/didOpen`, full-text `textDocument/didChange`, or `textDocument/didSave`"
        )));
    }
    if workspace.is_desynced(rel_path) {
        return Err(RpcError::request_failed(format!(
            "DOCUMENT_DESYNCED: cannot execute `{action}` for desynchronized document `{rel_path}`; resynchronize via a full-text `textDocument/didChange`, `textDocument/didSave`, or `textDocument/didClose` and reopen"
        )));
    }
    Ok(())
}

fn unavailable_dependencies_for_file(
    workspace: &mut LspWorkspace,
    start_file: &str,
) -> Vec<String> {
    if workspace.unavailable_sources().is_empty() {
        return Vec::new();
    }

    let snapshot = workspace.engine().snapshot().clone();
    let effective = snapshot.effective_files();
    let limits = snapshot.limits().clone();
    let unavailable = workspace.unavailable_sources().clone();

    // Build workspace index once as a fallback for files with syntax errors where
    // strict `modules::dependencies` cannot parse the full unit.
    let mut cached_index: Option<std::sync::Arc<crate::ide::WorkspaceIndex>> = None;

    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut hits: BTreeSet<String> = BTreeSet::new();

    visited.insert(start_file.to_owned());
    queue.push_back(start_file.to_owned());

    while let Some(current) = queue.pop_front() {
        let mut resolved_targets: Vec<String> = Vec::new();
        if let Some(source) = effective.get(&current) {
            let parsed_deps = limits.run(|| {
                modules::dependencies(source).ok().map(|specs| {
                    specs
                        .into_iter()
                        .filter_map(|spec| modules::resolve_path(&current, &spec).ok())
                        .collect::<Vec<_>>()
                })
            });
            if let Some(targets) = parsed_deps {
                resolved_targets = targets;
            } else {
                let index = cached_index.get_or_insert_with(|| {
                    let engine = workspace.engine_mut();
                    let snap = engine.snapshot().clone();
                    build_workspace_index(&snap, engine.cache_mut())
                });
                for edge in &index.import_edges {
                    if edge.file == current
                        && let Some(target) = &edge.target_file
                    {
                        resolved_targets.push(target.clone());
                    }
                }
            }
        }

        for target in resolved_targets {
            if unavailable.contains(&target) {
                hits.insert(target);
            } else if visited.insert(target.clone()) {
                queue.push_back(target);
            }
        }
    }

    hits.into_iter().collect()
}

fn ensure_no_unavailable_dependencies(
    workspace: &mut LspWorkspace,
    rel_path: &str,
    action: &str,
) -> Result<(), RpcError> {
    let unavailable = unavailable_dependencies_for_file(workspace, rel_path);
    if !unavailable.is_empty() {
        return Err(RpcError::request_failed(format!(
            "FILE_TOO_LARGE: cannot execute `{action}` in `{rel_path}` because imported module(s) {} are unavailable; restore valid content and resynchronize before editing",
            unavailable
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}

fn ensure_symbol_safe_with_unavailable_sources(
    workspace: &mut LspWorkspace,
    insp: &crate::ide::SymbolInspection,
    action: &str,
) -> Result<(), RpcError> {
    if workspace.unavailable_sources().is_empty() {
        return Ok(());
    }
    let decl_file = &insp.declaration.file;
    if workspace.is_unavailable_source(decl_file) {
        return Err(RpcError::request_failed(format!(
            "FILE_TOO_LARGE: cannot execute `{action}` because declaration file `{decl_file}` is unavailable; restore valid content and resynchronize before editing"
        )));
    }
    ensure_no_unavailable_dependencies(workspace, decl_file, action)?;

    // If the target symbol can be exported from a library module (or is an import/export alias),
    // any unavailable workspace source on disk could import it and would be missed by rename.
    let engine = workspace.engine_mut();
    let snap = engine.snapshot().clone();
    let index = build_workspace_index(&snap, engine.cache_mut());
    let is_exported = index.export_edges.iter().any(|edge| {
        edge.file == *decl_file
            && (edge.resolved_target.as_ref().is_some_and(|t| {
                t.file == insp.declaration.file
                    && t.start_byte == insp.declaration.span.start_byte
                    && t.end_byte == insp.declaration.span.end_byte
            }) || edge.local_name == insp.name
                || edge.public_name == insp.name)
    });
    if is_exported || matches!(insp.kind.as_str(), "import_alias" | "export_alias") {
        let unavailable: Vec<String> = workspace
            .unavailable_sources()
            .iter()
            .map(|p| format!("`{p}`"))
            .collect();
        return Err(RpcError::request_failed(format!(
            "FILE_TOO_LARGE: cannot execute `{action}` for exported symbol `{}` while workspace source(s) {} are unavailable; restore valid content and resynchronize before renaming",
            insp.name,
            unavailable.join(", ")
        )));
    }
    Ok(())
}

fn unavailable_edit_targets(
    workspace: &LspWorkspace,
    edit: &crate::ide::WorkspaceEdit,
) -> Vec<String> {
    let mut bad = BTreeSet::new();
    for text_edit in &edit.edits {
        if workspace.is_unavailable_source(&text_edit.file)
            || workspace.disk_limit_error(&text_edit.file).is_some()
        {
            bad.insert(text_edit.file.clone());
        }
    }
    bad.into_iter().collect()
}

fn desynced_edit_targets(
    workspace: &LspWorkspace,
    edit: &crate::ide::WorkspaceEdit,
) -> Vec<String> {
    let mut bad = BTreeSet::new();
    for text_edit in &edit.edits {
        if workspace.is_desynced(&text_edit.file) {
            bad.insert(text_edit.file.clone());
        }
    }
    bad.into_iter().collect()
}

fn ide_span_to_lsp_range(span: IdeSpan) -> Value {
    json!({
        "start": {
            "line": span.utf16_start.line,
            "character": span.utf16_start.character
        },
        "end": {
            "line": span.utf16_end.line,
            "character": span.utf16_end.character
        }
    })
}

pub fn accessibility_report(
    workspace: &mut LspWorkspace,
    params: Value,
) -> Result<Value, RpcError> {
    if !workspace.desynced_documents().is_empty() || !workspace.unavailable_sources().is_empty() {
        return Err(RpcError::request_failed(
            "Resynchronize unavailable or out-of-date documents before requesting a workspace report.",
        ));
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(default, deny_unknown_fields, rename_all = "camelCase")]
    struct Options {
        strict_css: bool,
        require_wcag_aa: bool,
    }
    let opts: Options = if params.is_null() {
        Options::default()
    } else {
        serde_json::from_value(params).map_err(|e| RpcError::invalid_params(e.to_string()))?
    };
    let opts = crate::check::CheckOptions {
        strict_css: opts.strict_css,
        require_wcag_aa: opts.require_wcag_aa,
    };
    let report = workspace
        .engine_mut()
        .diagnose_with_options(true, opts, true);
    Ok(json!(report))
}

fn ide_diagnostic_to_lsp(workspace: &LspWorkspace, diag: &IdeDiagnostic) -> Value {
    let severity = match diag.severity {
        IdeSeverity::Error => 1,
        IdeSeverity::Warning => 2,
        IdeSeverity::Info => 3,
    };
    let mut obj = Map::new();
    obj.insert("range".into(), ide_span_to_lsp_range(diag.span));
    obj.insert("severity".into(), json!(severity));
    obj.insert("code".into(), Value::String(diag.code.clone()));
    obj.insert("source".into(), Value::String("wodget".into()));
    let mut message = diag.message.clone();
    if !diag.wcag_sc.is_empty() {
        message.push_str(&format!(" [WCAG {}]", diag.wcag_sc.join(", ")));
    }
    if let Some(hint) = &diag.quick_fix {
        message.push_str(&format!("\n{hint}"));
    }
    if diag.quick_fix.is_some() || !diag.wcag_sc.is_empty() {
        obj.insert(
            "data".into(),
            json!({"wcag_sc":diag.wcag_sc,"quick_fix":diag.quick_fix}),
        );
    }
    obj.insert("message".into(), Value::String(message));

    if !diag.related.is_empty() {
        let related: Vec<Value> = diag
            .related
            .iter()
            .filter_map(|rel| {
                let uri = workspace.relative_path_to_uri(&rel.file).ok()?;
                Some(json!({
                    "location": {
                        "uri": uri,
                        "range": ide_span_to_lsp_range(rel.span),
                    },
                    "message": rel.message,
                }))
            })
            .collect();
        if !related.is_empty() {
            obj.insert("relatedInformation".into(), Value::Array(related));
        }
    }

    Value::Object(obj)
}

fn workspace_edit_to_lsp(
    workspace: &LspWorkspace,
    edit: &crate::ide::WorkspaceEdit,
    action: &str,
) -> Result<Value, RpcError> {
    let unavailable = unavailable_edit_targets(workspace, edit);
    if !unavailable.is_empty() {
        return Err(RpcError::request_failed(format!(
            "FILE_TOO_LARGE: cannot execute `{action}` because target document(s) {} are unavailable; restore valid content and resynchronize before editing",
            unavailable
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let desynced = desynced_edit_targets(workspace, edit);
    if !desynced.is_empty() {
        return Err(RpcError::request_failed(format!(
            "DOCUMENT_DESYNCED: cannot execute `{action}` because target document(s) {} are desynchronized; resynchronize via a full-text `textDocument/didChange`, `textDocument/didSave`, or `textDocument/didClose` and reopen",
            desynced
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for text_edit in &edit.edits {
        let uri = workspace
            .relative_path_to_uri(&text_edit.file)
            .map_err(|err| RpcError::internal(err.to_string()))?;
        changes.entry(uri).or_default().push(json!({
            "range": ide_span_to_lsp_range(text_edit.span),
            "newText": text_edit.new_text,
        }));
    }
    let mut map = Map::new();
    for (uri, edits) in changes {
        map.insert(uri, Value::Array(edits));
    }
    Ok(json!({ "changes": Value::Object(map) }))
}

fn span_overlaps_lsp_range(span: IdeSpan, range: LspRange) -> bool {
    let diag_start = (
        span.utf16_start.line as u32,
        span.utf16_start.character as u32,
    );
    let diag_end = (span.utf16_end.line as u32, span.utf16_end.character as u32);
    let req_start = (range.start.line, range.start.character);
    let req_end = (range.end.line, range.end.character);

    // Match exact overlap OR same-line cursor request (typical for point-cursor quick fixes).
    let overlaps = diag_start <= req_end && req_start <= diag_end;
    let same_line = span.utf16_start.line as u32 <= range.end.line
        && range.start.line <= span.utf16_end.line as u32;
    overlaps || same_line
}

fn code_action_kind_allowed(kind: &str, only: Option<&[String]>) -> bool {
    let Some(allowed) = only else {
        return true;
    };
    if allowed.is_empty() {
        return true;
    }
    allowed.iter().any(|prefix| {
        kind == prefix
            || kind
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
    })
}

fn document_symbol_to_lsp(sym: &DocumentSymbol) -> Value {
    let range = ide_span_to_lsp_range(sym.span);
    let children: Vec<Value> = sym.children.iter().map(document_symbol_to_lsp).collect();
    json!({
        "name": sym.name,
        "detail": sym.detail,
        "kind": symbol_kind_to_lsp(&sym.kind),
        "range": range,
        "selectionRange": ide_span_to_lsp_range(sym.span),
        "children": children,
    })
}

fn symbol_kind_to_lsp(kind: &str) -> u32 {
    match kind {
        "actor" | "component" => 5,             // Class
        "action" => 6,                          // Method
        "field" | "prop" => 7,                  // Property
        "union" => 10,                          // Enum
        "capability" | "operation" => 11,       // Interface
        "function" => 12,                       // Function
        "state" | "derived" | "resource" => 13, // Variable
        "layout_slot" => 19,                    // Object
        "variant" => 22,                        // EnumMember
        "store" | "record" => 23,               // Struct
        _ => 13,                                // Variable
    }
}

fn completion_kind_to_lsp(kind: CompletionKind) -> u32 {
    match kind {
        CompletionKind::Method => 2,                            // Method
        CompletionKind::Function => 3,                          // Function
        CompletionKind::Field => 5,                             // Field
        CompletionKind::Variable => 6,                          // Variable
        CompletionKind::Class | CompletionKind::Component => 7, // Class
        CompletionKind::Capability => 8,                        // Interface
        CompletionKind::Property | CompletionKind::Tag => 10,   // Property
        CompletionKind::Endpoint => 12,                         // Value
        CompletionKind::Keyword => 14,                          // Keyword
        CompletionKind::CssVariable => 16,                      // Color / CSS property
        CompletionKind::EnumMember => 20,                       // EnumMember
        CompletionKind::Store => 22,                            // Struct
    }
}

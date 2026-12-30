//! Deterministic machine-applicable quick fixes and source formatting (spec Sections 2.2, 2.3 & 4.1A).

use crate::{
    flow_contract::{
        self, Contract, Endpoint, NodeKind, RestrictionAllow, RestrictionFrom, RuleStatus, Segment,
        analysis::{WitnessExplanation, WitnessSinkClass},
        lower::Place,
    },
    ide::{
        cache::AnalysisCache,
        diagnostics::{diagnose, extract_mentioned_token},
        snapshot::WorkspaceSnapshot,
        symbols::WorkspaceIndex,
        types::{
            DiagnoseResult, IdeDiagnostic, IdeError, IdeSpan, QuickFix, TextEdit, WorkspaceEdit,
            normalize_workspace_path, unified_diff,
        },
    },
    language::{
        formatter,
        source::{ByteRange, SourceFile, is_source_path},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Structured flow-contract violation context derived from `flow_contract::Contract`
/// and `flow_contract::analysis::PreparedFlowAnalysis` (never scraped from diagnostic text).
#[derive(Clone, Debug)]
pub(crate) struct FlowViolationContext {
    pub contract: Arc<Contract>,
    pub explanation: WitnessExplanation,
}

/// Selector identifying a target diagnostic for [`apply_quick_fix_targeted`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickFixSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
}

impl QuickFixSelector {
    /// Targets one exact snapshot-bound diagnostic by `diagnostic_id`.
    pub fn by_id(diagnostic_id: impl Into<String>) -> Self {
        Self {
            diagnostic_id: Some(diagnostic_id.into()),
            file: None,
            diagnostic_code: None,
        }
    }

    /// Targets a diagnostic by legacy `(file, diagnostic_code)` (rejected if ambiguous).
    pub fn by_file_and_code(file: impl Into<String>, diagnostic_code: impl Into<String>) -> Self {
        Self {
            diagnostic_id: None,
            file: Some(file.into()),
            diagnostic_code: Some(diagnostic_code.into()),
        }
    }
}

/// Result of formatting one workspace file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormattedFile {
    pub file: String,
    pub changed: bool,
    pub formatted: String,
    pub diff: String,
}

/// Result of applying (or dry-running) a quick fix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyQuickFixResult {
    pub applied_title: String,
    pub dry_run: bool,
    pub updated_files: BTreeMap<String, String>,
    pub diffs: BTreeMap<String, String>,
    pub diagnose: DiagnoseResult,
}

/// Formats `.wodget`/`.ifc` files via the canonical AST-verified formatter and
/// `.json` policy/contract files via canonical pretty JSON.
pub fn format_source(
    snapshot: &WorkspaceSnapshot,
    files: &[String],
) -> Result<Vec<FormattedFile>, IdeError> {
    let effective = snapshot.effective_files();
    let targets: Vec<String> = if files.is_empty() {
        effective.keys().cloned().collect()
    } else {
        files
            .iter()
            .map(|p| normalize_workspace_path(p))
            .collect::<Result<Vec<_>, _>>()?
    };

    let mut out = Vec::with_capacity(targets.len());
    for path in targets {
        let original = effective
            .get(&path)
            .map(String::as_str)
            .or_else(|| {
                if snapshot.policy_path() == Some(path.as_str()) {
                    snapshot.effective_policy()
                } else if snapshot.flow_contract_path() == Some(path.as_str()) {
                    snapshot.effective_flow_contract()
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                IdeError::new(
                    "FILE_NOT_FOUND",
                    format!("file `{path}` is not in workspace"),
                )
            })?;

        let formatted = if is_source_path(&path) {
            snapshot
                .limits()
                .run(|| formatter::format(original))
                .map_err(|d| IdeError::new(d.code, d.message))?
        } else if path.ends_with(".json") {
            let value: serde_json::Value = serde_json::from_str(original)
                .map_err(|e| IdeError::new("JSON_FORMAT", e.to_string()))?;
            let mut pretty = serde_json::to_string_pretty(&value)
                .map_err(|e| IdeError::new("JSON_FORMAT", e.to_string()))?;
            pretty.push('\n');
            pretty
        } else {
            original.to_owned()
        };

        let changed = formatted != original;
        let diff = if changed {
            unified_diff(&path, original, &formatted)
        } else {
            String::new()
        };
        out.push(FormattedFile {
            file: path,
            changed,
            formatted,
            diff,
        });
    }
    Ok(out)
}

/// Applies (or previews when `dry_run` is true) quick fix `fix_index` from the
/// diagnostic matched by `selector`, returning updated file contents, unified
/// diffs, and re-run diagnostics.
///
/// - When `selector.diagnostic_id` is supplied, matches that exact snapshot-bound
///   diagnostic (rejecting with `STALE_DIAGNOSTIC` if absent or `DIAGNOSTIC_MISMATCH`
///   if `file`/`diagnostic_code` disagree).
/// - When `selector.diagnostic_id` is omitted, requires `(file, diagnostic_code)` to
///   match **exactly one** diagnostic (rejecting with `AMBIGUOUS_DIAGNOSTIC` listing
///   candidate `diagnostic_id`s when 2+ match).
pub fn apply_quick_fix_targeted(
    snapshot: &mut WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    selector: &QuickFixSelector,
    fix_index: usize,
    dry_run: bool,
) -> Result<ApplyQuickFixResult, IdeError> {
    let norm_file = match selector.file.as_deref() {
        Some(f) => Some(normalize_workspace_path(f)?),
        None => None,
    };

    if selector.diagnostic_id.is_none() && norm_file.is_none() && selector.diagnostic_code.is_none()
    {
        return Err(IdeError::new(
            "INVALID_SELECTOR",
            "quick fix selector must provide `diagnostic_id` or `(file, diagnostic_code)`",
        ));
    }

    let initial = diagnose(snapshot, cache, true);

    let diag = if let Some(diag_id) = selector.diagnostic_id.as_deref() {
        if diag_id.trim().is_empty() {
            return Err(IdeError::new(
                "STALE_DIAGNOSTIC",
                "diagnostic_id cannot be empty; re-run `diagnose` to obtain a fresh diagnostic_id",
            ));
        }
        let found = initial
            .diagnostics
            .iter()
            .find(|d| d.diagnostic_id == diag_id)
            .ok_or_else(|| {
                IdeError::new(
                    "STALE_DIAGNOSTIC",
                    format!(
                        "diagnostic `{diag_id}` is not present in the current workspace snapshot; re-run `diagnose` to obtain fresh diagnostic IDs"
                    ),
                )
            })?;
        if let Some(expected_file) = norm_file.as_deref()
            && found.file != expected_file
        {
            return Err(IdeError::new(
                "DIAGNOSTIC_MISMATCH",
                format!(
                    "diagnostic `{diag_id}` belongs to `{}` rather than `{expected_file}`",
                    found.file
                ),
            ));
        }
        if let Some(expected_code) = selector.diagnostic_code.as_deref()
            && found.code != expected_code
        {
            return Err(IdeError::new(
                "DIAGNOSTIC_MISMATCH",
                format!(
                    "diagnostic `{diag_id}` has code `{}` rather than `{expected_code}`",
                    found.code
                ),
            ));
        }
        found
    } else {
        let matches: Vec<&IdeDiagnostic> = initial
            .diagnostics
            .iter()
            .filter(|d| {
                norm_file.as_deref().is_none_or(|f| d.file == f)
                    && selector
                        .diagnostic_code
                        .as_deref()
                        .is_none_or(|c| d.code == c)
            })
            .collect();
        match matches.as_slice() {
            [] => {
                let code_desc = selector.diagnostic_code.as_deref().unwrap_or("<any>");
                let file_desc = norm_file.as_deref().unwrap_or("<any>");
                return Err(IdeError::new(
                    "DIAGNOSTIC_NOT_FOUND",
                    format!("no diagnostic `{code_desc}` found in `{file_desc}`"),
                ));
            }
            [only] => *only,
            many => {
                let ids: Vec<&str> = many.iter().map(|d| d.diagnostic_id.as_str()).collect();
                return Err(IdeError::new(
                    "AMBIGUOUS_DIAGNOSTIC",
                    format!(
                        "selector matched {} diagnostics (candidates: {}); specify `diagnostic_id` to target one exact diagnostic",
                        many.len(),
                        ids.join(", ")
                    ),
                ));
            }
        }
    };

    let fix = diag.quick_fixes.get(fix_index).ok_or_else(|| {
        IdeError::new(
            "QUICK_FIX_NOT_FOUND",
            format!(
                "quick fix index {fix_index} out of range for diagnostic `{}` (available: {})",
                diag.diagnostic_id,
                diag.quick_fixes.len()
            ),
        )
    })?;

    let mut effective = snapshot.effective_files();
    if let Some(p_json) = snapshot.effective_policy() {
        let p_path = snapshot.policy_path().unwrap_or("policy.json");
        effective.insert(p_path.to_owned(), p_json.to_owned());
    }
    if let Some(c_json) = snapshot.effective_flow_contract() {
        let c_path = snapshot
            .flow_contract_path()
            .unwrap_or("flow.contract.json");
        effective.insert(c_path.to_owned(), c_json.to_owned());
    }

    let updated_files = fix.edits.apply_to_files(&effective)?;
    let mut diffs = BTreeMap::new();
    for (path, new_text) in &updated_files {
        if let Some(old_text) = effective.get(path) {
            diffs.insert(path.clone(), unified_diff(path, old_text, new_text));
        }
    }

    // Apply edits onto a cloned preview first so overlay errors never partially mutate `snapshot`.
    let mut preview = snapshot.clone();
    for (path, new_text) in &updated_files {
        let is_contract = preview.flow_contract_path() == Some(path.as_str())
            || (preview.flow_contract_path().is_none()
                && path == "flow.contract.json"
                && preview.effective_flow_contract().is_some());
        let is_policy = preview.policy_path() == Some(path.as_str())
            || (preview.policy_path().is_none()
                && path == "policy.json"
                && preview.effective_policy().is_some());
        if is_contract {
            preview.set_flow_contract_overlay(new_text.clone())?;
        } else if is_policy {
            preview.set_policy_overlay(new_text.clone())?;
        } else {
            preview.set_overlay(path, new_text.clone())?;
        }
    }

    let diag_after = if dry_run {
        diagnose(&preview, cache, true)
    } else {
        *snapshot = preview;
        diagnose(snapshot, cache, true)
    };

    Ok(ApplyQuickFixResult {
        applied_title: fix.title.clone(),
        dry_run,
        updated_files,
        diffs,
        diagnose: diag_after,
    })
}

/// Applies (or previews when `dry_run` is true) quick fix `fix_index` from the
/// matching diagnostic `(file, diagnostic_code)`, returning updated file contents,
/// unified diffs, and re-run diagnostics.
///
/// Rejects ambiguous `(file, diagnostic_code)` matches with `AMBIGUOUS_DIAGNOSTIC`;
/// callers targeting multi-error files should prefer [`apply_quick_fix_targeted`]
/// with `QuickFixSelector::by_id(...)`.
pub fn apply_quick_fix(
    snapshot: &mut WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
    diagnostic_code: &str,
    fix_index: usize,
    dry_run: bool,
) -> Result<ApplyQuickFixResult, IdeError> {
    apply_quick_fix_targeted(
        snapshot,
        cache,
        &QuickFixSelector::by_file_and_code(file, diagnostic_code),
        fix_index,
        dry_run,
    )
}

/// Generates deterministic quick fixes for a single diagnostic.
pub(crate) fn suggest_quick_fixes(
    diag: &IdeDiagnostic,
    sources: &BTreeMap<String, SourceFile>,
    index: &WorkspaceIndex,
    snapshot: &WorkspaceSnapshot,
    flow_violation: Option<&FlowViolationContext>,
) -> Vec<QuickFix> {
    let mut fixes = Vec::new();
    let lower_msg = diag.message.to_ascii_lowercase();

    // 1. Typo / edit-distance replacement when candidates exist.
    if let (Some(sf), Some(top_candidate)) = (sources.get(&diag.file), diag.candidates.first())
        && let Some(needle) = extract_mentioned_token(&diag.message)
        && let Some(edit_span) = find_token_span_near(sf, &needle, diag.span)
    {
        fixes.push(QuickFix {
            title: format!("Replace `{needle}` with `{top_candidate}`"),
            kind: "quickfix".into(),
            edits: WorkspaceEdit::single(&diag.file, edit_span, top_candidate.clone()),
        });
    }

    // 2. Missing `uses <cap>` declaration in an actor.
    if (diag.code == "CAP_DENIED"
        || diag.code == "AUTHORITY"
        || lower_msg.contains("uses")
        || lower_msg.contains("grant")
        || lower_msg.contains("not allowed to invoke"))
        && let Some(fix) = suggest_insert_uses(diag, sources, index)
    {
        fixes.push(fix);
    }

    // 3. Missing `match` arm for a union variant.
    if lower_msg.contains("match")
        && (lower_msg.contains("missing")
            || lower_msg.contains("exhaustive")
            || lower_msg.contains("variant"))
        && let Some(fix) = suggest_insert_match_arm(diag, sources, index)
    {
        fixes.push(fix);
    }

    // 4. Flow-contract violation -> suggest exact narrow `allow_only` entry strictly
    //    from structured contract + witness data (never scraped from diagnostic text).
    if diag.code == "FLOW_CONTRACT_VIOLATION"
        && let Some(ctx) = flow_violation
        && let Some(fix) = suggest_flow_contract_allow_fix(ctx, snapshot)
    {
        fixes.push(fix);
    }

    // 5. Formatting quick fix if the file parses and differs from canonical format.
    if let Some(sf) = sources.get(&diag.file)
        && is_source_path(&diag.file)
        && let Ok(formatted) = formatter::format(sf.text())
        && formatted != sf.text()
    {
        let full_span = IdeSpan::from_byte_range(
            sf,
            ByteRange {
                start: 0,
                end: sf.text().len(),
            },
        );
        fixes.push(QuickFix {
            title: format!("Format `{}`", diag.file),
            kind: "source.format".into(),
            edits: WorkspaceEdit::single(&diag.file, full_span, formatted),
        });
    }

    fixes
}

fn find_token_span_near(sf: &SourceFile, needle: &str, around: IdeSpan) -> Option<IdeSpan> {
    let text = sf.text();
    // Direct check at diagnostic span.
    if around.end_byte <= text.len() && around.start_byte <= around.end_byte {
        let slice = &text[around.start_byte..around.end_byte];
        if slice == needle {
            return Some(around);
        }
    }
    // Search on diagnostic line first, then nearby lines.
    let line_idx = around.start_line.saturating_sub(1);
    let line_start = *sf.line_starts().get(line_idx)?;
    let line_end = sf
        .line_starts()
        .get(line_idx + 1)
        .copied()
        .unwrap_or(text.len());
    if let Some(rel) = find_whole_word(&text[line_start..line_end], needle) {
        let start = line_start + rel;
        let end = start + needle.len();
        return Some(IdeSpan::from_byte_range(sf, ByteRange { start, end }));
    }
    // Fallback: closest whole-word match in the file.
    let mut best: Option<(usize, usize)> = None;
    let mut search_from = 0;
    while let Some(rel) = find_whole_word(&text[search_from..], needle) {
        let abs = search_from + rel;
        let dist = abs.abs_diff(around.start_byte);
        if best.is_none_or(|(best_dist, _)| dist < best_dist) {
            best = Some((dist, abs));
        }
        search_from = abs + needle.len();
    }
    let (_, start) = best?;
    Some(IdeSpan::from_byte_range(
        sf,
        ByteRange {
            start,
            end: start + needle.len(),
        },
    ))
}

fn find_whole_word(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let bytes = haystack.as_bytes();
    let mut offset = 0;
    while let Some(pos) = haystack[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let left_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if left_ok && right_ok {
            return Some(start);
        }
        offset = start + 1;
    }
    None
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn suggest_insert_uses(
    diag: &IdeDiagnostic,
    sources: &BTreeMap<String, SourceFile>,
    index: &WorkspaceIndex,
) -> Option<QuickFix> {
    let sf = sources.get(&diag.file)?;
    // Identify capability name from message against known capabilities/operations.
    let cap_name = index
        .symbols
        .iter()
        .filter(|s| matches!(s.kind.as_str(), "capability" | "operation"))
        .map(|s| s.name.as_str())
        .find(|name| find_whole_word(&diag.message, name).is_some())
        .map(str::to_owned)
        .or_else(|| {
            extract_mentioned_token(&diag.message).filter(|t| {
                index
                    .symbols
                    .iter()
                    .any(|s| matches!(s.kind.as_str(), "capability" | "operation") && s.name == *t)
            })
        })?;

    // Find enclosing actor in this file (handling both full-block and header-only actor spans).
    let actor = index
        .actors
        .iter()
        .filter(|a| a.file == diag.file && a.span.start_line <= diag.span.start_line)
        .max_by_key(|a| a.span.start_line)
        .or_else(|| {
            index
                .actors
                .iter()
                .find(|a| a.file == diag.file && find_whole_word(&diag.message, &a.name).is_some())
        })?;
    if actor.uses.iter().any(|u| u == &cap_name) {
        return None;
    }

    let text = sf.text();
    let actor_start = actor.span.start_byte.min(text.len());
    let tail = &text[actor_start..];
    let open_brace = tail.find('{')?;
    let mut depth = 0usize;
    let mut block_end_rel = tail.len();
    for (i, ch) in tail[open_brace..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    block_end_rel = open_brace + i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let actor_slice = &tail[..block_end_rel];

    // If actor already has a `uses ...;` line, append `, <cap>` before `;`.
    if let Some(uses_rel) = find_whole_word(actor_slice, "uses") {
        let after_uses = &actor_slice[uses_rel..];
        if let Some(semi_rel) = after_uses.find(';') {
            let insert_at = actor_start + uses_rel + semi_rel;
            let insert_span = IdeSpan::from_byte_range(
                sf,
                ByteRange {
                    start: insert_at,
                    end: insert_at,
                },
            );
            return Some(QuickFix {
                title: format!("Add `{cap_name}` to `uses` in actor `{}`", actor.name),
                kind: "quickfix".into(),
                edits: WorkspaceEdit::single(&diag.file, insert_span, format!(", {cap_name}")),
            });
        }
    }

    // Otherwise insert `    uses <cap>;\n` right after the actor opening `{`.
    let after_brace = actor_start + open_brace + 1;
    let insert_at = if text[after_brace..].starts_with('\n') {
        after_brace + 1
    } else if text[after_brace..].starts_with("\r\n") {
        after_brace + 2
    } else {
        after_brace
    };
    let insert_span = IdeSpan::from_byte_range(
        sf,
        ByteRange {
            start: insert_at,
            end: insert_at,
        },
    );
    Some(QuickFix {
        title: format!("Insert `uses {cap_name};` in actor `{}`", actor.name),
        kind: "quickfix".into(),
        edits: WorkspaceEdit::single(&diag.file, insert_span, format!("    uses {cap_name};\n")),
    })
}

fn suggest_insert_match_arm(
    diag: &IdeDiagnostic,
    sources: &BTreeMap<String, SourceFile>,
    index: &WorkspaceIndex,
) -> Option<QuickFix> {
    let sf = sources.get(&diag.file)?;
    let variant = extract_mentioned_token(&diag.message).or_else(|| {
        index
            .unions
            .iter()
            .flat_map(|u| u.variants.iter().map(|(v, _)| v.as_str()))
            .find(|v| find_whole_word(&diag.message, v).is_some())
            .map(str::to_owned)
    })?;
    let text = sf.text();
    let search_from = diag.span.start_byte.min(text.len());
    // Locate closing `}` of the match block starting from diagnostic position.
    let tail = &text[search_from..];
    let open = tail.find('{')?;
    let mut depth = 0usize;
    let mut close_rel = None;
    for (i, ch) in tail[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_rel = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close_abs = search_from + close_rel?;
    let insert_span = IdeSpan::from_byte_range(
        sf,
        ByteRange {
            start: close_abs,
            end: close_abs,
        },
    );
    let has_payload = index.unions.iter().any(|u| {
        u.variants
            .iter()
            .any(|(v, payload)| v == &variant && payload.is_some())
    });
    let arm_snippet = if has_payload {
        format!("  {variant}(value) => {{}},\n")
    } else {
        format!("  {variant} => {{}},\n")
    };
    Some(QuickFix {
        title: format!("Add missing match arm `{variant}`"),
        kind: "quickfix".into(),
        edits: WorkspaceEdit::single(&diag.file, insert_span, arm_snippet),
    })
}

fn suggest_flow_contract_allow_fix(
    ctx: &FlowViolationContext,
    snapshot: &WorkspaceSnapshot,
) -> Option<QuickFix> {
    let contract = &ctx.contract;
    let exp = &ctx.explanation;

    // Only edit violated single-source inline `allow_only` restrictions when the
    // witness established one exact narrow endpoint; never touch `forbid` edges,
    // shared `allow_lists` (`allow_ref`), grouped `from: [...]` rules, or
    // ambiguous/opaque structured payloads.
    if exp.status != RuleStatus::Violated || exp.rule_kind != "allow_only" || !exp.sink_exact_narrow
    {
        return None;
    }
    if contract.edges().iter().any(|e| e.id == exp.rule_id) {
        return None;
    }
    let restriction = contract
        .restrictions()
        .iter()
        .find(|r| r.id == exp.rule_id)?;
    match &restriction.from {
        RestrictionFrom::Single(src) if src == &exp.from => {}
        _ => return None,
    }
    let RestrictionAllow::Inline(existing_allow) = &restriction.allow else {
        return None;
    };

    // Build the exact narrow sink endpoint from structured witness data.
    let target_endpoint = match exp.sink_class? {
        WitnessSinkClass::Payload => {
            let cap = exp.sink_capability.as_ref()?;
            if !flow_contract::contract::valid_name(cap) {
                return None;
            }
            Endpoint::CapabilityArgument {
                capability: cap.clone(),
                field_path: exp.sink_field_path.clone(),
            }
        }
        WitnessSinkClass::CapabilityOccurrence => {
            let cap = exp.sink_capability.as_ref()?;
            if !flow_contract::contract::valid_name(cap) {
                return None;
            }
            Endpoint::CapabilityOccurrence {
                capability: cap.clone(),
            }
        }
        // RequestListStructure has no exact narrow allow_only endpoint without
        // over-broadening to the entire list payload: suppress the quick fix.
        WitnessSinkClass::ListStructure => return None,
        WitnessSinkClass::DirectEffect => {
            // DirectEffect is only probed when a Selectable(effect) capability is
            // already narrowed in `allow`; adding `host_effect` would subsume and
            // broaden that capability's restriction, so suppress.
            if exp
                .hops
                .last()
                .is_some_and(|h| matches!(h.to_place, Place::DirectEffect(_)))
            {
                return None;
            }
            let effect = exp.sink_host_effect?;
            Endpoint::HostEffect { effect }
        }
    };

    let contract_path = snapshot
        .flow_contract_path()
        .unwrap_or("flow.contract.json");
    let raw = snapshot.effective_flow_contract()?;
    let mut doc: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sf = SourceFile::new(contract_path.to_owned(), raw);

    let obj = doc.as_object_mut()?;
    if obj
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(flow_contract::contract::SCHEMA_VERSION_V2)
    {
        return None;
    }

    // Reuse an existing sink node if and only if its endpoint matches the exact
    // required endpoint; otherwise allocate a deterministic collision-free node ID.
    let existing_match = contract
        .nodes()
        .iter()
        .find(|n| n.kind == NodeKind::Sink && n.endpoint == target_endpoint);

    let (node_id, insert_new_node) = if let Some(existing) = existing_match {
        if existing_allow.iter().any(|id| id == &existing.id) {
            return None;
        }
        (existing.id.clone(), false)
    } else {
        let used_ids = collect_contract_ids(contract);
        let candidate = unique_sink_node_id(&target_endpoint, &used_ids)?;
        (candidate, true)
    };

    // Verify the exact restriction in raw JSON is single-source inline `allow_only`
    // before mutating `nodes` or `restrictions`.
    {
        let restrictions = obj
            .get("restrictions")
            .and_then(serde_json::Value::as_array)?;
        let raw_rule = restrictions.iter().find(|r| {
            r.get("id").and_then(serde_json::Value::as_str) == Some(exp.rule_id.as_str())
        })?;
        if raw_rule.get("label").and_then(serde_json::Value::as_str)
            != Some(flow_contract::contract::ALLOW_ONLY)
        {
            return None;
        }
        if raw_rule.get("from").and_then(serde_json::Value::as_str) != Some(exp.from.as_str()) {
            return None;
        }
        if raw_rule.get("allow_ref").is_some() {
            return None;
        }
        let allow_arr = raw_rule
            .get("allow")
            .and_then(serde_json::Value::as_array)?;
        if allow_arr
            .iter()
            .any(|s| s.as_str() == Some(node_id.as_str()))
        {
            return None;
        }
    }

    if insert_new_node {
        let nodes = obj
            .get_mut("nodes")
            .and_then(serde_json::Value::as_array_mut)?;
        if nodes
            .iter()
            .any(|n| n.get("id").and_then(serde_json::Value::as_str) == Some(node_id.as_str()))
        {
            return None;
        }
        nodes.push(serde_json::json!({
            "id": node_id,
            "kind": "sink",
            "endpoint": endpoint_to_json(&target_endpoint)
        }));
    }

    let restrictions = obj
        .get_mut("restrictions")
        .and_then(serde_json::Value::as_array_mut)?;
    let raw_rule = restrictions
        .iter_mut()
        .find(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(exp.rule_id.as_str()))?;
    let allow_arr = raw_rule
        .get_mut("allow")
        .and_then(serde_json::Value::as_array_mut)?;
    allow_arr.push(serde_json::json!(node_id));

    let mut new_text = serde_json::to_string_pretty(&doc).ok()?;
    new_text.push('\n');
    if new_text == raw {
        return None;
    }

    // Validate the resulting JSON parses cleanly under the strict contract parser.
    if flow_contract::parse(&new_text).is_err() {
        return None;
    }

    let full_span = IdeSpan::from_byte_range(
        &sf,
        ByteRange {
            start: 0,
            end: raw.len(),
        },
    );
    let title = format_flow_fix_title(&target_endpoint, &exp.rule_id);

    Some(QuickFix {
        title,
        kind: "quickfix".into(),
        edits: WorkspaceEdit {
            edits: vec![TextEdit {
                file: contract_path.to_owned(),
                span: full_span,
                new_text,
            }],
        },
    })
}

fn collect_contract_ids(contract: &Contract) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for node in contract.nodes() {
        ids.insert(node.id.clone());
    }
    for list in contract.allow_lists() {
        ids.insert(list.id.clone());
    }
    for edge in contract.edges() {
        ids.insert(edge.id.clone());
    }
    for restriction in contract.restrictions() {
        ids.insert(restriction.id.clone());
    }
    ids
}

fn unique_sink_node_id(endpoint: &Endpoint, used_ids: &BTreeSet<String>) -> Option<String> {
    let raw_base = match endpoint {
        Endpoint::CapabilityOccurrence { capability } => format!("allow_occ_{capability}"),
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => {
            if field_path.is_empty() {
                format!("allow_{capability}")
            } else {
                let mut parts = Vec::with_capacity(field_path.len());
                for seg in field_path {
                    match seg {
                        Segment::Field(name) => parts.push(name.clone()),
                        Segment::Each => parts.push("each".to_owned()),
                        Segment::Variant(name) => parts.push(format!("variant_{name}")),
                    }
                }
                format!("allow_{capability}_{}", parts.join("_"))
            }
        }
        Endpoint::HostEffect { effect } => format!("allow_effect_{}", effect.name()),
        _ => return None,
    };

    let max_len = crate::limits::flow_contract_id_bytes();
    let base = sanitize_contract_node_id(&raw_base, max_len);
    if !used_ids.contains(&base) && flow_contract::contract::valid_id(&base) {
        return Some(base);
    }
    for n in 2usize..=10_000 {
        let suffix = format!("_{n}");
        let prefix_max = max_len.saturating_sub(suffix.len()).max(1);
        let prefix = sanitize_contract_node_id(&raw_base, prefix_max);
        let candidate = format!("{prefix}{suffix}");
        if !used_ids.contains(&candidate) && flow_contract::contract::valid_id(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn sanitize_contract_node_id(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        if out.len() < max_bytes {
            out.push(mapped);
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphabetic() {
        if out.len() >= max_bytes && max_bytes > 0 {
            out.pop();
        }
        out.insert(0, 'n');
    }
    out
}

fn endpoint_to_json(endpoint: &Endpoint) -> serde_json::Value {
    match endpoint {
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => {
            let path_json: Vec<serde_json::Value> = field_path
                .iter()
                .map(|seg| match seg {
                    Segment::Field(name) => serde_json::json!(name),
                    Segment::Each => serde_json::json!({"each": true}),
                    Segment::Variant(name) => serde_json::json!({"variant": name}),
                })
                .collect();
            serde_json::json!({
                "kind": "capability_argument",
                "capability": capability,
                "field_path": path_json
            })
        }
        Endpoint::CapabilityOccurrence { capability } => {
            serde_json::json!({
                "kind": "capability_occurrence",
                "capability": capability
            })
        }
        Endpoint::HostEffect { effect } => {
            serde_json::json!({
                "kind": "host_effect",
                "effect": effect.name(),
                "field_path": []
            })
        }
        _ => serde_json::Value::Null,
    }
}

fn format_flow_fix_title(endpoint: &Endpoint, rule_id: &str) -> String {
    match endpoint {
        Endpoint::CapabilityOccurrence { capability } => {
            format!("Allow capability_occurrence `{capability}` in rule `{rule_id}`")
        }
        Endpoint::CapabilityArgument {
            capability,
            field_path,
        } => {
            if field_path.is_empty() {
                format!("Allow capability_argument `{capability}` in rule `{rule_id}`")
            } else {
                let path_display: Vec<String> = field_path
                    .iter()
                    .map(|seg| match seg {
                        Segment::Field(name) => name.clone(),
                        Segment::Each => "each".to_owned(),
                        Segment::Variant(name) => format!("variant {name}"),
                    })
                    .collect();
                format!(
                    "Allow capability_argument `{capability}` [{}] in rule `{rule_id}`",
                    path_display.join(", ")
                )
            }
        }
        Endpoint::HostEffect { effect } => {
            format!("Allow host_effect `{}` in rule `{rule_id}`", effect.name())
        }
        _ => format!("Update flow contract rule `{rule_id}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide::flow::explain_flow_violation;

    fn structured_submit_app() -> &'static str {
        r#"app "StructuredFlow" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    action send() {
      let _r = await submit(Submission { public_note: "safe", secret_field: ssn });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#
    }

    fn structured_submit_policy() -> &'static str {
        r#"{
  "schema_version": 3,
  "records": {
    "Submission": { "public_note": "text", "secret_field": "text" },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Submission" },
      "output": { "record": "Ack" },
      "binding": "submit_api"
    }
  },
  "providers": {
    "submit_api": { "transport": "json", "path": "/api/submit" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit"] }
  }
}"#
    }

    #[test]
    fn flow_quickfix_emits_exact_narrow_field_path_not_empty_fallback() {
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_public_note"]
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", structured_submit_app())
            .unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let initial = diagnose(&snap, &mut cache, true);
        assert!(!initial.valid);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected flow violation");
        let fix_idx = vio
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("expected narrow flow quick fix");

        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply narrow quick fix");

        let new_contract_raw = &applied.updated_files["flow.contract.json"];
        let parsed = flow_contract::parse(new_contract_raw).expect("mutated contract must parse");
        let added_node = parsed
            .nodes()
            .iter()
            .find(|n| n.id == "allow_submit_secret_field")
            .expect("expected narrow field node");
        assert_eq!(
            added_node.endpoint,
            Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![Segment::Field("secret_field".into())],
            }
        );
        // Must NEVER have emitted an empty `field_path: []` node.
        assert!(!parsed.nodes().iter().any(|n| {
            matches!(
                &n.endpoint,
                Endpoint::CapabilityArgument { field_path, .. } if field_path.is_empty()
            )
        }));
        assert!(
            applied.diagnose.valid,
            "diagnostics after fix: {:?}",
            applied.diagnose.diagnostics
        );
    }

    #[test]
    fn flow_quickfix_emits_exact_list_each_field_path() {
        let app = r#"app "ListFieldFlow" {
  layout workspace;
  record Item {
    label: text;
    secret: text;
  }
  record Batch {
    items: list<Item>;
  }
  record Ack {
    ok: bool;
  }
  capability submit_batch mutation(Batch) -> Ack;
  actor intake {
    uses submit_batch;
    state ssn: text = "";
    action send() {
      let _r = await submit_batch(Batch { items: [Item { label: "ok", secret: ssn }] });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "records": {
    "Item": { "label": "text", "secret": "text" },
    "Batch": { "items": { "list": { "record": "Item" } } },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit_batch": {
      "kind": "mutation",
      "input": { "record": "Batch" },
      "output": { "record": "Ack" },
      "binding": "batch_api"
    }
  },
  "providers": {
    "batch_api": { "transport": "json", "path": "/api/batch" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit_batch"] }
  }
}"#;
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_item_label",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["items", { "each": true }, "label"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_item_label"]
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), policy).unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let initial = diagnose(&snap, &mut cache, true);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected list-element violation");
        let fix_idx = vio
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("expected quick fix for list element path");

        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply list-element quick fix");

        let parsed = flow_contract::parse(&applied.updated_files["flow.contract.json"])
            .expect("mutated contract parses");
        let added = parsed
            .nodes()
            .iter()
            .find(|n| n.id == "allow_submit_batch_items_each_secret")
            .expect("expected list-element path node");
        assert_eq!(
            added.endpoint,
            Endpoint::CapabilityArgument {
                capability: "submit_batch".into(),
                field_path: vec![
                    Segment::Field("items".into()),
                    Segment::Each,
                    Segment::Field("secret".into()),
                ],
            }
        );
        assert!(
            applied.diagnose.valid,
            "diagnostics after fix: {:?}",
            applied.diagnose.diagnostics
        );
    }

    #[test]
    fn flow_quickfix_for_capability_occurrence_emits_only_occurrence_not_argument() {
        let app = r#"app "OccOnly" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    action send() {
      if (ssn == "secret") {
        let _r = await submit(Submission { public_note: "ok", secret_field: "safe" });
      }
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_public_note"]
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let initial = diagnose(&snap, &mut cache, true);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected occurrence violation");
        let fix_idx = vio
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("expected occurrence quick fix");

        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply occurrence quick fix");

        let new_raw = &applied.updated_files["flow.contract.json"];
        let parsed = flow_contract::parse(new_raw).expect("valid contract");
        let occ_node = parsed
            .nodes()
            .iter()
            .find(|n| n.id == "allow_occ_submit")
            .expect("expected capability_occurrence node");
        assert_eq!(
            occ_node.endpoint,
            Endpoint::CapabilityOccurrence {
                capability: "submit".into()
            }
        );
        // Must NOT have added a whole-argument `capability_argument` sink!
        assert!(!parsed.nodes().iter().any(|n| {
            matches!(
                &n.endpoint,
                Endpoint::CapabilityArgument { field_path, .. } if field_path.is_empty()
            )
        }));
        assert!(
            applied.diagnose.valid,
            "diagnostics after occurrence fix: {:?}",
            applied.diagnose.diagnostics
        );
    }

    #[test]
    fn flow_quickfix_suppresses_list_structure_violation() {
        let app = r#"app "ListStructureLeak" {
  layout workspace;
  record Item {
    label: text;
    secret: text;
  }
  record Batch {
    items: list<Item>;
  }
  record Ack {
    ok: bool;
  }
  capability submit_batch mutation(Batch) -> Ack;
  actor intake {
    uses submit_batch;
    state ssn: text = "";
    state rows: list<Item> = [];
    action send() {
      if (ssn == "secret") {
        set rows = [Item { label: "a", secret: "b" }];
      } else {
        set rows = [];
      }
      let _r = await submit_batch(Batch { items: rows });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "records": {
    "Item": { "label": "text", "secret": "text" },
    "Batch": { "items": { "list": { "record": "Item" } } },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit_batch": {
      "kind": "mutation",
      "input": { "record": "Batch" },
      "output": { "record": "Ack" },
      "binding": "batch_api"
    }
  },
  "providers": {
    "batch_api": { "transport": "json", "path": "/api/batch" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit_batch"] }
  }
}"#;
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_occ",
      "kind": "sink",
      "endpoint": { "kind": "capability_occurrence", "capability": "submit_batch" }
    },
    {
      "id": "allow_item_label",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["items", { "each": true }, "label"] }
    },
    {
      "id": "allow_item_secret",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit_batch", "field_path": ["items", { "each": true }, "secret"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_occ", "allow_item_label", "allow_item_secret"]
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), policy).unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let exp = explain_flow_violation(&snap, &mut cache, "confine_ssn", Some("ssn"))
            .expect("explain list structure violation");
        assert_eq!(exp.classification.as_deref(), Some("list_structure"));

        let initial = diagnose(&snap, &mut cache, true);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected list-structure flow violation");
        assert!(
            !vio.quick_fixes.iter().any(|f| f.kind == "quickfix"),
            "ListStructure quick fix must be suppressed, got: {:?}",
            vio.quick_fixes
        );
    }

    #[test]
    fn flow_quickfix_suppresses_forbid_allow_ref_and_grouped_from() {
        // 1. forbid edge -> suppressed
        let forbid_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "submit_secret",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["secret_field"] }
    }
  ],
  "edges": [
    { "id": "forbid_ssn_submit", "from": "ssn", "to": "submit_secret", "label": "forbid" }
  ],
  "restrictions": []
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", structured_submit_app())
            .unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), forbid_contract)
            .unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        let vio = res
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("forbid violation");
        assert!(!vio.quick_fixes.iter().any(|f| f.kind == "quickfix"));

        // 2. allow_ref -> suppressed
        let allow_ref_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "allow_lists": [
    { "id": "shared_public", "allow": ["allow_public_note"] }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow_ref": "shared_public"
    }
  ]
}"#;
        snap.set_flow_contract_overlay(allow_ref_contract).unwrap();
        let res_ref = diagnose(&snap, &mut cache, true);
        let vio_ref = res_ref
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("allow_ref violation");
        assert!(!vio_ref.quick_fixes.iter().any(|f| f.kind == "quickfix"));

        // 3. grouped from: [...] -> suppressed
        let grouped_app = r#"app "GroupedFlow" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    state dob: text = "";
    action send() {
      let _r = await submit(Submission { public_note: dob, secret_field: ssn });
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <input input="dob" bind:value={dob}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        let grouped_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "dob",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/dob", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_pii",
      "from": ["ssn", "dob"],
      "label": "allow_only",
      "allow": ["allow_public_note"]
    }
  ]
}"#;
        snap.set_overlay("app.wodget", grouped_app).unwrap();
        snap.set_flow_contract_overlay(grouped_contract).unwrap();
        let res_grp = diagnose(&snap, &mut cache, true);
        let vio_grp = res_grp
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("grouped violation");
        assert!(!vio_grp.quick_fixes.iter().any(|f| f.kind == "quickfix"));
    }

    #[test]
    fn flow_quickfix_handles_node_id_collision_and_exact_node_reuse() {
        // 1. Collision: `allow_submit_secret_field` already exists with a DIFFERENT endpoint!
        let colliding_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_submit_secret_field",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_submit_secret_field"]
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", structured_submit_app())
            .unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), colliding_contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let d1 = diagnose(&snap, &mut cache, true);
        let vio1 = d1
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("violation");
        let fix_idx = vio1
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("quick fix");
        let applied1 = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio1.diagnostic_id),
            fix_idx,
            true,
        )
        .expect("dry-run collision fix");
        let parsed1 = flow_contract::parse(&applied1.updated_files["flow.contract.json"])
            .expect("valid contract");
        assert_eq!(
            parsed1.node("allow_submit_secret_field").unwrap().endpoint,
            Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![Segment::Field("public_note".into())],
            },
            "existing mismatched node must remain intact"
        );
        assert_eq!(
            parsed1
                .node("allow_submit_secret_field_2")
                .expect("disambiguated node")
                .endpoint,
            Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![Segment::Field("secret_field".into())],
            }
        );
        assert!(applied1.diagnose.valid);

        // 2. Exact match reuse: existing sink node `predeclared_secret` already matches exact endpoint!
        let reuse_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    },
    {
      "id": "allow_public_note",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] }
    },
    {
      "id": "predeclared_secret",
      "kind": "sink",
      "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["secret_field"] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": ["allow_public_note"]
    }
  ]
}"#;
        snap.set_flow_contract_overlay(reuse_contract).unwrap();
        let d2 = diagnose(&snap, &mut cache, true);
        let vio2 = d2
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("violation");
        let fix_idx2 = vio2
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("quick fix");
        let applied2 = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio2.diagnostic_id),
            fix_idx2,
            false,
        )
        .expect("apply exact-match reuse fix");
        let parsed2 = flow_contract::parse(&applied2.updated_files["flow.contract.json"])
            .expect("valid contract");
        assert_eq!(parsed2.nodes().len(), 3, "should reuse existing sink node");
        assert!(
            parsed2.restrictions()[0]
                .effective_allow(&parsed2)
                .contains(&"predeclared_secret".to_owned())
        );
        assert!(applied2.diagnose.valid);
    }

    #[test]
    fn targeted_quickfix_handles_ambiguity_stale_mismatch_and_out_of_range() {
        let app = r#"app "AmbiguousUses" {
  layout workspace;
  data board {
    a: text = "";
    b: text = "";
  }
  capability write_a writes board.a;
  capability write_b writes board.b;
  actor first {
    action go() {
      invoke write_a("x");
    }
    view { <button on:click={go()}>A</button> }
  }
  actor second {
    action go() {
      invoke write_b("y");
    }
    view { <button on:click={go()}>B</button> }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "data": { "board": { "fields": { "a": "text", "b": "text" } } },
  "capabilities": {
    "write_a": { "store": "board", "field": "a" },
    "write_b": { "store": "board", "field": "b" }
  },
  "actors": {
    "first": { "reads": [], "uses": ["write_a"] },
    "second": { "reads": [], "uses": ["write_b"] }
  }
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), policy).unwrap();
        let mut cache = AnalysisCache::new();

        let initial = diagnose(&snap, &mut cache, true);
        let auth_diags: Vec<&IdeDiagnostic> = initial
            .diagnostics
            .iter()
            .filter(|d| d.quick_fixes.iter().any(|f| f.title.contains("uses")))
            .collect();
        assert_eq!(auth_diags.len(), 2, "expected 2 missing-uses diagnostics");
        assert_eq!(auth_diags[0].code, auth_diags[1].code);
        assert_ne!(auth_diags[0].diagnostic_id, auth_diags[1].diagnostic_id);

        // 1. Legacy `(file, code)` must reject ambiguity with candidate IDs.
        let ambig_err = apply_quick_fix(
            &mut snap,
            &mut cache,
            "app.wodget",
            &auth_diags[0].code,
            0,
            true,
        )
        .unwrap_err();
        assert_eq!(ambig_err.code, "AMBIGUOUS_DIAGNOSTIC");
        assert!(ambig_err.message.contains(&auth_diags[0].diagnostic_id));
        assert!(ambig_err.message.contains(&auth_diags[1].diagnostic_id));

        // 2. Out-of-range `fix_index` returns QUICK_FIX_NOT_FOUND without mutating snapshot.
        let before_text = snap.effective_file("app.wodget").unwrap().to_owned();
        let oob_err = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&auth_diags[1].diagnostic_id),
            999,
            false,
        )
        .unwrap_err();
        assert_eq!(oob_err.code, "QUICK_FIX_NOT_FOUND");
        assert_eq!(snap.effective_file("app.wodget").unwrap(), before_text);

        // 3. Mismatched `file` or `diagnostic_code` with valid `diagnostic_id` is rejected.
        let mismatch_err = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector {
                diagnostic_id: Some(auth_diags[1].diagnostic_id.clone()),
                file: Some("other.wodget".into()),
                diagnostic_code: None,
            },
            0,
            true,
        )
        .unwrap_err();
        assert_eq!(mismatch_err.code, "DIAGNOSTIC_MISMATCH");

        let code_mismatch_err = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector {
                diagnostic_id: Some(auth_diags[1].diagnostic_id.clone()),
                file: Some("app.wodget".into()),
                diagnostic_code: Some("OTHER_CODE".into()),
            },
            0,
            true,
        )
        .unwrap_err();
        assert_eq!(code_mismatch_err.code, "DIAGNOSTIC_MISMATCH");

        // 4. Targeting the SECOND diagnostic by `diagnostic_id` applies ONLY `uses write_b;`.
        let second_fix_idx = auth_diags[1]
            .quick_fixes
            .iter()
            .position(|f| f.title.contains("write_b"))
            .expect("write_b fix");
        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&auth_diags[1].diagnostic_id),
            second_fix_idx,
            false,
        )
        .expect("apply second diagnostic fix");
        assert!(applied.updated_files["app.wodget"].contains("uses write_b;"));
        assert!(!applied.updated_files["app.wodget"].contains("uses write_a;"));

        // 5. Reusing an old `diagnostic_id` after snapshot mutation returns STALE_DIAGNOSTIC.
        let stale_err = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&auth_diags[0].diagnostic_id),
            0,
            true,
        )
        .unwrap_err();
        assert_eq!(stale_err.code, "STALE_DIAGNOSTIC");

        // 6. Now only 1 diagnostic remains, so legacy `(file, code)` succeeds unambiguously!
        let remaining_idx = applied.diagnose.diagnostics[0]
            .quick_fixes
            .iter()
            .position(|f| f.title.contains("write_a"))
            .expect("write_a fix");
        let final_applied = apply_quick_fix(
            &mut snap,
            &mut cache,
            "app.wodget",
            &auth_diags[0].code,
            remaining_idx,
            false,
        )
        .expect("single remaining diagnostic succeeds via legacy selector");
        assert!(
            final_applied.diagnose.valid,
            "diagnostics: {:?}",
            final_applied.diagnose.diagnostics
        );
    }

    #[test]
    fn occurrence_only_without_existing_allowance_emits_only_capability_occurrence() {
        let app = r#"app "OccNoAllowance" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    action send() {
      if (ssn == "secret") {
        let _r = await submit(Submission { public_note: "const", secret_field: "const" });
      }
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        // NO existing allowance for `submit` (`allow: []`)!
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        // 1. explain_flow_violation must identify CapabilityOccurrence, NOT whole-argument payload.
        let exp = explain_flow_violation(&snap, &mut cache, "confine_ssn", Some("ssn"))
            .expect("explain occurrence-only violation without existing allowance");
        assert_eq!(exp.status, "violated");
        assert_eq!(exp.dependency.as_deref(), Some("control"));
        assert_eq!(exp.classification.as_deref(), Some("capability_occurrence"));
        assert_eq!(
            exp.sink_description.as_deref(),
            Some("capability_occurrence submit")
        );
        assert!(
            exp.remediations
                .iter()
                .any(|r| r.kind == "contract_allow_occurrence")
        );
        assert!(
            !exp.remediations
                .iter()
                .any(|r| r.kind == "contract_allow_only")
        );

        // 2. diagnose quick fix must emit ONLY `capability_occurrence`, NEVER `field_path: []`.
        let initial = diagnose(&snap, &mut cache, true);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected violation");
        let fix_idx = vio
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("expected occurrence quick fix");

        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply occurrence quick fix");
        let parsed = flow_contract::parse(&applied.updated_files["flow.contract.json"])
            .expect("mutated contract parses");
        let occ_node = parsed
            .node("allow_occ_submit")
            .expect("expected capability_occurrence node");
        assert_eq!(
            occ_node.endpoint,
            Endpoint::CapabilityOccurrence {
                capability: "submit".into()
            }
        );
        assert!(!parsed.nodes().iter().any(|n| {
            matches!(
                &n.endpoint,
                Endpoint::CapabilityArgument { field_path, .. } if field_path.is_empty()
            )
        }));
        assert!(
            applied.diagnose.valid,
            "diagnostics after occurrence-only fix: {:?}",
            applied.diagnose.diagnostics
        );

        // 3. Tainting a payload field afterward must STILL be rejected!
        let tainted_payload_app = app.replace("secret_field: \"const\"", "secret_field: ssn");
        snap.set_overlay("app.wodget", tainted_payload_app).unwrap();
        let after_payload_taint = diagnose(&snap, &mut cache, true);
        assert!(!after_payload_taint.valid);
        assert!(
            after_payload_taint
                .diagnostics
                .iter()
                .any(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        );
    }

    #[test]
    fn structured_single_field_without_existing_allowance_emits_narrow_field_and_rejects_sibling() {
        // NO existing allowance for `submit` (`allow: []`)!
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", structured_submit_app())
            .unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        // 1. explain_flow_violation identifies uniquely tainted `secret_field`.
        let exp = explain_flow_violation(&snap, &mut cache, "confine_ssn", Some("ssn"))
            .expect("explain single-field violation without existing allowance");
        assert_eq!(exp.status, "violated");
        assert_eq!(exp.dependency.as_deref(), Some("value"));
        assert_eq!(exp.classification.as_deref(), Some("payload"));
        assert_eq!(
            exp.sink_description.as_deref(),
            Some("capability_argument submit [secret_field]")
        );

        // 2. diagnose quick fix emits ONLY `field_path: ["secret_field"]`, NEVER `field_path: []`.
        let initial = diagnose(&snap, &mut cache, true);
        let vio = initial
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected violation");
        let fix_idx = vio
            .quick_fixes
            .iter()
            .position(|f| f.kind == "quickfix")
            .expect("expected narrow single-field quick fix");

        let applied = apply_quick_fix_targeted(
            &mut snap,
            &mut cache,
            &QuickFixSelector::by_id(&vio.diagnostic_id),
            fix_idx,
            false,
        )
        .expect("apply narrow single-field quick fix");
        let parsed = flow_contract::parse(&applied.updated_files["flow.contract.json"])
            .expect("mutated contract parses");
        let added = parsed
            .node("allow_submit_secret_field")
            .expect("expected narrow field node");
        assert_eq!(
            added.endpoint,
            Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![Segment::Field("secret_field".into())],
            }
        );
        assert!(!parsed.nodes().iter().any(|n| {
            matches!(
                &n.endpoint,
                Endpoint::CapabilityArgument { field_path, .. } if field_path.is_empty()
            )
        }));
        assert!(
            applied.diagnose.valid,
            "diagnostics after narrow single-field fix: {:?}",
            applied.diagnose.diagnostics
        );

        // 3. Tainting the untouched sibling field `public_note` MUST still fail!
        let sibling_tainted_app =
            structured_submit_app().replace("public_note: \"safe\"", "public_note: ssn");
        snap.set_overlay("app.wodget", sibling_tainted_app).unwrap();
        let after_sibling_taint = diagnose(&snap, &mut cache, true);
        assert!(
            !after_sibling_taint.valid,
            "sibling field `public_note` must still be rejected after narrow `secret_field` fix"
        );
        let sib_vio = after_sibling_taint
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("expected sibling violation");
        assert!(
            sib_vio.message.contains("public_note"),
            "unexpected sibling diagnostic: {}",
            sib_vio.message
        );
    }

    #[test]
    fn ambiguous_multi_field_and_opaque_whole_record_without_allowance_suppress_quickfix() {
        let empty_allow_contract = r#"{
  "schema_version": 2,
  "nodes": [
    {
      "id": "ssn",
      "kind": "source",
      "endpoint": { "kind": "user_input", "input": "actor:intake/ssn", "field_path": [] }
    }
  ],
  "edges": [],
  "restrictions": [
    {
      "id": "confine_ssn",
      "from": "ssn",
      "label": "allow_only",
      "allow": []
    }
  ]
}"#;

        // 1. Multiple sibling fields tainted (`public_note: ssn, secret_field: ssn`) -> suppress!
        let multi_field_app =
            structured_submit_app().replace("public_note: \"safe\"", "public_note: ssn");
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", multi_field_app).unwrap();
        snap.set_policy(Some("policy.json"), structured_submit_policy())
            .unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), empty_allow_contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let d_multi = diagnose(&snap, &mut cache, true);
        let vio_multi = d_multi
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("multi-field violation");
        assert!(
            !vio_multi.quick_fixes.iter().any(|f| f.kind == "quickfix"),
            "multi-field ambiguity must suppress quick fix rather than emitting field_path: [], got: {:?}",
            vio_multi.quick_fixes
        );
        let exp_multi = explain_flow_violation(&snap, &mut cache, "confine_ssn", Some("ssn"))
            .expect("explain multi-field");
        assert_eq!(exp_multi.status, "violated");
        assert!(
            exp_multi
                .remediations
                .iter()
                .any(|r| r.kind == "code_change")
        );
        assert!(
            !exp_multi
                .remediations
                .iter()
                .any(|r| r.kind == "contract_allow_only"),
            "ambiguous multi-field explanation must not emit over-broad field_path: [] snippet"
        );

        // 2. Opaque whole-record flow (`if (ssn == "x") { set draft = Submission { ... }; }`) -> suppress!
        let opaque_record_app = r#"app "OpaqueRecord" {
  layout workspace;
  record Submission {
    public_note: text;
    secret_field: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Submission) -> Ack;
  actor intake {
    uses submit;
    state ssn: text = "";
    state draft: Submission = { public_note: "a", secret_field: "b" };
    action send() {
      if (ssn == "secret") {
        set draft = Submission { public_note: "c", secret_field: "d" };
      }
      let _r = await submit(draft);
    }
    view {
      <section>
        <input input="ssn" bind:value={ssn}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#;
        snap.set_overlay("app.wodget", opaque_record_app).unwrap();
        let d_opaque = diagnose(&snap, &mut cache, true);
        let vio_opaque = d_opaque
            .diagnostics
            .iter()
            .find(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .expect("opaque record violation");
        assert!(
            !vio_opaque.quick_fixes.iter().any(|f| f.kind == "quickfix"),
            "opaque whole-record flow must suppress quick fix, got: {:?}",
            vio_opaque.quick_fixes
        );
        let exp_opaque = explain_flow_violation(&snap, &mut cache, "confine_ssn", Some("ssn"))
            .expect("explain opaque record");
        assert_eq!(exp_opaque.status, "violated");
        assert!(
            !exp_opaque
                .remediations
                .iter()
                .any(|r| r.kind == "contract_allow_only")
        );
    }
}

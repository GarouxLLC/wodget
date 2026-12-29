//! Deterministic machine-applicable quick fixes and source formatting (spec Sections 2.2, 2.3 & 4.1A).

use crate::{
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
use std::collections::BTreeMap;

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
/// matching diagnostic `(file, diagnostic_code)`, returning updated file contents,
/// unified diffs, and re-run diagnostics.
pub fn apply_quick_fix(
    snapshot: &mut WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
    diagnostic_code: &str,
    fix_index: usize,
    dry_run: bool,
) -> Result<ApplyQuickFixResult, IdeError> {
    let norm_file = normalize_workspace_path(file)?;
    let initial = diagnose(snapshot, cache, true);
    let diag = initial
        .diagnostics
        .iter()
        .find(|d| d.file == norm_file && d.code == diagnostic_code)
        .ok_or_else(|| {
            IdeError::new(
                "DIAGNOSTIC_NOT_FOUND",
                format!("no diagnostic `{diagnostic_code}` found in `{norm_file}`"),
            )
        })?;
    let fix = diag.quick_fixes.get(fix_index).ok_or_else(|| {
        IdeError::new(
            "QUICK_FIX_NOT_FOUND",
            format!(
                "quick fix index {fix_index} out of range (available: {})",
                diag.quick_fixes.len()
            ),
        )
    })?;

    let mut effective = snapshot.effective_files();
    if let (Some(p_path), Some(p_json)) = (snapshot.policy_path(), snapshot.effective_policy()) {
        effective
            .entry(p_path.to_owned())
            .or_insert_with(|| p_json.to_owned());
    }
    if let (Some(c_path), Some(c_json)) = (
        snapshot.flow_contract_path(),
        snapshot.effective_flow_contract(),
    ) {
        effective
            .entry(c_path.to_owned())
            .or_insert_with(|| c_json.to_owned());
    }

    let updated_files = fix.edits.apply_to_files(&effective)?;
    let mut diffs = BTreeMap::new();
    for (path, new_text) in &updated_files {
        if let Some(old_text) = effective.get(path) {
            diffs.insert(path.clone(), unified_diff(path, old_text, new_text));
        }
    }

    let diag_after = if dry_run {
        let mut preview = snapshot.clone();
        for (path, new_text) in &updated_files {
            if preview.flow_contract_path() == Some(path.as_str()) {
                preview.set_flow_contract_overlay(new_text.clone())?;
            } else if preview.policy_path() == Some(path.as_str()) {
                preview.set_policy_overlay(new_text.clone())?;
            } else {
                preview.set_overlay(path, new_text.clone())?;
            }
        }
        diagnose(&preview, cache, true)
    } else {
        for (path, new_text) in &updated_files {
            if snapshot.flow_contract_path() == Some(path.as_str()) {
                snapshot.set_flow_contract_overlay(new_text.clone())?;
            } else if snapshot.policy_path() == Some(path.as_str()) {
                snapshot.set_policy_overlay(new_text.clone())?;
            } else {
                snapshot.set_overlay(path, new_text.clone())?;
            }
        }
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

/// Generates deterministic quick fixes for a single diagnostic.
pub(crate) fn suggest_quick_fixes(
    diag: &IdeDiagnostic,
    sources: &BTreeMap<String, SourceFile>,
    index: &WorkspaceIndex,
    snapshot: &WorkspaceSnapshot,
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

    // 4. Flow-contract violation -> suggest narrow `allow_only` / `capability_occurrence` entry.
    if diag.code == "FLOW_CONTRACT_VIOLATION"
        && let Some(fix) = suggest_flow_contract_allow_fix(diag, snapshot)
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
    diag: &IdeDiagnostic,
    snapshot: &WorkspaceSnapshot,
) -> Option<QuickFix> {
    let contract_path = snapshot
        .flow_contract_path()
        .unwrap_or("flow.contract.json");
    let raw = snapshot.effective_flow_contract()?;
    let mut doc: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sf = SourceFile::new(contract_path.to_owned(), raw);

    // Extract rule ID and capability name from the violation message.
    let rest = diag.message.strip_prefix("flow contract rule ")?;
    let rule_id = rest.split_whitespace().next()?;
    let cap_name = if let Some(idx) = diag.message.find("capability_argument ") {
        diag.message[idx + "capability_argument ".len()..]
            .split_whitespace()
            .next()
    } else if let Some(idx) = diag.message.find("capability_occurrence ") {
        diag.message[idx + "capability_occurrence ".len()..]
            .split_whitespace()
            .next()
    } else {
        None
    }?;

    let is_occurrence = diag.message.contains("capability_occurrence ");
    let node_id = if is_occurrence {
        format!("allow_occ_{cap_name}")
    } else {
        format!("allow_{cap_name}")
    };

    let obj = doc.as_object_mut()?;
    obj.insert("schema_version".into(), serde_json::json!(2));

    let endpoint = if is_occurrence {
        serde_json::json!({
            "kind": "capability_occurrence",
            "capability": cap_name
        })
    } else {
        serde_json::json!({
            "kind": "capability_argument",
            "capability": cap_name,
            "field_path": []
        })
    };

    let nodes = obj
        .entry("nodes")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()?;
    if !nodes
        .iter()
        .any(|n| n.get("id").and_then(serde_json::Value::as_str) == Some(node_id.as_str()))
    {
        nodes.push(serde_json::json!({
            "id": node_id,
            "kind": "sink",
            "endpoint": endpoint
        }));
    }

    let mut updated_rule = false;
    if let Some(restrictions) = obj
        .get_mut("restrictions")
        .and_then(serde_json::Value::as_array_mut)
    {
        for r in restrictions {
            if r.get("id").and_then(serde_json::Value::as_str) == Some(rule_id)
                && let Some(allow) = r.get_mut("allow").and_then(serde_json::Value::as_array_mut)
                && !allow.iter().any(|s| s.as_str() == Some(node_id.as_str()))
            {
                allow.push(serde_json::json!(node_id));
                updated_rule = true;
            }
        }
    }
    if !updated_rule {
        // For a forbid rule or allow_ref, still offer adding the sink node + restriction suggestion.
        let restrictions = obj
            .entry("restrictions")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()?;
        let source_id = rest
            .split("is violated: ")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or("source");
        let new_rule_id = format!("{rule_id}_allow_{cap_name}");
        if !restrictions
            .iter()
            .any(|r| r.get("id").and_then(serde_json::Value::as_str) == Some(new_rule_id.as_str()))
        {
            restrictions.push(serde_json::json!({
                "id": new_rule_id,
                "from": source_id,
                "label": "allow_only",
                "allow": [node_id]
            }));
        }
    }

    let mut new_text = serde_json::to_string_pretty(&doc).ok()?;
    new_text.push('\n');
    let full_span = IdeSpan::from_byte_range(
        &sf,
        ByteRange {
            start: 0,
            end: raw.len(),
        },
    );
    Some(QuickFix {
        title: if is_occurrence {
            format!("Allow capability_occurrence `{cap_name}` in flow contract")
        } else {
            format!("Add `{cap_name}` to allow_only in flow contract")
        },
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

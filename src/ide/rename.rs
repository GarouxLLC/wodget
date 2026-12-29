//! Safe workspace-wide symbol rename with JSON reference flagging and post-rename diagnostics.

use crate::ide::{
    cache::AnalysisCache,
    diagnostics::diagnose,
    snapshot::WorkspaceSnapshot,
    symbols::{SymbolQuery, build_workspace_index, find_references, resolve_symbol_decl},
    types::{
        IdeError, IdeSpan, TextEdit, WorkspaceEdit, is_keyword, is_valid_identifier, unified_diff,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A matching reference in policy or flow-contract JSON flagged during rename.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlaggedJsonReference {
    pub file: String,
    pub line: usize,
    pub excerpt: String,
}

/// Output of [`rename_symbol`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameResult {
    pub old_name: String,
    pub new_name: String,
    pub dry_run: bool,
    pub edits: WorkspaceEdit,
    pub diffs: BTreeMap<String, String>,
    pub updated_files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flagged_json_references: Vec<FlaggedJsonReference>,
    pub post_rename_error_count: usize,
    pub post_rename_warning_count: usize,
}

/// Performs a safe workspace-wide rename of a symbol (identified by name or position).
///
/// Updates all `.wodget`/`.ifc` declaration and reference sites, flags matching
/// policy / flow-contract JSON references, previews unified diffs, and computes
/// post-rename diagnostic counts.
pub fn rename_symbol(
    snapshot: &mut WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    query: &SymbolQuery,
    new_name: &str,
    dry_run: bool,
) -> Result<RenameResult, IdeError> {
    if !is_valid_identifier(new_name) || is_keyword(new_name) {
        return Err(IdeError::new(
            "INVALID_RENAME_TARGET",
            format!("`{new_name}` is not a valid Wodget identifier"),
        ));
    }

    let index = build_workspace_index(snapshot, cache);
    let decl = resolve_symbol_decl(snapshot, &index, query).ok_or_else(|| {
        IdeError::new(
            "SYMBOL_NOT_FOUND",
            "could not resolve target symbol for rename",
        )
    })?;
    let old_name = decl.name.clone();
    let owner = decl.owner.clone();

    if old_name == new_name {
        return Err(IdeError::new(
            "RENAME_NOOP",
            format!("symbol is already named `{new_name}`"),
        ));
    }

    // Reject name collision within the same scope.
    let collides = index
        .symbols
        .iter()
        .any(|s| s.name == new_name && s.owner == owner && s.qualified_name != decl.qualified_name);
    if collides {
        return Err(IdeError::new(
            "RENAME_COLLISION",
            format!("a symbol named `{new_name}` already exists in this scope"),
        ));
    }

    let refs = find_references(snapshot, cache, query);
    let effective = snapshot.effective_files();
    let mut seen_ranges: BTreeSet<(String, usize, usize)> = BTreeSet::new();
    let mut edits = Vec::new();

    for reference in &refs {
        let Some(content) = effective.get(&reference.file) else {
            continue;
        };
        let span = reference.span;
        if span.end_byte > content.len() || span.start_byte > span.end_byte {
            continue;
        }
        if content[span.start_byte..span.end_byte] != old_name {
            continue;
        }
        if seen_ranges.insert((reference.file.clone(), span.start_byte, span.end_byte)) {
            edits.push(TextEdit {
                file: reference.file.clone(),
                span,
                new_text: new_name.to_owned(),
            });
        }
    }

    // Ensure closing tags for renamed components (`</OldName>`) are also updated.
    if decl.kind == "component" {
        let closing = format!("</{old_name}>");
        for (path, content) in &effective {
            if !crate::language::source::is_source_path(path) {
                continue;
            }
            let sf = crate::language::source::SourceFile::new(path.clone(), content);
            let mut offset = 0;
            while let Some(pos) = content[offset..].find(&closing) {
                let start = offset + pos + 2;
                let end = start + old_name.len();
                if seen_ranges.insert((path.clone(), start, end)) {
                    let span = IdeSpan::from_byte_range(
                        &sf,
                        crate::language::source::ByteRange { start, end },
                    );
                    edits.push(TextEdit {
                        file: path.clone(),
                        span,
                        new_text: new_name.to_owned(),
                    });
                }
                offset = end;
            }
        }
    }

    edits.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_byte.cmp(&b.span.start_byte))
    });
    let workspace_edit = WorkspaceEdit { edits };
    let updated_files = workspace_edit.apply_to_files(&effective)?;

    let mut diffs = BTreeMap::new();
    for (path, new_text) in &updated_files {
        if let Some(old_text) = effective.get(path) {
            let d = unified_diff(path, old_text, new_text);
            if !d.is_empty() {
                diffs.insert(path.clone(), d);
            }
        }
    }

    // Flag matching policy & flow-contract JSON references so the caller/agent knows.
    let mut flagged_json_references = Vec::new();
    if let Some(policy_raw) = snapshot.effective_policy() {
        let policy_file = snapshot.policy_path().unwrap_or("policy.json").to_owned();
        collect_json_flags(
            &policy_file,
            policy_raw,
            &old_name,
            &mut flagged_json_references,
        );
    }
    if let Some(contract_raw) = snapshot.effective_flow_contract() {
        let contract_file = snapshot
            .flow_contract_path()
            .unwrap_or("flow.contract.json")
            .to_owned();
        collect_json_flags(
            &contract_file,
            contract_raw,
            &old_name,
            &mut flagged_json_references,
        );
    }

    let post_diag = if dry_run {
        let mut preview = snapshot.clone();
        for (path, new_text) in &updated_files {
            preview.set_overlay(path, new_text.clone())?;
        }
        diagnose(&preview, cache, true)
    } else {
        for (path, new_text) in &updated_files {
            snapshot.set_overlay(path, new_text.clone())?;
        }
        diagnose(snapshot, cache, true)
    };

    Ok(RenameResult {
        old_name,
        new_name: new_name.to_owned(),
        dry_run,
        edits: workspace_edit,
        diffs,
        updated_files,
        flagged_json_references,
        post_rename_error_count: post_diag.error_count,
        post_rename_warning_count: post_diag.warning_count,
    })
}

fn collect_json_flags(file: &str, raw: &str, symbol: &str, out: &mut Vec<FlaggedJsonReference>) {
    let quoted = format!("\"{symbol}\"");
    let slash_suffix = format!("/{symbol}\"");
    for (idx, line) in raw.lines().enumerate() {
        if line.contains(&quoted) || line.contains(&slash_suffix) {
            out.push(FlaggedJsonReference {
                file: file.to_owned(),
                line: idx + 1,
                excerpt: line.trim().to_owned(),
            });
        }
    }
}

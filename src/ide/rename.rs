//! Safe workspace-wide symbol rename with JSON reference flagging and post-rename diagnostics.

use crate::ide::{
    cache::AnalysisCache,
    diagnostics::diagnose,
    snapshot::WorkspaceSnapshot,
    symbols::{
        LocalScopeEntry, ReferenceKind, SymbolDecl, SymbolId, SymbolQuery, WorkspaceIndex,
        build_workspace_index, resolve_symbol_decl_strict, unwrap_alias_decl,
    },
    types::{
        IdeError, IdeSpan, TextEdit, WorkspaceEdit, is_keyword, is_valid_identifier, unified_diff,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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

#[derive(Default)]
struct RenamePlan {
    sites: Vec<(String, IdeSpan)>,
    local_binding_renames: BTreeSet<String>,
    export_name_renames: BTreeSet<String>,
}

/// Performs a safe workspace-wide rename of a symbol (identified by name or position).
///
/// Updates all `.wodget`/`.ifc` declaration, import/re-export, and reference sites
/// (including AST-resolved component opening/closing tags), rejects ambiguous short-name
/// queries, broken import chains, and scope collisions before mutating `snapshot`, flags
/// matching policy / flow-contract JSON references, previews unified diffs, and computes
/// post-rename diagnostic counts.
pub fn rename_symbol(
    snapshot: &mut WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    query: &SymbolQuery,
    new_name: &str,
    dry_run: bool,
) -> Result<RenameResult, IdeError> {
    if !is_valid_identifier(new_name) || is_keyword(new_name) || is_reserved_parser_ident(new_name)
    {
        return Err(IdeError::new(
            "INVALID_RENAME_TARGET",
            format!("`{new_name}` is not a valid Wodget identifier"),
        ));
    }

    let index = build_workspace_index(snapshot, cache);
    let decl = resolve_symbol_decl_strict(snapshot, &index, query)?;
    let old_name = decl.name.clone();

    if old_name == new_name {
        return Err(IdeError::new(
            "RENAME_NOOP",
            format!("symbol is already named `{new_name}`"),
        ));
    }

    // Components (and aliases pointing to components) must begin with an ASCII uppercase letter.
    let underlying = unwrap_alias_decl(&index, decl);
    if underlying.kind == "component" && !new_name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return Err(IdeError::new(
            "INVALID_RENAME_TARGET",
            format!("component name `{new_name}` must start with an uppercase ASCII letter"),
        ));
    }

    let plan = build_rename_plan(&index, decl)?;
    check_rename_collisions(&index, decl, new_name, &plan)?;

    let effective = snapshot.effective_files();
    let mut seen_ranges: BTreeSet<(String, usize, usize)> = BTreeSet::new();
    let mut edits = Vec::new();

    for (file, span) in &plan.sites {
        let Some(content) = effective.get(file) else {
            return Err(IdeError::new(
                "INCOMPLETE_RENAME",
                format!("target file `{file}` is missing from workspace snapshot"),
            ));
        };
        if span.end_byte > content.len()
            || span.start_byte > span.end_byte
            || !content.is_char_boundary(span.start_byte)
            || !content.is_char_boundary(span.end_byte)
        {
            return Err(IdeError::new(
                "INCOMPLETE_RENAME",
                format!(
                    "invalid token span {}..{} in `{file}` for `{old_name}`",
                    span.start_byte, span.end_byte
                ),
            ));
        }
        let slice = &content[span.start_byte..span.end_byte];
        if slice != old_name {
            return Err(IdeError::new(
                "INCOMPLETE_RENAME",
                format!(
                    "expected identifier `{old_name}` at `{file}:{}:{}` but found `{slice}`",
                    span.start_line, span.start_col
                ),
            ));
        }
        if seen_ranges.insert((file.clone(), span.start_byte, span.end_byte)) {
            edits.push(TextEdit {
                file: file.clone(),
                span: *span,
                new_text: new_name.to_owned(),
            });
        }
    }

    if edits.is_empty() {
        return Err(IdeError::new(
            "INCOMPLETE_RENAME",
            format!("no editable occurrences found for `{old_name}`"),
        ));
    }

    edits.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_byte.cmp(&b.span.start_byte))
    });
    let workspace_edit = WorkspaceEdit { edits };
    let updated_files = workspace_edit.apply_to_files(&effective)?;

    // Speculatively re-index the edited workspace BEFORE mutating `snapshot` or
    // returning any `WorkspaceEdit` to guarantee bidirectional capture freedom:
    // neither any untouched reference nor any renamed reference may change its
    // resolved declaration identity.
    let mut preview = snapshot.clone();
    for (path, new_text) in &updated_files {
        preview.set_overlay(path, new_text.clone())?;
    }
    let mut verify_cache = AnalysisCache::new();
    let new_index = build_workspace_index(&preview, &mut verify_cache);
    verify_rename_binding_preservation(&index, &new_index, &workspace_edit, &old_name, new_name)?;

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
        let policy_file = snapshot
            .effective_policy_path()
            .unwrap_or("policy.json")
            .to_owned();
        collect_json_flags(
            &policy_file,
            policy_raw,
            &old_name,
            &mut flagged_json_references,
        );
    }
    if let Some(contract_raw) = snapshot.effective_flow_contract() {
        let contract_file = snapshot
            .effective_flow_contract_path()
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

fn is_reserved_parser_ident(name: &str) -> bool {
    matches!(name, "__proto__" | "prototype" | "constructor" | "then")
}

fn build_rename_plan(index: &WorkspaceIndex, decl: &SymbolDecl) -> Result<RenamePlan, IdeError> {
    let mut plan = RenamePlan::default();

    match decl.kind.as_str() {
        "import_alias" => {
            let edge = index
                .import_edges
                .iter()
                .find(|e| e.alias_id.as_ref() == Some(&decl.id))
                .ok_or_else(|| {
                    IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!("could not locate import binding for alias `{}`", decl.name),
                    )
                })?;
            if let Some(err) = &edge.resolution_error {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!(
                        "cannot rename alias `{}` in `{}`: {err}",
                        decl.name, edge.file
                    ),
                ));
            }
            if edge.resolved_target.is_none() {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!(
                        "cannot rename unresolved import alias `{}` in `{}`",
                        decl.name, edge.file
                    ),
                ));
            }

            plan.sites.push((edge.file.clone(), edge.local_span));
            plan.local_binding_renames.insert(edge.file.clone());

            for r in &index.references {
                if r.file == edge.file && r.via_alias.as_ref() == Some(&decl.id) {
                    plan.sites.push((r.file.clone(), r.span));
                }
            }

            // If this module locally re-exports the alias (`export { B };` or `export { B as Pub };`),
            // update the local side and propagate only when unaliased.
            for exp in index
                .export_edges
                .iter()
                .filter(|e| e.file == edge.file && e.local_name == decl.name)
            {
                if let Some(err) = &exp.resolution_error {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename `{}` across broken export in `{}`: {err}",
                            decl.name, exp.file
                        ),
                    ));
                }
                plan.sites.push((exp.file.clone(), exp.local_span));
                if !exp.aliased {
                    propagate_export_rename(index, &exp.file, &exp.public_name, &mut plan)?;
                }
            }
        }
        "export_alias" => {
            if let Some(edge) = index
                .import_edges
                .iter()
                .find(|e| e.reexport && e.alias_id.as_ref() == Some(&decl.id))
            {
                if let Some(err) = &edge.resolution_error {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename re-export alias `{}` in `{}`: {err}",
                            decl.name, edge.file
                        ),
                    ));
                }
                if edge.resolved_target.is_none() {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename unresolved re-export alias `{}` in `{}`",
                            decl.name, edge.file
                        ),
                    ));
                }
                plan.sites.push((edge.file.clone(), edge.local_span));
                propagate_export_rename(index, &edge.file, &edge.local_name, &mut plan)?;
            } else if let Some(exp) = index
                .export_edges
                .iter()
                .find(|e| e.alias_id.as_ref() == Some(&decl.id))
            {
                if let Some(err) = &exp.resolution_error {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename export alias `{}` in `{}`: {err}",
                            decl.name, exp.file
                        ),
                    ));
                }
                if exp.resolved_target.is_none() {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename unresolved export alias `{}` in `{}`",
                            decl.name, exp.file
                        ),
                    ));
                }
                plan.sites.push((exp.file.clone(), exp.public_span));
                propagate_export_rename(index, &exp.file, &exp.public_name, &mut plan)?;
            } else {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!("could not locate export alias `{}`", decl.name),
                ));
            }
        }
        _ if decl.owner.is_none() => {
            // Top-level declaration in `decl.file`.
            plan.sites.push((decl.file.clone(), decl.span));
            plan.local_binding_renames.insert(decl.file.clone());

            // Refuse if any broken import edge targets this file and symbol name.
            if let Some(broken) = index.import_edges.iter().find(|e| {
                e.target_file.as_deref() == Some(decl.file.as_str())
                    && e.imported_name == decl.name
                    && e.resolution_error.is_some()
            }) {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!(
                        "cannot rename `{}` while `{}` has a broken import: {}",
                        decl.name,
                        broken.file,
                        broken
                            .resolution_error
                            .as_deref()
                            .unwrap_or("broken import")
                    ),
                ));
            }

            // Include all direct (non-aliased) references to this declaration in `decl.file`.
            for r in &index.references {
                if r.file == decl.file
                    && r.target.as_ref() == Some(&decl.id)
                    && r.via_alias.is_none()
                    && r.symbol == decl.name
                {
                    plan.sites.push((r.file.clone(), r.span));
                }
            }

            // Check exports from `decl.file` and propagate across unaliased export/import chains.
            for exp in index
                .export_edges
                .iter()
                .filter(|e| e.file == decl.file && e.local_name == decl.name)
            {
                if let Some(err) = &exp.resolution_error {
                    return Err(IdeError::new(
                        "UNRESOLVED_IMPORT",
                        format!(
                            "cannot rename `{}` across broken export in `{}`: {err}",
                            decl.name, exp.file
                        ),
                    ));
                }
                if !exp.inline {
                    plan.sites.push((exp.file.clone(), exp.local_span));
                }
                if !exp.aliased {
                    propagate_export_rename(index, &exp.file, &exp.public_name, &mut plan)?;
                }
            }
        }
        _ => {
            // Member declaration (record/store field, union variant, actor/component member)
            // or lexically-scoped local/parameter binding.
            plan.sites.push((decl.file.clone(), decl.span));
            for r in &index.references {
                if r.target.as_ref() == Some(&decl.id) {
                    plan.sites.push((r.file.clone(), r.span));
                }
            }
        }
    }

    Ok(plan)
}

fn propagate_export_rename(
    index: &WorkspaceIndex,
    start_file: &str,
    start_export_name: &str,
    plan: &mut RenamePlan,
) -> Result<(), IdeError> {
    let mut queue: VecDeque<(String, String)> = VecDeque::new();
    let mut visited: BTreeSet<(String, String)> = BTreeSet::new();
    queue.push_back((start_file.to_owned(), start_export_name.to_owned()));

    while let Some((src_file, exp_name)) = queue.pop_front() {
        if !visited.insert((src_file.clone(), exp_name.clone())) {
            continue;
        }
        plan.export_name_renames.insert(src_file.clone());

        for edge in index.import_edges.iter().filter(|e| {
            e.target_file.as_deref() == Some(src_file.as_str()) && e.imported_name == exp_name
        }) {
            if let Some(err) = &edge.resolution_error {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!(
                        "cannot propagate rename of `{exp_name}` into `{}`: {err}",
                        edge.file
                    ),
                ));
            }
            let Some(target_id) = &edge.resolved_target else {
                return Err(IdeError::new(
                    "UNRESOLVED_IMPORT",
                    format!(
                        "unresolved import of `{exp_name}` from `{src_file}` in `{}`",
                        edge.file
                    ),
                ));
            };

            // Always update the imported name on the left of any `as` (or the sole unaliased name).
            plan.sites.push((edge.file.clone(), edge.imported_span));

            if edge.aliased {
                // `import { Old as Alias }` or `export { Old as Alias } from "..."`:
                // only `Old` changes; `Alias` and its local/downstream uses remain untouched.
                continue;
            }

            if edge.reexport {
                // `export { Old } from "..."`: continue propagating downstream.
                queue.push_back((edge.file.clone(), edge.local_name.clone()));
            } else {
                // Unaliased `import { Old } from "..."`: update local uses bound via `edge.local_name`.
                plan.local_binding_renames.insert(edge.file.clone());
                for r in &index.references {
                    if r.file == edge.file
                        && r.target.as_ref() == Some(target_id)
                        && r.via_alias.is_none()
                        && r.symbol == edge.local_name
                    {
                        plan.sites.push((r.file.clone(), r.span));
                    }
                }
                // If `edge.file` locally exports the imported binding (`export { Old };` or `export { Old as Pub };`):
                for local_exp in index
                    .export_edges
                    .iter()
                    .filter(|e| e.file == edge.file && e.local_name == edge.local_name)
                {
                    if let Some(err) = &local_exp.resolution_error {
                        return Err(IdeError::new(
                            "UNRESOLVED_IMPORT",
                            format!(
                                "cannot propagate rename across broken export in `{}`: {err}",
                                local_exp.file
                            ),
                        ));
                    }
                    plan.sites
                        .push((local_exp.file.clone(), local_exp.local_span));
                    if !local_exp.aliased {
                        queue.push_back((local_exp.file.clone(), local_exp.public_name.clone()));
                    }
                }
            }
        }
    }

    Ok(())
}

fn check_rename_collisions(
    index: &WorkspaceIndex,
    decl: &SymbolDecl,
    new_name: &str,
    plan: &RenamePlan,
) -> Result<(), IdeError> {
    // 1. Module-level local binding collisions in every affected module.
    for file in &plan.local_binding_renames {
        if let Some(bindings) = index.module_bindings.get(file)
            && let Some(existing) = bindings.get(new_name)
            && existing.target.as_ref() != Some(&decl.id)
            && existing.via_alias.as_ref() != Some(&decl.id)
        {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!("a binding named `{new_name}` already exists in `{file}`"),
            ));
        }
        if index
            .symbols
            .iter()
            .any(|s| s.file == *file && s.owner.is_none() && s.name == new_name && s.id != decl.id)
        {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!("a top-level declaration named `{new_name}` already exists in `{file}`"),
            ));
        }
    }

    // 2. Module-level export name collisions in every re-exporting/exporting module.
    for file in &plan.export_name_renames {
        if let Some(exports) = index.module_exports.get(file)
            && exports.contains_key(new_name)
        {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!("an export named `{new_name}` already exists in `{file}`"),
            ));
        }
    }

    // 3. Scoped local / parameter binding collisions and bidirectional capture checks.
    if matches!(decl.kind.as_str(), "param" | "local") {
        let my_scope = index.local_scopes.iter().find(|s| s.decl_id == decl.id);
        if let Some(scope) = my_scope {
            let collides = index.local_scopes.iter().any(|other| {
                other.file == scope.file
                    && other.scope_group == scope.scope_group
                    && other.decl_id != scope.decl_id
                    && other.name == new_name
                    && ranges_overlap(
                        scope.scope_start,
                        scope.scope_end,
                        other.scope_start,
                        other.scope_end,
                    )
            });
            if collides {
                return Err(IdeError::new(
                    "RENAME_COLLISION",
                    format!("a local binding named `{new_name}` already exists in this scope"),
                ));
            }
            // Direction 2: renaming this local/param/lambda/loop/match binding to `new_name`
            // must not capture any untouched outer read of `new_name` inside its lexical lifetime.
            check_capture_of_outer_reads(index, decl, scope, new_name)?;
        }
        // Direction 1: renaming this outer local/param to `new_name` must not cause its
        // references to be captured by an inner local binding already named `new_name`.
        check_capture_by_inner_local(index, &decl.id, my_scope, new_name, &plan.sites)?;
        return Ok(());
    }

    // 4. Member collisions within the owning record / store / union / actor / component.
    if let Some(owner) = &decl.owner {
        let sibling_collides = index.symbols.iter().any(|s| {
            s.file == decl.file
                && s.owner.as_deref() == Some(owner.as_str())
                && s.id != decl.id
                && s.name == new_name
                && same_member_namespace(&decl.kind, &s.kind)
        });
        if sibling_collides {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!("a member named `{new_name}` already exists in `{owner}`"),
            ));
        }

        // For actor members, also check `reads`/`uses` and capture by existing action locals/params.
        if matches!(
            decl.kind.as_str(),
            "state" | "derived" | "action" | "resource"
        ) {
            if let Some(actor) = index
                .actors
                .iter()
                .find(|a| a.file == decl.file && a.name == *owner)
                && (actor.reads.iter().any(|r| r == new_name)
                    || actor.uses.iter().any(|u| u == new_name))
            {
                return Err(IdeError::new(
                    "RENAME_COLLISION",
                    format!(
                        "`{new_name}` collides with a store or capability used by actor `{owner}`"
                    ),
                ));
            }
            check_capture_by_inner_local(index, &decl.id, None, new_name, &plan.sites)?;
        } else if decl.kind == "prop" {
            check_capture_by_inner_local(index, &decl.id, None, new_name, &plan.sites)?;
        }
    } else {
        // Top-level value bindings (e.g., stores, assets, import aliases) can also be
        // captured by inner local scopes when renamed.
        check_capture_by_inner_local(index, &decl.id, None, new_name, &plan.sites)?;
    }

    Ok(())
}

fn same_member_namespace(a: &str, b: &str) -> bool {
    match (a, b) {
        ("event", "event") | ("slot", "slot") => true,
        ("event", _) | (_, "event") | ("slot", _) | (_, "slot") => false,
        _ => true,
    }
}

fn ranges_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    a_start < b_end && b_start < a_end
}

fn check_capture_by_inner_local(
    index: &WorkspaceIndex,
    decl_id: &SymbolId,
    decl_scope: Option<&LocalScopeEntry>,
    new_name: &str,
    sites: &[(String, IdeSpan)],
) -> Result<(), IdeError> {
    for (file, span) in sites {
        // Check whether any lexical value read site would be captured by an inner local named `new_name`.
        let is_lexical_read = index.lexical_value_reads.iter().any(|r| {
            r.file == *file
                && r.start_byte == span.start_byte
                && r.end_byte == span.end_byte
                && r.target.as_ref() == Some(decl_id)
        });
        if !is_lexical_read {
            continue;
        }
        let captured = index.local_scopes.iter().any(|scope| {
            if scope.file != *file
                || scope.decl_id == *decl_id
                || scope.name != new_name
                || span.start_byte < scope.scope_start
                || span.end_byte > scope.scope_end
            {
                return false;
            }
            if let Some(outer) = decl_scope {
                // Only an inner scope (not strictly enclosing `outer`) can capture `outer`'s reads.
                outer.scope_start <= scope.scope_start && scope.scope_end <= outer.scope_end
            } else {
                true
            }
        });
        if captured {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!(
                    "renaming to `{new_name}` would be shadowed by an existing local binding in `{file}`"
                ),
            ));
        }
    }
    Ok(())
}

fn check_capture_of_outer_reads(
    index: &WorkspaceIndex,
    decl: &SymbolDecl,
    scope: &LocalScopeEntry,
    new_name: &str,
) -> Result<(), IdeError> {
    for read in &index.lexical_value_reads {
        if read.file != scope.file
            || read.name != new_name
            || read.start_byte < scope.scope_start
            || read.end_byte > scope.scope_end
            || read.target.as_ref() == Some(&scope.decl_id)
        {
            continue;
        }
        // If an even-more-inner local binding strictly inside `scope` already binds
        // `new_name` and encloses `read`, `read` stays bound to that inner local.
        let shadowed_by_inner = index.local_scopes.iter().any(|inner| {
            inner.file == scope.file
                && inner.decl_id != scope.decl_id
                && inner.name == new_name
                && scope.scope_start <= inner.scope_start
                && inner.scope_end <= scope.scope_end
                && (inner.scope_start > scope.scope_start || inner.scope_end < scope.scope_end)
                && inner.scope_start <= read.start_byte
                && read.end_byte <= inner.scope_end
        });
        if !shadowed_by_inner {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!(
                    "renaming `{}` to `{new_name}` would capture an existing read of `{new_name}` in `{}`",
                    decl.name, scope.file
                ),
            ));
        }
    }
    Ok(())
}

fn verify_rename_binding_preservation(
    old_index: &WorkspaceIndex,
    new_index: &WorkspaceIndex,
    workspace_edit: &WorkspaceEdit,
    old_name: &str,
    new_name: &str,
) -> Result<(), IdeError> {
    let mut edits_by_file: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for edit in &workspace_edit.edits {
        edits_by_file
            .entry(edit.file.as_str())
            .or_default()
            .push((edit.span.start_byte, edit.span.end_byte));
    }

    let delta = new_name.len() as isize - old_name.len() as isize;
    let project_span = |file: &str, start: usize, end: usize| -> (usize, usize) {
        let Some(file_edits) = edits_by_file.get(file) else {
            return (start, end);
        };
        let before = file_edits.partition_point(|&(_, e)| e <= start);
        let shift = before as isize * delta;
        let new_start = (start as isize + shift) as usize;
        if file_edits
            .get(before)
            .is_some_and(|&(es, ee)| es == start && ee == end)
        {
            (new_start, new_start + new_name.len())
        } else {
            (new_start, (end as isize + shift) as usize)
        }
    };

    type DeclKey = (String, String, usize, usize);
    let decl_key = |id: &SymbolId| -> DeclKey {
        (id.file.clone(), id.kind.clone(), id.start_byte, id.end_byte)
    };
    let project_decl_key = |id: &SymbolId| -> DeclKey {
        let (ns, ne) = project_span(&id.file, id.start_byte, id.end_byte);
        (id.file.clone(), id.kind.clone(), ns, ne)
    };

    type RefKey = (String, usize, usize, ReferenceKind);
    let mut new_ref_targets: BTreeMap<RefKey, BTreeSet<Option<DeclKey>>> = BTreeMap::new();
    for r in &new_index.references {
        new_ref_targets
            .entry((r.file.clone(), r.span.start_byte, r.span.end_byte, r.kind))
            .or_default()
            .insert(r.target.as_ref().map(decl_key));
    }

    let mut expected_ref_targets: BTreeMap<RefKey, BTreeSet<Option<DeclKey>>> = BTreeMap::new();
    for r in &old_index.references {
        let (ns, ne) = project_span(&r.file, r.span.start_byte, r.span.end_byte);
        expected_ref_targets
            .entry((r.file.clone(), ns, ne, r.kind))
            .or_default()
            .insert(r.target.as_ref().map(project_decl_key));
    }

    for (ref_key, expected_targets) in &expected_ref_targets {
        if new_ref_targets.get(ref_key) != Some(expected_targets) {
            return Err(IdeError::new(
                "RENAME_COLLISION",
                format!(
                    "renaming `{old_name}` to `{new_name}` would change reference resolution in `{}`",
                    ref_key.0
                ),
            ));
        }
    }

    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::source::SourceFile;

    fn line_col_of(source: &str, needle: &str) -> (usize, usize) {
        let idx = source
            .find(needle)
            .unwrap_or_else(|| panic!("needle `{needle}` not found"));
        let sf = SourceFile::new("test.wodget".into(), source);
        sf.position(idx).expect("valid offset")
    }

    #[test]
    fn renames_imported_and_reexported_component_open_and_close_tags_without_touching_comments_strings_or_unrelated_files()
     {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "ui/badge.wodget",
            r#"module {
  export component Badge {
    prop text: text;
    view { <span>{text}</span> }
  }
}
"#,
        )
        .unwrap();
        snap.set_file(
            "ui/index.wodget",
            r#"module {
  export { Badge } from "./badge.wodget";
}
"#,
        )
        .unwrap();
        let app_src = r#"app "Multi" {
  import { Badge } from "./ui/index.wodget";
  layout workspace;
  style {
    /* </Badge> CSS block comment must remain untouched */
    .chip { color: #112233; }
  }
  actor main {
    state literal_tag: text = "</Badge>";
    // </Badge> line comment must remain untouched
    view {
      <section>
        <Badge text={literal_tag}></Badge>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        let unrelated_src = r#"module {
  export component Other {
    prop label: text;
    // </Badge> in unrelated module
    view { <span>{label}</span> }
  }
}
"#;
        snap.set_file("ui/unrelated.wodget", unrelated_src).unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        snap.set_entry("app.wodget").unwrap();

        let mut cache = AnalysisCache::new();
        let res = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Badge".into(),
            },
            "StatusChip",
            false,
        )
        .expect("rename Badge -> StatusChip");

        assert_eq!(
            res.post_rename_error_count, 0,
            "updated: {:#?}",
            res.updated_files
        );
        assert!(res.updated_files["ui/badge.wodget"].contains("export component StatusChip {"));
        assert!(
            res.updated_files["ui/index.wodget"]
                .contains("export { StatusChip } from \"./badge.wodget\";")
        );
        let updated_app = &res.updated_files["app.wodget"];
        assert!(updated_app.contains("import { StatusChip } from \"./ui/index.wodget\";"));
        assert!(updated_app.contains("<StatusChip text={literal_tag}></StatusChip>"));
        // Comments and string literals stay byte-identical!
        assert!(updated_app.contains("/* </Badge> CSS block comment must remain untouched */"));
        assert!(updated_app.contains("state literal_tag: text = \"</Badge>\";"));
        assert!(updated_app.contains("// </Badge> line comment must remain untouched"));
        // Unrelated module is not touched at all!
        assert!(!res.updated_files.contains_key("ui/unrelated.wodget"));
        assert_eq!(
            snap.effective_file("ui/unrelated.wodget"),
            Some(unrelated_src)
        );
    }

    #[test]
    fn rename_respects_import_and_reexport_aliases_cleanly() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "ui/badge.wodget",
            r#"module {
  export component Badge {
    prop text: text;
    view { <span>{text}</span> }
  }
}
"#,
        )
        .unwrap();
        let barrel_src = r#"module {
  export { Badge as Pill } from "./badge.wodget";
}
"#;
        snap.set_file("ui/barrel.wodget", barrel_src).unwrap();
        let app_src = r#"app "Aliases" {
  import { Badge as LocalBadge } from "./ui/badge.wodget";
  import { Pill } from "./ui/barrel.wodget";
  layout workspace;
  actor main {
    state msg: text = "hi";
    view {
      <section>
        <LocalBadge text={msg}></LocalBadge>
        <Pill text={msg}></Pill>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        snap.set_entry("app.wodget").unwrap();

        let mut cache = AnalysisCache::new();

        // 1. Renaming original `Badge` updates:
        //    - `ui/badge.wodget`: `export component Tag`
        //    - `ui/barrel.wodget`: `export { Tag as Pill }` (preserves `Pill`!)
        //    - `app.wodget`: `import { Tag as LocalBadge }` (preserves `LocalBadge` and `<LocalBadge>` and `<Pill>`!)
        let res1 = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Badge".into(),
            },
            "Tag",
            true,
        )
        .expect("rename original Badge");
        assert_eq!(res1.post_rename_error_count, 0);
        assert!(res1.updated_files["ui/badge.wodget"].contains("export component Tag {"));
        assert!(
            res1.updated_files["ui/barrel.wodget"]
                .contains("export { Tag as Pill } from \"./badge.wodget\";")
        );
        let app1 = &res1.updated_files["app.wodget"];
        assert!(app1.contains("import { Tag as LocalBadge } from \"./ui/badge.wodget\";"));
        assert!(app1.contains("<LocalBadge text={msg}></LocalBadge>"));
        assert!(app1.contains("<Pill text={msg}></Pill>"));

        // 2. Renaming the local import alias `LocalBadge` updates ONLY `LocalBadge` and `<LocalBadge>`/`</LocalBadge>`.
        let (l, c) = line_col_of(app_src, "<LocalBadge");
        let res2 = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: l,
                column: c + 1,
            },
            "MyBadge",
            true,
        )
        .expect("rename alias LocalBadge");
        assert_eq!(res2.post_rename_error_count, 0);
        assert!(!res2.updated_files.contains_key("ui/badge.wodget"));
        assert!(!res2.updated_files.contains_key("ui/barrel.wodget"));
        let app2 = &res2.updated_files["app.wodget"];
        assert!(app2.contains("import { Badge as MyBadge } from \"./ui/badge.wodget\";"));
        assert!(app2.contains("<MyBadge text={msg}></MyBadge>"));
        assert!(app2.contains("<Pill text={msg}></Pill>"));

        // 3. Renaming re-export alias `Pill` updates `ui/barrel.wodget` AND `app.wodget`, leaving `ui/badge.wodget` untouched!
        let (pl, pc) = line_col_of(barrel_src, "as Pill");
        let res3 = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "ui/barrel.wodget".into(),
                line: pl,
                column: pc + 3,
            },
            "Chip",
            true,
        )
        .expect("rename re-export alias Pill");
        assert_eq!(res3.post_rename_error_count, 0);
        assert!(!res3.updated_files.contains_key("ui/badge.wodget"));
        assert!(
            res3.updated_files["ui/barrel.wodget"]
                .contains("export { Badge as Chip } from \"./badge.wodget\";")
        );
        let app3 = &res3.updated_files["app.wodget"];
        assert!(app3.contains("import { Chip } from \"./ui/barrel.wodget\";"));
        assert!(app3.contains("<Chip text={msg}></Chip>"));
    }

    #[test]
    fn refuses_broken_import_chains_ambiguous_short_names_and_collisions_without_mutating_snapshot()
    {
        // 1. Broken import refusal.
        let broken_app = r#"app "Broken" {
  import { Ghost } from "./missing.wodget";
  layout workspace;
  actor main {
    view { <section><Ghost>hi</Ghost></section> }
  }
}
"#;
        let mut broken_snap = WorkspaceSnapshot::new();
        broken_snap.set_file("app.wodget", broken_app).unwrap();
        broken_snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();
        let (gl, gc) = line_col_of(broken_app, "Ghost }");
        let err = rename_symbol(
            &mut broken_snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: gl,
                column: gc,
            },
            "Phantom",
            false,
        )
        .unwrap_err();
        assert_eq!(err.code, "UNRESOLVED_IMPORT");
        assert_eq!(broken_snap.effective_file("app.wodget"), Some(broken_app));

        // 2. Ambiguous short-name refusal + collision refusal.
        let multi_src = r#"app "Disambig" {
  layout workspace;
  record RecordA {
    title: text;
    existing: text;
  }
  record RecordB {
    title: text;
  }
  data store_a {
    title: text = "sa";
  }
  capability write_a writes store_a.title;
  actor actor_a {
    reads store_a;
    uses write_a;
    state title: text = "a";
    state item_a: RecordA = { title: "x", existing: "e" };
    state item_b: RecordB = { title: "y" };
    action run(input: text) {
      set item_a = RecordA { title: item_a.title, existing: item_a.existing };
      set item_b = RecordB { title: item_b.title };
      set title = input;
      invoke write_a(store_a.title);
    }
    view {
      <section>
        <p>{item_a.title}</p>
        <p>{item_b.title}</p>
        <p>{store_a.title}</p>
        <p>{title}</p>
      </section>
    }
  }
  actor actor_b {
    state out: text = "";
    action echo(title: text) {
      set out = title;
    }
    view {
      <p>{out}</p>
    }
  }
}
"#;
        let multi_policy = r#"{
  "schema_version": 3,
  "data": { "store_a": { "fields": { "title": "text" } } },
  "capabilities": { "write_a": { "store": "store_a", "field": "title" } },
  "actors": {
    "actor_a": { "reads": ["store_a"], "uses": ["write_a"] },
    "actor_b": { "reads": [], "uses": [] }
  }
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", multi_src).unwrap();
        snap.set_policy(Some("policy.json"), multi_policy).unwrap();
        snap.set_entry("app.wodget").unwrap();

        // Ambiguous short name `title` rejected before edits.
        let ambig = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "title".into(),
            },
            "heading",
            false,
        )
        .unwrap_err();
        assert_eq!(ambig.code, "AMBIGUOUS_SYMBOL");
        assert_eq!(snap.effective_file("app.wodget"), Some(multi_src));

        // Sibling collision (`RecordA.title` -> `existing`) rejected before edits.
        let coll = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "RecordA.title".into(),
            },
            "existing",
            false,
        )
        .unwrap_err();
        assert_eq!(coll.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(multi_src));

        // Qualified rename of `RecordA.title` -> `heading` updates ONLY RecordA.title (including state initializer!),
        // leaving RecordB.title, store_a.title, actor_a.title, and actor_b's action param `title` untouched!
        let ok = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "RecordA.title".into(),
            },
            "heading",
            true,
        )
        .expect("qualified RecordA.title rename");
        assert_eq!(ok.post_rename_error_count, 0);
        let updated = &ok.updated_files["app.wodget"];
        assert!(updated.contains("record RecordA {\n    heading: text;"));
        assert!(updated.contains("state item_a: RecordA = { heading: \"x\", existing: \"e\" };"));
        assert!(updated.contains("RecordA { heading: item_a.heading, existing: item_a.existing }"));
        assert!(updated.contains("<p>{item_a.heading}</p>"));
        // Unrelated `title` symbols stay intact:
        assert!(updated.contains("record RecordB {\n    title: text;"));
        assert!(updated.contains("state item_b: RecordB = { title: \"y\" };"));
        assert!(updated.contains("RecordB { title: item_b.title }"));
        assert!(updated.contains("data store_a {\n    title: text = \"sa\";"));
        assert!(updated.contains("capability write_a writes store_a.title;"));
        assert!(updated.contains("state title: text = \"a\";"));
        assert!(updated.contains("action echo(title: text)"));
        assert!(updated.contains("<p>{item_b.title}</p>"));
        assert!(updated.contains("<p>{store_a.title}</p>"));
        assert!(updated.contains("<p>{title}</p>"));

        // Qualified rename of `store_a.title` -> `headline` updates store decl, capability target, and store reads ONLY!
        let ok_store = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "store_a.title".into(),
            },
            "headline",
            true,
        )
        .expect("qualified store_a.title rename");
        let updated_store = &ok_store.updated_files["app.wodget"];
        assert!(updated_store.contains("data store_a {\n    headline: text = \"sa\";"));
        assert!(updated_store.contains("capability write_a writes store_a.headline;"));
        assert!(updated_store.contains("invoke write_a(store_a.headline);"));
        assert!(updated_store.contains("<p>{store_a.headline}</p>"));
        assert!(updated_store.contains("<p>{item_a.title}</p>"));
        assert!(updated_store.contains("<p>{title}</p>"));

        // Qualified rename of `actor_a.title` -> `actor_label` does NOT touch shadowed action param `title`!
        let shadow_src = r#"app "ShadowActor" {
  layout workspace;
  actor actor_a {
    state title: text = "a";
    action run(title: text) {
      set title = title;
    }
    view {
      <p>{title}</p>
    }
  }
}
"#;
        let mut shadow_snap = WorkspaceSnapshot::new();
        shadow_snap.set_file("app.wodget", shadow_src).unwrap();
        shadow_snap
            .set_policy(
                Some("policy.json"),
                r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"actor_a":{"reads":[],"uses":[]}}}"#,
            )
            .unwrap();
        shadow_snap.set_entry("app.wodget").unwrap();
        let ok_actor = rename_symbol(
            &mut shadow_snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "actor_a.title".into(),
            },
            "actor_label",
            true,
        )
        .expect("qualified actor_a.title rename");
        assert_eq!(ok_actor.post_rename_error_count, 0);
        let updated_actor = &ok_actor.updated_files["app.wodget"];
        assert!(updated_actor.contains("state actor_label: text = \"a\";"));
        assert!(updated_actor.contains("action run(title: text)"));
        assert!(updated_actor.contains("set actor_label = title;"));
        assert!(updated_actor.contains("<p>{actor_label}</p>"));
    }

    #[test]
    fn refuses_cross_module_import_collision_before_editing() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "ui/badge.wodget",
            r#"module {
  export component Badge {
    view { <span>ok</span> }
  }
}
"#,
        )
        .unwrap();
        let app_src = r#"app "Collide" {
  import { Badge } from "./ui/badge.wodget";
  layout workspace;
  component Chip {
    view { <span>existing</span> }
  }
  actor main {
    view {
      <section>
        <Badge>a</Badge>
        <Chip>b</Chip>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        snap.set_entry("app.wodget").unwrap();

        let mut cache = AnalysisCache::new();
        let err = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Badge".into(),
            },
            "Chip",
            false,
        )
        .unwrap_err();
        assert_eq!(err.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(app_src));
    }

    #[test]
    fn renames_local_export_and_multihop_reexport_and_nested_component_tags() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "ui/box.wodget",
            r#"module {
  component Panel {
    slot children;
    view { <div><slot></slot></div> }
  }
  export { Panel };
}
"#,
        )
        .unwrap();
        snap.set_file(
            "ui/mid.wodget",
            r#"module {
  export { Panel } from "./box.wodget";
}
"#,
        )
        .unwrap();
        snap.set_file(
            "ui/index.wodget",
            r#"module {
  export { Panel } from "./mid.wodget";
}
"#,
        )
        .unwrap();
        let app_src = r#"app "NestedPanel" {
  import { Panel } from "./ui/index.wodget";
  layout workspace;
  actor main {
    view {
      <section>
        <Panel><Panel><span>nested</span></Panel></Panel>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        snap.set_entry("app.wodget").unwrap();

        let mut cache = AnalysisCache::new();
        let res = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Panel".into(),
            },
            "Card",
            true,
        )
        .expect("rename Panel -> Card");
        assert_eq!(
            res.post_rename_error_count, 0,
            "updated: {:#?}",
            res.updated_files
        );
        assert!(res.updated_files["ui/box.wodget"].contains("component Card {"));
        assert!(res.updated_files["ui/box.wodget"].contains("export { Card };"));
        assert!(
            res.updated_files["ui/mid.wodget"].contains("export { Card } from \"./box.wodget\";")
        );
        assert!(
            res.updated_files["ui/index.wodget"].contains("export { Card } from \"./mid.wodget\";")
        );
        assert!(
            res.updated_files["app.wodget"]
                .contains("<Card><Card><span>nested</span></Card></Card>")
        );
    }

    #[test]
    fn renames_shadowed_local_param_independently_and_rejects_capture_collision() {
        let src = r#"app "ShadowRename" {
  layout workspace;
  actor demo {
    state count: number = 0;
    action add(step: number) {
      set count = count + step;
    }
    action shadow(count: number) {
      set count = count + 1;
    }
    view {
      <p>{count}</p>
    }
  }
}
"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"demo":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        // 1. Renaming shadowed param `count` inside `action shadow` -> `delta` leaves state `count` untouched!
        let (pl, pc) = line_col_of(src, "shadow(count:");
        let param_res = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: pl,
                column: pc + "shadow(".len(),
            },
            "delta",
            true,
        )
        .expect("rename shadowed param count -> delta");
        assert_eq!(param_res.post_rename_error_count, 0);
        let updated = &param_res.updated_files["app.wodget"];
        assert!(updated.contains("state count: number = 0;"));
        assert!(updated.contains("action shadow(delta: number)"));
        assert!(updated.contains("set count = delta + 1;"));
        assert!(updated.contains("<p>{count}</p>"));

        // 2. Renaming actor state `demo.count` -> `step` is REJECTED because `count` is read inside `action add(step: number)` and would be captured by param `step`!
        let capture_err = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "demo.count".into(),
            },
            "step",
            false,
        )
        .unwrap_err();
        assert_eq!(capture_err.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(src));
    }

    #[test]
    fn refuses_unexported_symbol_import_and_cross_module_record_field_rename_works() {
        // 1. Target module exists but does NOT export `PrivateComp`.
        let mut bad_snap = WorkspaceSnapshot::new();
        bad_snap
            .set_file(
                "ui/priv.wodget",
                r#"module {
  component PrivateComp {
    view { <span>hi</span> }
  }
}
"#,
            )
            .unwrap();
        let bad_app = r#"app "BadImport" {
  import { PrivateComp } from "./ui/priv.wodget";
  layout workspace;
  actor main {
    view { <section><PrivateComp></PrivateComp></section> }
  }
}
"#;
        bad_snap.set_file("app.wodget", bad_app).unwrap();
        bad_snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();
        let (l, c) = line_col_of(bad_app, "PrivateComp }");
        let err = rename_symbol(
            &mut bad_snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: l,
                column: c,
            },
            "PublicComp",
            false,
        )
        .unwrap_err();
        assert_eq!(err.code, "UNRESOLVED_IMPORT");
        assert_eq!(bad_snap.effective_file("app.wodget"), Some(bad_app));

        // 2. Cross-module record field rename works cleanly through an import alias!
        let mut ok_snap = WorkspaceSnapshot::new();
        ok_snap
            .set_file(
                "types/item.wodget",
                r#"module {
  export record Item {
    title: text;
  }
}
"#,
            )
            .unwrap();
        ok_snap
            .set_file(
                "app.wodget",
                r#"app "CrossRec" {
  import { Item as Entry } from "./types/item.wodget";
  layout workspace;
  actor main {
    state current: Entry = { title: "init" };
    action update_item() {
      set current = Entry { title: current.title };
    }
    view {
      <p>{current.title}</p>
    }
  }
}
"#,
            )
            .unwrap();
        ok_snap
            .set_policy(
                Some("policy.json"),
                r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
            )
            .unwrap();
        ok_snap.set_entry("app.wodget").unwrap();

        let res = rename_symbol(
            &mut ok_snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Item.title".into(),
            },
            "label",
            true,
        )
        .expect("rename cross-module Item.title -> label");
        assert_eq!(
            res.post_rename_error_count, 0,
            "updated: {:#?}",
            res.updated_files
        );
        assert!(res.updated_files["types/item.wodget"].contains("label: text;"));
        assert!(
            res.updated_files["app.wodget"].contains("state current: Entry = { label: \"init\" };")
        );
        assert!(res.updated_files["app.wodget"].contains("Entry { label: current.label }"));
        assert!(res.updated_files["app.wodget"].contains("<p>{current.label}</p>"));
    }

    #[test]
    fn rejects_param_rename_capturing_outer_state_read_without_mutating_snapshot() {
        use crate::ide::symbols::goto_definition;

        let src = r#"app "CaptureReverse" {
  layout workspace;
  actor demo {
    state count: number = 0;
    action add(step: number) {
      set count = count + step;
    }
    view {
      <p>{count}</p>
    }
  }
}
"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"demo":{"reads":[],"uses":[]}}}"#,
        )
        .unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        let (step_l, step_c) = line_col_of(src, "add(step:");
        let step_query = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: step_l,
            column: step_c + "add(".len(),
        };
        let (rhs_l, rhs_c) = line_col_of(src, "= count + step;");
        let rhs_count_col = rhs_c + "= ".len();
        let rhs_step_col = rhs_c + "= count + ".len();

        let before_count_def =
            goto_definition(&snap, &mut cache, "app.wodget", rhs_l, rhs_count_col);
        let before_step_def = goto_definition(&snap, &mut cache, "app.wodget", rhs_l, rhs_step_col);
        assert_eq!(before_count_def.len(), 1);
        assert_eq!(before_step_def.len(), 1);
        assert_ne!(before_count_def[0].span, before_step_def[0].span);

        // Direction 2 (param -> state): dry_run = true MUST reject with RENAME_COLLISION.
        let err_dry = rename_symbol(&mut snap, &mut cache, &step_query, "count", true).unwrap_err();
        assert_eq!(err_dry.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(src));

        // Direction 2 (param -> state): dry_run = false MUST reject with RENAME_COLLISION and leave snapshot untouched.
        let err_apply =
            rename_symbol(&mut snap, &mut cache, &step_query, "count", false).unwrap_err();
        assert_eq!(err_apply.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(src));

        // Subsequent goto_definition on both `count` and `step` remains unchanged.
        assert_eq!(
            goto_definition(&snap, &mut cache, "app.wodget", rhs_l, rhs_count_col),
            before_count_def
        );
        assert_eq!(
            goto_definition(&snap, &mut cache, "app.wodget", rhs_l, rhs_step_col),
            before_step_def
        );

        // Direction 1 (state -> param): reverse rename `demo.count` -> `step` is STILL rejected.
        let err_rev = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "demo.count".into(),
            },
            "step",
            false,
        )
        .unwrap_err();
        assert_eq!(err_rev.code, "RENAME_COLLISION");
        assert_eq!(snap.effective_file("app.wodget"), Some(src));
    }

    #[test]
    fn rejects_nested_let_lambda_loop_each_and_match_bindings_capturing_outer_reads() {
        let src = r#"app "CaptureAllForms" {
  layout workspace;
  union MaybeNum {
    None;
    Some(number);
  }
  capability compute mutation(number) -> number;
  actor demo {
    uses compute;
    state offset: number = 10;
    state bonus: number = 5;
    state prefix: text = "item:";
    state nums: list<number> = [1, 2, 3];
    state labels: list<text> = ["a", "b"];
    derive maybe_val: MaybeNum = MaybeNum::None;
    state total: number = 0;

    derive mapped: list<number> = map(nums, n => n + offset);
    derive filtered: list<number> = filter(nums, f => f > offset);
    derive folded: number = fold(nums, 0, (acc, elem) => acc + elem + offset);

    action run_let(base: number) {
      let outer_val = await compute(base);
      if (base > 0) {
        let inner_val = await compute(outer_val);
        set total = outer_val + inner_val + offset;
      }
    }

    action run_for() {
      for item in nums limit 10 {
        set total = total + item + bonus;
      }
    }

    action run_match() {
      match(maybe_val) {
        Some(v) => {
          set total = v + bonus;
        }
        None => {
          set total = bonus;
        }
      }
    }

    view {
      <section>
        {#each labels as entry key entry}
          <p>{prefix + entry}</p>
        {/each}
      </section>
    }
  }
}
"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        // 1. Nested `let inner_val` -> `outer_val` (captures outer `let` read) AND -> `offset` (captures outer `state` read).
        let (ll, lc) = line_col_of(src, "let inner_val =");
        let inner_let_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: ll,
            column: lc + "let ".len(),
        };
        let err_let_outer =
            rename_symbol(&mut snap, &mut cache, &inner_let_q, "outer_val", false).unwrap_err();
        assert_eq!(err_let_outer.code, "RENAME_COLLISION");
        let err_let_state =
            rename_symbol(&mut snap, &mut cache, &inner_let_q, "offset", false).unwrap_err();
        assert_eq!(err_let_state.code, "RENAME_COLLISION");

        // 2. `map` lambda param `n` -> `offset` captures outer `state offset`.
        let (ml, mc) = line_col_of(src, "n => n + offset");
        let map_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: ml,
            column: mc,
        };
        let err_map = rename_symbol(&mut snap, &mut cache, &map_q, "offset", false).unwrap_err();
        assert_eq!(err_map.code, "RENAME_COLLISION");

        // 3. `filter` lambda param `f` -> `offset` captures outer `state offset`.
        let (fl, fc) = line_col_of(src, "f => f > offset");
        let filter_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: fl,
            column: fc,
        };
        let err_filter =
            rename_symbol(&mut snap, &mut cache, &filter_q, "offset", false).unwrap_err();
        assert_eq!(err_filter.code, "RENAME_COLLISION");

        // 4. `fold` lambda params `acc` -> `offset` and `elem` -> `offset` capture outer `state offset`.
        let (fdl, fdc) = line_col_of(src, "(acc, elem) =>");
        let fold_acc_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: fdl,
            column: fdc + 1,
        };
        let fold_elem_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: fdl,
            column: fdc + "(acc, ".len(),
        };
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &fold_acc_q, "offset", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &fold_elem_q, "offset", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );

        // 5. `for` loop binding `item` -> `bonus` (and -> `total`) captures outer state read.
        let (for_l, for_c) = line_col_of(src, "for item in");
        let for_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: for_l,
            column: for_c + "for ".len(),
        };
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &for_q, "bonus", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &for_q, "total", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );

        // 6. `match` arm binding `v` -> `bonus` captures outer state read.
        let (mat_l, mat_c) = line_col_of(src, "Some(v) =>");
        let match_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: mat_l,
            column: mat_c + "Some(".len(),
        };
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &match_q, "bonus", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );

        // 7. `{#each ... as entry}` binding `entry` -> `prefix` captures outer state read.
        let (each_l, each_c) = line_col_of(src, "as entry key");
        let each_q = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: each_l,
            column: each_c + "as ".len(),
        };
        assert_eq!(
            rename_symbol(&mut snap, &mut cache, &each_q, "prefix", false)
                .unwrap_err()
                .code,
            "RENAME_COLLISION"
        );

        // Snapshot was never mutated by any rejected rename.
        assert_eq!(snap.effective_file("app.wodget"), Some(src));
    }

    #[test]
    fn allows_disjoint_scope_reuse_safe_param_rename_and_renaming_away_from_shadowing() {
        use crate::ide::symbols::goto_definition;

        let src = r#"app "SafeRenames" {
  layout workspace;
  record Item {
    label: text;
  }
  union Choice {
    Left(number);
    Right(number);
  }
  actor demo {
    state count: number = 0;
    state current: Item = { label: "ok" };
    state nums: list<number> = [1, 2];
    derive choice: Choice = Choice::Left(1);
    state out: text = "";

    action first(x: number) {
      set count = count + x;
    }

    action second(y: number) {
      set count = count + y;
    }

    action use_field(raw: text) {
      set out = current.label + raw;
    }

    action disjoint_branches(flag: bool) {
      if (flag) {
        for a in nums limit 10 {
          set count = count + a;
        }
      } else {
        for b in nums limit 10 {
          set count = count + b;
        }
      }
      match(choice) {
        Left(lv) => {
          set count = count + lv;
        }
        Right(rv) => {
          set count = count + rv;
        }
      }
    }

    view {
      <p>{out}</p>
    }
  }
}
"#;
        let policy = r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"demo":{"reads":[],"uses":[]}}}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_policy(Some("policy.json"), policy).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        // 1. Legal reuse across sibling actions: rename `second`'s `y` -> `x`.
        let (yl, yc) = line_col_of(src, "second(y:");
        let res_sibling = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: yl,
                column: yc + "second(".len(),
            },
            "x",
            false,
        )
        .expect("sibling action param reuse y -> x");
        assert_eq!(res_sibling.post_rename_error_count, 0);
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        assert!(cur.contains("action first(x: number)"));
        assert!(cur.contains("action second(x: number)"));
        // Verify `x` in `second` resolves to `second`'s param, NOT `first`'s param!
        let (s_use_l, s_use_c) = line_col_of(
            &cur,
            "action second(x: number) {\n      set count = count + x;",
        );
        let (s_decl_l, _) = line_col_of(&cur, "action second(x: number)");
        let second_x_defs = goto_definition(
            &snap,
            &mut cache,
            "app.wodget",
            s_use_l + 1,
            "      set count = count + ".len() + 1,
        );
        assert_eq!(second_x_defs.len(), 1);
        assert_eq!(second_x_defs[0].span.start_line, s_decl_l);
        let _ = s_use_c;

        // 2. Legal reuse across disjoint `if`/`else` branches: rename `for b` -> `a`.
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        let (bl, bc) = line_col_of(&cur, "for b in");
        let res_if = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: bl,
                column: bc + "for ".len(),
            },
            "a",
            false,
        )
        .expect("disjoint if/else for binding reuse b -> a");
        assert_eq!(res_if.post_rename_error_count, 0);
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        let (else_l, _) = line_col_of(&cur, "} else {\n        for a in");
        let else_a_defs = goto_definition(
            &snap,
            &mut cache,
            "app.wodget",
            else_l + 2,
            "          set count = count + ".len() + 1,
        );
        assert_eq!(else_a_defs.len(), 1);
        assert_eq!(else_a_defs[0].span.start_line, else_l + 1);

        // 3. Legal reuse across disjoint `match` arms: rename `Right(rv)` -> `lv`.
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        let (rl, rc) = line_col_of(&cur, "Right(rv) =>");
        let res_match = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: rl,
                column: rc + "Right(".len(),
            },
            "lv",
            false,
        )
        .expect("disjoint match arm binding reuse rv -> lv");
        assert_eq!(res_match.post_rename_error_count, 0);
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        let (right_l, _) = line_col_of(&cur, "Right(lv) =>");
        let right_lv_defs = goto_definition(
            &snap,
            &mut cache,
            "app.wodget",
            right_l + 1,
            "          set count = count + ".len() + 1,
        );
        assert_eq!(right_lv_defs.len(), 1);
        assert_eq!(right_lv_defs[0].span.start_line, right_l);

        // 4. Safe parameter rename (including to a name that only appears as a record field `.label`):
        //    renaming `raw` -> `label` must NOT falsely treat `current.label` as a lexical capture!
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        let (raw_l, raw_c) = line_col_of(&cur, "use_field(raw:");
        let res_safe_param = rename_symbol(
            &mut snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: raw_l,
                column: raw_c + "use_field(".len(),
            },
            "label",
            false,
        )
        .expect("safe parameter rename raw -> label");
        assert_eq!(res_safe_param.post_rename_error_count, 0);
        let cur = snap.effective_file("app.wodget").unwrap().to_owned();
        assert!(cur.contains("action use_field(label: text)"));
        assert!(cur.contains("set out = current.label + label;"));
        let (field_decl_l, _) = line_col_of(&cur, "label: text;");
        let (param_decl_l, _) = line_col_of(&cur, "use_field(label: text)");
        let (use_line, use_col) = line_col_of(&cur, "current.label + label;");
        let field_defs = goto_definition(
            &snap,
            &mut cache,
            "app.wodget",
            use_line,
            use_col + "current.".len(),
        );
        let param_defs = goto_definition(
            &snap,
            &mut cache,
            "app.wodget",
            use_line,
            use_col + "current.label + ".len(),
        );
        assert_eq!(field_defs.len(), 1);
        assert_eq!(field_defs[0].span.start_line, field_decl_l);
        assert_eq!(param_defs.len(), 1);
        assert_eq!(param_defs[0].span.start_line, param_decl_l);

        // 5. Renaming away from existing shadowing succeeds and leaves exact read/write targets.
        let shadow_src = r#"app "Unshadow" {
  layout workspace;
  actor demo {
    state count: number = 0;
    action bump(count: number) {
      set count = count + 1;
    }
    view {
      <p>{count}</p>
    }
  }
}
"#;
        let mut shadow_snap = WorkspaceSnapshot::new();
        shadow_snap.set_file("app.wodget", shadow_src).unwrap();
        shadow_snap.set_policy(Some("policy.json"), policy).unwrap();
        shadow_snap.set_entry("app.wodget").unwrap();

        let (p_l, p_c) = line_col_of(shadow_src, "bump(count:");
        let res_unshadow = rename_symbol(
            &mut shadow_snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: p_l,
                column: p_c + "bump(".len(),
            },
            "delta",
            false,
        )
        .expect("rename shadowed param count -> delta");
        assert_eq!(res_unshadow.post_rename_error_count, 0);
        let updated = shadow_snap.effective_file("app.wodget").unwrap();
        assert!(updated.contains("state count: number = 0;"));
        assert!(updated.contains("action bump(delta: number)"));
        assert!(updated.contains("set count = delta + 1;"));

        let (state_l, _) = line_col_of(updated, "state count: number = 0;");
        let (delta_decl_l, _) = line_col_of(updated, "action bump(delta: number)");
        let (set_l, set_c) = line_col_of(updated, "set count = delta + 1;");
        let lhs_defs = goto_definition(
            &shadow_snap,
            &mut cache,
            "app.wodget",
            set_l,
            set_c + "set ".len(),
        );
        let rhs_defs = goto_definition(
            &shadow_snap,
            &mut cache,
            "app.wodget",
            set_l,
            set_c + "set count = ".len(),
        );
        assert_eq!(lhs_defs.len(), 1);
        assert_eq!(lhs_defs[0].span.start_line, state_l);
        assert_eq!(rhs_defs.len(), 1);
        assert_eq!(rhs_defs[0].span.start_line, delta_decl_l);
    }
}

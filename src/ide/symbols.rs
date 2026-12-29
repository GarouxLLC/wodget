//! Workspace symbol index, hover, go-to-definition, find-references, and summaries.

use crate::{
    ast::{Actor, Attribute, Expr, ExprKind, Node, Program, Statement, Type},
    check::Policy,
    flow_contract,
    ide::{
        cache::{AnalysisCache, ProgramCacheKey},
        diagnostics::{SymbolPool, collect_layout_slots, parse_file_for_ide},
        snapshot::WorkspaceSnapshot,
        types::{IdeSpan, Location, format_type, normalize_workspace_path},
    },
    language::source::{ByteRange, SourceFile, is_source_path},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Compiler version exposed in summaries.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Kind of symbol reference across the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    Declaration,
    Read,
    Write,
    Call,
    CapabilityInvoke,
    TypeRef,
}

/// Indexed symbol declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDecl {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: String,
    pub span: IdeSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    pub signature: String,
}

/// Indexed symbol reference site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolReference {
    pub symbol: String,
    pub kind: ReferenceKind,
    pub file: String,
    pub span: IdeSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// Actor metadata stored in [`WorkspaceIndex`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    pub headless: bool,
    pub reads: Vec<String>,
    pub uses: Vec<String>,
    pub surfaces: Vec<String>,
    pub states: Vec<String>,
    pub derived: Vec<String>,
    pub actions: Vec<String>,
    pub resources: Vec<String>,
}

/// Record type metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    pub fields: Vec<(String, String)>,
}

/// Union type metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnionInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    pub variants: Vec<(String, Option<String>)>,
}

/// Store (`data`) metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    pub fields: Vec<(String, String)>,
}

/// Component metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    pub props: Vec<(String, String)>,
    pub events: Vec<(String, String)>,
    pub slots: Vec<String>,
}

/// Layout slot metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutSlotInfo {
    pub name: String,
    pub file: String,
    pub span: IdeSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_actor: Option<String>,
}

/// Cached whole-workspace semantic symbol index.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceIndex {
    pub modules: Vec<String>,
    pub actors: Vec<ActorInfo>,
    pub stores: Vec<StoreInfo>,
    pub components: Vec<ComponentInfo>,
    pub records: Vec<RecordInfo>,
    pub unions: Vec<UnionInfo>,
    pub layout_slots: Vec<LayoutSlotInfo>,
    pub css_custom_properties: BTreeSet<String>,
    pub symbols: Vec<SymbolDecl>,
    pub references: Vec<SymbolReference>,
}

/// Query selector for [`inspect_symbol`] and [`find_references`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SymbolQuery {
    Position {
        file: String,
        line: usize,
        column: usize,
    },
    Name {
        symbol: String,
    },
}

/// Compact map returned by [`workspace_summary`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSummary {
    pub compiler_version: String,
    pub profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_contract_path: Option<String>,
    pub modules: Vec<String>,
    pub actors: Vec<String>,
    pub layout_slots: Vec<String>,
    pub stores: Vec<String>,
    pub components: Vec<String>,
    pub records: Vec<String>,
    pub unions: Vec<String>,
    pub actions: Vec<String>,
    pub resources: Vec<String>,
    pub capabilities: Vec<String>,
    pub operations: Vec<String>,
}

/// Detailed semantic inspection of a symbol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolInspection {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub declaration: Location,
    pub references: Vec<SymbolReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_contract_rules: Vec<String>,
}

/// Hover tooltip payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoverResult {
    pub symbol: String,
    pub kind: String,
    pub contents: String,
    pub span: IdeSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_contract_rules: Vec<String>,
}

/// Hierarchical or flat document symbol entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: String,
    pub detail: String,
    pub span: IdeSpan,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<DocumentSymbol>,
}

/// Workspace symbol search match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: String,
    pub span: IdeSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// Builds (or retrieves from `cache`) the full [`WorkspaceIndex`] for `snapshot`.
pub fn build_workspace_index(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
) -> Arc<WorkspaceIndex> {
    let effective = snapshot.effective_files();
    let entry = snapshot.resolved_entry();
    let key = ProgramCacheKey::compute(
        entry.as_deref(),
        snapshot.profile(),
        &effective,
        snapshot.effective_policy(),
        snapshot.effective_flow_contract(),
    );
    if let Some(cached) = cache.get_index(&key) {
        return cached;
    }

    let mut index = WorkspaceIndex::default();
    for (path, content) in &effective {
        if !is_source_path(path) {
            continue;
        }
        index.modules.push(path.clone());
        let parsed = cache.get_or_parse_file(path, content, parse_file_for_ide);
        if let Some(program) = &parsed.program {
            index_program(path, &parsed.source, program, &mut index);
        } else {
            for decl in &parsed.fallback_decls {
                let qualified = match &decl.owner {
                    Some(o) => format!("{o}.{}", decl.name),
                    None => decl.name.clone(),
                };
                index.symbols.push(SymbolDecl {
                    name: decl.name.clone(),
                    qualified_name: qualified,
                    kind: decl.kind.clone(),
                    file: path.clone(),
                    span: decl.span,
                    owner: decl.owner.clone(),
                    ty: None,
                    signature: format!("{} {}", decl.kind, decl.name),
                });
            }
        }
    }

    // Link surface ownership back to layout slots.
    let mut slot_owners: BTreeMap<String, String> = BTreeMap::new();
    for actor in &index.actors {
        for slot in &actor.surfaces {
            slot_owners.insert(slot.clone(), actor.name.clone());
        }
    }
    for slot in &mut index.layout_slots {
        slot.owner_actor = slot_owners.get(&slot.name).cloned();
    }

    let arc = Arc::new(index);
    cache.insert_index(key, Arc::clone(&arc));
    arc
}

/// Returns a compact [`WorkspaceSummary`] for the workspace.
pub fn workspace_summary(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
) -> WorkspaceSummary {
    let index = build_workspace_index(snapshot, cache);
    let profile = match snapshot.profile() {
        crate::backends::web::profile::Profile::Legacy => "web-legacy",
        crate::backends::web::profile::Profile::Uix1 => "web-uix-1",
    };
    let actions = index
        .symbols
        .iter()
        .filter(|s| s.kind == "action")
        .map(|s| s.qualified_name.clone())
        .collect();
    let resources = index
        .symbols
        .iter()
        .filter(|s| s.kind == "resource")
        .map(|s| s.qualified_name.clone())
        .collect();
    let capabilities = index
        .symbols
        .iter()
        .filter(|s| s.kind == "capability")
        .map(|s| s.name.clone())
        .collect();
    let operations = index
        .symbols
        .iter()
        .filter(|s| s.kind == "operation")
        .map(|s| s.name.clone())
        .collect();

    WorkspaceSummary {
        compiler_version: COMPILER_VERSION.to_owned(),
        profile: profile.to_owned(),
        entry: snapshot.resolved_entry(),
        policy_path: snapshot.policy_path().map(str::to_owned),
        flow_contract_path: snapshot.flow_contract_path().map(str::to_owned),
        modules: index.modules.clone(),
        actors: index.actors.iter().map(|a| a.name.clone()).collect(),
        layout_slots: index.layout_slots.iter().map(|s| s.name.clone()).collect(),
        stores: index.stores.iter().map(|s| s.name.clone()).collect(),
        components: index.components.iter().map(|c| c.name.clone()).collect(),
        records: index.records.iter().map(|r| r.name.clone()).collect(),
        unions: index.unions.iter().map(|u| u.name.clone()).collect(),
        actions,
        resources,
        capabilities,
        operations,
    }
}

/// Inspects a symbol by position or name.
pub fn inspect_symbol(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    query: &SymbolQuery,
) -> Option<SymbolInspection> {
    let index = build_workspace_index(snapshot, cache);
    let decl = resolve_symbol_decl(snapshot, &index, query)?;
    let refs = collect_references_for_decl(&index, decl);
    let flow_rules = active_flow_rules_for_symbol(snapshot, &decl.name, decl.owner.as_deref());
    Some(SymbolInspection {
        name: decl.name.clone(),
        qualified_name: decl.qualified_name.clone(),
        kind: decl.kind.clone(),
        ty: decl.ty.clone(),
        signature: decl.signature.clone(),
        owner: decl.owner.clone(),
        declaration: Location {
            file: decl.file.clone(),
            span: decl.span,
        },
        references: refs,
        flow_contract_rules: flow_rules,
    })
}

/// Computes hover information at 1-based `(file, line, column)`.
pub fn hover(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
    line: usize,
    column: usize,
) -> Option<HoverResult> {
    let norm_file = normalize_workspace_path(file).ok()?;
    let index = build_workspace_index(snapshot, cache);
    let text = snapshot.effective_file(&norm_file)?;
    let sf = SourceFile::new(norm_file.clone(), text);
    let (word, word_span) = word_at_position(&sf, line, column)?;

    // Check if hovering a layout slot.
    if let Some(slot) = index.layout_slots.iter().find(|s| s.name == word) {
        let owner = slot.owner_actor.as_deref().unwrap_or("unassigned");
        return Some(HoverResult {
            symbol: slot.name.clone(),
            kind: "layout_slot".into(),
            contents: format!("layout slot `{}` (owned by actor `{owner}`)", slot.name),
            span: word_span,
            ty: None,
            owner: slot.owner_actor.clone(),
            flow_contract_rules: Vec::new(),
        });
    }

    let query = SymbolQuery::Position {
        file: norm_file,
        line,
        column,
    };
    let decl = resolve_symbol_decl(snapshot, &index, &query)?;
    let flow_rules = active_flow_rules_for_symbol(snapshot, &decl.name, decl.owner.as_deref());
    let mut contents = decl.signature.clone();

    // Enrich with policy operation schema if applicable.
    if matches!(decl.kind.as_str(), "operation" | "capability")
        && let Some(raw_policy) = snapshot.effective_policy()
        && let Ok(policy) = Policy::from_json(raw_policy)
    {
        if let Some(op) = policy.operations.get(&decl.name) {
            contents.push_str(&format!(
                "\npolicy: {:?} ({}) -> {} [binding: {}]",
                op.kind,
                format_type(&op.input),
                format_type(&op.output),
                op.binding
            ));
        } else if let Some(cap) = policy.capabilities.get(&decl.name) {
            contents.push_str(&format!("\npolicy: writes {}.{}", cap.store, cap.field));
        }
    }
    if !flow_rules.is_empty() {
        contents.push_str(&format!("\nflow-contract rules: {}", flow_rules.join(", ")));
    }

    Some(HoverResult {
        symbol: decl.name.clone(),
        kind: decl.kind.clone(),
        contents,
        span: word_span,
        ty: decl.ty.clone(),
        owner: decl.owner.clone(),
        flow_contract_rules: flow_rules,
    })
}

/// Resolves definition location(s) for the symbol under 1-based `(file, line, column)`.
pub fn goto_definition(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
    line: usize,
    column: usize,
) -> Vec<Location> {
    let Ok(norm_file) = normalize_workspace_path(file) else {
        return Vec::new();
    };
    let index = build_workspace_index(snapshot, cache);
    let query = SymbolQuery::Position {
        file: norm_file.clone(),
        line,
        column,
    };
    if let Some(decl) = resolve_symbol_decl(snapshot, &index, &query) {
        return vec![Location {
            file: decl.file.clone(),
            span: decl.span,
        }];
    }
    // Check flow-contract node ID navigation when inside a contract JSON file.
    if let Some(text) = snapshot.effective_file(&norm_file) {
        let sf = SourceFile::new(norm_file, text);
        if let Some((word, _)) = word_at_position(&sf, line, column) {
            if let Some(c_path) = snapshot.flow_contract_path()
                && let Some(c_raw) = snapshot.effective_flow_contract()
                && let Some(loc) = find_json_key_value_location(c_path, c_raw, &word)
            {
                return vec![loc];
            }
            if let Some(p_path) = snapshot.policy_path()
                && let Some(p_raw) = snapshot.effective_policy()
                && let Some(loc) = find_json_key_value_location(p_path, p_raw, &word)
            {
                return vec![loc];
            }
        }
    }
    Vec::new()
}

/// Finds all typed references (read/write/call/capability_invoke/declaration/type_ref) across the workspace.
pub fn find_references(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    query: &SymbolQuery,
) -> Vec<SymbolReference> {
    let index = build_workspace_index(snapshot, cache);
    if let Some(decl) = resolve_symbol_decl(snapshot, &index, query) {
        return collect_references_for_decl(&index, decl);
    }
    let name = match query {
        SymbolQuery::Name { symbol } => symbol.clone(),
        SymbolQuery::Position { file, line, column } => {
            let Ok(norm) = normalize_workspace_path(file) else {
                return Vec::new();
            };
            let Some(text) = snapshot.effective_file(&norm) else {
                return Vec::new();
            };
            let sf = SourceFile::new(norm, text);
            match word_at_position(&sf, *line, *column) {
                Some((w, _)) => w,
                None => return Vec::new(),
            }
        }
    };
    index
        .references
        .iter()
        .filter(|r| r.symbol == name)
        .cloned()
        .collect()
}

/// Lists hierarchical document symbols for `file`.
pub fn document_symbols(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
) -> Vec<DocumentSymbol> {
    let Ok(norm_file) = normalize_workspace_path(file) else {
        return Vec::new();
    };
    let index = build_workspace_index(snapshot, cache);
    let mut top: Vec<DocumentSymbol> = Vec::new();
    let mut children_by_owner: BTreeMap<String, Vec<DocumentSymbol>> = BTreeMap::new();

    for decl in index.symbols.iter().filter(|s| s.file == norm_file) {
        let sym = DocumentSymbol {
            name: decl.name.clone(),
            kind: decl.kind.clone(),
            detail: decl.signature.clone(),
            span: decl.span,
            children: Vec::new(),
        };
        if let Some(owner) = &decl.owner {
            children_by_owner
                .entry(owner.clone())
                .or_default()
                .push(sym);
        } else {
            top.push(sym);
        }
    }
    for slot in index.layout_slots.iter().filter(|s| s.file == norm_file) {
        top.push(DocumentSymbol {
            name: slot.name.clone(),
            kind: "layout_slot".into(),
            detail: format!(
                "layout slot {}",
                slot.owner_actor
                    .as_deref()
                    .map_or("unassigned".to_owned(), |a| format!("(actor {a})"))
            ),
            span: slot.span,
            children: Vec::new(),
        });
    }
    for sym in &mut top {
        if let Some(children) = children_by_owner.remove(&sym.name) {
            sym.children = children;
        }
    }
    for (_, orphans) in children_by_owner {
        top.extend(orphans);
    }
    top.sort_by_key(|s| (s.span.start_line, s.span.start_col));
    top
}

/// Searches symbols across the entire workspace matching `query` (case-insensitive substring).
pub fn workspace_symbols(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    query: &str,
) -> Vec<WorkspaceSymbol> {
    let index = build_workspace_index(snapshot, cache);
    let needle = query.to_ascii_lowercase();
    let mut out: Vec<WorkspaceSymbol> = index
        .symbols
        .iter()
        .filter(|s| {
            needle.is_empty()
                || s.name.to_ascii_lowercase().contains(&needle)
                || s.qualified_name.to_ascii_lowercase().contains(&needle)
        })
        .map(|s| WorkspaceSymbol {
            name: s.name.clone(),
            qualified_name: s.qualified_name.clone(),
            kind: s.kind.clone(),
            file: s.file.clone(),
            span: s.span,
            owner: s.owner.clone(),
        })
        .collect();
    for slot in &index.layout_slots {
        if needle.is_empty() || slot.name.to_ascii_lowercase().contains(&needle) {
            out.push(WorkspaceSymbol {
                name: slot.name.clone(),
                qualified_name: format!("layout::{}", slot.name),
                kind: "layout_slot".into(),
                file: slot.file.clone(),
                span: slot.span,
                owner: slot.owner_actor.clone(),
            });
        }
    }
    out.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then(a.file.cmp(&b.file))
            .then(a.span.start_line.cmp(&b.span.start_line))
    });
    out
}

pub(crate) fn collect_symbol_pool(index: &WorkspaceIndex) -> SymbolPool {
    let mut pool = SymbolPool::default();
    for s in &index.symbols {
        pool.all.push(s.name.clone());
        match s.kind.as_str() {
            "capability" => pool.capabilities.push(s.name.clone()),
            "operation" => pool.operations.push(s.name.clone()),
            "store" => pool.stores.push(s.name.clone()),
            "component" => pool.components.push(s.name.clone()),
            "field" | "state" | "derived" | "prop" => pool.fields.push(s.name.clone()),
            _ => {}
        }
    }
    pool
}

pub(crate) fn word_at_position(
    sf: &SourceFile,
    line: usize,
    column: usize,
) -> Option<(String, IdeSpan)> {
    let text = sf.text();
    let offset = sf.offset(line, column)?;
    let bytes = text.as_bytes();
    let is_ident_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut probe = offset.min(bytes.len());
    if probe == bytes.len() || !is_ident_byte(bytes[probe]) {
        if probe > 0 && is_ident_byte(bytes[probe - 1]) {
            probe -= 1;
        } else {
            return None;
        }
    }
    let mut start = probe;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    let word = text[start..end].to_owned();
    let span = IdeSpan::from_byte_range(sf, ByteRange { start, end });
    Some((word, span))
}

pub(crate) fn resolve_symbol_decl<'a>(
    snapshot: &WorkspaceSnapshot,
    index: &'a WorkspaceIndex,
    query: &SymbolQuery,
) -> Option<&'a SymbolDecl> {
    match query {
        SymbolQuery::Name { symbol } => {
            // Exact qualified name first, then exact short name.
            index
                .symbols
                .iter()
                .find(|s| s.qualified_name == *symbol)
                .or_else(|| index.symbols.iter().find(|s| s.name == *symbol))
        }
        SymbolQuery::Position { file, line, column } => {
            let norm = normalize_workspace_path(file).ok()?;
            let text = snapshot.effective_file(&norm)?;
            let sf = SourceFile::new(norm.clone(), text);
            let (word, _) = word_at_position(&sf, *line, *column)?;

            // Check enclosing actor/component/store owner at position.
            let enclosing_owner = index
                .actors
                .iter()
                .find(|a| a.file == norm && a.span.contains_position(*line, *column))
                .map(|a| a.name.as_str())
                .or_else(|| {
                    index
                        .components
                        .iter()
                        .find(|c| c.file == norm && c.span.contains_position(*line, *column))
                        .map(|c| c.name.as_str())
                })
                .or_else(|| {
                    index
                        .stores
                        .iter()
                        .find(|s| s.file == norm && s.span.contains_position(*line, *column))
                        .map(|s| s.name.as_str())
                });

            // 1. Exact declaration at cursor.
            if let Some(d) = index.symbols.iter().find(|s| {
                s.file == norm && s.name == word && s.span.contains_position(*line, *column)
            }) {
                return Some(d);
            }
            // 2. Member inside enclosing owner.
            if let Some(owner) = enclosing_owner
                && let Some(d) = index
                    .symbols
                    .iter()
                    .find(|s| s.name == word && s.owner.as_deref() == Some(owner))
            {
                return Some(d);
            }
            // 3. Qualified `owner.member` pattern right before cursor.
            if let Some(offset) = sf.offset(*line, *column) {
                let prefix = &text[..offset.min(text.len())];
                if let Some(dot_idx) = prefix.rfind('.') {
                    let before_dot = &prefix[..dot_idx];
                    let owner_tok: String = before_dot
                        .chars()
                        .rev()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    if !owner_tok.is_empty()
                        && let Some(d) = index.symbols.iter().find(|s| {
                            s.name == word && s.owner.as_deref() == Some(owner_tok.as_str())
                        })
                    {
                        return Some(d);
                    }
                }
            }
            // 4. Top-level symbol across workspace, then any matching symbol.
            index
                .symbols
                .iter()
                .find(|s| s.name == word && s.owner.is_none())
                .or_else(|| index.symbols.iter().find(|s| s.name == word))
        }
    }
}

fn collect_references_for_decl(index: &WorkspaceIndex, decl: &SymbolDecl) -> Vec<SymbolReference> {
    let mut out: Vec<SymbolReference> = index
        .references
        .iter()
        .filter(|r| {
            if r.symbol != decl.name && r.symbol != decl.qualified_name {
                return false;
            }
            // Scope actor-local symbols (state/derived/action/resource) to their owning actor.
            if matches!(
                decl.kind.as_str(),
                "state" | "derived" | "action" | "resource" | "prop"
            ) && let Some(owner) = &decl.owner
            {
                return r.owner.as_deref() == Some(owner.as_str())
                    || r.symbol == decl.qualified_name;
            }
            true
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_line.cmp(&b.span.start_line))
            .then(a.span.start_col.cmp(&b.span.start_col))
    });
    out.dedup();
    out
}

fn active_flow_rules_for_symbol(
    snapshot: &WorkspaceSnapshot,
    name: &str,
    owner: Option<&str>,
) -> Vec<String> {
    let Some(raw) = snapshot.effective_flow_contract() else {
        return Vec::new();
    };
    let Ok(contract) = flow_contract::parse(raw) else {
        return Vec::new();
    };
    let mut matching_nodes = BTreeSet::new();
    for node in contract.nodes() {
        let hit = match &node.endpoint {
            flow_contract::Endpoint::UserInput { input } => {
                input.ends_with(&format!("/{name}"))
                    || owner.is_some_and(|o| input == &format!("actor:{o}/{name}"))
            }
            flow_contract::Endpoint::CapabilityArgument {
                capability,
                field_path,
            }
            | flow_contract::Endpoint::CapabilityResult {
                capability,
                field_path,
                ..
            } => {
                capability == name
                    || field_path
                        .iter()
                        .any(|seg| matches!(seg, flow_contract::Segment::Field(f) if f == name))
            }
            flow_contract::Endpoint::CapabilityOccurrence { capability } => capability == name,
            flow_contract::Endpoint::HostEffect { effect } => effect.name() == name,
        };
        if hit || node.id == name {
            matching_nodes.insert(node.id.clone());
        }
    }
    let mut rules = BTreeSet::new();
    for edge in contract.edges() {
        if matching_nodes.contains(&edge.from) || matching_nodes.contains(&edge.to) {
            rules.insert(edge.id.clone());
        }
    }
    for restriction in contract.effective_restrictions() {
        if matching_nodes.contains(restriction.from)
            || restriction.allow.iter().any(|s| matching_nodes.contains(s))
        {
            rules.insert(restriction.id.to_owned());
        }
    }
    rules.into_iter().collect()
}

fn find_json_key_value_location(path: &str, raw: &str, needle: &str) -> Option<Location> {
    let sf = SourceFile::new(path.to_owned(), raw);
    let quoted = format!("\"{needle}\"");
    let pos = raw.find(&quoted)?;
    let span = IdeSpan::from_byte_range(
        &sf,
        ByteRange {
            start: pos + 1,
            end: pos + 1 + needle.len(),
        },
    );
    Some(Location {
        file: path.to_owned(),
        span,
    })
}

fn name_span_in_source(sf: &SourceFile, fallback: crate::ast::Span, name: &str) -> IdeSpan {
    let text = sf.text();
    let approx = fallback.range.map_or_else(
        || sf.offset(fallback.line, fallback.column).unwrap_or(0),
        |r| r.start,
    );
    let start_search = approx.min(text.len());
    let end_search = (start_search + 256).min(text.len());
    let mut window_start = start_search;
    while window_start > 0 && !text.is_char_boundary(window_start) {
        window_start -= 1;
    }
    let mut window_end = end_search;
    while window_end < text.len() && !text.is_char_boundary(window_end) {
        window_end += 1;
    }
    if let Some(rel) = find_ident_in_slice(&text[window_start..window_end], name) {
        let abs = window_start + rel;
        return IdeSpan::from_byte_range(
            sf,
            ByteRange {
                start: abs,
                end: abs + name.len(),
            },
        );
    }
    IdeSpan::from_ast_span(fallback, Some(sf))
}

fn find_ident_in_slice(slice: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    let bytes = slice.as_bytes();
    let mut offset = 0;
    while let Some(pos) = slice[offset..].find(name) {
        let start = offset + pos;
        let end = start + name.len();
        let left_ok =
            start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let right_ok =
            end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if left_ok && right_ok {
            return Some(start);
        }
        offset = start + 1;
    }
    None
}

fn index_program(path: &str, sf: &SourceFile, program: &Program, index: &mut WorkspaceIndex) {
    // Layout slots.
    let mut slots = Vec::new();
    collect_layout_slots(&program.layout_nodes, &mut slots);
    for (slot_name, span) in slots {
        index.layout_slots.push(LayoutSlotInfo {
            name: slot_name,
            file: path.to_owned(),
            span: IdeSpan::from_ast_span(span, Some(sf)),
            owner_actor: None,
        });
    }

    // CSS custom properties from styles.
    for style in &program.styles {
        if let Some(param) = &style.parameter {
            let prop = if param.name.starts_with("--") {
                param.name.clone()
            } else {
                format!("--{}", param.name)
            };
            index.css_custom_properties.insert(prop);
        }
        for (prop, val) in &style.properties {
            if prop.starts_with("--") {
                index.css_custom_properties.insert(prop.clone());
            }
            for part in val.split("var(").skip(1) {
                if let Some(var_name) = part.split([',', ')']).next().map(str::trim)
                    && var_name.starts_with("--")
                {
                    index.css_custom_properties.insert(var_name.to_owned());
                }
            }
        }
    }

    // Data stores.
    for store in &program.data {
        let store_span = IdeSpan::from_ast_span(store.span, Some(sf));
        let decl_span = name_span_in_source(sf, store.span, &store.name);
        index.symbols.push(SymbolDecl {
            name: store.name.clone(),
            qualified_name: store.name.clone(),
            kind: "store".into(),
            file: path.to_owned(),
            span: decl_span,
            owner: None,
            ty: None,
            signature: format!("data {}", store.name),
        });
        index.references.push(SymbolReference {
            symbol: store.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: decl_span,
            owner: None,
        });
        let mut fields = Vec::new();
        for field in &store.fields {
            let ty_str = format_type(&field.ty);
            fields.push((field.name.clone(), ty_str.clone()));
            let fspan = name_span_in_source(sf, field.span, &field.name);
            index.symbols.push(SymbolDecl {
                name: field.name.clone(),
                qualified_name: format!("{}.{}", store.name, field.name),
                kind: "field".into(),
                file: path.to_owned(),
                span: fspan,
                owner: Some(store.name.clone()),
                ty: Some(ty_str.clone()),
                signature: format!("{}.{}: {ty_str}", store.name, field.name),
            });
            index.references.push(SymbolReference {
                symbol: field.name.clone(),
                kind: ReferenceKind::Declaration,
                file: path.to_owned(),
                span: fspan,
                owner: Some(store.name.clone()),
            });
            record_type_refs(path, sf, &field.ty, field.span, None, index);
        }
        index.stores.push(StoreInfo {
            name: store.name.clone(),
            file: path.to_owned(),
            span: store_span,
            fields,
        });
    }

    // Capabilities.
    for cap in &program.capabilities {
        let cspan = name_span_in_source(sf, cap.span, &cap.name);
        index.symbols.push(SymbolDecl {
            name: cap.name.clone(),
            qualified_name: cap.name.clone(),
            kind: "capability".into(),
            file: path.to_owned(),
            span: cspan,
            owner: None,
            ty: None,
            signature: format!("capability {} writes {}.{}", cap.name, cap.store, cap.field),
        });
        index.references.push(SymbolReference {
            symbol: cap.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: cspan,
            owner: None,
        });
        index.references.push(SymbolReference {
            symbol: cap.store.clone(),
            kind: ReferenceKind::Write,
            file: path.to_owned(),
            span: name_span_in_source(sf, cap.span, &cap.store),
            owner: None,
        });
    }

    // Operations.
    for op in &program.operations {
        let ospan = name_span_in_source(sf, op.span, &op.name);
        let sig = format!(
            "{:?} {}({}) -> {}",
            op.kind,
            op.name,
            format_type(&op.input),
            format_type(&op.output)
        )
        .to_lowercase();
        index.symbols.push(SymbolDecl {
            name: op.name.clone(),
            qualified_name: op.name.clone(),
            kind: "operation".into(),
            file: path.to_owned(),
            span: ospan,
            owner: None,
            ty: Some(format!(
                "({}) -> {}",
                format_type(&op.input),
                format_type(&op.output)
            )),
            signature: sig,
        });
        index.references.push(SymbolReference {
            symbol: op.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: ospan,
            owner: None,
        });
        record_type_refs(path, sf, &op.input, op.span, None, index);
        record_type_refs(path, sf, &op.output, op.span, None, index);
    }

    // Records.
    for rec in &program.records {
        let rspan = IdeSpan::from_ast_span(rec.span, Some(sf));
        let decl_span = name_span_in_source(sf, rec.span, &rec.name);
        let mut fields = Vec::new();
        for f in &rec.fields {
            let fty = format_type(&f.ty);
            fields.push((f.name.clone(), fty.clone()));
            let fspan = name_span_in_source(sf, f.span, &f.name);
            index.symbols.push(SymbolDecl {
                name: f.name.clone(),
                qualified_name: format!("{}.{}", rec.name, f.name),
                kind: "field".into(),
                file: path.to_owned(),
                span: fspan,
                owner: Some(rec.name.clone()),
                ty: Some(fty.clone()),
                signature: format!("{}.{}: {fty}", rec.name, f.name),
            });
            record_type_refs(path, sf, &f.ty, f.span, None, index);
        }
        index.symbols.push(SymbolDecl {
            name: rec.name.clone(),
            qualified_name: rec.name.clone(),
            kind: "record".into(),
            file: path.to_owned(),
            span: decl_span,
            owner: None,
            ty: Some(rec.name.clone()),
            signature: format!("record {}", rec.name),
        });
        index.references.push(SymbolReference {
            symbol: rec.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: decl_span,
            owner: None,
        });
        index.records.push(RecordInfo {
            name: rec.name.clone(),
            file: path.to_owned(),
            span: rspan,
            fields,
        });
    }

    // Unions.
    for un in &program.unions {
        let uspan = IdeSpan::from_ast_span(un.span, Some(sf));
        let decl_span = name_span_in_source(sf, un.span, &un.name);
        let mut variants = Vec::new();
        for (i, (vname, payload)) in un.variants.iter().enumerate() {
            let pty = payload.as_ref().map(format_type);
            variants.push((vname.clone(), pty.clone()));
            let v_ast_span = un.variant_spans.get(i).copied().unwrap_or(un.span);
            let vspan = name_span_in_source(sf, v_ast_span, vname);
            index.symbols.push(SymbolDecl {
                name: vname.clone(),
                qualified_name: format!("{}::{vname}", un.name),
                kind: "variant".into(),
                file: path.to_owned(),
                span: vspan,
                owner: Some(un.name.clone()),
                ty: pty.clone(),
                signature: match &pty {
                    Some(t) => format!("{}::{vname}({t})", un.name),
                    None => format!("{}::{vname}", un.name),
                },
            });
            if let Some(p) = payload {
                record_type_refs(path, sf, p, v_ast_span, None, index);
            }
        }
        index.symbols.push(SymbolDecl {
            name: un.name.clone(),
            qualified_name: un.name.clone(),
            kind: "union".into(),
            file: path.to_owned(),
            span: decl_span,
            owner: None,
            ty: Some(un.name.clone()),
            signature: format!("union {}", un.name),
        });
        index.references.push(SymbolReference {
            symbol: un.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: decl_span,
            owner: None,
        });
        index.unions.push(UnionInfo {
            name: un.name.clone(),
            file: path.to_owned(),
            span: uspan,
            variants,
        });
    }

    // Pure functions.
    for func in &program.functions {
        let fspan = name_span_in_source(sf, func.span, &func.name);
        let params: Vec<String> = func
            .parameters
            .iter()
            .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
            .collect();
        let ret = format_type(&func.result);
        index.symbols.push(SymbolDecl {
            name: func.name.clone(),
            qualified_name: func.name.clone(),
            kind: "function".into(),
            file: path.to_owned(),
            span: fspan,
            owner: None,
            ty: Some(ret.clone()),
            signature: format!("function {}({}) -> {ret}", func.name, params.join(", ")),
        });
        index.references.push(SymbolReference {
            symbol: func.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: fspan,
            owner: None,
        });
        walk_expr_refs(path, sf, &func.body, None, index);
    }

    // Components.
    for comp in &program.components {
        let cspan = IdeSpan::from_ast_span(comp.span, Some(sf));
        let decl_span = name_span_in_source(sf, comp.span, &comp.name);
        index.symbols.push(SymbolDecl {
            name: comp.name.clone(),
            qualified_name: comp.name.clone(),
            kind: "component".into(),
            file: path.to_owned(),
            span: decl_span,
            owner: None,
            ty: None,
            signature: format!("component {}", comp.name),
        });
        index.references.push(SymbolReference {
            symbol: comp.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: decl_span,
            owner: None,
        });
        let props: Vec<(String, String)> = comp
            .props
            .iter()
            .map(|p| {
                let ty = format_type(&p.ty);
                let pspan = name_span_in_source(sf, p.span, &p.name);
                index.symbols.push(SymbolDecl {
                    name: p.name.clone(),
                    qualified_name: format!("{}.{}", comp.name, p.name),
                    kind: "prop".into(),
                    file: path.to_owned(),
                    span: pspan,
                    owner: Some(comp.name.clone()),
                    ty: Some(ty.clone()),
                    signature: format!("prop {}: {ty}", p.name),
                });
                (p.name.clone(), ty)
            })
            .collect();
        let events: Vec<(String, String)> = comp
            .events
            .iter()
            .map(|e| (e.name.clone(), format_type(&e.ty)))
            .collect();
        let slots: Vec<String> = comp.slots.iter().map(|s| s.name.clone()).collect();
        walk_nodes_refs(path, sf, &comp.view, Some(&comp.name), index);
        index.components.push(ComponentInfo {
            name: comp.name.clone(),
            file: path.to_owned(),
            span: cspan,
            props,
            events,
            slots,
        });
    }

    // Actors.
    for actor in &program.actors {
        index_actor(path, sf, actor, index);
    }
}

fn index_actor(path: &str, sf: &SourceFile, actor: &Actor, index: &mut WorkspaceIndex) {
    let aspan = IdeSpan::from_ast_span(actor.span, Some(sf));
    let decl_span = name_span_in_source(sf, actor.span, &actor.name);
    let prefix = if actor.headless {
        "headless actor"
    } else {
        "actor"
    };
    index.symbols.push(SymbolDecl {
        name: actor.name.clone(),
        qualified_name: actor.name.clone(),
        kind: "actor".into(),
        file: path.to_owned(),
        span: decl_span,
        owner: None,
        ty: None,
        signature: format!("{prefix} {}", actor.name),
    });
    index.references.push(SymbolReference {
        symbol: actor.name.clone(),
        kind: ReferenceKind::Declaration,
        file: path.to_owned(),
        span: decl_span,
        owner: None,
    });

    for read_store in &actor.reads {
        index.references.push(SymbolReference {
            symbol: read_store.clone(),
            kind: ReferenceKind::Read,
            file: path.to_owned(),
            span: name_span_in_source(sf, actor.span, read_store),
            owner: Some(actor.name.clone()),
        });
    }
    for used_cap in &actor.uses {
        index.references.push(SymbolReference {
            symbol: used_cap.clone(),
            kind: ReferenceKind::CapabilityInvoke,
            file: path.to_owned(),
            span: name_span_in_source(sf, actor.span, used_cap),
            owner: Some(actor.name.clone()),
        });
    }

    let mut states = Vec::new();
    for st in &actor.state {
        let ty = format_type(&st.field.ty);
        states.push(st.field.name.clone());
        let sspan = name_span_in_source(sf, st.field.span, &st.field.name);
        index.symbols.push(SymbolDecl {
            name: st.field.name.clone(),
            qualified_name: format!("{}.{}", actor.name, st.field.name),
            kind: "state".into(),
            file: path.to_owned(),
            span: sspan,
            owner: Some(actor.name.clone()),
            ty: Some(ty.clone()),
            signature: format!("state {}: {ty}", st.field.name),
        });
        index.references.push(SymbolReference {
            symbol: st.field.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: sspan,
            owner: Some(actor.name.clone()),
        });
        record_type_refs(
            path,
            sf,
            &st.field.ty,
            st.field.span,
            Some(&actor.name),
            index,
        );
    }

    let mut derived = Vec::new();
    for d in &actor.derived {
        let ty = format_type(&d.ty);
        derived.push(d.name.clone());
        let dspan = name_span_in_source(sf, d.span, &d.name);
        index.symbols.push(SymbolDecl {
            name: d.name.clone(),
            qualified_name: format!("{}.{}", actor.name, d.name),
            kind: "derived".into(),
            file: path.to_owned(),
            span: dspan,
            owner: Some(actor.name.clone()),
            ty: Some(ty.clone()),
            signature: format!("derive {}: {ty}", d.name),
        });
        index.references.push(SymbolReference {
            symbol: d.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: dspan,
            owner: Some(actor.name.clone()),
        });
        walk_expr_refs(path, sf, &d.value, Some(&actor.name), index);
    }

    let mut actions = Vec::new();
    for act in &actor.actions {
        actions.push(act.name.clone());
        let act_span = name_span_in_source(sf, act.span, &act.name);
        let params: Vec<String> = act
            .parameters
            .iter()
            .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
            .collect();
        index.symbols.push(SymbolDecl {
            name: act.name.clone(),
            qualified_name: format!("{}.{}", actor.name, act.name),
            kind: "action".into(),
            file: path.to_owned(),
            span: act_span,
            owner: Some(actor.name.clone()),
            ty: None,
            signature: format!("action {}({})", act.name, params.join(", ")),
        });
        index.references.push(SymbolReference {
            symbol: act.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: act_span,
            owner: Some(actor.name.clone()),
        });
        for stmt in &act.body {
            walk_stmt_refs(path, sf, stmt, Some(&actor.name), index);
        }
    }

    let mut resources = Vec::new();
    for res in &actor.resources {
        let ty = format_type(&res.ty);
        resources.push(res.name.clone());
        let rspan = name_span_in_source(sf, res.span, &res.name);
        index.symbols.push(SymbolDecl {
            name: res.name.clone(),
            qualified_name: format!("{}.{}", actor.name, res.name),
            kind: "resource".into(),
            file: path.to_owned(),
            span: rspan,
            owner: Some(actor.name.clone()),
            ty: Some(ty.clone()),
            signature: format!("resource {}: {ty} = {}", res.name, res.operation),
        });
        index.references.push(SymbolReference {
            symbol: res.name.clone(),
            kind: ReferenceKind::Declaration,
            file: path.to_owned(),
            span: rspan,
            owner: Some(actor.name.clone()),
        });
        index.references.push(SymbolReference {
            symbol: res.operation.clone(),
            kind: ReferenceKind::CapabilityInvoke,
            file: path.to_owned(),
            span: name_span_in_source(sf, res.span, &res.operation),
            owner: Some(actor.name.clone()),
        });
        walk_expr_refs(path, sf, &res.argument, Some(&actor.name), index);
    }

    walk_nodes_refs(path, sf, &actor.view, Some(&actor.name), index);
    let mut surfaces = Vec::new();
    for surface in &actor.surfaces {
        surfaces.push(surface.slot.clone());
        walk_nodes_refs(path, sf, &surface.view, Some(&actor.name), index);
    }

    index.actors.push(ActorInfo {
        name: actor.name.clone(),
        file: path.to_owned(),
        span: aspan,
        headless: actor.headless,
        reads: actor.reads.clone(),
        uses: actor.uses.clone(),
        surfaces,
        states,
        derived,
        actions,
        resources,
    });
}

fn record_type_refs(
    path: &str,
    sf: &SourceFile,
    ty: &Type,
    span: crate::ast::Span,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    match ty {
        Type::Record(name) => {
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::TypeRef,
                file: path.to_owned(),
                span: name_span_in_source(sf, span, name),
                owner: owner.map(str::to_owned),
            });
        }
        Type::List(inner)
        | Type::Option(inner)
        | Type::Patch(inner)
        | Type::Outcome(inner)
        | Type::Form(inner)
        | Type::Submission(inner)
        | Type::Issue(inner)
        | Type::Flags(inner)
        | Type::Snapshot(inner)
        | Type::QueryEntry(inner) => record_type_refs(path, sf, inner, span, owner, index),
        Type::Application(app) => {
            index.references.push(SymbolReference {
                symbol: app.name.clone(),
                kind: ReferenceKind::TypeRef,
                file: path.to_owned(),
                span: name_span_in_source(sf, span, &app.name),
                owner: owner.map(str::to_owned),
            });
            for arg in &app.arguments {
                record_type_refs(path, sf, arg, span, owner, index);
            }
        }
        _ => {}
    }
}

fn walk_stmt_refs(
    path: &str,
    sf: &SourceFile,
    stmt: &Statement,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    match stmt {
        Statement::Set {
            span,
            path: target,
            value,
        } => {
            if let Some(first) = target.first() {
                index.references.push(SymbolReference {
                    symbol: first.clone(),
                    kind: ReferenceKind::Write,
                    file: path.to_owned(),
                    span: name_span_in_source(sf, *span, first),
                    owner: owner.map(str::to_owned),
                });
            }
            walk_expr_refs(path, sf, value, owner, index);
        }
        Statement::Update {
            span,
            path: target,
            value,
            ..
        } => {
            if let Some(first) = target.first() {
                index.references.push(SymbolReference {
                    symbol: first.clone(),
                    kind: ReferenceKind::Write,
                    file: path.to_owned(),
                    span: name_span_in_source(sf, *span, first),
                    owner: owner.map(str::to_owned),
                });
            }
            walk_expr_refs(path, sf, value, owner, index);
        }
        Statement::Invoke {
            span,
            capability,
            argument,
        }
        | Statement::Await {
            span,
            capability,
            argument,
            ..
        } => {
            index.references.push(SymbolReference {
                symbol: capability.clone(),
                kind: ReferenceKind::CapabilityInvoke,
                file: path.to_owned(),
                span: name_span_in_source(sf, *span, capability),
                owner: owner.map(str::to_owned),
            });
            walk_expr_refs(path, sf, argument, owner, index);
        }
        Statement::InvokeUpdate {
            span,
            capability,
            value,
            ..
        } => {
            index.references.push(SymbolReference {
                symbol: capability.clone(),
                kind: ReferenceKind::CapabilityInvoke,
                file: path.to_owned(),
                span: name_span_in_source(sf, *span, capability),
                owner: owner.map(str::to_owned),
            });
            walk_expr_refs(path, sf, value, owner, index);
        }
        Statement::If {
            condition, yes, no, ..
        } => {
            walk_expr_refs(path, sf, condition, owner, index);
            for s in yes.iter().chain(no.iter()) {
                walk_stmt_refs(path, sf, s, owner, index);
            }
        }
        Statement::Match { value, arms, .. } => {
            walk_expr_refs(path, sf, value, owner, index);
            for arm in arms {
                for s in &arm.body {
                    walk_stmt_refs(path, sf, s, owner, index);
                }
            }
        }
        Statement::For { items, body, .. } => {
            walk_expr_refs(path, sf, items, owner, index);
            for s in body {
                walk_stmt_refs(path, sf, s, owner, index);
            }
        }
        Statement::Emit { argument, .. } | Statement::Deliver { argument, .. } => {
            walk_expr_refs(path, sf, argument, owner, index);
        }
        Statement::Invalidate { predicate, .. } => {
            walk_expr_refs(path, sf, predicate, owner, index);
        }
        Statement::ResourceCommand {
            name, key, span, ..
        } => {
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::Call,
                file: path.to_owned(),
                span: name_span_in_source(sf, *span, name),
                owner: owner.map(str::to_owned),
            });
            if let Some(k) = key {
                walk_expr_refs(path, sf, k, owner, index);
            }
        }
        Statement::Refresh(name, span)
        | Statement::Cancel(name, span)
        | Statement::CancelAction(name, span) => {
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::Call,
                file: path.to_owned(),
                span: name_span_in_source(sf, *span, name),
                owner: owner.map(str::to_owned),
            });
        }
    }
}

fn walk_expr_refs(
    path: &str,
    sf: &SourceFile,
    expr: &Expr,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    match &expr.kind {
        ExprKind::Name(name) => {
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, name),
                owner: owner.map(str::to_owned),
            });
        }
        ExprKind::Data(store, field) => {
            index.references.push(SymbolReference {
                symbol: store.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, store),
                owner: owner.map(str::to_owned),
            });
            index.references.push(SymbolReference {
                symbol: field.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, field),
                owner: Some(store.clone()),
            });
        }
        ExprKind::Call(callee, args) => {
            index.references.push(SymbolReference {
                symbol: callee.clone(),
                kind: ReferenceKind::Call,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, callee),
                owner: owner.map(str::to_owned),
            });
            for a in args {
                walk_expr_refs(path, sf, a, owner, index);
            }
        }
        ExprKind::Binary(_, l, r) => {
            walk_expr_refs(path, sf, l, owner, index);
            walk_expr_refs(path, sf, r, owner, index);
        }
        ExprKind::Unary(_, inner) | ExprKind::Length(inner) => {
            walk_expr_refs(path, sf, inner, owner, index);
        }
        ExprKind::If(c, y, n) => {
            walk_expr_refs(path, sf, c, owner, index);
            walk_expr_refs(path, sf, y, owner, index);
            walk_expr_refs(path, sf, n, owner, index);
        }
        ExprKind::Field(base, field) => {
            walk_expr_refs(path, sf, base, owner, index);
            index.references.push(SymbolReference {
                symbol: field.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, field),
                owner: owner.map(str::to_owned),
            });
        }
        ExprKind::Index(base, idx) => {
            walk_expr_refs(path, sf, base, owner, index);
            walk_expr_refs(path, sf, idx, owner, index);
        }
        ExprKind::Record(name, fields) | ExprKind::Patch(name, fields) => {
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::TypeRef,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, name),
                owner: owner.map(str::to_owned),
            });
            for (_, v) in fields {
                walk_expr_refs(path, sf, v, owner, index);
            }
        }
        ExprKind::Variant {
            union,
            variant,
            value,
        } => {
            index.references.push(SymbolReference {
                symbol: union.clone(),
                kind: ReferenceKind::TypeRef,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, union),
                owner: owner.map(str::to_owned),
            });
            index.references.push(SymbolReference {
                symbol: variant.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, variant),
                owner: Some(union.clone()),
            });
            if let Some(v) = value {
                walk_expr_refs(path, sf, v, owner, index);
            }
        }
        ExprKind::List(items) => {
            for item in items {
                walk_expr_refs(path, sf, item, owner, index);
            }
        }
        ExprKind::Match { value, arms } => {
            walk_expr_refs(path, sf, value, owner, index);
            for arm in arms {
                walk_expr_refs(path, sf, &arm.body, owner, index);
            }
        }
        ExprKind::Transform { items, body, .. } => {
            walk_expr_refs(path, sf, items, owner, index);
            walk_expr_refs(path, sf, body, owner, index);
        }
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            walk_expr_refs(path, sf, items, owner, index);
            if let Some(o) = other {
                walk_expr_refs(path, sf, o, owner, index);
            }
            walk_expr_refs(path, sf, body, owner, index);
        }
        ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            walk_expr_refs(path, sf, items, owner, index);
            walk_expr_refs(path, sf, initial, owner, index);
            walk_expr_refs(path, sf, body, owner, index);
        }
        ExprKind::AssociatedCall {
            target, arguments, ..
        } => {
            index.references.push(SymbolReference {
                symbol: target.clone(),
                kind: ReferenceKind::Read,
                file: path.to_owned(),
                span: name_span_in_source(sf, expr.span, target),
                owner: owner.map(str::to_owned),
            });
            for a in arguments {
                walk_expr_refs(path, sf, a, owner, index);
            }
        }
        ExprKind::Literal(_) => {}
    }
}

fn walk_nodes_refs(
    path: &str,
    sf: &SourceFile,
    nodes: &[Node],
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    for node in nodes {
        match node {
            Node::Text { value } => walk_expr_refs(path, sf, value, owner, index),
            Node::If {
                condition, yes, no, ..
            } => {
                walk_expr_refs(path, sf, condition, owner, index);
                walk_nodes_refs(path, sf, yes, owner, index);
                walk_nodes_refs(path, sf, no, owner, index);
            }
            Node::Each {
                items,
                key,
                children,
                ..
            } => {
                walk_expr_refs(path, sf, items, owner, index);
                walk_expr_refs(path, sf, key, owner, index);
                walk_nodes_refs(path, sf, children, owner, index);
            }
            Node::Outlet {
                bindings, children, ..
            } => {
                for (_, expr) in bindings {
                    walk_expr_refs(path, sf, expr, owner, index);
                }
                walk_nodes_refs(path, sf, children, owner, index);
            }
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                if tag.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    index.references.push(SymbolReference {
                        symbol: tag.clone(),
                        kind: ReferenceKind::Call,
                        file: path.to_owned(),
                        span: name_span_in_source(sf, *span, tag),
                        owner: owner.map(str::to_owned),
                    });
                }
                for attr in attributes {
                    match attr {
                        Attribute::Bind { span, state, .. } => {
                            index.references.push(SymbolReference {
                                symbol: state.clone(),
                                kind: ReferenceKind::Write,
                                file: path.to_owned(),
                                span: name_span_in_source(sf, *span, state),
                                owner: owner.map(str::to_owned),
                            });
                        }
                        Attribute::Event {
                            span,
                            action,
                            arguments,
                            ..
                        } => {
                            index.references.push(SymbolReference {
                                symbol: action.clone(),
                                kind: ReferenceKind::Call,
                                file: path.to_owned(),
                                span: name_span_in_source(sf, *span, action),
                                owner: owner.map(str::to_owned),
                            });
                            for a in arguments {
                                walk_expr_refs(path, sf, a, owner, index);
                            }
                        }
                        Attribute::Dynamic { value, .. } => {
                            walk_expr_refs(path, sf, value, owner, index);
                        }
                        Attribute::Static { .. } | Attribute::Types { .. } => {}
                    }
                }
                walk_nodes_refs(path, sf, children, owner, index);
            }
        }
    }
}

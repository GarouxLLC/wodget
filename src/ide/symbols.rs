//! Workspace symbol index, hover, go-to-definition, find-references, and summaries.

use crate::{
    ast::{
        Actor, Attribute, Component, Expr, ExprKind, Function, Node, Program, Span, Statement, Type,
    },
    check::Policy,
    flow_contract,
    ide::{
        cache::{AnalysisCache, ProgramCacheKey},
        diagnostics::{SymbolPool, collect_layout_slots, parse_file_for_ide},
        snapshot::WorkspaceSnapshot,
        types::{IdeError, IdeSpan, Location, format_type, normalize_workspace_path},
    },
    language::{
        lexer::{self, Kind as TokKind, Token},
        modules, parser,
        source::{ByteRange, SourceFile, is_source_path},
    },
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

/// Stable declaration identity across modules and scopes.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SymbolId {
    pub file: String,
    pub kind: String,
    pub qualified_name: String,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl SymbolId {
    pub fn new(
        file: impl Into<String>,
        kind: impl Into<String>,
        qualified_name: impl Into<String>,
        span: IdeSpan,
    ) -> Self {
        Self {
            file: file.into(),
            kind: kind.into(),
            qualified_name: qualified_name.into(),
            start_byte: span.start_byte,
            end_byte: span.end_byte,
        }
    }
}

/// Indexed symbol declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDecl {
    #[serde(skip)]
    pub id: SymbolId,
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
    #[serde(skip)]
    pub target: Option<SymbolId>,
    #[serde(skip)]
    pub via_alias: Option<SymbolId>,
}

/// Parsed import or re-export specifier between two modules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleImportEdge {
    pub file: String,
    pub raw_specifier: String,
    pub target_file: Option<String>,
    pub imported_name: String,
    pub local_name: String,
    pub aliased: bool,
    pub reexport: bool,
    pub imported_span: IdeSpan,
    pub local_span: IdeSpan,
    pub spec_span: IdeSpan,
    pub resolved_target: Option<SymbolId>,
    pub alias_id: Option<SymbolId>,
    pub resolution_error: Option<String>,
}

/// Parsed local export entry (`export { X }`, `export { X as Y }`, or inline `export <decl>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleExportEdge {
    pub file: String,
    pub local_name: String,
    pub public_name: String,
    pub aliased: bool,
    pub inline: bool,
    pub local_span: IdeSpan,
    pub public_span: IdeSpan,
    pub resolved_target: Option<SymbolId>,
    pub alias_id: Option<SymbolId>,
    pub resolution_error: Option<String>,
}

/// Module-scope binding entry in a single file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModuleBinding {
    pub local_name: String,
    pub target: Option<SymbolId>,
    pub via_alias: Option<SymbolId>,
    pub import_edge_idx: Option<usize>,
    pub resolution_error: Option<String>,
}

/// Lexical scope range for a local variable or parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalScopeEntry {
    pub file: String,
    pub scope_start: usize,
    pub scope_end: usize,
    pub decl_id: SymbolId,
    pub name: String,
    pub scope_group: String,
}

/// Bare lexical value identifier read (`ExprKind::Name`) resolved via `resolve_value_name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LexicalValueRead {
    pub file: String,
    pub start_byte: usize,
    pub end_byte: usize,
    pub name: String,
    pub target: Option<SymbolId>,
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
    pub local_symbols: Vec<SymbolDecl>,
    pub references: Vec<SymbolReference>,
    pub import_edges: Vec<ModuleImportEdge>,
    pub export_edges: Vec<ModuleExportEdge>,
    pub(crate) parsed_files: BTreeSet<String>,
    pub(crate) module_bindings: BTreeMap<String, BTreeMap<String, ModuleBinding>>,
    pub(crate) module_exports: BTreeMap<String, BTreeMap<String, SymbolId>>,
    pub(crate) alias_targets: BTreeMap<SymbolId, SymbolId>,
    pub(crate) local_scopes: Vec<LocalScopeEntry>,
    pub(crate) lexical_value_reads: Vec<LexicalValueRead>,
    builtin_calls: BTreeMap<String, BTreeSet<usize>>,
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

/// Internal per-file parsed data gathered during Pass 1.
struct IndexedFile {
    path: String,
    source: SourceFile,
    tokens: Vec<Token>,
    program: Option<Program>,
    imports: Vec<modules::Import>,
    exports: Vec<(String, String, Span)>,
}

type TypedFieldMap = BTreeMap<String, (SymbolId, String, Type)>;
type OptionalTypedMemberMap = BTreeMap<String, (SymbolId, String, Option<Type>)>;

/// Internal metadata table built during Pass 1 for Pass 2 type/member resolution.
#[derive(Default)]
struct Pass1Meta {
    /// Local top-level declarations per file (`file -> name -> SymbolId`).
    file_decls: BTreeMap<String, BTreeMap<String, SymbolId>>,
    /// Record fields (`record SymbolId -> field_name -> (field SymbolId, record_name, ast::Type)`).
    record_fields: BTreeMap<SymbolId, TypedFieldMap>,
    /// Store fields (`store SymbolId -> field_name -> (field SymbolId, store_name, ast::Type)`).
    store_fields: BTreeMap<SymbolId, TypedFieldMap>,
    /// Union variants (`union SymbolId -> variant_name -> (variant SymbolId, union_name, Option<ast::Type>)`).
    union_variants: BTreeMap<SymbolId, OptionalTypedMemberMap>,
    /// Component props (`component SymbolId -> prop_name -> (prop SymbolId, component_name, ast::Type)`).
    component_props: BTreeMap<SymbolId, TypedFieldMap>,
    /// Component events (`component SymbolId -> event_name -> (event SymbolId, component_name, ast::Type)`).
    component_events: BTreeMap<SymbolId, TypedFieldMap>,
    /// Operations (`(file, op_name) -> (op SymbolId, input Type, output Type)`).
    operations: BTreeMap<(String, String), (SymbolId, Type, Type)>,
    /// Store-write capabilities (`(file, cap_name) -> (cap SymbolId, store_name, field_name)`).
    capabilities: BTreeMap<(String, String), (SymbolId, String, String)>,
    /// Pure functions (`function SymbolId -> result Type`).
    function_returns: BTreeMap<SymbolId, Type>,
    /// Queries (`query SymbolId -> (input Type, output Type)`).
    queries: BTreeMap<SymbolId, (Type, Type)>,
    /// Actor members (`(file, actor_name) -> member_name -> (SymbolId, kind, Option<Type>)`).
    actor_members: BTreeMap<(String, String), OptionalTypedMemberMap>,
    /// Component members (`(file, comp_name) -> member_name -> (SymbolId, kind, Option<Type>)`).
    component_members: BTreeMap<(String, String), OptionalTypedMemberMap>,
    /// Declaring file of any `SymbolId` (redundant with `id.file`, plus kind lookup).
    decl_names: BTreeMap<SymbolId, (String, String)>,
}

/// Resolved semantic type used for accurate field/member resolution in Pass 2.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ResolvedType {
    Text,
    Number,
    Bool,
    Scalar(SymbolId),
    Store(SymbolId),
    Record(SymbolId),
    Union(SymbolId),
    List(Box<ResolvedType>),
    Option(Box<ResolvedType>),
    Patch(Box<ResolvedType>),
    Outcome(Box<ResolvedType>),
    Form(Box<ResolvedType>),
    Submission(Box<ResolvedType>),
    Issue(Box<ResolvedType>),
    Flags(Box<ResolvedType>),
    Snapshot(Box<ResolvedType>),
    QueryEntry(Box<ResolvedType>),
    Primitive,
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
    let mut meta = Pass1Meta::default();
    let mut indexed_files: Vec<IndexedFile> = Vec::new();
    let source_paths: BTreeSet<String> = effective
        .keys()
        .filter(|p| is_source_path(p))
        .cloned()
        .collect();

    // Pass 1: Parse every source file and index all declarations + raw import/export metadata.
    for (path, content) in &effective {
        if !is_source_path(path) {
            continue;
        }
        index.modules.push(path.clone());
        let parsed = cache.get_or_parse_file(path, content, parse_file_for_ide);
        let tokens = lexer::lex(content).unwrap_or_default();

        // Extract imports and exports directly from the parser for library modules,
        // and from `parsed.imports` for app files (which cannot have exports).
        let (imports, exports) = if parsed.library {
            let (unit_opt, _) = parser::parse_unit_recovering(content);
            match unit_opt {
                Some(unit) => (unit.imports, unit.exports),
                None => (
                    parsed
                        .imports
                        .iter()
                        .map(|imp| modules::Import {
                            span: imp.span,
                            path: imp.path.clone(),
                            names: imp.names.clone(),
                            reexport: imp.reexport,
                        })
                        .collect(),
                    Vec::new(),
                ),
            }
        } else {
            (
                parsed
                    .imports
                    .iter()
                    .map(|imp| modules::Import {
                        span: imp.span,
                        path: imp.path.clone(),
                        names: imp.names.clone(),
                        reexport: imp.reexport,
                    })
                    .collect(),
                Vec::new(),
            )
        };

        if let Some(program) = &parsed.program {
            index.parsed_files.insert(path.clone());
            index_program_declarations(
                path,
                &parsed.source,
                &tokens,
                program,
                &mut index,
                &mut meta,
            );
        } else {
            for decl in &parsed.fallback_decls {
                let qualified = match &decl.owner {
                    Some(o) => format!("{o}.{}", decl.name),
                    None => decl.name.clone(),
                };
                let id = SymbolId::new(path, &decl.kind, &qualified, decl.span);
                index.symbols.push(SymbolDecl {
                    id: id.clone(),
                    name: decl.name.clone(),
                    qualified_name: qualified,
                    kind: decl.kind.clone(),
                    file: path.clone(),
                    span: decl.span,
                    owner: decl.owner.clone(),
                    ty: None,
                    signature: format!("{} {}", decl.kind, decl.name),
                });
                if decl.owner.is_none() {
                    meta.file_decls
                        .entry(path.clone())
                        .or_default()
                        .insert(decl.name.clone(), id.clone());
                    meta.decl_names
                        .insert(id, (decl.name.clone(), decl.kind.clone()));
                }
            }
        }

        indexed_files.push(IndexedFile {
            path: path.clone(),
            source: parsed.source.clone(),
            tokens,
            program: parsed.program.clone(),
            imports,
            exports,
        });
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

    // Pass 1.5: Build and resolve module import/export graph across all workspace files.
    resolve_module_graph(&indexed_files, &source_paths, &meta, &mut index);

    // Pass 2: Walk expressions, statements, types, and templates with full type & scope resolution.
    for file in &indexed_files {
        if let Some(program) = &file.program {
            index_program_references(file, program, &meta, &mut index);
        }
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
        policy_path: snapshot.effective_policy_path().map(str::to_owned),
        flow_contract_path: snapshot.effective_flow_contract_path().map(str::to_owned),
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
    let flow_target = unwrap_alias_decl(&index, decl);
    let flow_rules =
        active_flow_rules_for_symbol(snapshot, &flow_target.name, flow_target.owner.as_deref());
    Some(SymbolInspection {
        name: decl.name.clone(),
        qualified_name: decl.qualified_name.clone(),
        kind: decl.kind.clone(),
        ty: decl.ty.clone().or_else(|| flow_target.ty.clone()),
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

    if word == "file"
        && text[..word_span.start_byte]
            .strip_suffix("local::")
            .is_some_and(|prefix| prefix.trim_end().ends_with([':', '<', '(', ',', '>']))
    {
        return Some(HoverResult{
            symbol:word,kind:"type".into(),span:word_span,
            contents:"local::file\nOpaque, actor-local file reference. Selection, reading, upload and export require separate transfer grants. Inspect disclosures with transfer-requirements.".into(),
            ty:Some("local::file".into()),owner:None,flow_contract_rules:Vec::new()
        });
    }
    if let Some((ns, queries)) = super::completion::standard_queries(&text[..word_span.start_byte])
        && let Some(query) = queries.into_iter().find(|q| q.label == word)
    {
        return Some(HoverResult {
            symbol: word,
            kind: "capability".into(),
            contents: query.detail?,
            span: word_span,
            ty: None,
            owner: Some(format!("std/{ns}")),
            flow_contract_rules: Vec::new(),
        });
    }

    if index
        .builtin_calls
        .get(&norm_file)
        .is_some_and(|starts| starts.contains(&word_span.start_byte))
        && let Some(call) = crate::language::calls::lookup(&word)
        && call.available(snapshot.profile() == crate::web::profile::Profile::Uix1)
    {
        return Some(HoverResult {
            symbol: word,
            kind: "builtin".into(),
            contents: call.detail(),
            span: word_span,
            ty: None,
            owner: None,
            flow_contract_rules: Vec::new(),
        });
    }

    // Check if hovering a layout slot.
    if let Some(slot) = index.layout_slots.iter().find(|s| {
        s.name == word
            && (s.file == norm_file && s.span.contains_position(line, column)
                || !index.parsed_files.contains(&norm_file))
    }) {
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
    let resolved = resolve_symbol_decl(snapshot, &index, &query)?;
    let decl = unwrap_alias_decl(&index, resolved);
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
        let target = unwrap_alias_decl(&index, decl);
        return vec![Location {
            file: target.file.clone(),
            span: target.span,
        }];
    }
    // Check flow-contract node ID navigation when inside a contract JSON file.
    if !is_source_path(&norm_file)
        && let Some(text) = snapshot.effective_file(&norm_file)
    {
        let sf = SourceFile::new(norm_file, text);
        if let Some((word, _)) = word_at_position(&sf, line, column) {
            if let Some(c_path) = snapshot.effective_flow_contract_path()
                && let Some(c_raw) = snapshot.effective_flow_contract()
                && let Some(loc) = find_json_key_value_location(c_path, c_raw, &word)
            {
                return vec![loc];
            }
            if let Some(p_path) = snapshot.effective_policy_path()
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
    let Some(decl) = resolve_symbol_decl(snapshot, &index, query) else {
        return Vec::new();
    };
    collect_references_for_decl(&index, decl)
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

/// Looks up a [`SymbolDecl`] by its stable [`SymbolId`] across both global/member
/// symbols and scoped local/alias symbols.
pub(crate) fn find_decl_by_id<'a>(
    index: &'a WorkspaceIndex,
    id: &SymbolId,
) -> Option<&'a SymbolDecl> {
    index
        .symbols
        .iter()
        .find(|s| &s.id == id)
        .or_else(|| index.local_symbols.iter().find(|s| &s.id == id))
}

/// Unwraps `import_alias` / `export_alias` declarations to their underlying target declaration.
pub(crate) fn unwrap_alias_decl<'a>(
    index: &'a WorkspaceIndex,
    decl: &'a SymbolDecl,
) -> &'a SymbolDecl {
    let mut current = decl;
    let mut hops = 0usize;
    while matches!(current.kind.as_str(), "import_alias" | "export_alias") && hops < 16 {
        let Some(target_id) = index.alias_targets.get(&current.id) else {
            break;
        };
        let Some(next) = find_decl_by_id(index, target_id) else {
            break;
        };
        current = next;
        hops += 1;
    }
    current
}

/// Resolves a [`SymbolQuery`] to an exact declaration, returning a structured [`IdeError`]
/// on ambiguity (`AMBIGUOUS_SYMBOL`), broken imports (`UNRESOLVED_IMPORT`), or missing symbols
/// (`SYMBOL_NOT_FOUND`).
pub fn resolve_symbol_decl_strict<'a>(
    snapshot: &WorkspaceSnapshot,
    index: &'a WorkspaceIndex,
    query: &SymbolQuery,
) -> Result<&'a SymbolDecl, IdeError> {
    match query {
        SymbolQuery::Name { symbol } => resolve_by_name_strict(index, symbol),
        SymbolQuery::Position { file, line, column } => {
            resolve_by_position_strict(snapshot, index, file, *line, *column)
        }
    }
}

pub(crate) fn resolve_symbol_decl<'a>(
    snapshot: &WorkspaceSnapshot,
    index: &'a WorkspaceIndex,
    query: &SymbolQuery,
) -> Option<&'a SymbolDecl> {
    resolve_symbol_decl_strict(snapshot, index, query).ok()
}

fn resolve_by_name_strict<'a>(
    index: &'a WorkspaceIndex,
    symbol: &str,
) -> Result<&'a SymbolDecl, IdeError> {
    let all_decls = || index.symbols.iter().chain(index.local_symbols.iter());

    // 0. Optional module-qualified syntax `path/to/file.wodget::qualified_name`.
    if let Some((file_part, rest)) = symbol.split_once("::")
        && is_source_path(file_part)
        && let Ok(norm_file) = normalize_workspace_path(file_part)
    {
        let exact: Vec<&SymbolDecl> = all_decls()
            .filter(|s| s.file == norm_file && (s.qualified_name == rest || s.name == rest))
            .collect();
        return pick_unique_decl(symbol, exact);
    }

    // 1. Exact qualified name matches (`RecordA.title`, `store_a.title`, `actor_a.title`, `U::V`, or top-level name).
    let qualified_matches: Vec<&SymbolDecl> =
        all_decls().filter(|s| s.qualified_name == symbol).collect();
    if !qualified_matches.is_empty() {
        // If `symbol` has no `.` or `::`, a top-level declaration and a member/local declaration
        // could both share the same short name; check whether other declarations also have `s.name == symbol`.
        if !symbol.contains('.') && !symbol.contains("::") {
            let short_matches: Vec<&SymbolDecl> =
                all_decls().filter(|s| s.name == symbol).collect();
            if short_matches.len() > 1 {
                return pick_unique_decl(symbol, short_matches);
            }
        }
        return pick_unique_decl(symbol, qualified_matches);
    }

    // 2. Short-name matches across all declarations (must be unique!).
    let short_matches: Vec<&SymbolDecl> = all_decls().filter(|s| s.name == symbol).collect();
    if !short_matches.is_empty() {
        return pick_unique_decl(symbol, short_matches);
    }

    // 3. Check if this name comes from a broken/unresolved import or export edge.
    if let Some(edge) = index.import_edges.iter().find(|e| {
        e.resolution_error.is_some() && (e.imported_name == symbol || e.local_name == symbol)
    }) {
        return Err(IdeError::new(
            "UNRESOLVED_IMPORT",
            format!(
                "cannot resolve `{symbol}` in `{}`: {}",
                edge.file,
                edge.resolution_error.as_deref().unwrap_or("broken import")
            ),
        ));
    }
    if let Some(edge) = index.export_edges.iter().find(|e| {
        e.resolution_error.is_some() && (e.local_name == symbol || e.public_name == symbol)
    }) {
        return Err(IdeError::new(
            "UNRESOLVED_IMPORT",
            format!(
                "cannot resolve export `{symbol}` in `{}`: {}",
                edge.file,
                edge.resolution_error.as_deref().unwrap_or("broken export")
            ),
        ));
    }

    Err(IdeError::new(
        "SYMBOL_NOT_FOUND",
        format!("could not resolve symbol `{symbol}`"),
    ))
}

fn pick_unique_decl<'a>(
    query: &str,
    matches: Vec<&'a SymbolDecl>,
) -> Result<&'a SymbolDecl, IdeError> {
    if matches.len() == 1 {
        return Ok(matches[0]);
    }
    let candidates: Vec<String> = matches
        .iter()
        .map(|d| {
            format!(
                "{} ({} in {}:{})",
                d.qualified_name, d.kind, d.file, d.span.start_line
            )
        })
        .collect();
    Err(IdeError::new(
        "AMBIGUOUS_SYMBOL",
        format!(
            "symbol `{query}` is ambiguous across {} declarations: {}",
            matches.len(),
            candidates.join(", ")
        ),
    ))
}

fn span_matches_offset(span: IdeSpan, offset: usize, strict_inside: bool) -> bool {
    if span.start_byte == span.end_byte {
        return false;
    }
    if strict_inside {
        span.start_byte <= offset && offset < span.end_byte
    } else {
        span.start_byte <= offset && offset <= span.end_byte
    }
}

fn resolve_by_position_strict<'a>(
    snapshot: &WorkspaceSnapshot,
    index: &'a WorkspaceIndex,
    file: &str,
    line: usize,
    column: usize,
) -> Result<&'a SymbolDecl, IdeError> {
    let norm = normalize_workspace_path(file)?;
    let text = snapshot.effective_file(&norm).ok_or_else(|| {
        IdeError::new(
            "FILE_NOT_FOUND",
            format!("file `{norm}` is not in workspace"),
        )
    })?;
    let sf = SourceFile::new(norm.clone(), text);
    let offset = sf.offset(line, column).ok_or_else(|| {
        IdeError::new(
            "SYMBOL_NOT_FOUND",
            format!("position {line}:{column} is out of bounds in `{norm}`"),
        )
    })?;

    // Check broken import/export edges right at the cursor first so callers get a precise error.
    for edge in index.import_edges.iter().filter(|e| e.file == norm) {
        if edge.resolution_error.is_some()
            && (span_matches_offset(edge.imported_span, offset, false)
                || span_matches_offset(edge.local_span, offset, false))
        {
            return Err(IdeError::new(
                "UNRESOLVED_IMPORT",
                format!(
                    "cannot resolve imported binding `{}` in `{norm}`: {}",
                    edge.local_name,
                    edge.resolution_error.as_deref().unwrap_or("broken import")
                ),
            ));
        }
    }
    for edge in index.export_edges.iter().filter(|e| e.file == norm) {
        if edge.resolution_error.is_some()
            && (span_matches_offset(edge.local_span, offset, false)
                || span_matches_offset(edge.public_span, offset, false))
        {
            return Err(IdeError::new(
                "UNRESOLVED_IMPORT",
                format!(
                    "cannot resolve exported binding `{}` in `{norm}`: {}",
                    edge.public_name,
                    edge.resolution_error.as_deref().unwrap_or("broken export")
                ),
            ));
        }
    }

    // 1. Exact reference at cursor (prefer strictly-inside token, then end-boundary, narrowest span).
    let matched_ref = find_best_ref_at_offset(index, &norm, offset, true)
        .or_else(|| find_best_ref_at_offset(index, &norm, offset, false));
    if let Some(reference) = matched_ref {
        if let Some(alias_id) = &reference.via_alias
            && let Some(decl) = find_decl_by_id(index, alias_id)
        {
            return Ok(decl);
        }
        if let Some(target_id) = &reference.target
            && let Some(decl) = find_decl_by_id(index, target_id)
        {
            return Ok(decl);
        }
        // Check if this unresolved reference came from a broken module binding in this file.
        if let Some(bindings) = index.module_bindings.get(&norm)
            && let Some(binding) = bindings.get(&reference.symbol)
            && let Some(reason) = &binding.resolution_error
        {
            return Err(IdeError::new(
                "UNRESOLVED_IMPORT",
                format!(
                    "cannot resolve `{}` in `{norm}`: {reason}",
                    reference.symbol
                ),
            ));
        }
        return Err(IdeError::new(
            "SYMBOL_NOT_FOUND",
            format!(
                "could not resolve symbol `{}` at `{norm}:{line}:{column}`",
                reference.symbol
            ),
        ));
    }

    // 2. Exact declaration at cursor (covers fallback declarations or anything without a ref entry).
    let matched_decl = find_best_decl_at_offset(index, &norm, offset, true)
        .or_else(|| find_best_decl_at_offset(index, &norm, offset, false));
    if let Some(decl) = matched_decl {
        return Ok(decl);
    }

    // 3. Fallback ONLY for files that failed to parse completely (no AST available).
    if !index.parsed_files.contains(&norm)
        && let Some((word, _)) = word_at_position(&sf, line, column)
        && let Some(decl) = index
            .symbols
            .iter()
            .find(|s| s.file == norm && s.name == word)
    {
        return Ok(decl);
    }

    Err(IdeError::new(
        "SYMBOL_NOT_FOUND",
        format!("no resolvable symbol at `{norm}:{line}:{column}`"),
    ))
}

fn find_best_ref_at_offset<'a>(
    index: &'a WorkspaceIndex,
    file: &str,
    offset: usize,
    strict_inside: bool,
) -> Option<&'a SymbolReference> {
    index
        .references
        .iter()
        .filter(|r| r.file == file && span_matches_offset(r.span, offset, strict_inside))
        .min_by_key(|r| {
            let width = r.span.end_byte.saturating_sub(r.span.start_byte);
            let decl_prio = usize::from(r.kind != ReferenceKind::Declaration);
            let resolved_prio = usize::from(r.target.is_none() && r.via_alias.is_none());
            (width, resolved_prio, decl_prio)
        })
}

fn find_best_decl_at_offset<'a>(
    index: &'a WorkspaceIndex,
    file: &str,
    offset: usize,
    strict_inside: bool,
) -> Option<&'a SymbolDecl> {
    index
        .symbols
        .iter()
        .chain(index.local_symbols.iter())
        .filter(|s| s.file == file && span_matches_offset(s.span, offset, strict_inside))
        .min_by_key(|s| s.span.end_byte.saturating_sub(s.span.start_byte))
}

pub(crate) fn collect_references_for_decl(
    index: &WorkspaceIndex,
    decl: &SymbolDecl,
) -> Vec<SymbolReference> {
    let mut out: Vec<SymbolReference> = index
        .references
        .iter()
        .filter(|r| {
            if matches!(decl.kind.as_str(), "import_alias" | "export_alias") {
                r.target.as_ref() == Some(&decl.id) || r.via_alias.as_ref() == Some(&decl.id)
            } else {
                r.target.as_ref() == Some(&decl.id)
            }
        })
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_byte.cmp(&b.span.start_byte))
            .then(a.span.end_byte.cmp(&b.span.end_byte))
            .then(a.kind.cmp(&b.kind))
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

// ---------------------------------------------------------------------------
// Token-exact span helpers (never match comments, strings, or substrings)
// ---------------------------------------------------------------------------

fn tokens_in_span(tokens: &[Token], span: Span) -> &[Token] {
    let Some(range) = span.range else {
        return &[];
    };
    let lo = tokens.partition_point(|t| t.start < range.start);
    let hi = tokens.partition_point(|t| t.start < range.end);
    if lo <= hi && hi <= tokens.len() {
        &tokens[lo..hi]
    } else {
        &[]
    }
}

fn lex_range_tokens(sf: &SourceFile, start: usize, end: usize) -> Vec<Token> {
    let text = sf.text();
    let start = start.min(text.len());
    let end = end.min(text.len());
    if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return Vec::new();
    }
    let Ok(mut toks) = lexer::lex(&text[start..end]) else {
        return Vec::new();
    };
    for tok in &mut toks {
        tok.start += start;
        tok.end += start;
    }
    toks
}

fn tokens_for_ast_span(sf: &SourceFile, file_tokens: &[Token], span: Span) -> Vec<Token> {
    let slice = tokens_in_span(file_tokens, span);
    if !slice.is_empty() {
        return slice.to_vec();
    }
    if let Some(range) = span.range {
        return lex_range_tokens(sf, range.start, range.end);
    }
    Vec::new()
}

fn token_to_ide_span(sf: &SourceFile, tok: &Token) -> IdeSpan {
    IdeSpan::from_byte_range(
        sf,
        ByteRange {
            start: tok.start,
            end: tok.end,
        },
    )
}

fn decl_ident_span(
    sf: &SourceFile,
    file_tokens: &[Token],
    span: Span,
    leading_keywords: &[&str],
    name: &str,
) -> IdeSpan {
    let toks = tokens_for_ast_span(sf, file_tokens, span);
    let mut i = 0usize;
    // Skip leading export / declaration keywords cleanly.
    while i < toks.len() {
        if let TokKind::Ident(word) = &toks[i].kind
            && (word == "export" || leading_keywords.contains(&word.as_str()))
        {
            i += 1;
            continue;
        }
        break;
    }
    for tok in &toks[i..] {
        if matches!(&tok.kind, TokKind::Ident(w) if w == name) {
            return token_to_ide_span(sf, tok);
        }
        if matches!(tok.kind, TokKind::Symbol('{' | ';' | '(' | ':')) {
            break;
        }
    }
    // Fallback within tokens of this span only.
    if let Some(tok) = toks
        .iter()
        .find(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
    {
        return token_to_ide_span(sf, tok);
    }
    IdeSpan::from_ast_span(span, Some(sf))
}

fn parse_module_specifier_spans(
    sf: &SourceFile,
    file_tokens: &[Token],
    span: Span,
    left_name: &str,
    right_name: &str,
) -> (IdeSpan, IdeSpan, bool) {
    let toks = tokens_for_ast_span(sf, file_tokens, span);
    let mut idents: Vec<&Token> = Vec::new();
    let mut saw_as = false;
    for tok in &toks {
        match &tok.kind {
            TokKind::Ident(w) if w == "as" && idents.len() == 1 => {
                saw_as = true;
            }
            TokKind::Ident(_) => idents.push(tok),
            _ => {}
        }
    }
    if saw_as && idents.len() >= 2 {
        let left_span = token_to_ide_span(sf, idents[0]);
        let right_span = token_to_ide_span(sf, idents[1]);
        return (left_span, right_span, true);
    }
    if let Some(first) = idents.first() {
        let s = token_to_ide_span(sf, first);
        return (s, s, left_name != right_name);
    }
    let fallback = IdeSpan::from_ast_span(span, Some(sf));
    (fallback, fallback, left_name != right_name)
}

/// Extracts exact opening and closing tag name spans directly from a parsed `Node::Element`.
/// Never uses raw substring scanning; strictly inspects the AST element's own `span.range`.
fn element_tag_spans(
    sf: &SourceFile,
    elem_span: Span,
    tag: &str,
) -> (Option<IdeSpan>, Option<IdeSpan>) {
    let Some(range) = elem_span.range else {
        return (None, None);
    };
    let text = sf.text();
    if range.start >= range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return (None, None);
    }
    let bytes = text.as_bytes();
    let open_span = if bytes.get(range.start) == Some(&b'<') {
        let name_start = range.start + 1;
        let name_end = name_start + tag.len();
        if name_end <= range.end && text.get(name_start..name_end) == Some(tag) {
            let after_ok = bytes
                .get(name_end)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'-');
            after_ok.then(|| {
                IdeSpan::from_byte_range(
                    sf,
                    ByteRange {
                        start: name_start,
                        end: name_end,
                    },
                )
            })
        } else {
            None
        }
    } else {
        None
    };

    let open_end = open_span.map_or(range.start, |s| s.end_byte);
    let close_span = if bytes.get(range.end - 1) == Some(&b'>') {
        let mut idx = range.end - 1;
        while idx > open_end && bytes[idx - 1].is_ascii_whitespace() {
            idx -= 1;
        }
        if idx >= open_end + 2 + tag.len() {
            let name_start = idx - tag.len();
            let slash_start = name_start - 2;
            if text.get(slash_start..name_start) == Some("</")
                && text.get(name_start..idx) == Some(tag)
            {
                Some(IdeSpan::from_byte_range(
                    sf,
                    ByteRange {
                        start: name_start,
                        end: idx,
                    },
                ))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    (open_span, close_span)
}

// ---------------------------------------------------------------------------
// Pass 1: Declarations
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn register_decl(
    index: &mut WorkspaceIndex,
    meta: &mut Pass1Meta,
    file: &str,
    name: String,
    qualified_name: String,
    kind: &str,
    span: IdeSpan,
    owner: Option<String>,
    ty: Option<String>,
    signature: String,
) -> SymbolId {
    let id = SymbolId::new(file, kind, &qualified_name, span);
    let is_top = owner.is_none();
    index.symbols.push(SymbolDecl {
        id: id.clone(),
        name: name.clone(),
        qualified_name,
        kind: kind.to_owned(),
        file: file.to_owned(),
        span,
        owner: owner.clone(),
        ty,
        signature,
    });
    index.references.push(SymbolReference {
        symbol: name.clone(),
        kind: ReferenceKind::Declaration,
        file: file.to_owned(),
        span,
        owner,
        target: Some(id.clone()),
        via_alias: None,
    });
    if is_top {
        meta.file_decls
            .entry(file.to_owned())
            .or_default()
            .insert(name.clone(), id.clone());
    }
    meta.decl_names.insert(id.clone(), (name, kind.to_owned()));
    id
}

fn index_program_declarations(
    path: &str,
    sf: &SourceFile,
    tokens: &[Token],
    program: &Program,
    index: &mut WorkspaceIndex,
    meta: &mut Pass1Meta,
) {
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
        let decl_span = decl_ident_span(sf, tokens, store.span, &["data"], &store.name);
        let store_id = register_decl(
            index,
            meta,
            path,
            store.name.clone(),
            store.name.clone(),
            "store",
            decl_span,
            None,
            None,
            format!("data {}", store.name),
        );
        let mut fields = Vec::new();
        let mut field_map = BTreeMap::new();
        for field in &store.fields {
            let ty_str = format_type(&field.ty);
            fields.push((field.name.clone(), ty_str.clone()));
            let fspan = decl_ident_span(sf, tokens, field.span, &[], &field.name);
            let field_id = register_decl(
                index,
                meta,
                path,
                field.name.clone(),
                format!("{}.{}", store.name, field.name),
                "field",
                fspan,
                Some(store.name.clone()),
                Some(ty_str.clone()),
                format!("{}.{}: {ty_str}", store.name, field.name),
            );
            field_map.insert(
                field.name.clone(),
                (field_id, store.name.clone(), field.ty.clone()),
            );
        }
        meta.store_fields.insert(store_id, field_map);
        index.stores.push(StoreInfo {
            name: store.name.clone(),
            file: path.to_owned(),
            span: store_span,
            fields,
        });
    }

    // Capabilities.
    for cap in &program.capabilities {
        let cspan = decl_ident_span(sf, tokens, cap.span, &["capability"], &cap.name);
        let cap_id = register_decl(
            index,
            meta,
            path,
            cap.name.clone(),
            cap.name.clone(),
            "capability",
            cspan,
            None,
            None,
            format!("capability {} writes {}.{}", cap.name, cap.store, cap.field),
        );
        meta.capabilities.insert(
            (path.to_owned(), cap.name.clone()),
            (cap_id, cap.store.clone(), cap.field.clone()),
        );
    }

    // Operations.
    for op in &program.operations {
        let ospan = decl_ident_span(sf, tokens, op.span, &["capability"], &op.name);
        let sig = format!(
            "{:?} {}({}) -> {}",
            op.kind,
            op.name,
            format_type(&op.input),
            format_type(&op.output)
        )
        .to_lowercase();
        let op_id = register_decl(
            index,
            meta,
            path,
            op.name.clone(),
            op.name.clone(),
            "operation",
            ospan,
            None,
            Some(format!(
                "({}) -> {}",
                format_type(&op.input),
                format_type(&op.output)
            )),
            sig,
        );
        meta.operations.insert(
            (path.to_owned(), op.name.clone()),
            (op_id, op.input.clone(), op.output.clone()),
        );
    }

    // Scalars (`type Foo = ...;`).
    for (name, span) in &program.scalar_spans {
        let sspan = decl_ident_span(sf, tokens, *span, &["type"], name);
        register_decl(
            index,
            meta,
            path,
            name.clone(),
            name.clone(),
            "scalar",
            sspan,
            None,
            Some(name.clone()),
            format!("type {name}"),
        );
    }

    // Assets & fonts.
    for asset in &program.assets {
        let aspan = decl_ident_span(sf, tokens, asset.span, &["asset"], &asset.name);
        register_decl(
            index,
            meta,
            path,
            asset.name.clone(),
            asset.name.clone(),
            "asset",
            aspan,
            None,
            None,
            format!("asset {}", asset.name),
        );
    }
    for font in &program.fonts {
        let fspan = decl_ident_span(sf, tokens, font.span, &["font"], &font.name);
        register_decl(
            index,
            meta,
            path,
            font.name.clone(),
            font.name.clone(),
            "font",
            fspan,
            None,
            None,
            format!("font {}", font.name),
        );
    }

    // Queries (`querydef`).
    for q in &program.queries {
        let qspan = decl_ident_span(sf, tokens, q.span, &["querydef"], &q.name);
        let qid = register_decl(
            index,
            meta,
            path,
            q.name.clone(),
            q.name.clone(),
            "query",
            qspan,
            None,
            Some(format!(
                "({}) -> {}",
                format_type(&q.input),
                format_type(&q.output)
            )),
            format!(
                "querydef {}({}) -> {}",
                q.name,
                format_type(&q.input),
                format_type(&q.output)
            ),
        );
        meta.queries
            .insert(qid, (q.input.clone(), q.output.clone()));
    }

    // Records.
    for rec in &program.records {
        let rspan = IdeSpan::from_ast_span(rec.span, Some(sf));
        let decl_span = decl_ident_span(sf, tokens, rec.span, &["record"], &rec.name);
        let rec_id = register_decl(
            index,
            meta,
            path,
            rec.name.clone(),
            rec.name.clone(),
            "record",
            decl_span,
            None,
            Some(rec.name.clone()),
            format!("record {}", rec.name),
        );
        let mut fields = Vec::new();
        let mut field_map = BTreeMap::new();
        for f in &rec.fields {
            let fty = format_type(&f.ty);
            fields.push((f.name.clone(), fty.clone()));
            let fspan = decl_ident_span(sf, tokens, f.span, &[], &f.name);
            let field_id = register_decl(
                index,
                meta,
                path,
                f.name.clone(),
                format!("{}.{}", rec.name, f.name),
                "field",
                fspan,
                Some(rec.name.clone()),
                Some(fty.clone()),
                format!("{}.{}: {fty}", rec.name, f.name),
            );
            field_map.insert(f.name.clone(), (field_id, rec.name.clone(), f.ty.clone()));
        }
        meta.record_fields.insert(rec_id, field_map);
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
        let decl_span = decl_ident_span(sf, tokens, un.span, &["union"], &un.name);
        let un_id = register_decl(
            index,
            meta,
            path,
            un.name.clone(),
            un.name.clone(),
            "union",
            decl_span,
            None,
            Some(un.name.clone()),
            format!("union {}", un.name),
        );
        let mut variants = Vec::new();
        let mut var_map = BTreeMap::new();
        for (i, (vname, payload)) in un.variants.iter().enumerate() {
            let pty = payload.as_ref().map(format_type);
            variants.push((vname.clone(), pty.clone()));
            let v_ast_span = un.variant_spans.get(i).copied().unwrap_or(un.span);
            let vspan = decl_ident_span(sf, tokens, v_ast_span, &[], vname);
            let vid = register_decl(
                index,
                meta,
                path,
                vname.clone(),
                format!("{}::{vname}", un.name),
                "variant",
                vspan,
                Some(un.name.clone()),
                pty.clone(),
                match &pty {
                    Some(t) => format!("{}::{vname}({t})", un.name),
                    None => format!("{}::{vname}", un.name),
                },
            );
            var_map.insert(vname.clone(), (vid, un.name.clone(), payload.clone()));
        }
        meta.union_variants.insert(un_id, var_map);
        index.unions.push(UnionInfo {
            name: un.name.clone(),
            file: path.to_owned(),
            span: uspan,
            variants,
        });
    }

    // Pure functions.
    for func in &program.functions {
        let fspan = decl_ident_span(sf, tokens, func.span, &["fn"], &func.name);
        let params: Vec<String> = func
            .parameters
            .iter()
            .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
            .collect();
        let ret = format_type(&func.result);
        let func_id = register_decl(
            index,
            meta,
            path,
            func.name.clone(),
            func.name.clone(),
            "function",
            fspan,
            None,
            Some(ret.clone()),
            format!("function {}({}) -> {ret}", func.name, params.join(", ")),
        );
        meta.function_returns.insert(func_id, func.result.clone());
    }

    // Behaviors.
    for beh in &program.behaviors {
        let bspan = decl_ident_span(sf, tokens, beh.span, &["behavior"], &beh.name);
        register_decl(
            index,
            meta,
            path,
            beh.name.clone(),
            beh.name.clone(),
            "behavior",
            bspan,
            None,
            None,
            format!("behavior {}", beh.name),
        );
    }

    // Components.
    for comp in &program.components {
        let cspan = IdeSpan::from_ast_span(comp.span, Some(sf));
        let decl_span = decl_ident_span(sf, tokens, comp.span, &["component"], &comp.name);
        let comp_id = register_decl(
            index,
            meta,
            path,
            comp.name.clone(),
            comp.name.clone(),
            "component",
            decl_span,
            None,
            None,
            format!("component {}", comp.name),
        );
        let mut comp_members = BTreeMap::new();
        let mut prop_map = BTreeMap::new();
        let mut event_map = BTreeMap::new();
        let props: Vec<(String, String)> = comp
            .props
            .iter()
            .map(|p| {
                let ty = format_type(&p.ty);
                let pspan = decl_ident_span(sf, tokens, p.span, &["prop"], &p.name);
                let pid = register_decl(
                    index,
                    meta,
                    path,
                    p.name.clone(),
                    format!("{}.{}", comp.name, p.name),
                    "prop",
                    pspan,
                    Some(comp.name.clone()),
                    Some(ty.clone()),
                    format!("prop {}: {ty}", p.name),
                );
                prop_map.insert(
                    p.name.clone(),
                    (pid.clone(), comp.name.clone(), p.ty.clone()),
                );
                comp_members.insert(p.name.clone(), (pid, "prop".into(), Some(p.ty.clone())));
                (p.name.clone(), ty)
            })
            .collect();
        let events: Vec<(String, String)> = comp
            .events
            .iter()
            .map(|e| {
                let ty = format_type(&e.ty);
                let espan = decl_ident_span(sf, tokens, e.span, &["event"], &e.name);
                let eid = register_decl(
                    index,
                    meta,
                    path,
                    e.name.clone(),
                    format!("{}.{}", comp.name, e.name),
                    "event",
                    espan,
                    Some(comp.name.clone()),
                    Some(ty.clone()),
                    format!("event {}: {ty}", e.name),
                );
                event_map.insert(e.name.clone(), (eid, comp.name.clone(), e.ty.clone()));
                (e.name.clone(), ty)
            })
            .collect();
        let slots: Vec<String> = comp.slots.iter().map(|s| s.name.clone()).collect();
        for st in &comp.state {
            let ty = format_type(&st.field.ty);
            let sspan = decl_ident_span(
                sf,
                tokens,
                st.field.span,
                &["state", "form"],
                &st.field.name,
            );
            let sid = register_decl(
                index,
                meta,
                path,
                st.field.name.clone(),
                format!("{}.{}", comp.name, st.field.name),
                "state",
                sspan,
                Some(comp.name.clone()),
                Some(ty.clone()),
                format!("state {}: {ty}", st.field.name),
            );
            comp_members.insert(
                st.field.name.clone(),
                (sid, "state".into(), Some(st.field.ty.clone())),
            );
        }
        for act in &comp.actions {
            let act_span = decl_ident_span(sf, tokens, act.span, &["action"], &act.name);
            let params: Vec<String> = act
                .parameters
                .iter()
                .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                .collect();
            let aid = register_decl(
                index,
                meta,
                path,
                act.name.clone(),
                format!("{}.{}", comp.name, act.name),
                "action",
                act_span,
                Some(comp.name.clone()),
                None,
                format!("action {}({})", act.name, params.join(", ")),
            );
            comp_members.insert(act.name.clone(), (aid, "action".into(), None));
        }
        meta.component_props.insert(comp_id.clone(), prop_map);
        meta.component_events.insert(comp_id, event_map);
        meta.component_members
            .insert((path.to_owned(), comp.name.clone()), comp_members);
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
        index_actor_declarations(path, sf, tokens, actor, index, meta);
    }
}

fn index_actor_declarations(
    path: &str,
    sf: &SourceFile,
    tokens: &[Token],
    actor: &Actor,
    index: &mut WorkspaceIndex,
    meta: &mut Pass1Meta,
) {
    let aspan = IdeSpan::from_ast_span(actor.span, Some(sf));
    let decl_span = decl_ident_span(sf, tokens, actor.span, &["headless", "actor"], &actor.name);
    let prefix = if actor.headless {
        "headless actor"
    } else {
        "actor"
    };
    register_decl(
        index,
        meta,
        path,
        actor.name.clone(),
        actor.name.clone(),
        "actor",
        decl_span,
        None,
        None,
        format!("{prefix} {}", actor.name),
    );

    let mut members = BTreeMap::new();
    let mut states = Vec::new();
    for st in &actor.state {
        let ty = format_type(&st.field.ty);
        states.push(st.field.name.clone());
        let sspan = decl_ident_span(
            sf,
            tokens,
            st.field.span,
            &["state", "form"],
            &st.field.name,
        );
        let sid = register_decl(
            index,
            meta,
            path,
            st.field.name.clone(),
            format!("{}.{}", actor.name, st.field.name),
            "state",
            sspan,
            Some(actor.name.clone()),
            Some(ty.clone()),
            format!("state {}: {ty}", st.field.name),
        );
        members.insert(
            st.field.name.clone(),
            (sid, "state".into(), Some(st.field.ty.clone())),
        );
    }

    let mut derived = Vec::new();
    for d in &actor.derived {
        let ty = format_type(&d.ty);
        derived.push(d.name.clone());
        let dspan = decl_ident_span(sf, tokens, d.span, &["derive"], &d.name);
        let did = register_decl(
            index,
            meta,
            path,
            d.name.clone(),
            format!("{}.{}", actor.name, d.name),
            "derived",
            dspan,
            Some(actor.name.clone()),
            Some(ty.clone()),
            format!("derive {}: {ty}", d.name),
        );
        members.insert(d.name.clone(), (did, "derived".into(), Some(d.ty.clone())));
    }

    let mut actions = Vec::new();
    for act in &actor.actions {
        actions.push(act.name.clone());
        let act_span = decl_ident_span(sf, tokens, act.span, &["action"], &act.name);
        let params: Vec<String> = act
            .parameters
            .iter()
            .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
            .collect();
        let aid = register_decl(
            index,
            meta,
            path,
            act.name.clone(),
            format!("{}.{}", actor.name, act.name),
            "action",
            act_span,
            Some(actor.name.clone()),
            None,
            format!("action {}({})", act.name, params.join(", ")),
        );
        members.insert(act.name.clone(), (aid, "action".into(), None));
    }

    let mut resources = Vec::new();
    for res in &actor.resources {
        let ty = format_type(&res.ty);
        resources.push(res.name.clone());
        let rspan = decl_ident_span(sf, tokens, res.span, &["resource"], &res.name);
        let rid = register_decl(
            index,
            meta,
            path,
            res.name.clone(),
            format!("{}.{}", actor.name, res.name),
            "resource",
            rspan,
            Some(actor.name.clone()),
            Some(ty.clone()),
            format!("resource {}: {ty} = {}", res.name, res.operation),
        );
        members.insert(
            res.name.clone(),
            (rid, "resource".into(), Some(res.ty.clone())),
        );
    }

    let surfaces: Vec<String> = actor.surfaces.iter().map(|s| s.slot.clone()).collect();
    meta.actor_members
        .insert((path.to_owned(), actor.name.clone()), members);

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

// ---------------------------------------------------------------------------
// Pass 1.5: Module Import & Export Graph Resolution
// ---------------------------------------------------------------------------

fn resolve_module_graph(
    files: &[IndexedFile],
    source_paths: &BTreeSet<String>,
    meta: &Pass1Meta,
    index: &mut WorkspaceIndex,
) {
    // Seed each file's module_bindings with its own local top-level declarations.
    for (file, decls) in &meta.file_decls {
        let entry = index.module_bindings.entry(file.clone()).or_default();
        for (name, id) in decls {
            entry.insert(
                name.clone(),
                ModuleBinding {
                    local_name: name.clone(),
                    target: Some(id.clone()),
                    via_alias: None,
                    import_edge_idx: None,
                    resolution_error: None,
                },
            );
        }
    }

    // Collect raw import / re-export / local export edges with exact token spans.
    for file in files {
        let local_decls = meta.file_decls.get(&file.path);

        for imp in &file.imports {
            let (target_file, path_err) = match modules::resolve_path(&file.path, &imp.path) {
                Ok(resolved) => {
                    if source_paths.contains(&resolved) {
                        (Some(resolved), None)
                    } else {
                        (
                            Some(resolved.clone()),
                            Some(format!("missing module `{resolved}`")),
                        )
                    }
                }
                Err(diag) => (None, Some(diag.message)),
            };

            for (orig, alias, spec_span) in &imp.names {
                let (imported_span, local_span, aliased) = parse_module_specifier_spans(
                    &file.source,
                    &file.tokens,
                    *spec_span,
                    orig,
                    alias,
                );
                index.import_edges.push(ModuleImportEdge {
                    file: file.path.clone(),
                    raw_specifier: imp.path.clone(),
                    target_file: target_file.clone(),
                    imported_name: orig.clone(),
                    local_name: alias.clone(),
                    aliased,
                    reexport: imp.reexport,
                    imported_span,
                    local_span,
                    spec_span: IdeSpan::from_ast_span(*spec_span, Some(&file.source)),
                    resolved_target: None,
                    alias_id: None,
                    resolution_error: path_err.clone(),
                });
            }
        }

        for (local, public, spec_span) in &file.exports {
            let (local_span, public_span, aliased) =
                parse_module_specifier_spans(&file.source, &file.tokens, *spec_span, local, public);
            let inline = !aliased
                && local_decls.and_then(|m| m.get(local)).is_some_and(|id| {
                    id.start_byte == local_span.start_byte && id.end_byte == local_span.end_byte
                });
            index.export_edges.push(ModuleExportEdge {
                file: file.path.clone(),
                local_name: local.clone(),
                public_name: public.clone(),
                aliased,
                inline,
                local_span,
                public_span,
                resolved_target: None,
                alias_id: None,
                resolution_error: None,
            });
        }
    }

    // Fixed-point resolution of module exports and imports (bounded to detect cycles).
    let max_iters = (index.import_edges.len() + index.export_edges.len() + 2).min(64);
    for _ in 0..max_iters {
        let mut changed = false;

        // 1. Resolve local export edges against `module_bindings[file]`.
        for edge in &mut index.export_edges {
            if edge.resolved_target.is_some() {
                continue;
            }
            if let Some(target_id) = index
                .module_bindings
                .get(&edge.file)
                .and_then(|b| b.get(&edge.local_name))
                .and_then(|mb| mb.target.clone())
            {
                edge.resolved_target = Some(target_id.clone());
                edge.resolution_error = None;
                let prev = index
                    .module_exports
                    .entry(edge.file.clone())
                    .or_default()
                    .insert(edge.public_name.clone(), target_id);
                if prev.is_none() {
                    changed = true;
                }
            }
        }

        // 2. Resolve import & re-export edges against `module_exports[target_file]`.
        for (edge_idx, edge) in index.import_edges.iter_mut().enumerate() {
            if edge.resolved_target.is_some() || edge.resolution_error.is_some() {
                continue;
            }
            let Some(target_file) = &edge.target_file else {
                continue;
            };
            if let Some(target_id) = index
                .module_exports
                .get(target_file)
                .and_then(|exports| exports.get(&edge.imported_name))
                .cloned()
            {
                edge.resolved_target = Some(target_id.clone());
                if edge.reexport {
                    let prev = index
                        .module_exports
                        .entry(edge.file.clone())
                        .or_default()
                        .insert(edge.local_name.clone(), target_id);
                    if prev.is_none() {
                        changed = true;
                    }
                } else {
                    let bindings = index.module_bindings.entry(edge.file.clone()).or_default();
                    let inserted = !bindings.contains_key(&edge.local_name);
                    bindings.insert(
                        edge.local_name.clone(),
                        ModuleBinding {
                            local_name: edge.local_name.clone(),
                            target: Some(target_id),
                            via_alias: None,
                            import_edge_idx: Some(edge_idx),
                            resolution_error: None,
                        },
                    );
                    if inserted {
                        changed = true;
                    }
                }
            }
        }

        if !changed {
            break;
        }
    }

    // Finalize unresolved errors, create alias declarations, and emit specifier references.
    for edge_idx in 0..index.import_edges.len() {
        let mut edge = index.import_edges[edge_idx].clone();
        if edge.resolved_target.is_none() && edge.resolution_error.is_none() {
            let reason = match &edge.target_file {
                Some(tf) => format!("`{tf}` does not export `{}`", edge.imported_name),
                None => format!("invalid import specifier `{}`", edge.raw_specifier),
            };
            edge.resolution_error = Some(reason.clone());
            if !edge.reexport {
                index
                    .module_bindings
                    .entry(edge.file.clone())
                    .or_default()
                    .entry(edge.local_name.clone())
                    .or_insert(ModuleBinding {
                        local_name: edge.local_name.clone(),
                        target: None,
                        via_alias: None,
                        import_edge_idx: Some(edge_idx),
                        resolution_error: Some(reason),
                    });
            }
        }

        let target_sig = edge
            .resolved_target
            .as_ref()
            .and_then(|id| find_decl_by_id(index, id))
            .map(|d| (d.signature.clone(), d.ty.clone()));

        if edge.aliased {
            // Left-hand name references the upstream exported target.
            index.references.push(SymbolReference {
                symbol: edge.imported_name.clone(),
                kind: ReferenceKind::TypeRef,
                file: edge.file.clone(),
                span: edge.imported_span,
                owner: None,
                target: edge.resolved_target.clone(),
                via_alias: None,
            });
            // Right-hand alias is a local/export alias declaration.
            let alias_kind = if edge.reexport {
                "export_alias"
            } else {
                "import_alias"
            };
            let qname = format!("{}::{alias_kind}::{}", edge.file, edge.local_name);
            let alias_id = SymbolId::new(&edge.file, alias_kind, &qname, edge.local_span);
            let sig = match &target_sig {
                Some((s, _)) => format!("{alias_kind} {} -> {s}", edge.local_name),
                None => format!("{alias_kind} {}", edge.local_name),
            };
            index.local_symbols.push(SymbolDecl {
                id: alias_id.clone(),
                name: edge.local_name.clone(),
                qualified_name: qname,
                kind: alias_kind.into(),
                file: edge.file.clone(),
                span: edge.local_span,
                owner: None,
                ty: target_sig.and_then(|(_, t)| t),
                signature: sig,
            });
            index.references.push(SymbolReference {
                symbol: edge.local_name.clone(),
                kind: ReferenceKind::Declaration,
                file: edge.file.clone(),
                span: edge.local_span,
                owner: None,
                target: Some(alias_id.clone()),
                via_alias: None,
            });
            if let Some(target_id) = &edge.resolved_target {
                index
                    .alias_targets
                    .insert(alias_id.clone(), target_id.clone());
            }
            edge.alias_id = Some(alias_id.clone());
            if !edge.reexport
                && let Some(mb) = index
                    .module_bindings
                    .get_mut(&edge.file)
                    .and_then(|b| b.get_mut(&edge.local_name))
            {
                mb.via_alias = Some(alias_id);
            }
        } else {
            // Unaliased import or re-export: single specifier token referencing the target.
            index.references.push(SymbolReference {
                symbol: edge.imported_name.clone(),
                kind: ReferenceKind::TypeRef,
                file: edge.file.clone(),
                span: edge.imported_span,
                owner: None,
                target: edge.resolved_target.clone(),
                via_alias: None,
            });
        }

        index.import_edges[edge_idx] = edge;
    }

    for edge_idx in 0..index.export_edges.len() {
        let mut edge = index.export_edges[edge_idx].clone();
        if edge.resolved_target.is_none() && edge.resolution_error.is_none() {
            edge.resolution_error = Some(format!(
                "`{}` cannot export unknown name `{}`",
                edge.file, edge.local_name
            ));
        }

        if !edge.inline {
            // Check if the exported local name itself came from a local import alias.
            let local_via_alias = index
                .module_bindings
                .get(&edge.file)
                .and_then(|b| b.get(&edge.local_name))
                .and_then(|mb| mb.via_alias.clone());
            index.references.push(SymbolReference {
                symbol: edge.local_name.clone(),
                kind: ReferenceKind::TypeRef,
                file: edge.file.clone(),
                span: edge.local_span,
                owner: None,
                target: edge.resolved_target.clone(),
                via_alias: local_via_alias,
            });
            if edge.aliased {
                let target_sig = edge
                    .resolved_target
                    .as_ref()
                    .and_then(|id| find_decl_by_id(index, id))
                    .map(|d| (d.signature.clone(), d.ty.clone()));
                let qname = format!("{}::export_alias::{}", edge.file, edge.public_name);
                let alias_id = SymbolId::new(&edge.file, "export_alias", &qname, edge.public_span);
                let sig = match &target_sig {
                    Some((s, _)) => format!("export_alias {} -> {s}", edge.public_name),
                    None => format!("export_alias {}", edge.public_name),
                };
                index.local_symbols.push(SymbolDecl {
                    id: alias_id.clone(),
                    name: edge.public_name.clone(),
                    qualified_name: qname,
                    kind: "export_alias".into(),
                    file: edge.file.clone(),
                    span: edge.public_span,
                    owner: None,
                    ty: target_sig.and_then(|(_, t)| t),
                    signature: sig,
                });
                index.references.push(SymbolReference {
                    symbol: edge.public_name.clone(),
                    kind: ReferenceKind::Declaration,
                    file: edge.file.clone(),
                    span: edge.public_span,
                    owner: None,
                    target: Some(alias_id.clone()),
                    via_alias: None,
                });
                if let Some(target_id) = &edge.resolved_target {
                    index
                        .alias_targets
                        .insert(alias_id.clone(), target_id.clone());
                }
                edge.alias_id = Some(alias_id);
            }
        }
        index.export_edges[edge_idx] = edge;
    }
}

// ---------------------------------------------------------------------------
// Pass 2: Typed, Lexically-Scoped Reference Indexing
// ---------------------------------------------------------------------------

struct LocalBinding {
    id: SymbolId,
    ty: Option<ResolvedType>,
}

struct ScopeCtx<'a> {
    file: &'a IndexedFile,
    meta: &'a Pass1Meta,
    owner_name: Option<String>,
    owner_is_component: bool,
    scope_group: String,
    frames: Vec<BTreeMap<String, LocalBinding>>,
}

impl<'a> ScopeCtx<'a> {
    fn new(file: &'a IndexedFile, meta: &'a Pass1Meta) -> Self {
        Self {
            file,
            meta,
            owner_name: None,
            owner_is_component: false,
            scope_group: file.path.clone(),
            frames: Vec::new(),
        }
    }

    fn push_frame(&mut self) {
        self.frames.push(BTreeMap::new());
    }

    fn pop_frame(&mut self) {
        self.frames.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn define_local(
        &mut self,
        index: &mut WorkspaceIndex,
        name: &str,
        kind: &str,
        span: IdeSpan,
        scope_range: (usize, usize),
        ast_ty: Option<&Type>,
        resolved_ty: Option<ResolvedType>,
    ) -> SymbolId {
        let qname = format!("{}.{}", self.scope_group, name);
        let id = SymbolId::new(&self.file.path, kind, &qname, span);
        let ty_str = ast_ty.map(format_type).or_else(|| {
            resolved_ty
                .as_ref()
                .and_then(|rt| self.format_resolved_type(rt))
        });
        let sig = match &ty_str {
            Some(t) => format!("{kind} {name}: {t}"),
            None => format!("{kind} {name}"),
        };
        index.local_symbols.push(SymbolDecl {
            id: id.clone(),
            name: name.to_owned(),
            qualified_name: qname,
            kind: kind.to_owned(),
            file: self.file.path.clone(),
            span,
            owner: Some(self.scope_group.clone()),
            ty: ty_str,
            signature: sig,
        });
        index.references.push(SymbolReference {
            symbol: name.to_owned(),
            kind: ReferenceKind::Declaration,
            file: self.file.path.clone(),
            span,
            owner: Some(self.scope_group.clone()),
            target: Some(id.clone()),
            via_alias: None,
        });
        index.local_scopes.push(LocalScopeEntry {
            file: self.file.path.clone(),
            scope_start: scope_range.0,
            scope_end: scope_range.1,
            decl_id: id.clone(),
            name: name.to_owned(),
            scope_group: self.scope_group.clone(),
        });
        let final_ty = resolved_ty.or_else(|| ast_ty.and_then(|t| self.resolve_ast_type(index, t)));
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(
                name.to_owned(),
                LocalBinding {
                    id: id.clone(),
                    ty: final_ty,
                },
            );
        }
        id
    }

    fn format_resolved_type(&self, rt: &ResolvedType) -> Option<String> {
        match rt {
            ResolvedType::Record(id) | ResolvedType::Union(id) | ResolvedType::Store(id) => {
                self.meta.decl_names.get(id).map(|(n, _)| n.clone())
            }
            ResolvedType::List(inner) => {
                Some(format!("list<{}>", self.format_resolved_type(inner)?))
            }
            ResolvedType::Option(inner) => {
                Some(format!("option<{}>", self.format_resolved_type(inner)?))
            }
            ResolvedType::Patch(inner) => {
                Some(format!("patch<{}>", self.format_resolved_type(inner)?))
            }
            ResolvedType::Outcome(inner) => {
                Some(format!("outcome<{}>", self.format_resolved_type(inner)?))
            }
            ResolvedType::Form(inner) => {
                Some(format!("form<{}>", self.format_resolved_type(inner)?))
            }
            _ => None,
        }
    }

    fn lookup_module_binding<'b>(
        &self,
        index: &'b WorkspaceIndex,
        name: &str,
    ) -> Option<&'b ModuleBinding> {
        index
            .module_bindings
            .get(&self.file.path)
            .and_then(|m| m.get(name))
    }

    fn resolve_module_symbol(
        &self,
        index: &WorkspaceIndex,
        name: &str,
    ) -> (Option<SymbolId>, Option<SymbolId>) {
        if let Some(mb) = self.lookup_module_binding(index, name) {
            return (mb.target.clone(), mb.via_alias.clone());
        }
        (None, None)
    }

    fn resolve_ast_type(&self, index: &WorkspaceIndex, ty: &Type) -> Option<ResolvedType> {
        resolve_ast_type_in_file(index, self.meta, &self.file.path, ty)
    }

    fn resolve_owner_member(
        &self,
        index: &WorkspaceIndex,
        name: &str,
        allowed_kinds: &[&str],
    ) -> Option<(SymbolId, Option<ResolvedType>)> {
        let owner = self.owner_name.as_deref()?;
        let members = if self.owner_is_component {
            self.meta
                .component_members
                .get(&(self.file.path.clone(), owner.to_owned()))?
        } else {
            self.meta
                .actor_members
                .get(&(self.file.path.clone(), owner.to_owned()))?
        };
        let (id, kind, ast_ty) = members.get(name)?;
        if !allowed_kinds.is_empty() && !allowed_kinds.contains(&kind.as_str()) {
            return None;
        }
        let rty = ast_ty
            .as_ref()
            .and_then(|t| self.resolve_ast_type(index, t));
        Some((id.clone(), rty))
    }

    /// Resolves a value identifier in expression scope:
    /// innermost lexical local -> outer locals -> enclosing actor/component member -> store -> module binding.
    fn resolve_value_name(
        &self,
        index: &WorkspaceIndex,
        name: &str,
    ) -> (
        Option<SymbolId>,
        Option<SymbolId>,
        Option<String>,
        Option<ResolvedType>,
    ) {
        // 1. Lexical frames (innermost shadows outer and shadows actor/component state!).
        for frame in self.frames.iter().rev() {
            if let Some(binding) = frame.get(name) {
                return (
                    Some(binding.id.clone()),
                    None,
                    Some(self.scope_group.clone()),
                    binding.ty.clone(),
                );
            }
        }
        // 2. Enclosing actor/component member.
        if let Some((id, rty)) =
            self.resolve_owner_member(index, name, &["state", "derived", "resource", "prop"])
        {
            return (Some(id), None, self.owner_name.clone(), rty);
        }
        // 3. Module-level binding (store, asset, etc.).
        if let Some(mb) = self.lookup_module_binding(index, name) {
            let rty = mb.target.as_ref().and_then(|id| {
                let kind = self.meta.decl_names.get(id).map(|(_, k)| k.as_str());
                match kind {
                    Some("store") => Some(ResolvedType::Store(id.clone())),
                    Some("record") => Some(ResolvedType::Record(id.clone())),
                    Some("union") => Some(ResolvedType::Union(id.clone())),
                    _ => None,
                }
            });
            return (mb.target.clone(), mb.via_alias.clone(), None, rty);
        }
        (None, None, None, None)
    }
}

fn resolve_ast_type_in_file(
    index: &WorkspaceIndex,
    meta: &Pass1Meta,
    file: &str,
    ty: &Type,
) -> Option<ResolvedType> {
    match ty {
        Type::Text => Some(ResolvedType::Text),
        Type::Number => Some(ResolvedType::Number),
        Type::Bool => Some(ResolvedType::Bool),
        Type::Record(name) => {
            let id = index
                .module_bindings
                .get(file)
                .and_then(|b| b.get(name))
                .and_then(|mb| mb.target.clone())?;
            let kind = meta.decl_names.get(&id).map(|(_, k)| k.as_str());
            match kind {
                Some("scalar") => Some(ResolvedType::Scalar(id)),
                Some("union") => Some(ResolvedType::Union(id)),
                Some("record") => Some(ResolvedType::Record(id)),
                _ => Some(ResolvedType::Primitive),
            }
        }
        Type::Application(app) => {
            let id = index
                .module_bindings
                .get(file)
                .and_then(|b| b.get(&app.name))
                .and_then(|mb| mb.target.clone())?;
            let kind = meta.decl_names.get(&id).map(|(_, k)| k.as_str());
            match kind {
                Some("union") => Some(ResolvedType::Union(id)),
                Some("record") => Some(ResolvedType::Record(id)),
                _ => Some(ResolvedType::Primitive),
            }
        }
        Type::List(inner) => Some(ResolvedType::List(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Option(inner) => Some(ResolvedType::Option(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Patch(inner) => Some(ResolvedType::Patch(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Outcome(inner) => Some(ResolvedType::Outcome(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Form(inner) => Some(ResolvedType::Form(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Submission(inner) => Some(ResolvedType::Submission(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Issue(inner) => Some(ResolvedType::Issue(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Flags(inner) => Some(ResolvedType::Flags(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::Snapshot(inner) => Some(ResolvedType::Snapshot(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        Type::QueryEntry(inner) => Some(ResolvedType::QueryEntry(Box::new(
            resolve_ast_type_in_file(index, meta, file, inner).unwrap_or(ResolvedType::Primitive),
        ))),
        _ => Some(ResolvedType::Primitive),
    }
}

fn index_program_references(
    file: &IndexedFile,
    program: &Program,
    meta: &Pass1Meta,
    index: &mut WorkspaceIndex,
) {
    let ctx = ScopeCtx::new(file, meta);

    // Store field type references and record-literal initializers.
    for store in &program.data {
        for field in &store.fields {
            record_type_refs_after_symbol(&ctx, &field.ty, field.span, ':', None, index);
            if let Some(rty) = ctx.resolve_ast_type(index, &field.ty) {
                index_initializer_field_refs(&ctx, field.span, &rty, index);
            }
        }
    }

    // Capabilities: `capability <name> writes <store>.<field>;`.
    for cap in &program.capabilities {
        let toks = tokens_for_ast_span(&file.source, &file.tokens, cap.span);
        if let Some(writes_pos) = toks
            .iter()
            .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "writes"))
            && let Some(store_tok) = toks.get(writes_pos + 1)
            && matches!(&store_tok.kind, TokKind::Ident(s) if s == &cap.store)
        {
            let (store_id, via_alias) = ctx.resolve_module_symbol(index, &cap.store);
            index.references.push(SymbolReference {
                symbol: cap.store.clone(),
                kind: ReferenceKind::Write,
                file: file.path.clone(),
                span: token_to_ide_span(&file.source, store_tok),
                owner: None,
                target: store_id.clone(),
                via_alias,
            });
            if let Some(field_tok) = toks.get(writes_pos + 3)
                && matches!(
                    toks.get(writes_pos + 2).map(|t| &t.kind),
                    Some(TokKind::Symbol('.'))
                )
                && matches!(&field_tok.kind, TokKind::Ident(f) if f == &cap.field)
            {
                let field_id = store_id.as_ref().and_then(|sid| {
                    meta.store_fields
                        .get(sid)
                        .and_then(|fm| fm.get(&cap.field))
                        .map(|(fid, _, _)| fid.clone())
                });
                index.references.push(SymbolReference {
                    symbol: cap.field.clone(),
                    kind: ReferenceKind::Write,
                    file: file.path.clone(),
                    span: token_to_ide_span(&file.source, field_tok),
                    owner: Some(cap.store.clone()),
                    target: field_id,
                    via_alias: None,
                });
            }
        }
    }

    // Operations input/output type references.
    for op in &program.operations {
        record_type_refs_after_symbol(&ctx, &op.input, op.span, '(', None, index);
        record_type_refs_after_arrow(&ctx, &op.output, op.span, None, index);
    }

    // Record field type references.
    for rec in &program.records {
        for f in &rec.fields {
            record_type_refs_after_symbol(&ctx, &f.ty, f.span, ':', None, index);
        }
    }

    // Union variant payload type references.
    for un in &program.unions {
        for (i, (_, payload)) in un.variants.iter().enumerate() {
            if let Some(p) = payload {
                let vspan = un.variant_spans.get(i).copied().unwrap_or(un.span);
                record_type_refs_after_symbol(&ctx, p, vspan, '(', None, index);
            }
        }
    }

    // Pure functions.
    for func in &program.functions {
        index_function_references(file, meta, func, index);
    }

    // Components.
    for comp in &program.components {
        index_component_references(file, meta, comp, index);
    }

    // Actors.
    for actor in &program.actors {
        index_actor_references(file, meta, actor, index);
    }
}

fn index_function_references(
    file: &IndexedFile,
    meta: &Pass1Meta,
    func: &Function,
    index: &mut WorkspaceIndex,
) {
    let mut ctx = ScopeCtx::new(file, meta);
    ctx.scope_group = func.name.clone();
    ctx.push_frame();

    let fallback_range = func
        .span
        .range
        .map_or((0, file.source.text().len()), |r| (r.start, r.end));
    let scope_range = func
        .body
        .span
        .range
        .map_or(fallback_range, |r| (r.start, r.end));
    for param in &func.parameters {
        let pspan = decl_ident_span(&file.source, &file.tokens, param.span, &[], &param.name);
        record_type_refs_after_symbol(&ctx, &param.ty, param.span, ':', None, index);
        ctx.define_local(
            index,
            &param.name,
            "param",
            pspan,
            scope_range,
            Some(&param.ty),
            None,
        );
    }
    record_type_refs_after_arrow(&ctx, &func.result, func.span, None, index);
    walk_expr_refs(&mut ctx, &func.body, index);
    ctx.pop_frame();
}

fn index_component_references(
    file: &IndexedFile,
    meta: &Pass1Meta,
    comp: &Component,
    index: &mut WorkspaceIndex,
) {
    let mut ctx = ScopeCtx::new(file, meta);
    ctx.owner_name = Some(comp.name.clone());
    ctx.owner_is_component = true;
    ctx.scope_group = comp.name.clone();

    for p in &comp.props {
        record_type_refs_after_symbol(&ctx, &p.ty, p.span, ':', Some(&comp.name), index);
    }
    for e in &comp.events {
        record_type_refs_after_symbol(&ctx, &e.ty, e.span, ':', Some(&comp.name), index);
    }
    for st in &comp.state {
        record_type_refs_after_symbol(
            &ctx,
            &st.field.ty,
            st.field.span,
            ':',
            Some(&comp.name),
            index,
        );
        if let Some(rty) = ctx.resolve_ast_type(index, &st.field.ty) {
            index_initializer_field_refs(&ctx, st.field.span, &rty, index);
        }
    }
    for default_expr in comp.defaults.values() {
        walk_expr_refs(&mut ctx, default_expr, index);
    }
    for act in &comp.actions {
        index_action_references(&mut ctx, &comp.name, act, index);
    }
    walk_nodes_refs(&mut ctx, &comp.view, index);
}

fn index_actor_references(
    file: &IndexedFile,
    meta: &Pass1Meta,
    actor: &Actor,
    index: &mut WorkspaceIndex,
) {
    let mut ctx = ScopeCtx::new(file, meta);
    ctx.owner_name = Some(actor.name.clone());
    ctx.owner_is_component = false;
    ctx.scope_group = actor.name.clone();

    // Index `reads s1, s2;` and `uses c1, c2;` clauses via exact actor-body tokens.
    index_actor_clause_refs(&ctx, actor, index);

    for st in &actor.state {
        record_type_refs_after_symbol(
            &ctx,
            &st.field.ty,
            st.field.span,
            ':',
            Some(&actor.name),
            index,
        );
        if let Some(rty) = ctx.resolve_ast_type(index, &st.field.ty) {
            index_initializer_field_refs(&ctx, st.field.span, &rty, index);
        }
    }
    for d in &actor.derived {
        record_type_refs_after_symbol(&ctx, &d.ty, d.span, ':', Some(&actor.name), index);
        walk_expr_refs(&mut ctx, &d.value, index);
    }
    for act in &actor.actions {
        index_action_references(&mut ctx, &actor.name, act, index);
    }
    for res in &actor.resources {
        record_type_refs_after_symbol(&ctx, &res.ty, res.span, ':', Some(&actor.name), index);
        let toks = tokens_for_ast_span(&file.source, &file.tokens, res.span);
        if let Some(eq_pos) = toks.iter().position(|t| t.kind == TokKind::Symbol('='))
            && let Some(op_tok) = toks[eq_pos + 1..]
                .iter()
                .find(|t| matches!(&t.kind, TokKind::Ident(w) if w == &res.operation))
        {
            let (op_id, via_alias) = ctx.resolve_module_symbol(index, &res.operation);
            index.references.push(SymbolReference {
                symbol: res.operation.clone(),
                kind: ReferenceKind::CapabilityInvoke,
                file: file.path.clone(),
                span: token_to_ide_span(&file.source, op_tok),
                owner: Some(actor.name.clone()),
                target: op_id,
                via_alias,
            });
        }
        walk_expr_refs(&mut ctx, &res.argument, index);
        if let Some(when) = &res.when {
            walk_expr_refs(&mut ctx, when, index);
        }
        if let Some(watch) = &res.watch {
            walk_expr_refs(&mut ctx, watch, index);
        }
    }

    walk_nodes_refs(&mut ctx, &actor.view, index);
    for surface in &actor.surfaces {
        walk_nodes_refs(&mut ctx, &surface.view, index);
    }
}

fn index_actor_clause_refs(ctx: &ScopeCtx<'_>, actor: &Actor, index: &mut WorkspaceIndex) {
    let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, actor.span);
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < toks.len() {
        match &toks[i].kind {
            TokKind::Symbol('{') => depth += 1,
            TokKind::Symbol('}') => depth = depth.saturating_sub(1),
            TokKind::Ident(kw) if depth == 1 && (kw == "reads" || kw == "uses") => {
                let ref_kind = if kw == "reads" {
                    ReferenceKind::Read
                } else {
                    ReferenceKind::CapabilityInvoke
                };
                i += 1;
                while i < toks.len() {
                    match &toks[i].kind {
                        TokKind::Symbol(';') => break,
                        TokKind::Symbol(',') => {}
                        TokKind::Ident(name) => {
                            let (target, via_alias) = ctx.resolve_module_symbol(index, name);
                            index.references.push(SymbolReference {
                                symbol: name.clone(),
                                kind: ref_kind,
                                file: ctx.file.path.clone(),
                                span: token_to_ide_span(&ctx.file.source, &toks[i]),
                                owner: Some(actor.name.clone()),
                                target,
                                via_alias,
                            });
                        }
                        _ => break,
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn index_action_references(
    ctx: &mut ScopeCtx<'_>,
    owner: &str,
    act: &crate::ast::Action,
    index: &mut WorkspaceIndex,
) {
    let prev_group = std::mem::replace(&mut ctx.scope_group, format!("{owner}.{}", act.name));
    ctx.push_frame();

    let act_range = act
        .span
        .range
        .map_or((0, ctx.file.source.text().len()), |r| (r.start, r.end));
    let scope_range = find_action_body_range(&ctx.file.tokens, act.span, act_range);
    for param in &act.parameters {
        let pspan = decl_ident_span(
            &ctx.file.source,
            &ctx.file.tokens,
            param.span,
            &[],
            &param.name,
        );
        record_type_refs_after_symbol(ctx, &param.ty, param.span, ':', Some(owner), index);
        ctx.define_local(
            index,
            &param.name,
            "param",
            pspan,
            scope_range,
            Some(&param.ty),
            None,
        );
    }

    walk_stmt_block(ctx, &act.body, scope_range.1, index);
    ctx.pop_frame();
    ctx.scope_group = prev_group;
}

fn record_type_refs_after_symbol(
    ctx: &ScopeCtx<'_>,
    ty: &Type,
    enclosing: Span,
    delim: char,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, enclosing);
    if let Some(pos) = toks.iter().position(|t| t.kind == TokKind::Symbol(delim)) {
        let mut cursor = pos + 1;
        record_type_refs_tokens(ctx, ty, &toks, &mut cursor, owner, index);
    }
}

fn index_initializer_field_refs(
    ctx: &ScopeCtx<'_>,
    field_span: Span,
    rty: &ResolvedType,
    index: &mut WorkspaceIndex,
) {
    let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, field_span);
    if let Some(eq_pos) = toks.iter().position(|t| t.kind == TokKind::Symbol('=')) {
        let mut cursor = eq_pos + 1;
        walk_value_literal_tokens(ctx, &toks, &mut cursor, Some(rty), index);
    }
}

fn walk_value_literal_tokens(
    ctx: &ScopeCtx<'_>,
    toks: &[Token],
    cursor: &mut usize,
    expected_ty: Option<&ResolvedType>,
    index: &mut WorkspaceIndex,
) {
    let Some(tok) = toks.get(*cursor) else {
        return;
    };
    let unwrapped = match expected_ty {
        Some(ResolvedType::Option(inner))
        | Some(ResolvedType::Form(inner))
        | Some(ResolvedType::Patch(inner)) => Some(inner.as_ref()),
        other => other,
    };
    match &tok.kind {
        TokKind::Symbol('{') => {
            let rec_id = match unwrapped {
                Some(ResolvedType::Record(id)) => Some(id),
                _ => None,
            };
            *cursor += 1;
            while *cursor < toks.len() {
                if toks[*cursor].kind == TokKind::Symbol('}') {
                    *cursor += 1;
                    break;
                }
                let field_tok = &toks[*cursor];
                let field_name = match &field_tok.kind {
                    TokKind::Ident(name) => name.clone(),
                    _ => {
                        *cursor += 1;
                        continue;
                    }
                };
                *cursor += 1;
                if toks.get(*cursor).map(|t| &t.kind) == Some(&TokKind::Symbol(':')) {
                    *cursor += 1;
                }
                let (fid, rname, next_ty) = rec_id
                    .and_then(|rid| {
                        ctx.meta
                            .record_fields
                            .get(rid)
                            .and_then(|fm| fm.get(&field_name))
                            .map(|(fid, rname, fty)| {
                                (
                                    Some(fid.clone()),
                                    Some(rname.clone()),
                                    resolve_ast_type_in_file(index, ctx.meta, &rid.file, fty),
                                )
                            })
                    })
                    .unwrap_or((None, None, None));
                if fid.is_some() {
                    index.references.push(SymbolReference {
                        symbol: field_name,
                        kind: ReferenceKind::Write,
                        file: ctx.file.path.clone(),
                        span: token_to_ide_span(&ctx.file.source, field_tok),
                        owner: rname,
                        target: fid,
                        via_alias: None,
                    });
                }
                walk_value_literal_tokens(ctx, toks, cursor, next_ty.as_ref(), index);
                if toks.get(*cursor).map(|t| &t.kind) == Some(&TokKind::Symbol(',')) {
                    *cursor += 1;
                }
            }
        }
        TokKind::Symbol('[') => {
            let elem_ty = match unwrapped {
                Some(ResolvedType::List(inner)) => Some(inner.as_ref()),
                _ => None,
            };
            *cursor += 1;
            while *cursor < toks.len() {
                if toks[*cursor].kind == TokKind::Symbol(']') {
                    *cursor += 1;
                    break;
                }
                walk_value_literal_tokens(ctx, toks, cursor, elem_ty, index);
                if toks.get(*cursor).map(|t| &t.kind) == Some(&TokKind::Symbol(',')) {
                    *cursor += 1;
                }
            }
        }
        TokKind::Symbol('-') => {
            *cursor += 1;
            if *cursor < toks.len() {
                *cursor += 1;
            }
        }
        _ => {
            *cursor += 1;
        }
    }
}

fn record_type_refs_after_arrow(
    ctx: &ScopeCtx<'_>,
    ty: &Type,
    enclosing: Span,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, enclosing);
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].kind == TokKind::Symbol('-') && toks[i + 1].kind == TokKind::Symbol('>') {
            let mut cursor = i + 2;
            record_type_refs_tokens(ctx, ty, &toks, &mut cursor, owner, index);
            return;
        }
    }
}

fn record_type_refs_tokens(
    ctx: &ScopeCtx<'_>,
    ty: &Type,
    toks: &[Token],
    cursor: &mut usize,
    owner: Option<&str>,
    index: &mut WorkspaceIndex,
) {
    match ty {
        Type::Record(name) => {
            if let Some(pos) = toks[*cursor..]
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
            {
                let tok = &toks[*cursor + pos];
                *cursor += pos + 1;
                let (target, via_alias) = ctx.resolve_module_symbol(index, name);
                index.references.push(SymbolReference {
                    symbol: name.clone(),
                    kind: ReferenceKind::TypeRef,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, tok),
                    owner: owner.map(str::to_owned),
                    target,
                    via_alias,
                });
            }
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
        | Type::QueryEntry(inner) => {
            if let Some(lt) = toks[*cursor..]
                .iter()
                .position(|t| t.kind == TokKind::Symbol('<'))
            {
                *cursor += lt + 1;
            }
            record_type_refs_tokens(ctx, inner, toks, cursor, owner, index);
        }
        Type::Application(app) => {
            if let Some(pos) = toks[*cursor..]
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == &app.name))
            {
                let tok = &toks[*cursor + pos];
                *cursor += pos + 1;
                let (target, via_alias) = ctx.resolve_module_symbol(index, &app.name);
                index.references.push(SymbolReference {
                    symbol: app.name.clone(),
                    kind: ReferenceKind::TypeRef,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, tok),
                    owner: owner.map(str::to_owned),
                    target,
                    via_alias,
                });
            }
            for arg in &app.arguments {
                record_type_refs_tokens(ctx, arg, toks, cursor, owner, index);
            }
        }
        _ => {}
    }
}

fn walk_stmt_block(
    ctx: &mut ScopeCtx<'_>,
    stmts: &[Statement],
    block_end: usize,
    index: &mut WorkspaceIndex,
) {
    ctx.push_frame();
    for stmt in stmts {
        walk_stmt_refs(ctx, stmt, block_end, index);
    }
    ctx.pop_frame();
}

fn resolve_state_path_write(
    ctx: &ScopeCtx<'_>,
    span: Span,
    keyword: &str,
    path: &[String],
    index: &mut WorkspaceIndex,
) -> Option<ResolvedType> {
    let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, span);
    let mut cursor = toks
        .iter()
        .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == keyword))
        .map_or(0, |p| p + 1);

    let first = path.first()?;
    let first_tok = toks
        .get(cursor)
        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == first))?;
    cursor += 1;

    // `set` / `update` target root is ALWAYS actor/component state (never local bindings).
    let (state_id, mut cur_ty) = match ctx.resolve_owner_member(index, first, &["state"]) {
        Some((id, ty)) => (Some(id), ty),
        None => (None, None),
    };
    index.references.push(SymbolReference {
        symbol: first.clone(),
        kind: ReferenceKind::Write,
        file: ctx.file.path.clone(),
        span: token_to_ide_span(&ctx.file.source, first_tok),
        owner: ctx.owner_name.clone(),
        target: state_id,
        via_alias: None,
    });

    for seg in &path[1..] {
        if toks.get(cursor).map(|t| &t.kind) == Some(&TokKind::Symbol('.')) {
            cursor += 1;
        }
        let Some(seg_tok) = toks
            .get(cursor)
            .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == seg))
        else {
            break;
        };
        cursor += 1;
        let (field_id, owner_name, next_ty) =
            resolve_member_on_type(ctx, cur_ty.as_ref(), seg, index);
        index.references.push(SymbolReference {
            symbol: seg.clone(),
            kind: ReferenceKind::Write,
            file: ctx.file.path.clone(),
            span: token_to_ide_span(&ctx.file.source, seg_tok),
            owner: owner_name,
            target: field_id,
            via_alias: None,
        });
        cur_ty = next_ty;
    }

    cur_ty
}

fn walk_stmt_refs(
    ctx: &mut ScopeCtx<'_>,
    stmt: &Statement,
    block_end: usize,
    index: &mut WorkspaceIndex,
) {
    match stmt {
        Statement::Set {
            span,
            path: target,
            value,
        } => {
            resolve_state_path_write(ctx, *span, "set", target, index);
            walk_expr_refs(ctx, value, index);
        }
        Statement::Update {
            span,
            path: target,
            binding,
            value,
        } => {
            let target_ty = resolve_state_path_write(ctx, *span, "update", target, index);
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            let bind_span = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "using"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == binding))
                .map(|t| token_to_ide_span(&ctx.file.source, t));
            ctx.push_frame();
            if let Some(bspan) = bind_span {
                let stmt_end = span.range.map_or(block_end, |r| r.end);
                let srange = value
                    .span
                    .range
                    .map_or((bspan.end_byte, stmt_end), |r| (r.start, r.end));
                ctx.define_local(index, binding, "local", bspan, srange, None, target_ty);
            }
            walk_expr_refs(ctx, value, index);
            ctx.pop_frame();
        }
        Statement::Invoke {
            span,
            capability,
            argument,
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            if let Some(cap_tok) = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "invoke"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == capability))
            {
                let (cap_id, via_alias) = ctx.resolve_module_symbol(index, capability);
                index.references.push(SymbolReference {
                    symbol: capability.clone(),
                    kind: ReferenceKind::CapabilityInvoke,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, cap_tok),
                    owner: ctx.owner_name.clone(),
                    target: cap_id,
                    via_alias,
                });
            }
            walk_expr_refs(ctx, argument, index);
        }
        Statement::Await {
            span,
            settled,
            name,
            capability,
            argument,
        } => {
            // Evaluate argument in the outer scope BEFORE binding `name`.
            walk_expr_refs(ctx, argument, index);

            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            let mut cap_tok: Option<&Token> = None;
            let mut bind_tok: Option<&Token> = None;
            if *settled {
                // `await settled <name> = <capability>(...)`
                if let Some(spos) = toks
                    .iter()
                    .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "settled"))
                {
                    if let Some(n) = name {
                        bind_tok = toks
                            .get(spos + 1)
                            .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == n));
                    }
                    if let Some(eq) = toks[spos..]
                        .iter()
                        .position(|t| t.kind == TokKind::Symbol('='))
                    {
                        cap_tok = toks
                            .get(spos + eq + 1)
                            .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == capability));
                    }
                }
            } else if let Some(n) = name {
                // `let <name> = await <capability>(...)`
                if let Some(lpos) = toks
                    .iter()
                    .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "let"))
                {
                    bind_tok = toks
                        .get(lpos + 1)
                        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == n));
                }
                if let Some(apos) = toks
                    .iter()
                    .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "await"))
                {
                    cap_tok = toks
                        .get(apos + 1)
                        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == capability));
                }
            } else if let Some(apos) = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "await"))
            {
                cap_tok = toks
                    .get(apos + 1)
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == capability));
            }

            if let Some(ct) = cap_tok {
                let (cap_id, via_alias) = ctx.resolve_module_symbol(index, capability);
                index.references.push(SymbolReference {
                    symbol: capability.clone(),
                    kind: ReferenceKind::CapabilityInvoke,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ct),
                    owner: ctx.owner_name.clone(),
                    target: cap_id,
                    via_alias,
                });
            }

            if let (Some(bind_name), Some(bt)) = (name, bind_tok) {
                let op_out_ast = ctx
                    .meta
                    .operations
                    .get(&(ctx.file.path.clone(), capability.clone()))
                    .map(|(_, _, out)| out.clone());
                let resolved_ty = op_out_ast.as_ref().and_then(|out| {
                    let base = ctx.resolve_ast_type(index, out)?;
                    if *settled {
                        Some(ResolvedType::Outcome(Box::new(base)))
                    } else {
                        Some(base)
                    }
                });
                let bspan = token_to_ide_span(&ctx.file.source, bt);
                let stmt_end = span.range.map_or(bspan.end_byte, |r| r.end);
                let lifetime_start = stmt_end.min(block_end);
                ctx.define_local(
                    index,
                    bind_name,
                    "local",
                    bspan,
                    (lifetime_start, block_end),
                    op_out_ast.as_ref(),
                    resolved_ty,
                );
            }
        }
        Statement::InvokeUpdate {
            span,
            capability,
            binding,
            value,
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            if let Some(cap_tok) = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "invoke"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == capability))
            {
                let (cap_id, via_alias) = ctx.resolve_module_symbol(index, capability);
                index.references.push(SymbolReference {
                    symbol: capability.clone(),
                    kind: ReferenceKind::CapabilityInvoke,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, cap_tok),
                    owner: ctx.owner_name.clone(),
                    target: cap_id,
                    via_alias,
                });
            }
            let bind_ty = ctx
                .meta
                .capabilities
                .get(&(ctx.file.path.clone(), capability.clone()))
                .and_then(|(_, store_name, field_name)| {
                    let (store_id, _) = ctx.resolve_module_symbol(index, store_name);
                    let sid = store_id?;
                    let (_, _, fty) = ctx.meta.store_fields.get(&sid)?.get(field_name)?;
                    resolve_ast_type_in_file(index, ctx.meta, &sid.file, fty)
                });
            let bind_span = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "using"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == binding))
                .map(|t| token_to_ide_span(&ctx.file.source, t));
            ctx.push_frame();
            if let Some(bspan) = bind_span {
                let stmt_end = span.range.map_or(block_end, |r| r.end);
                let srange = value
                    .span
                    .range
                    .map_or((bspan.end_byte, stmt_end), |r| (r.start, r.end));
                ctx.define_local(index, binding, "local", bspan, srange, None, bind_ty);
            }
            walk_expr_refs(ctx, value, index);
            ctx.pop_frame();
        }
        Statement::If {
            span,
            condition,
            yes,
            no,
        } => {
            walk_expr_refs(ctx, condition, index);
            let end = span.range.map_or(block_end, |r| r.end);
            let yes_end = find_if_yes_block_end(&ctx.file.tokens, condition.span, end)
                .unwrap_or_else(|| {
                    yes.last()
                        .and_then(|s| s.span().range.map(|r| r.end))
                        .unwrap_or(end)
                });
            walk_stmt_block(ctx, yes, yes_end, index);
            walk_stmt_block(ctx, no, end, index);
        }
        Statement::Match { value, arms, .. } => {
            let val_ty = walk_expr_refs(ctx, value, index);
            let union_id = match val_ty {
                Some(ResolvedType::Union(uid)) => Some(uid),
                _ => None,
            };
            for arm in arms {
                let arm_toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, arm.span);
                let mut payload_ty = None;
                if let Some(vtok) = arm_toks
                    .first()
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == &arm.variant))
                {
                    let (vid, uname, pty) = union_id
                        .as_ref()
                        .and_then(|uid| {
                            ctx.meta
                                .union_variants
                                .get(uid)
                                .and_then(|vm| vm.get(&arm.variant))
                                .map(|(vid, uname, pty)| {
                                    (
                                        Some(vid.clone()),
                                        Some(uname.clone()),
                                        pty.as_ref().and_then(|t| {
                                            resolve_ast_type_in_file(index, ctx.meta, &uid.file, t)
                                        }),
                                    )
                                })
                        })
                        .unwrap_or((None, None, None));
                    payload_ty = pty;
                    index.references.push(SymbolReference {
                        symbol: arm.variant.clone(),
                        kind: ReferenceKind::Read,
                        file: ctx.file.path.clone(),
                        span: token_to_ide_span(&ctx.file.source, vtok),
                        owner: uname,
                        target: vid,
                        via_alias: None,
                    });
                }
                ctx.push_frame();
                let arm_range = arm.span.range.map_or((0, block_end), |r| (r.start, r.end));
                if let Some(binding) = &arm.binding
                    && let Some(btok) = arm_toks
                        .get(2)
                        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == binding))
                {
                    let bspan = token_to_ide_span(&ctx.file.source, btok);
                    let binding_range = (bspan.end_byte.min(arm_range.1), arm_range.1);
                    ctx.define_local(
                        index,
                        binding,
                        "local",
                        bspan,
                        binding_range,
                        None,
                        payload_ty,
                    );
                }
                walk_stmt_block(ctx, &arm.body, arm_range.1, index);
                ctx.pop_frame();
            }
        }
        Statement::For {
            span,
            binding,
            items,
            body,
            ..
        } => {
            let items_ty = walk_expr_refs(ctx, items, index);
            let elem_ty = match items_ty {
                Some(ResolvedType::List(inner)) => Some(*inner),
                _ => None,
            };
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            let bind_span = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "for"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == binding))
                .map(|t| token_to_ide_span(&ctx.file.source, t));
            let loop_range = span.range.map_or((0, block_end), |r| (r.start, r.end));
            ctx.push_frame();
            if let Some(bspan) = bind_span {
                let body_start = items
                    .span
                    .range
                    .map_or(bspan.end_byte, |r| r.end)
                    .min(loop_range.1);
                ctx.define_local(
                    index,
                    binding,
                    "local",
                    bspan,
                    (body_start, loop_range.1),
                    None,
                    elem_ty,
                );
            }
            walk_stmt_block(ctx, body, loop_range.1, index);
            ctx.pop_frame();
        }
        Statement::Emit {
            span,
            event,
            argument,
        } => {
            if ctx.owner_is_component
                && let Some(comp_name) = &ctx.owner_name
            {
                let (comp_id, _) = ctx.resolve_module_symbol(index, comp_name);
                let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
                if let Some(etok) = toks
                    .iter()
                    .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "emit"))
                    .and_then(|pos| toks.get(pos + 1))
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == event))
                {
                    let eid = comp_id.as_ref().and_then(|cid| {
                        ctx.meta
                            .component_events
                            .get(cid)
                            .and_then(|em| em.get(event))
                            .map(|(eid, _, _)| eid.clone())
                    });
                    index.references.push(SymbolReference {
                        symbol: event.clone(),
                        kind: ReferenceKind::Call,
                        file: ctx.file.path.clone(),
                        span: token_to_ide_span(&ctx.file.source, etok),
                        owner: Some(comp_name.clone()),
                        target: eid,
                        via_alias: None,
                    });
                }
            }
            walk_expr_refs(ctx, argument, index);
        }
        Statement::Deliver { argument, .. } => {
            walk_expr_refs(ctx, argument, index);
        }
        Statement::Invalidate {
            span,
            query,
            input,
            result,
            predicate,
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            let (qid, via_alias) = ctx.resolve_module_symbol(index, query);
            if let Some(qtok) = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "invalidate"))
                .and_then(|pos| toks.get(pos + 1))
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == query))
            {
                index.references.push(SymbolReference {
                    symbol: query.clone(),
                    kind: ReferenceKind::Call,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, qtok),
                    owner: ctx.owner_name.clone(),
                    target: qid.clone(),
                    via_alias,
                });
            }
            let (in_ty, out_ty) = qid
                .as_ref()
                .and_then(|id| {
                    ctx.meta.queries.get(id).map(|(i, o)| {
                        (
                            resolve_ast_type_in_file(index, ctx.meta, &id.file, i),
                            resolve_ast_type_in_file(index, ctx.meta, &id.file, o),
                        )
                    })
                })
                .unwrap_or((None, None));
            let stmt_range = span.range.map_or((0, block_end), |r| (r.start, r.end));
            let srange = predicate
                .span
                .range
                .map_or(stmt_range, |r| (r.start, r.end));
            ctx.push_frame();
            if let Some(wpos) = toks
                .iter()
                .position(|t| matches!(&t.kind, TokKind::Ident(w) if w == "where"))
            {
                if let Some(itok) = toks
                    .get(wpos + 2)
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == input))
                {
                    ctx.define_local(
                        index,
                        input,
                        "local",
                        token_to_ide_span(&ctx.file.source, itok),
                        srange,
                        None,
                        in_ty,
                    );
                }
                if let Some(rtok) = toks
                    .get(wpos + 4)
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == result))
                {
                    ctx.define_local(
                        index,
                        result,
                        "local",
                        token_to_ide_span(&ctx.file.source, rtok),
                        srange,
                        None,
                        out_ty,
                    );
                }
            }
            walk_expr_refs(ctx, predicate, index);
            ctx.pop_frame();
        }
        Statement::ResourceCommand {
            name, key, span, ..
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            if let Some(ntok) = toks
                .get(1)
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
            {
                let res_id = ctx
                    .resolve_owner_member(index, name, &["resource"])
                    .map(|(id, _)| id);
                index.references.push(SymbolReference {
                    symbol: name.clone(),
                    kind: ReferenceKind::Call,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ntok),
                    owner: ctx.owner_name.clone(),
                    target: res_id,
                    via_alias: None,
                });
            }
            if let Some(k) = key {
                walk_expr_refs(ctx, k, index);
            }
        }
        Statement::Refresh(name, span) | Statement::Cancel(name, span) => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            if let Some(ntok) = toks
                .get(1)
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
            {
                let res_id = ctx
                    .resolve_owner_member(index, name, &["resource"])
                    .map(|(id, _)| id);
                index.references.push(SymbolReference {
                    symbol: name.clone(),
                    kind: ReferenceKind::Call,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ntok),
                    owner: ctx.owner_name.clone(),
                    target: res_id,
                    via_alias: None,
                });
            }
        }
        Statement::CancelAction(name, span) => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, *span);
            if let Some(ntok) = toks
                .get(2)
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
            {
                let act_id = ctx
                    .resolve_owner_member(index, name, &["action"])
                    .map(|(id, _)| id);
                index.references.push(SymbolReference {
                    symbol: name.clone(),
                    kind: ReferenceKind::Call,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ntok),
                    owner: ctx.owner_name.clone(),
                    target: act_id,
                    via_alias: None,
                });
            }
        }
    }
}

fn resolve_member_on_type(
    ctx: &ScopeCtx<'_>,
    base_ty: Option<&ResolvedType>,
    field: &str,
    index: &WorkspaceIndex,
) -> (Option<SymbolId>, Option<String>, Option<ResolvedType>) {
    match base_ty {
        Some(ResolvedType::Record(rec_id)) => {
            if let Some((fid, rname, fty)) = ctx
                .meta
                .record_fields
                .get(rec_id)
                .and_then(|fm| fm.get(field))
            {
                return (
                    Some(fid.clone()),
                    Some(rname.clone()),
                    resolve_ast_type_in_file(index, ctx.meta, &rec_id.file, fty),
                );
            }
            (None, None, None)
        }
        Some(ResolvedType::Store(store_id)) => {
            if let Some((fid, sname, fty)) = ctx
                .meta
                .store_fields
                .get(store_id)
                .and_then(|fm| fm.get(field))
            {
                return (
                    Some(fid.clone()),
                    Some(sname.clone()),
                    resolve_ast_type_in_file(index, ctx.meta, &store_id.file, fty),
                );
            }
            (None, None, None)
        }
        Some(ResolvedType::Form(inner)) if field == "values" => {
            (None, None, Some((**inner).clone()))
        }
        Some(ResolvedType::Option(inner))
        | Some(ResolvedType::Outcome(inner))
        | Some(ResolvedType::Snapshot(inner))
        | Some(ResolvedType::QueryEntry(inner))
            if matches!(field, "value" | "data") =>
        {
            (None, None, Some((**inner).clone()))
        }
        _ => (None, None, None),
    }
}

// Follow the same visibility and exact key/member criteria as the resolver.
// Alias spellings may designate the same record. Incomplete or ambiguous
// expressions must not create speculative rename targets.
fn inferred_group(
    ctx: &ScopeCtx<'_>,
    index: &WorkspaceIndex,
    items: &ResolvedType,
    key: &ResolvedType,
) -> Option<ResolvedType> {
    let bindings = index.module_bindings.get(&ctx.file.path)?;
    let mut result = None;
    for id in bindings
        .values()
        .filter_map(|binding| binding.target.as_ref())
    {
        let Some(fields) = ctx.meta.record_fields.get(id) else {
            continue;
        };
        if fields.len() != 2 {
            continue;
        }
        let field_type =
            |name: &str| resolve_ast_type_in_file(index, ctx.meta, &id.file, &fields.get(name)?.2);
        if field_type("items").as_ref() != Some(items) || field_type("key").as_ref() != Some(key) {
            continue;
        }
        if result.is_some_and(|previous| previous != id) {
            return None;
        }
        result = Some(id);
    }
    result.map(|id| ResolvedType::Record(id.clone()))
}

fn walk_expr_refs(
    ctx: &mut ScopeCtx<'_>,
    expr: &Expr,
    index: &mut WorkspaceIndex,
) -> Option<ResolvedType> {
    // Index actual call tokens only. A name in a string, a field or a local
    // declaration must never acquire hover text from a builtin.
    let call_name = match &expr.kind {
        ExprKind::Call(name, _) | ExprKind::Transform { name, .. } => Some(name.as_str()),
        ExprKind::PairTransform { name, .. } => Some(name.as_str()),
        ExprKind::Length(_) => Some("length"),
        ExprKind::Fold { .. } => Some("fold"),
        _ => None,
    };
    if let Some(name) = call_name
        && crate::language::calls::lookup(name).is_some()
        && ctx.lookup_module_binding(index, name).is_none()
    {
        let tokens = tokens_in_span(&ctx.file.tokens, expr.span);
        let local;
        let tokens = if tokens.is_empty()
            && let Some(r) = expr.span.range
        {
            local = lex_range_tokens(&ctx.file.source, r.start, r.end);
            local.as_slice()
        } else {
            tokens
        };
        if let Some(token) = tokens
            .iter()
            .find(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
        {
            index
                .builtin_calls
                .entry(ctx.file.path.clone())
                .or_default()
                .insert(token.start);
        }
    }
    match &expr.kind {
        ExprKind::Name(name) => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let span = toks
                .iter()
                .find(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
                .map_or_else(
                    || IdeSpan::from_ast_span(expr.span, Some(&ctx.file.source)),
                    |t| token_to_ide_span(&ctx.file.source, t),
                );
            let (target, via_alias, owner, rty) = ctx.resolve_value_name(index, name);
            index.lexical_value_reads.push(LexicalValueRead {
                file: ctx.file.path.clone(),
                start_byte: span.start_byte,
                end_byte: span.end_byte,
                name: name.clone(),
                target: target.clone(),
            });
            index.references.push(SymbolReference {
                symbol: name.clone(),
                kind: ReferenceKind::Read,
                file: ctx.file.path.clone(),
                span,
                owner,
                target,
                via_alias,
            });
            rty
        }
        ExprKind::Data(store, field) => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let (store_id, via_alias) = ctx.resolve_module_symbol(index, store);
            if let Some(st_tok) = toks
                .first()
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == store))
            {
                index.references.push(SymbolReference {
                    symbol: store.clone(),
                    kind: ReferenceKind::Read,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, st_tok),
                    owner: ctx.owner_name.clone(),
                    target: store_id.clone(),
                    via_alias,
                });
            }
            let (field_id, owner_name, next_ty) = resolve_member_on_type(
                ctx,
                store_id
                    .as_ref()
                    .map(|id| ResolvedType::Store(id.clone()))
                    .as_ref(),
                field,
                index,
            );
            if let Some(ftok) = toks
                .get(2)
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == field))
            {
                index.references.push(SymbolReference {
                    symbol: field.clone(),
                    kind: ReferenceKind::Read,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ftok),
                    owner: owner_name.or_else(|| Some(store.clone())),
                    target: field_id,
                    via_alias: None,
                });
            }
            next_ty
        }
        ExprKind::Field(base, field) => {
            let base_ty = walk_expr_refs(ctx, base, index);
            let field_span = extract_postfix_field_span(
                &ctx.file.source,
                &ctx.file.tokens,
                base.span,
                expr.span,
                field,
            );
            let (field_id, owner_name, next_ty) =
                resolve_member_on_type(ctx, base_ty.as_ref(), field, index);
            if let Some(fspan) = field_span {
                index.references.push(SymbolReference {
                    symbol: field.clone(),
                    kind: ReferenceKind::Read,
                    file: ctx.file.path.clone(),
                    span: fspan,
                    owner: owner_name,
                    target: field_id,
                    via_alias: None,
                });
            }
            next_ty
        }
        ExprKind::Call(callee, args) => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let (callee_id, via_alias) = ctx.resolve_module_symbol(index, callee);
            if let Some(ctok) = toks
                .iter()
                .find(|t| matches!(&t.kind, TokKind::Ident(w) if w == callee))
            {
                index.references.push(SymbolReference {
                    symbol: callee.clone(),
                    kind: ReferenceKind::Call,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ctok),
                    owner: ctx.owner_name.clone(),
                    target: callee_id.clone(),
                    via_alias,
                });
            }
            let arg_tys: Vec<Option<ResolvedType>> =
                args.iter().map(|a| walk_expr_refs(ctx, a, index)).collect();
            if let Some(fid) = &callee_id
                && let Some(ret_ast) = ctx.meta.function_returns.get(fid)
            {
                return resolve_ast_type_in_file(index, ctx.meta, &fid.file, ret_ast);
            }
            // Builtin return-type propagation for common combinators.
            match callee.as_str() {
                "checked_add" | "checked_scale" | "checked_sub" | "add_days" | "add_months"
                | "add_seconds" => arg_tys
                    .first()
                    .cloned()
                    .flatten()
                    .map(|t| ResolvedType::Option(Box::new(t))),
                "trim_start" | "trim_end" | "replace" | "start_of_month" | "end_of_month" => {
                    arg_tys.first().cloned().flatten()
                }
                "days_in_month" => Some(ResolvedType::Option(Box::new(ResolvedType::Primitive))),
                "diff_seconds" | "diff_days" | "starts_with" | "ends_with" => {
                    Some(ResolvedType::Primitive)
                }
                "value_or" => arg_tys.get(1).cloned().flatten().or_else(|| {
                    match arg_tys.first().cloned().flatten() {
                        Some(ResolvedType::Option(inner)) => Some(*inner),
                        _ => None,
                    }
                }),
                "patch" | "reverse" | "take" | "drop" | "sort_by" | "sort_desc_by"
                | "distinct_by" => arg_tys.first().cloned().flatten(),
                "append" => arg_tys.first().cloned().flatten(),
                "flatten" => match arg_tys.first().cloned().flatten() {
                    Some(ResolvedType::List(inner)) => Some(*inner),
                    _ => None,
                },
                "item_at" => match arg_tys.first().cloned().flatten() {
                    Some(ResolvedType::List(inner)) => Some(ResolvedType::Option(inner)),
                    _ => None,
                },
                _ => None,
            }
        }
        ExprKind::Binary(op, l, r) => {
            let lhs = walk_expr_refs(ctx, l, index);
            walk_expr_refs(ctx, r, index);
            use crate::ast::BinaryOp;
            match op {
                BinaryOp::Add => lhs,
                BinaryOp::Subtract | BinaryOp::Multiply | BinaryOp::Divide => {
                    Some(ResolvedType::Number)
                }
                _ => Some(ResolvedType::Bool),
            }
        }
        ExprKind::Unary(_, inner) | ExprKind::Length(inner) => {
            walk_expr_refs(ctx, inner, index);
            Some(
                if matches!(expr.kind, ExprKind::Unary(crate::ast::UnaryOp::Not, _)) {
                    ResolvedType::Bool
                } else {
                    ResolvedType::Number
                },
            )
        }
        ExprKind::If(c, y, n) => {
            walk_expr_refs(ctx, c, index);
            let yt = walk_expr_refs(ctx, y, index);
            let nt = walk_expr_refs(ctx, n, index);
            yt.or(nt)
        }
        ExprKind::Index(base, idx) => {
            let bty = walk_expr_refs(ctx, base, index);
            walk_expr_refs(ctx, idx, index);
            match bty {
                Some(ResolvedType::List(inner)) => Some(*inner),
                _ => None,
            }
        }
        ExprKind::Record(name, fields) | ExprKind::Patch(name, fields) => {
            let is_patch = matches!(expr.kind, ExprKind::Patch(..));
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let name_idx = usize::from(is_patch);
            let (rec_id, via_alias) = ctx.resolve_module_symbol(index, name);
            if let Some(ntok) = toks
                .get(name_idx)
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == name))
            {
                index.references.push(SymbolReference {
                    symbol: name.clone(),
                    kind: ReferenceKind::TypeRef,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ntok),
                    owner: ctx.owner_name.clone(),
                    target: rec_id.clone(),
                    via_alias,
                });
            }

            // Collect exact spans of top-level field keys (`key: expr`) inside this `{ ... }` literal.
            let key_spans = extract_record_literal_key_spans(&ctx.file.source, &toks);
            let mut key_iter = key_spans.into_iter();
            for (fname, fexpr) in fields {
                if let Some((kname, kspan)) = key_iter.next()
                    && kname == *fname
                {
                    let (fid, rname) = rec_id
                        .as_ref()
                        .and_then(|rid| ctx.meta.record_fields.get(rid))
                        .and_then(|fm| fm.get(fname))
                        .map(|(fid, rname, _)| (Some(fid.clone()), Some(rname.clone())))
                        .unwrap_or((None, None));
                    index.references.push(SymbolReference {
                        symbol: fname.clone(),
                        kind: ReferenceKind::Write,
                        file: ctx.file.path.clone(),
                        span: kspan,
                        owner: rname,
                        target: fid,
                        via_alias: None,
                    });
                }
                walk_expr_refs(ctx, fexpr, index);
            }

            rec_id.map(|rid| {
                if is_patch {
                    ResolvedType::Patch(Box::new(ResolvedType::Record(rid)))
                } else {
                    ResolvedType::Record(rid)
                }
            })
        }
        ExprKind::Variant {
            union,
            variant,
            value,
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let (union_id, via_alias) = ctx.resolve_module_symbol(index, union);
            if let Some(utok) = toks
                .first()
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == union))
            {
                index.references.push(SymbolReference {
                    symbol: union.clone(),
                    kind: ReferenceKind::TypeRef,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, utok),
                    owner: ctx.owner_name.clone(),
                    target: union_id.clone(),
                    via_alias,
                });
            }
            if let Some(vtok) = find_token_after_double_colon(&toks, variant) {
                let (vid, uname) = union_id
                    .as_ref()
                    .and_then(|uid| ctx.meta.union_variants.get(uid))
                    .and_then(|vm| vm.get(variant))
                    .map(|(vid, uname, _)| (Some(vid.clone()), Some(uname.clone())))
                    .unwrap_or((None, Some(union.clone())));
                index.references.push(SymbolReference {
                    symbol: variant.clone(),
                    kind: ReferenceKind::Read,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, vtok),
                    owner: uname,
                    target: vid,
                    via_alias: None,
                });
            }
            if let Some(v) = value {
                walk_expr_refs(ctx, v, index);
            }
            union_id.map(ResolvedType::Union)
        }
        ExprKind::List(items) => {
            let mut elem_ty = None;
            for item in items {
                let t = walk_expr_refs(ctx, item, index);
                if elem_ty.is_none() {
                    elem_ty = t;
                }
            }
            elem_ty.map(|e| ResolvedType::List(Box::new(e)))
        }
        ExprKind::Match { value, arms } => {
            let val_ty = walk_expr_refs(ctx, value, index);
            let union_id = match val_ty {
                Some(ResolvedType::Union(uid)) => Some(uid),
                _ => None,
            };
            let mut arm_result_ty = None;
            for arm in arms {
                let arm_toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, arm.span);
                let mut payload_ty = None;
                if let Some(vtok) = arm_toks
                    .first()
                    .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == &arm.variant))
                {
                    let (vid, uname, pty) = union_id
                        .as_ref()
                        .and_then(|uid| {
                            ctx.meta
                                .union_variants
                                .get(uid)
                                .and_then(|vm| vm.get(&arm.variant))
                                .map(|(vid, uname, pty)| {
                                    (
                                        Some(vid.clone()),
                                        Some(uname.clone()),
                                        pty.as_ref().and_then(|t| {
                                            resolve_ast_type_in_file(index, ctx.meta, &uid.file, t)
                                        }),
                                    )
                                })
                        })
                        .unwrap_or((None, None, None));
                    payload_ty = pty;
                    index.references.push(SymbolReference {
                        symbol: arm.variant.clone(),
                        kind: ReferenceKind::Read,
                        file: ctx.file.path.clone(),
                        span: token_to_ide_span(&ctx.file.source, vtok),
                        owner: uname,
                        target: vid,
                        via_alias: None,
                    });
                }
                ctx.push_frame();
                let arm_range = arm.span.range.map_or((0, 0), |r| (r.start, r.end));
                let body_range = arm.body.span.range.map_or(arm_range, |r| (r.start, r.end));
                if let Some(binding) = &arm.binding
                    && let Some(btok) = arm_toks
                        .get(2)
                        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == binding))
                {
                    ctx.define_local(
                        index,
                        binding,
                        "local",
                        token_to_ide_span(&ctx.file.source, btok),
                        body_range,
                        None,
                        payload_ty,
                    );
                }
                let body_ty = walk_expr_refs(ctx, &arm.body, index);
                if arm_result_ty.is_none() {
                    arm_result_ty = body_ty;
                }
                ctx.pop_frame();
            }
            arm_result_ty
        }
        ExprKind::Transform {
            name,
            syntax_spans,
            items,
            binding,
            body,
        } => {
            let items_ty = walk_expr_refs(ctx, items, index);
            if name == "$with" {
                // Feed the inferred base to normal record-field indexing. The
                // internal name is never exposed as a declaration or reference.
                if let Some(ResolvedType::Record(id)) = &items_ty
                    && let ExprKind::Record(_, fields) = &body.kind
                {
                    for (i, (field, value)) in fields.iter().enumerate() {
                        if let Some(at) = syntax_spans.get(i)
                            && let Some((target, owner, _)) =
                                ctx.meta.record_fields.get(id).and_then(|f| f.get(field))
                        {
                            index.references.push(SymbolReference {
                                symbol: field.clone(),
                                kind: ReferenceKind::Write,
                                file: ctx.file.path.clone(),
                                span: IdeSpan::from_ast_span(*at, Some(&ctx.file.source)),
                                owner: Some(owner.clone()),
                                target: Some(target.clone()),
                                via_alias: None,
                            });
                        }
                        walk_expr_refs(ctx, value, index);
                    }
                } else {
                    walk_expr_refs(ctx, body, index);
                }
                return items_ty;
            }
            let elem_ty = match &items_ty {
                _ if name == "$let" => items_ty.clone(),
                Some(ResolvedType::Option(inner))
                    if matches!(name.as_str(), "map_option" | "and_then") =>
                {
                    Some((**inner).clone())
                }
                Some(ResolvedType::List(inner)) => Some((**inner).clone()),
                _ => None,
            };
            let bspan = if name == "$let" {
                syntax_spans
                    .first()
                    .map(|at| IdeSpan::from_ast_span(*at, Some(&ctx.file.source)))
            } else {
                find_lambda_single_binding_span(
                    &ctx.file.source,
                    &ctx.file.tokens,
                    expr.span,
                    items.span.range.map(|r| r.end),
                    body.span.range.map(|r| r.start),
                    binding,
                )
            };
            let erange = expr.span.range.map_or((0, 0), |r| (r.start, r.end));
            ctx.push_frame();
            if let Some(s) = bspan {
                let body_range = body
                    .span
                    .range
                    .map_or((s.end_byte.min(erange.1), erange.1), |r| (r.start, r.end));
                ctx.define_local(
                    index,
                    binding,
                    "local",
                    s,
                    body_range,
                    None,
                    elem_ty.clone(),
                );
            }
            let body_ty = walk_expr_refs(ctx, body, index);
            ctx.pop_frame();
            match name.as_str() {
                "$let" | "and_then" | "flat_map" => body_ty,
                "map_option" => body_ty.map(|t| ResolvedType::Option(Box::new(t))),
                "filter_map" => match body_ty {
                    Some(ResolvedType::Option(t)) => Some(ResolvedType::List(t)),
                    _ => None,
                },
                "group_by" => {
                    let group = if let Some(ty) = expr.type_arguments.first() {
                        let toks =
                            tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
                        if let Some(start) =
                            toks.iter().position(|t| t.kind == TokKind::Symbol('<'))
                        {
                            record_type_refs_tokens(
                                ctx,
                                ty,
                                &toks[start + 1..],
                                &mut 0,
                                ctx.owner_name.as_deref(),
                                index,
                            );
                        }
                        ctx.resolve_ast_type(index, ty)
                    } else {
                        inferred_group(ctx, index, items_ty.as_ref()?, body_ty.as_ref()?)
                    };
                    group.map(|t| ResolvedType::List(Box::new(t)))
                }
                "map" => body_ty.map(|t| ResolvedType::List(Box::new(t))),
                "find" => elem_ty.map(|t| ResolvedType::Option(Box::new(t))),
                "filter" | "take_while" | "drop_while" | "sort_by" | "sort_desc_by"
                | "distinct_by" => items_ty,
                _ => Some(ResolvedType::Primitive),
            }
        }
        ExprKind::PairTransform {
            name,
            items,
            other,
            first,
            second,
            body,
        } => {
            let items_ty = walk_expr_refs(ctx, items, index);
            let other_ty = other.as_ref().and_then(|o| walk_expr_refs(ctx, o, index));
            let first_elem = match items_ty {
                Some(ResolvedType::List(inner)) => Some(*inner),
                _ => None,
            };
            let second_elem = match other_ty {
                Some(ResolvedType::List(inner)) => Some(*inner),
                _ => None,
            };
            let (t1, t2) = if name.as_str() == "map_indexed" {
                (first_elem, Some(ResolvedType::Primitive))
            } else {
                (first_elem, second_elem)
            };
            let after_byte = other.as_deref().unwrap_or(items).span.range.map(|r| r.end);
            let (s1, s2) = find_lambda_pair_binding_spans(
                &ctx.file.source,
                &ctx.file.tokens,
                expr.span,
                after_byte,
                body.span.range.map(|r| r.start),
                first,
                second,
            );
            let erange = expr.span.range.map_or((0, 0), |r| (r.start, r.end));
            let body_range = body.span.range.map_or(erange, |r| (r.start, r.end));
            ctx.push_frame();
            if let Some(s) = s1 {
                ctx.define_local(index, first, "local", s, body_range, None, t1);
            }
            if let Some(s) = s2 {
                ctx.define_local(index, second, "local", s, body_range, None, t2);
            }
            let body_ty = walk_expr_refs(ctx, body, index);
            ctx.pop_frame();
            body_ty.map(|t| ResolvedType::List(Box::new(t)))
        }
        ExprKind::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            let items_ty = walk_expr_refs(ctx, items, index);
            let init_ty = walk_expr_refs(ctx, initial, index);
            let elem_ty = match items_ty {
                Some(ResolvedType::List(inner)) => Some(*inner),
                _ => None,
            };
            let (s1, s2) = find_lambda_pair_binding_spans(
                &ctx.file.source,
                &ctx.file.tokens,
                expr.span,
                initial.span.range.map(|r| r.end),
                body.span.range.map(|r| r.start),
                accumulator,
                binding,
            );
            let erange = expr.span.range.map_or((0, 0), |r| (r.start, r.end));
            let body_range = body.span.range.map_or(erange, |r| (r.start, r.end));
            ctx.push_frame();
            if let Some(s) = s1 {
                ctx.define_local(
                    index,
                    accumulator,
                    "local",
                    s,
                    body_range,
                    None,
                    init_ty.clone(),
                );
            }
            if let Some(s) = s2 {
                ctx.define_local(index, binding, "local", s, body_range, None, elem_ty);
            }
            let body_ty = walk_expr_refs(ctx, body, index);
            ctx.pop_frame();
            body_ty.or(init_ty)
        }
        ExprKind::AssociatedCall {
            target, arguments, ..
        } => {
            let toks = tokens_for_ast_span(&ctx.file.source, &ctx.file.tokens, expr.span);
            let (tid, via_alias) = ctx.resolve_module_symbol(index, target);
            if let Some(ttok) = toks
                .first()
                .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == target))
            {
                index.references.push(SymbolReference {
                    symbol: target.clone(),
                    kind: ReferenceKind::TypeRef,
                    file: ctx.file.path.clone(),
                    span: token_to_ide_span(&ctx.file.source, ttok),
                    owner: ctx.owner_name.clone(),
                    target: tid,
                    via_alias,
                });
            }
            for a in arguments {
                walk_expr_refs(ctx, a, index);
            }
            None
        }
        ExprKind::Literal(value) => ctx.resolve_ast_type(index, &value.ty()),
    }
}

fn extract_postfix_field_span(
    sf: &SourceFile,
    file_tokens: &[Token],
    base_span: Span,
    expr_span: Span,
    field: &str,
) -> Option<IdeSpan> {
    let base_end = base_span.range?.end;
    let expr_end = expr_span.range?.end;
    if base_end >= expr_end {
        return None;
    }
    let tail_span = Span::parsed(expr_span.line, expr_span.column, base_end, expr_end);
    let toks = tokens_for_ast_span(sf, file_tokens, tail_span);
    for i in 0..toks.len().saturating_sub(1) {
        if toks[i].kind == TokKind::Symbol('.')
            && matches!(&toks[i + 1].kind, TokKind::Ident(w) if w == field)
        {
            return Some(token_to_ide_span(sf, &toks[i + 1]));
        }
    }
    None
}

fn extract_record_literal_key_spans(sf: &SourceFile, toks: &[Token]) -> Vec<(String, IdeSpan)> {
    let mut out = Vec::new();
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut expect_key = false;

    for i in 0..toks.len() {
        match &toks[i].kind {
            TokKind::Symbol('{') => {
                brace_depth += 1;
                if brace_depth == 1 && paren_depth == 0 && bracket_depth == 0 {
                    expect_key = true;
                }
            }
            TokKind::Symbol('}') => {
                brace_depth = brace_depth.saturating_sub(1);
                if brace_depth == 0 {
                    break;
                }
            }
            TokKind::Symbol('(') => paren_depth += 1,
            TokKind::Symbol(')') => paren_depth = paren_depth.saturating_sub(1),
            TokKind::Symbol('[') => bracket_depth += 1,
            TokKind::Symbol(']') => bracket_depth = bracket_depth.saturating_sub(1),
            TokKind::Symbol(',') if brace_depth == 1 && paren_depth == 0 && bracket_depth == 0 => {
                expect_key = true;
            }
            TokKind::Ident(key)
                if expect_key
                    && brace_depth == 1
                    && paren_depth == 0
                    && bracket_depth == 0
                    && toks.get(i + 1).map(|t| &t.kind) == Some(&TokKind::Symbol(':')) =>
            {
                out.push((key.clone(), token_to_ide_span(sf, &toks[i])));
                expect_key = false;
            }
            _ => {}
        }
    }
    out
}

fn find_token_after_double_colon<'a>(toks: &'a [Token], name: &str) -> Option<&'a Token> {
    for i in 0..toks.len().saturating_sub(2) {
        if toks[i].kind == TokKind::Symbol(':')
            && toks[i + 1].kind == TokKind::Symbol(':')
            && matches!(&toks[i + 2].kind, TokKind::Ident(w) if w == name)
        {
            return Some(&toks[i + 2]);
        }
    }
    None
}

fn find_action_body_range(
    file_tokens: &[Token],
    act_span: Span,
    fallback: (usize, usize),
) -> (usize, usize) {
    let Some(range) = act_span.range else {
        return fallback;
    };
    let mut paren_depth = 0usize;
    for tok in file_tokens {
        if tok.start < range.start {
            continue;
        }
        if tok.start >= range.end {
            break;
        }
        match tok.kind {
            TokKind::Symbol('(') => paren_depth += 1,
            TokKind::Symbol(')') => paren_depth = paren_depth.saturating_sub(1),
            TokKind::Symbol('{') if paren_depth == 0 => {
                return (tok.start, range.end);
            }
            _ => {}
        }
    }
    fallback
}

fn find_if_yes_block_end(file_tokens: &[Token], cond_span: Span, stmt_end: usize) -> Option<usize> {
    let cond_end = cond_span.range?.end;
    let mut depth = 0usize;
    let mut started = false;
    for tok in file_tokens {
        if tok.start < cond_end {
            continue;
        }
        if tok.start >= stmt_end {
            break;
        }
        match tok.kind {
            TokKind::Symbol('{') => {
                depth += 1;
                started = true;
            }
            TokKind::Symbol('}') if started => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(tok.end);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_lambda_single_binding_span(
    sf: &SourceFile,
    file_tokens: &[Token],
    span: Span,
    after_byte: Option<usize>,
    before_byte: Option<usize>,
    binding: &str,
) -> Option<IdeSpan> {
    let toks = tokens_for_ast_span(sf, file_tokens, span);
    for i in 1..toks.len().saturating_sub(1) {
        let bind_tok = &toks[i - 1];
        if after_byte.is_some_and(|a| bind_tok.start < a) {
            continue;
        }
        if before_byte.is_some_and(|b| toks[i + 1].end > b) {
            break;
        }
        if toks[i].kind == TokKind::Symbol('=')
            && toks[i + 1].kind == TokKind::Symbol('>')
            && matches!(&bind_tok.kind, TokKind::Ident(w) if w == binding)
        {
            return Some(token_to_ide_span(sf, bind_tok));
        }
    }
    None
}

fn find_lambda_pair_binding_spans(
    sf: &SourceFile,
    file_tokens: &[Token],
    span: Span,
    after_byte: Option<usize>,
    before_byte: Option<usize>,
    first: &str,
    second: &str,
) -> (Option<IdeSpan>, Option<IdeSpan>) {
    let toks = tokens_for_ast_span(sf, file_tokens, span);
    for i in 5..toks.len().saturating_sub(1) {
        if after_byte.is_some_and(|a| toks[i - 5].start < a) {
            continue;
        }
        if before_byte.is_some_and(|b| toks[i + 1].end > b) {
            break;
        }
        if toks[i].kind == TokKind::Symbol('=')
            && toks[i + 1].kind == TokKind::Symbol('>')
            && toks[i - 1].kind == TokKind::Symbol(')')
            && toks[i - 3].kind == TokKind::Symbol(',')
            && toks[i - 5].kind == TokKind::Symbol('(')
            && matches!(&toks[i - 4].kind, TokKind::Ident(w) if w == first)
            && matches!(&toks[i - 2].kind, TokKind::Ident(w) if w == second)
        {
            return (
                Some(token_to_ide_span(sf, &toks[i - 4])),
                Some(token_to_ide_span(sf, &toks[i - 2])),
            );
        }
    }
    (None, None)
}

fn walk_nodes_refs(ctx: &mut ScopeCtx<'_>, nodes: &[Node], index: &mut WorkspaceIndex) {
    for node in nodes {
        match node {
            Node::Text { value } => {
                walk_expr_refs(ctx, value, index);
            }
            Node::If {
                condition, yes, no, ..
            } => {
                walk_expr_refs(ctx, condition, index);
                walk_nodes_refs(ctx, yes, index);
                walk_nodes_refs(ctx, no, index);
            }
            Node::Each {
                span,
                items,
                name,
                key,
                children,
                ..
            } => {
                let items_ty = walk_expr_refs(ctx, items, index);
                let elem_ty = match items_ty {
                    Some(ResolvedType::List(inner)) => Some(*inner),
                    _ => None,
                };
                let nspan = extract_each_binding_span(&ctx.file.source, *span, items.span, name);
                let erange = span.range.map_or((0, 0), |r| (r.start, r.end));
                ctx.push_frame();
                if let Some(s) = nspan {
                    let body_range = (s.end_byte.min(erange.1), erange.1);
                    ctx.define_local(index, name, "local", s, body_range, None, elem_ty);
                }
                walk_expr_refs(ctx, key, index);
                walk_nodes_refs(ctx, children, index);
                ctx.pop_frame();
            }
            Node::Outlet {
                bindings, children, ..
            } => {
                for (_, expr) in bindings {
                    walk_expr_refs(ctx, expr, index);
                }
                walk_nodes_refs(ctx, children, index);
            }
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                let is_component = tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                let (comp_id, comp_via_alias) = if is_component {
                    ctx.resolve_module_symbol(index, tag)
                } else {
                    (None, None)
                };
                if is_component {
                    let (open_span, close_span) = element_tag_spans(&ctx.file.source, *span, tag);
                    if let Some(ospan) = open_span {
                        index.references.push(SymbolReference {
                            symbol: tag.clone(),
                            kind: ReferenceKind::Call,
                            file: ctx.file.path.clone(),
                            span: ospan,
                            owner: ctx.owner_name.clone(),
                            target: comp_id.clone(),
                            via_alias: comp_via_alias.clone(),
                        });
                    }
                    if let Some(cspan) = close_span {
                        index.references.push(SymbolReference {
                            symbol: tag.clone(),
                            kind: ReferenceKind::Call,
                            file: ctx.file.path.clone(),
                            span: cspan,
                            owner: ctx.owner_name.clone(),
                            target: comp_id.clone(),
                            via_alias: comp_via_alias.clone(),
                        });
                    }
                }
                for attr in attributes {
                    match attr {
                        Attribute::Bind { span, state, .. } => {
                            index_bind_attr_refs(ctx, *span, state, index);
                        }
                        Attribute::Event {
                            span,
                            event,
                            action,
                            arguments,
                        } => {
                            if let Some(cid) = &comp_id
                                && let Some((eid, cname, _)) = ctx
                                    .meta
                                    .component_events
                                    .get(cid)
                                    .and_then(|em| em.get(event))
                                && let Some(espan) =
                                    extract_attr_directive_name_span(&ctx.file.source, *span, event)
                            {
                                index.references.push(SymbolReference {
                                    symbol: event.clone(),
                                    kind: ReferenceKind::Call,
                                    file: ctx.file.path.clone(),
                                    span: espan,
                                    owner: Some(cname.clone()),
                                    target: Some(eid.clone()),
                                    via_alias: None,
                                });
                            }
                            if let Some(aspan) =
                                extract_attr_expr_ident_span(&ctx.file.source, *span, action)
                            {
                                let act_id = ctx
                                    .resolve_owner_member(index, action, &["action"])
                                    .map(|(id, _)| id);
                                index.references.push(SymbolReference {
                                    symbol: action.clone(),
                                    kind: ReferenceKind::Call,
                                    file: ctx.file.path.clone(),
                                    span: aspan,
                                    owner: ctx.owner_name.clone(),
                                    target: act_id,
                                    via_alias: None,
                                });
                            }
                            for a in arguments {
                                walk_expr_refs(ctx, a, index);
                            }
                        }
                        Attribute::Dynamic { span, name, value } => {
                            if let Some(cid) = &comp_id
                                && let Some((pid, cname, _)) = ctx
                                    .meta
                                    .component_props
                                    .get(cid)
                                    .and_then(|pm| pm.get(name))
                                && let Some(pspan) =
                                    extract_attr_name_span(&ctx.file.source, *span, name)
                            {
                                index.references.push(SymbolReference {
                                    symbol: name.clone(),
                                    kind: ReferenceKind::Write,
                                    file: ctx.file.path.clone(),
                                    span: pspan,
                                    owner: Some(cname.clone()),
                                    target: Some(pid.clone()),
                                    via_alias: None,
                                });
                            }
                            walk_expr_refs(ctx, value, index);
                        }
                        Attribute::Static { span, name, .. } => {
                            if let Some(cid) = &comp_id
                                && let Some((pid, cname, _)) = ctx
                                    .meta
                                    .component_props
                                    .get(cid)
                                    .and_then(|pm| pm.get(name))
                                && let Some(pspan) =
                                    extract_attr_name_span(&ctx.file.source, *span, name)
                            {
                                index.references.push(SymbolReference {
                                    symbol: name.clone(),
                                    kind: ReferenceKind::Write,
                                    file: ctx.file.path.clone(),
                                    span: pspan,
                                    owner: Some(cname.clone()),
                                    target: Some(pid.clone()),
                                    via_alias: None,
                                });
                            }
                        }
                        Attribute::Types { span, arguments } => {
                            if let Some(range) = span.range {
                                let text = ctx.file.source.text();
                                if let Some(brace_rel) =
                                    text.get(range.start..range.end).and_then(|s| s.find('{'))
                                {
                                    let toks = lex_range_tokens(
                                        &ctx.file.source,
                                        range.start + brace_rel + 1,
                                        range.end,
                                    );
                                    let mut cursor = 0usize;
                                    for arg in arguments {
                                        record_type_refs_tokens(
                                            ctx,
                                            arg,
                                            &toks,
                                            &mut cursor,
                                            ctx.owner_name.as_deref(),
                                            index,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                walk_nodes_refs(ctx, children, index);
            }
        }
    }
}

fn extract_each_binding_span(
    sf: &SourceFile,
    span: Span,
    items_span: Span,
    name: &str,
) -> Option<IdeSpan> {
    let range = span.range?;
    let slice = sf.text().get(range.start..range.end)?;
    let close = slice.find('}')?;
    let default_start = if slice.starts_with("{#outlet ") {
        range.start + "{#outlet ".len()
    } else {
        range.start + "{#each ".len()
    };
    let header_end = range.start + close;
    let header_start = items_span
        .range
        .map(|r| r.end)
        .filter(|&end| end >= default_start && end <= header_end)
        .unwrap_or(default_start);
    let toks = lex_range_tokens(sf, header_start, header_end);
    for i in 0..toks.len().saturating_sub(1) {
        if matches!(&toks[i].kind, TokKind::Ident(w) if w == "as")
            && matches!(&toks[i + 1].kind, TokKind::Ident(w) if w == name)
        {
            return Some(token_to_ide_span(sf, &toks[i + 1]));
        }
    }
    None
}

fn extract_attr_name_span(sf: &SourceFile, span: Span, name: &str) -> Option<IdeSpan> {
    let range = span.range?;
    let end = range.start + name.len();
    if end <= range.end && sf.text().get(range.start..end) == Some(name) {
        return Some(IdeSpan::from_byte_range(
            sf,
            ByteRange {
                start: range.start,
                end,
            },
        ));
    }
    None
}

fn extract_attr_directive_name_span(sf: &SourceFile, span: Span, key: &str) -> Option<IdeSpan> {
    let range = span.range?;
    let slice = sf.text().get(range.start..range.end)?;
    let colon = slice.find(':')?;
    let start = range.start + colon + 1;
    let end = start + key.len();
    if end <= range.end && sf.text().get(start..end) == Some(key) {
        return Some(IdeSpan::from_byte_range(sf, ByteRange { start, end }));
    }
    None
}

fn extract_attr_expr_ident_span(sf: &SourceFile, span: Span, ident: &str) -> Option<IdeSpan> {
    let range = span.range?;
    let slice = sf.text().get(range.start..range.end)?;
    let brace = slice.find('{')?;
    let toks = lex_range_tokens(sf, range.start + brace + 1, range.end);
    toks.first()
        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == ident))
        .map(|t| token_to_ide_span(sf, t))
}

fn index_bind_attr_refs(
    ctx: &ScopeCtx<'_>,
    span: Span,
    state_path: &str,
    index: &mut WorkspaceIndex,
) {
    let Some(range) = span.range else {
        return;
    };
    let Some(slice) = ctx.file.source.text().get(range.start..range.end) else {
        return;
    };
    let Some(brace) = slice.find('{') else {
        return;
    };
    let toks = lex_range_tokens(&ctx.file.source, range.start + brace + 1, range.end);
    let segments: Vec<&str> = state_path.split('.').collect();
    let Some(&first) = segments.first() else {
        return;
    };
    let mut cursor = 0usize;
    let Some(first_tok) = toks
        .get(cursor)
        .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == first))
    else {
        return;
    };
    cursor += 1;

    let (state_id, mut cur_ty) = match ctx.resolve_owner_member(index, first, &["state"]) {
        Some((id, ty)) => (Some(id), ty),
        None => (None, None),
    };
    index.references.push(SymbolReference {
        symbol: first.to_owned(),
        kind: ReferenceKind::Write,
        file: ctx.file.path.clone(),
        span: token_to_ide_span(&ctx.file.source, first_tok),
        owner: ctx.owner_name.clone(),
        target: state_id,
        via_alias: None,
    });

    for &seg in &segments[1..] {
        if toks.get(cursor).map(|t| &t.kind) == Some(&TokKind::Symbol('.')) {
            cursor += 1;
        }
        let Some(seg_tok) = toks
            .get(cursor)
            .filter(|t| matches!(&t.kind, TokKind::Ident(w) if w == seg))
        else {
            break;
        };
        cursor += 1;
        let (fid, owner_name, next_ty) = resolve_member_on_type(ctx, cur_ty.as_ref(), seg, index);
        index.references.push(SymbolReference {
            symbol: seg.to_owned(),
            kind: ReferenceKind::Write,
            file: ctx.file.path.clone(),
            span: token_to_ide_span(&ctx.file.source, seg_tok),
            owner: owner_name,
            target: fid,
            via_alias: None,
        });
        cur_ty = next_ty;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_col_of(source: &str, needle: &str) -> (usize, usize) {
        let idx = source
            .find(needle)
            .unwrap_or_else(|| panic!("needle `{needle}` not found"));
        let sf = SourceFile::new("test.wodget".into(), source);
        sf.position(idx).expect("valid offset")
    }

    fn line_col_of_nth(source: &str, needle: &str, nth: usize) -> (usize, usize) {
        let mut offset = 0usize;
        for i in 0..=nth {
            let rel = source[offset..]
                .find(needle)
                .unwrap_or_else(|| panic!("occurrence {i} of `{needle}` not found"));
            if i == nth {
                let sf = SourceFile::new("test.wodget".into(), source);
                return sf.position(offset + rel).expect("valid offset");
            }
            offset += rel + needle.len();
        }
        unreachable!()
    }

    #[test]
    fn resolves_distinct_members_with_same_name_across_records_stores_and_actor() {
        let src = r#"app "SameName" {
  layout workspace;
  record RecordA {
    title: text;
  }
  record RecordB {
    title: text;
  }
  data store_a {
    title: text = "sa";
  }
  data store_b {
    title: text = "sb";
  }
  capability write_a writes store_a.title;
  capability write_b writes store_b.title;
  actor actor_a {
    reads store_a, store_b;
    uses write_a, write_b;
    state title: text = "local_actor";
    state item_a: RecordA = { title: "a" };
    state item_b: RecordB = { title: "b" };
    derive combined: text = item_a.title + item_b.title + store_a.title + store_b.title + title;
    action update_all() {
      set item_a = RecordA { title: item_a.title };
      set item_b = RecordB { title: item_b.title };
      set title = store_a.title;
      invoke write_a(item_a.title);
      invoke write_b(item_b.title);
    }
    view {
      <section>
        <p>{combined}</p>
        <p>{item_a.title}</p>
        <p>{item_b.title}</p>
        <p>{store_a.title}</p>
        <p>{store_b.title}</p>
        <p>{title}</p>
      </section>
    }
  }
}
"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();
        let index = build_workspace_index(&snap, &mut cache);

        // Short name "title" is ambiguous across 5 declarations!
        let err = resolve_symbol_decl_strict(
            &snap,
            &index,
            &SymbolQuery::Name {
                symbol: "title".into(),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "AMBIGUOUS_SYMBOL");

        // Qualified name queries resolve unambiguously to exact declarations and disjoint refs.
        let cases = [
            ("RecordA.title", "field", Some("RecordA"), 7usize), // decl + state init + RecordA{title:} + 4x item_a.title
            ("RecordB.title", "field", Some("RecordB"), 7usize), // decl + state init + RecordB{title:} + 4x item_b.title
            ("store_a.title", "field", Some("store_a"), 5usize), // decl + writes store_a.title + 3x store_a.title
            ("store_b.title", "field", Some("store_b"), 4usize), // decl + writes store_b.title + 2x store_b.title
            ("actor_a.title", "state", Some("actor_a"), 4usize), // decl + combined + set title + {title}
        ];

        let mut all_spans: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (qname, expected_kind, expected_owner, expected_count) in cases {
            let decl = resolve_symbol_decl_strict(
                &snap,
                &index,
                &SymbolQuery::Name {
                    symbol: qname.into(),
                },
            )
            .unwrap_or_else(|e| panic!("failed to resolve `{qname}`: {e}"));
            assert_eq!(decl.kind, expected_kind, "kind for {qname}");
            assert_eq!(decl.owner.as_deref(), expected_owner, "owner for {qname}");

            let refs = find_references(
                &snap,
                &mut cache,
                &SymbolQuery::Name {
                    symbol: qname.into(),
                },
            );
            assert_eq!(refs.len(), expected_count, "refs for {qname}: {refs:#?}");
            assert_eq!(
                refs.iter()
                    .filter(|r| r.kind == ReferenceKind::Declaration)
                    .count(),
                1,
                "exactly one declaration ref for {qname}"
            );
            for r in &refs {
                assert_eq!(&src[r.span.start_byte..r.span.end_byte], "title");
                assert!(
                    all_spans.insert((r.span.start_byte, r.span.end_byte)),
                    "reference span overlap across distinct declarations for {qname}: {r:?}"
                );
            }
        }

        // Position queries on `item_a.title`, `RecordB { title:`, `writes store_a.title` resolve accurately.
        let (l, c) = line_col_of(src, "item_a.title");
        let insp = inspect_symbol(
            &snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: l,
                column: c + "item_a.".len(),
            },
        )
        .expect("item_a.title");
        assert_eq!(insp.qualified_name, "RecordA.title");

        let (l, c) = line_col_of(src, "RecordB { title:");
        let insp = inspect_symbol(
            &snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: l,
                column: c + "RecordB { ".len(),
            },
        )
        .expect("RecordB constructor key");
        assert_eq!(insp.qualified_name, "RecordB.title");

        let (l, c) = line_col_of(src, "writes store_a.title");
        let insp = inspect_symbol(
            &snap,
            &mut cache,
            &SymbolQuery::Position {
                file: "app.wodget".into(),
                line: l,
                column: c + "writes store_a.".len(),
            },
        )
        .expect("capability writes store_a.title");
        assert_eq!(insp.qualified_name, "store_a.title");
    }

    #[test]
    fn lexical_shadowing_isolates_action_param_and_let_await_from_actor_state() {
        let src = r#"app "Shadow" {
  layout workspace;
  capability fetch_text query(text) -> text;
  actor demo {
    uses fetch_text;
    state title: text = "state_val";
    action with_param(title: text) {
      set title = title + "!";
    }
    action with_let() {
      let title = await fetch_text(title);
      set title = title;
    }
    view {
      <p>{title}</p>
    }
  }
}
"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        // Actor state `demo.title`:
        // 1. decl `state title`
        // 2. LHS of `set title = title + "!"`
        // 3. arg `title` of `await fetch_text(title)` (evaluated BEFORE `let title` binds!)
        // 4. LHS of `set title = title;`
        // 5. view `{title}`
        let state_refs = find_references(
            &snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "demo.title".into(),
            },
        );
        assert_eq!(state_refs.len(), 5, "state_refs: {state_refs:#?}");

        // Parameter `title` in `action with_param(title: text)`:
        // 1. param decl
        // 2. RHS `title` in `set title = title + "!"`
        let (pl, pc) = line_col_of(src, "with_param(title:");
        let param_query = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: pl,
            column: pc + "with_param(".len(),
        };
        let param_insp = inspect_symbol(&snap, &mut cache, &param_query).expect("param title");
        assert_eq!(param_insp.kind, "param");
        assert_eq!(
            param_insp.references.len(),
            2,
            "param refs: {:#?}",
            param_insp.references
        );

        // Local `let title = await ...`:
        // 1. local decl
        // 2. RHS `title` in `set title = title;`
        let (ll, lc) = line_col_of(src, "let title =");
        let local_query = SymbolQuery::Position {
            file: "app.wodget".into(),
            line: ll,
            column: lc + "let ".len(),
        };
        let local_insp = inspect_symbol(&snap, &mut cache, &local_query).expect("local title");
        assert_eq!(local_insp.kind, "local");
        assert_eq!(
            local_insp.references.len(),
            2,
            "local refs: {:#?}",
            local_insp.references
        );

        // None of the three sets of spans overlap!
        let mut spans = BTreeSet::new();
        for r in state_refs
            .iter()
            .chain(param_insp.references.iter())
            .chain(local_insp.references.iter())
        {
            assert!(spans.insert((r.span.start_byte, r.span.end_byte)));
        }
        assert_eq!(spans.len(), 9);
    }

    #[test]
    fn traces_reexports_aliases_and_exact_component_open_close_tag_spans() {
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
        let app_src = r#"app "App" {
  import { Badge } from "./ui/index.wodget";
  layout workspace;
  actor main {
    state label: text = "</Badge>";
    // </Badge> comment must never be indexed
    view {
      <section>
        <Badge text={label}>hello</Badge>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        let refs = find_references(
            &snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Badge".into(),
            },
        );
        // 1. decl in ui/badge.wodget
        // 2. re-export in ui/index.wodget
        // 3. import in app.wodget
        // 4. opening <Badge ...> in app.wodget
        // 5. closing </Badge> in app.wodget
        assert_eq!(refs.len(), 5, "refs: {refs:#?}");
        let app_refs: Vec<&SymbolReference> =
            refs.iter().filter(|r| r.file == "app.wodget").collect();
        assert_eq!(app_refs.len(), 3, "app_refs: {app_refs:#?}");
        for r in &app_refs {
            assert_eq!(&app_src[r.span.start_byte..r.span.end_byte], "Badge");
        }
        // Verify neither the string literal `"</Badge>"` nor the comment `// </Badge>` was indexed.
        let (str_line, _) = line_col_of(app_src, "\"</Badge>\"");
        let (cmt_line, _) = line_col_of(app_src, "// </Badge>");
        assert!(app_refs.iter().all(|r| r.span.start_line != str_line));
        assert!(app_refs.iter().all(|r| r.span.start_line != cmt_line));

        // Goto-definition from closing `</Badge>` jumps straight to `ui/badge.wodget`!
        let (close_line, close_col) = line_col_of_nth(app_src, "</Badge>", 2);
        let defs = goto_definition(&snap, &mut cache, "app.wodget", close_line, close_col + 2);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].file, "ui/badge.wodget");
    }

    #[test]
    fn resolves_nested_record_constructors_chained_fields_and_cross_module_record_aliases() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "types/models.wodget",
            r#"module {
  export record Inner {
    title: text;
  }
  export record Outer {
    title: text;
    child: Inner;
  }
}
"#,
        )
        .unwrap();
        let app_src = r#"app "Nested" {
  import { Inner as ChildModel, Outer as ParentModel } from "./types/models.wodget";
  layout workspace;
  actor main {
    state parent: ParentModel = { title: "p", child: { title: "c" } };
    derive child_title: text = parent.child.title;
    action rebuild() {
      set parent = ParentModel {
        title: parent.title,
        child: ChildModel { title: parent.child.title }
      };
      set parent.child.title = "updated";
    }
    view {
      <section>
        <p>{parent.title}</p>
        <p>{child_title}</p>
      </section>
    }
  }
}
"#;
        snap.set_file("app.wodget", app_src).unwrap();
        snap.set_entry("app.wodget").unwrap();
        let mut cache = AnalysisCache::new();

        // Outer.title: decl in models.wodget + init `title: "p"` + `ParentModel { title:` + `parent.title` (x2) = 5
        let outer_refs = find_references(
            &snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Outer.title".into(),
            },
        );
        assert_eq!(outer_refs.len(), 5, "outer_refs: {outer_refs:#?}");

        // Inner.title: decl in models.wodget + nested init `child: { title: "c" }` + `parent.child.title` (derive)
        //              + `ChildModel { title:` + `parent.child.title` (rebuild) + `set parent.child.title` = 6
        let inner_refs = find_references(
            &snap,
            &mut cache,
            &SymbolQuery::Name {
                symbol: "Inner.title".into(),
            },
        );
        assert_eq!(inner_refs.len(), 6, "inner_refs: {inner_refs:#?}");

        // Disjoint spans!
        let mut spans = BTreeSet::new();
        for r in outer_refs.iter().chain(inner_refs.iter()) {
            assert!(spans.insert((r.file.clone(), r.span.start_byte, r.span.end_byte)));
        }
        assert_eq!(spans.len(), 11);
    }
}

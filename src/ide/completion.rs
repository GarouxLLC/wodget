//! Context-aware completions for Wodget source files, DOM tags/attributes, CSS vars, and flow contracts.

use crate::{
    flow_contract::HostEffect,
    ide::{
        cache::AnalysisCache,
        dom_vocab::{DomVocabContext, all_html_tags, all_svg_tags, allowed_attrs_for_tag},
        snapshot::WorkspaceSnapshot,
        symbols::{WorkspaceIndex, build_workspace_index},
        types::normalize_workspace_path,
    },
    language::source::SourceFile,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Completion item kind aligned with LSP categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionKind {
    Keyword,
    Variable,
    Field,
    Function,
    Method,
    Class,
    EnumMember,
    Property,
    Tag,
    Capability,
    Store,
    Component,
    Endpoint,
    CssVariable,
}

/// One deterministic completion suggestion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_text: Option<String>,
}

/// Syntax hints only. The compiler still requires the manifest and actor grants.
pub(super) fn standard_queries(before: &str) -> Option<(&'static str, Vec<CompletionItem>)> {
    use crate::{
        language::stdlib::Library,
        lexer::{Kind, lex},
        providers::neutral::contract::Type,
    };
    let prefix = before.strip_suffix('.')?;
    let lib = Library::named(trailing_ident_prefix(prefix))?;
    let ns = lib.namespace();
    let tokens = lex(before).ok()?;
    let n = tokens.len();
    if n < 9
        || !matches!(&tokens[n-3].kind, Kind::Ident(s) if s==ns)
        || tokens[n - 2].kind != Kind::Symbol('.')
        || tokens[n - 2].end != before.len()
        || tokens[n - 3].end != tokens[n - 2].start
    {
        return None;
    }
    let (end, libs) = crate::language::stdlib::prelude(before, &tokens).ok()?;
    if end == 0 || !libs.contains(&lib) {
        return None;
    }
    let items = lib.contract()
        .operations
        .into_iter()
        .filter_map(|(label, op)| {
            let (Type::Named { name: input }, Type::Named { name: output }) = (op.input, op.output)
            else {
                return None;
            };
            let label = lib.query(&label).to_owned();
            let detail = Some(format!(
                "std/{ns} · local query {label}({input}) -> {output} · requires actor grant {ns}_{label}"
            ));
            Some(CompletionItem {
                label,
                kind: CompletionKind::Capability,
                detail,
                insert_text: None,
            })
        })
        .collect();
    Some((ns, items))
}

/// Computes deterministic context-aware completions at 1-based `(file, line, column)`.
pub fn completions(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
    line: usize,
    column: usize,
) -> Vec<CompletionItem> {
    let Ok(norm_file) = normalize_workspace_path(file) else {
        return Vec::new();
    };
    let Some(text) = snapshot.effective_file(&norm_file) else {
        return Vec::new();
    };
    let sf = SourceFile::new(norm_file.clone(), text);
    let offset = sf.offset(line, column).unwrap_or(text.len());
    let before = &text[..offset.min(text.len())];
    let index = build_workspace_index(snapshot, cache);

    // 1. Flow-contract JSON context.
    if norm_file.ends_with(".json") {
        return complete_flow_contract_json(snapshot, &index, before);
    }

    let mut items = Vec::new();
    let prefix = trailing_ident_prefix(before);
    // Attribute completion intentionally treats ':' as an identifier byte.
    // A qualified type replaces only the text after the adjacent colons.
    if let Some((_, typed)) = prefix.rsplit_once("::")
        && let Some(context) = before[..before.len() - typed.len()].strip_suffix("local::")
        && context.trim_end().ends_with([':', '<', '(', ',', '>'])
    {
        for kind in [
            crate::ast::LocalKind::File,
            crate::ast::LocalKind::UploadGrant,
        ] {
            items.push(CompletionItem {
                label: kind.spelling()["local::".len()..].to_owned(),
                kind: CompletionKind::Class,
                detail: Some(format!("{} (requires transfer.local.v1)", kind.spelling())),
                insert_text: None,
            });
        }
        return filter_and_sort(items, typed);
    }
    if let Some((_, standard)) = standard_queries(&before[..before.len() - prefix.len()]) {
        return filter_and_sort(standard, prefix);
    }

    // 2. CSS custom properties (`--...` or `var(--`).
    if prefix.starts_with("--") || before.ends_with("var(--") || before.ends_with("var(") {
        for prop in &index.css_custom_properties {
            items.push(CompletionItem {
                label: prop.clone(),
                kind: CompletionKind::CssVariable,
                detail: Some("CSS custom property".into()),
                insert_text: None,
            });
        }
        return filter_and_sort(items, prefix);
    }

    // 3. Union variant completion (`UnionName::...`).
    if let Some(union_name) = preceding_double_colon_target(before, prefix)
        && let Some(un) = index.unions.iter().find(|u| u.name == union_name)
    {
        for (vname, payload) in &un.variants {
            items.push(CompletionItem {
                label: vname.clone(),
                kind: CompletionKind::EnumMember,
                detail: Some(match payload {
                    Some(t) => format!("{union_name}::{vname}({t})"),
                    None => format!("{union_name}::{vname}"),
                }),
                insert_text: payload.as_ref().map(|_| format!("{vname}()")),
            });
        }
        return filter_and_sort(items, prefix);
    }

    // 4. Member / field completion (`target.field`).
    if let Some(target) = preceding_dot_target(before, prefix) {
        complete_dot_members(&index, &norm_file, line, column, target, &mut items);
        if !items.is_empty() {
            return filter_and_sort(items, prefix);
        }
    }

    // 5. `uses ...` capability completion.
    if in_clause_keyword(before, "uses") {
        for sym in index
            .symbols
            .iter()
            .filter(|s| matches!(s.kind.as_str(), "capability" | "operation"))
        {
            items.push(CompletionItem {
                label: sym.name.clone(),
                kind: CompletionKind::Capability,
                detail: Some(sym.signature.clone()),
                insert_text: None,
            });
        }
        return filter_and_sort(items, prefix);
    }

    // 6. `reads ...` store completion.
    if in_clause_keyword(before, "reads") {
        for store in &index.stores {
            items.push(CompletionItem {
                label: store.name.clone(),
                kind: CompletionKind::Store,
                detail: Some(format!("data {}", store.name)),
                insert_text: None,
            });
        }
        return filter_and_sort(items, prefix);
    }

    // 7. View tag & per-tag attribute completion (backed by `wodget-dom-vocab`).
    if let Some(tag_ctx) = detect_template_tag_context(before) {
        match tag_ctx {
            TagContext::TagName => {
                for tag in all_html_tags() {
                    items.push(CompletionItem {
                        label: tag,
                        kind: CompletionKind::Tag,
                        detail: Some("HTML tag (wodget-dom-vocab)".into()),
                        insert_text: None,
                    });
                }
                for tag in all_svg_tags() {
                    items.push(CompletionItem {
                        label: tag,
                        kind: CompletionKind::Tag,
                        detail: Some("SVG tag (wodget-dom-vocab)".into()),
                        insert_text: None,
                    });
                }
                for comp in &index.components {
                    items.push(CompletionItem {
                        label: comp.name.clone(),
                        kind: CompletionKind::Component,
                        detail: Some(format!("component {}", comp.name)),
                        insert_text: None,
                    });
                }
                return filter_and_sort(items, prefix);
            }
            TagContext::AttributeName(tag) => {
                if let Some(comp) = index.components.iter().find(|c| c.name == tag) {
                    for (pname, pty) in &comp.props {
                        items.push(CompletionItem {
                            label: pname.clone(),
                            kind: CompletionKind::Property,
                            detail: Some(format!("prop {pname}: {pty}")),
                            insert_text: Some(format!("{pname}={{}}")),
                        });
                    }
                    for (ename, ety) in &comp.events {
                        items.push(CompletionItem {
                            label: format!("on:{ename}"),
                            kind: CompletionKind::Method,
                            detail: Some(format!("event {ename}: {ety}")),
                            insert_text: Some(format!("on:{ename}={{}}")),
                        });
                    }
                } else {
                    for attr in allowed_attrs_for_tag(&tag, DomVocabContext::Template) {
                        items.push(CompletionItem {
                            label: attr.clone(),
                            kind: CompletionKind::Property,
                            detail: Some(format!("allowed attribute on <{tag}>")),
                            insert_text: None,
                        });
                    }
                    for directive in [
                        ("bind:value", "Two-way state binding"),
                        ("bind:checked", "Two-way checkbox binding"),
                        ("on:click", "Click event handler"),
                        ("on:input", "Input event handler"),
                        ("on:change", "Change event handler"),
                        ("on:submit", "Form submit handler"),
                        ("input", "Flow-contract user input site name"),
                    ] {
                        items.push(CompletionItem {
                            label: directive.0.into(),
                            kind: CompletionKind::Property,
                            detail: Some(directive.1.into()),
                            insert_text: None,
                        });
                    }
                }
                return filter_and_sort(items, prefix);
            }
        }
    }

    // 8. General expression / statement scope completions.
    let enclosing_actor = index
        .actors
        .iter()
        .find(|a| a.file == norm_file && a.span.contains_position(line, column));

    if let Some(actor) = enclosing_actor {
        for sym in index
            .symbols
            .iter()
            .filter(|s| s.owner.as_deref() == Some(actor.name.as_str()))
        {
            let kind = match sym.kind.as_str() {
                "action" => CompletionKind::Method,
                "state" | "derived" | "resource" => CompletionKind::Variable,
                _ => CompletionKind::Field,
            };
            items.push(CompletionItem {
                label: sym.name.clone(),
                kind,
                detail: Some(sym.signature.clone()),
                insert_text: None,
            });
        }
        for store_name in &actor.reads {
            items.push(CompletionItem {
                label: store_name.clone(),
                kind: CompletionKind::Store,
                detail: Some(format!("readable store {store_name}")),
                insert_text: None,
            });
        }
        for cap_name in &actor.uses {
            items.push(CompletionItem {
                label: cap_name.clone(),
                kind: CompletionKind::Capability,
                detail: Some(format!("granted capability {cap_name}")),
                insert_text: None,
            });
        }
    }

    // Imported names (including aliases) take precedence over fallback calls.
    let native = snapshot.profile() == crate::web::profile::Profile::Uix1;
    let bindings = index.module_bindings.get(&norm_file);
    let functions: std::collections::BTreeMap<_, _> = index
        .symbols
        .iter()
        .filter(|s| s.kind == "function" && s.owner.is_none())
        .map(|s| (&s.id, &s.signature))
        .collect();
    for (name, binding) in bindings.into_iter().flatten() {
        if let Some(signature) = binding.target.as_ref().and_then(|id| functions.get(id)) {
            items.push(CompletionItem {
                label: name.clone(),
                kind: CompletionKind::Function,
                detail: Some((*signature).clone()),
                insert_text: None,
            });
        }
    }
    for call in crate::language::calls::ALL {
        if !call.available(native) || bindings.is_some_and(|b| b.contains_key(call.name)) {
            continue;
        }
        items.push(CompletionItem {
            label: call.name.into(),
            kind: CompletionKind::Function,
            detail: Some(call.detail()),
            insert_text: None,
        });
    }
    // A function in an unrelated module cannot shadow a builtin here.
    for sym in index.symbols.iter().filter(|s| {
        s.owner.is_none()
            && (s.kind != "function"
                || (s.file == norm_file && !index.parsed_files.contains(&norm_file)))
    }) {
        let kind = match sym.kind.as_str() {
            "function" => CompletionKind::Function,
            "record" | "union" => CompletionKind::Class,
            "store" => CompletionKind::Store,
            "capability" | "operation" => CompletionKind::Capability,
            "component" => CompletionKind::Component,
            _ => CompletionKind::Variable,
        };
        items.push(CompletionItem {
            label: sym.name.clone(),
            kind,
            detail: Some(sym.signature.clone()),
            insert_text: None,
        });
    }
    for kw in [
        "actor",
        "headless",
        "data",
        "capability",
        "operation",
        "record",
        "union",
        "component",
        "fn",
        "state",
        "derive",
        "action",
        "resource",
        "reads",
        "uses",
        "view",
        "style",
        "layout",
        "set",
        "update",
        "invoke",
        "await",
        "if",
        "else",
        "match",
        "for",
        "let",
        "with",
        "in",
    ] {
        items.push(CompletionItem {
            label: kw.into(),
            kind: CompletionKind::Keyword,
            detail: Some(
                match kw {
                    "let" => "let name = value in expression · evaluates once",
                    "with" => "record with { field: value } · shallow record copy",
                    "in" => "body of an expression-local binding",
                    _ => "keyword",
                }
                .into(),
            ),
            insert_text: None,
        });
    }

    filter_and_sort(items, prefix)
}

fn complete_dot_members(
    index: &WorkspaceIndex,
    file: &str,
    line: usize,
    column: usize,
    target: &str,
    items: &mut Vec<CompletionItem>,
) {
    // Store fields (`board.message`).
    if let Some(store) = index.stores.iter().find(|s| s.name == target) {
        for (fname, fty) in &store.fields {
            items.push(CompletionItem {
                label: fname.clone(),
                kind: CompletionKind::Field,
                detail: Some(format!("{}.{fname}: {fty}", store.name)),
                insert_text: None,
            });
        }
        return;
    }

    // Record fields (direct record name or variable typed as a record).
    let record_name = index
        .records
        .iter()
        .find(|r| r.name == target)
        .map(|r| r.name.as_str())
        .or_else(|| {
            let enclosing = index
                .actors
                .iter()
                .find(|a| a.file == file && a.span.contains_position(line, column))
                .map(|a| a.name.as_str());
            index
                .symbols
                .iter()
                .find(|s| {
                    s.name == target && (enclosing.is_none() || s.owner.as_deref() == enclosing)
                })
                .and_then(|s| s.ty.as_deref())
        });

    if let Some(rname) = record_name
        && let Some(rec) = index.records.iter().find(|r| r.name == rname)
    {
        for (fname, fty) in &rec.fields {
            items.push(CompletionItem {
                label: fname.clone(),
                kind: CompletionKind::Field,
                detail: Some(format!("{}.{fname}: {fty}", rec.name)),
                insert_text: None,
            });
        }
    }
}

fn complete_flow_contract_json(
    snapshot: &WorkspaceSnapshot,
    index: &WorkspaceIndex,
    before: &str,
) -> Vec<CompletionItem> {
    let prefix = trailing_json_string_prefix(before);
    let mut items = Vec::new();
    for kind in [
        "user_input",
        "capability_result",
        "capability_argument",
        "capability_occurrence",
        "host_effect",
    ] {
        items.push(CompletionItem {
            label: kind.into(),
            kind: CompletionKind::Endpoint,
            detail: Some("flow-contract endpoint kind".into()),
            insert_text: None,
        });
    }
    for effect in HostEffect::ALL {
        items.push(CompletionItem {
            label: effect.name().into(),
            kind: CompletionKind::Endpoint,
            detail: Some("host_effect sink".into()),
            insert_text: None,
        });
    }
    for sym in index
        .symbols
        .iter()
        .filter(|s| matches!(s.kind.as_str(), "capability" | "operation"))
    {
        items.push(CompletionItem {
            label: sym.name.clone(),
            kind: CompletionKind::Capability,
            detail: Some(format!("capability endpoint ({})", sym.signature)),
            insert_text: None,
        });
    }
    // Include existing node IDs in the flow contract for edge/restriction references.
    if let Some(raw) = snapshot.effective_flow_contract()
        && let Ok(contract) = crate::flow_contract::parse(raw)
    {
        for node in contract.nodes() {
            items.push(CompletionItem {
                label: node.id.clone(),
                kind: CompletionKind::Endpoint,
                detail: Some(format!("contract {:?} node", node.kind).to_lowercase()),
                insert_text: None,
            });
        }
    }
    filter_and_sort(items, prefix)
}

enum TagContext {
    TagName,
    AttributeName(String),
}

fn detect_template_tag_context(before: &str) -> Option<TagContext> {
    let lt = before.rfind('<')?;
    let after_lt = &before[lt + 1..];
    if after_lt.contains('>') || after_lt.starts_with('/') {
        return None;
    }
    // Ignore comparison operators like `a < b` when `<` is followed by whitespace or digits.
    if after_lt.starts_with(' ') || after_lt.starts_with('=') {
        return None;
    }
    if let Some(ws_idx) = after_lt.find(|c: char| c.is_whitespace()) {
        let tag = &after_lt[..ws_idx];
        if !tag.is_empty()
            && tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            // Ensure we are not inside a quoted attribute value or `{expr}`.
            let tail = &after_lt[ws_idx..];
            let quotes = tail.bytes().filter(|&b| b == b'"').count();
            let opens = tail.bytes().filter(|&b| b == b'{').count();
            let closes = tail.bytes().filter(|&b| b == b'}').count();
            if quotes % 2 == 0 && opens <= closes {
                return Some(TagContext::AttributeName(tag.to_owned()));
            }
        }
        None
    } else {
        Some(TagContext::TagName)
    }
}

fn trailing_ident_prefix(before: &str) -> &str {
    let bytes = before.as_bytes();
    let mut start = bytes.len();
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':') {
            start -= 1;
        } else {
            break;
        }
    }
    &before[start..]
}

fn trailing_json_string_prefix(before: &str) -> &str {
    if let Some(q) = before.rfind('"') {
        let tail = &before[q + 1..];
        if !tail.contains(['\n', ',', '}', ']']) {
            return tail;
        }
    }
    trailing_ident_prefix(before)
}

fn preceding_dot_target<'a>(before: &'a str, prefix: &str) -> Option<&'a str> {
    let without_prefix = before.strip_suffix(prefix)?;
    let before_dot = without_prefix.strip_suffix('.')?;
    let bytes = before_dot.as_bytes();
    let mut start = bytes.len();
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    let target = &before_dot[start..];
    (!target.is_empty()).then_some(target)
}

fn preceding_double_colon_target<'a>(before: &'a str, prefix: &str) -> Option<&'a str> {
    let without_prefix = before.strip_suffix(prefix)?;
    let before_cc = without_prefix.strip_suffix("::")?;
    let bytes = before_cc.as_bytes();
    let mut start = bytes.len();
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    let target = &before_cc[start..];
    (!target.is_empty()).then_some(target)
}

fn in_clause_keyword(before: &str, kw: &str) -> bool {
    let last_semi = before.rfind([';', '{', '}']).map_or(0, |i| i + 1);
    let clause = before[last_semi..].trim_start();
    clause == kw || clause.starts_with(&format!("{kw} ")) || clause.starts_with(&format!("{kw}\n"))
}

fn filter_and_sort(items: Vec<CompletionItem>, prefix: &str) -> Vec<CompletionItem> {
    let lower_prefix = prefix.to_ascii_lowercase();
    let mut seen = BTreeSet::new();
    let mut out: Vec<CompletionItem> = items
        .into_iter()
        .filter(|item| {
            (lower_prefix.is_empty() || item.label.to_ascii_lowercase().starts_with(&lower_prefix))
                && seen.insert((item.label.clone(), item.kind))
        })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label).then(a.kind.cmp(&b.kind)));
    out
}

//! Incremental diagnostics engine with clean recovery-adapter seams (spec Section 2.2 & 4.1A).

use crate::{
    Diagnostic, Severity,
    ast::{LayoutNode, Program, Span},
    backends::web::profile::Profile,
    check::{Checked, ContractOptions, Policy},
    flow_contract::{self, Contract},
    ide::{
        cache::{AnalysisCache, ProgramCacheKey},
        dom_vocab::{all_html_tags, all_svg_tags},
        quickfix,
        snapshot::WorkspaceSnapshot,
        symbols::collect_symbol_pool,
        types::{
            DiagnoseResult, IdeDiagnostic, IdeSeverity, IdeSpan, RelatedLocation, rank_candidates,
        },
    },
    language::{
        modules::{self, LinkedProgram},
        parser,
        source::{SourceFile, is_source_path},
    },
};
use std::collections::BTreeMap;

/// Per-file parsed representation cached in [`AnalysisCache`].
#[derive(Clone, Debug)]
pub struct ParsedFileData {
    pub path: String,
    pub source: SourceFile,
    pub library: bool,
    pub imports: Vec<ParsedImport>,
    pub program: Option<Program>,
    pub fallback_decls: Vec<FallbackDecl>,
    pub parse_diagnostics: Vec<Diagnostic>,
}

/// Lightweight import record kept in [`ParsedFileData`].
#[derive(Clone, Debug)]
pub struct ParsedImport {
    pub span: Span,
    pub path: String,
    pub names: Vec<(String, String, Span)>,
    pub reexport: bool,
}

/// Fallback declaration extracted via line scanning when full parsing fails.
#[derive(Clone, Debug)]
pub struct FallbackDecl {
    pub kind: String,
    pub name: String,
    pub owner: Option<String>,
    pub span: IdeSpan,
}

/// Clean internal adapter for parsing a single `.wodget`/`.ifc` file for IDE analysis
/// using the multi-error recovering parser.
pub(crate) fn parse_file_for_ide(path: &str, source_text: &str) -> ParsedFileData {
    let source = SourceFile::new(path.to_owned(), source_text);
    let (maybe_unit, mut parse_diagnostics) = parser::parse_unit_recovering(source_text);
    for diag in &mut parse_diagnostics {
        diag.source = Some(path.to_owned());
    }
    match maybe_unit {
        Some(mut unit) => {
            unit.program.sources.insert(0, source.clone());
            let imports = unit
                .imports
                .into_iter()
                .map(|imp| ParsedImport {
                    span: imp.span,
                    path: imp.path,
                    names: imp.names,
                    reexport: imp.reexport,
                })
                .collect();
            let fallback_decls = if parse_diagnostics.is_empty() {
                Vec::new()
            } else {
                scan_fallback_declarations(&source)
            };
            ParsedFileData {
                path: path.to_owned(),
                source,
                library: unit.library,
                imports,
                program: Some(unit.program),
                fallback_decls,
                parse_diagnostics,
            }
        }
        None => {
            let fallback_decls = scan_fallback_declarations(&source);
            ParsedFileData {
                path: path.to_owned(),
                source,
                library: looks_like_module(source_text),
                imports: Vec::new(),
                program: None,
                fallback_decls,
                parse_diagnostics,
            }
        }
    }
}

/// Outcome of [`check_program_for_ide`].
pub(crate) struct ProgramCheckOutcome<'a> {
    #[allow(dead_code)]
    pub checked: Option<Checked<'a>>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Clean internal adapter for checking a linked program (with optional flow contract)
/// using the multi-error recovering checker.
pub(crate) fn check_program_for_ide<'a>(
    linked: &'a LinkedProgram,
    policy: &'a Policy,
    profile: Profile,
    contract: Option<&Contract>,
) -> ProgramCheckOutcome<'a> {
    let recovering = linked.check_profile_recovering(policy, profile);
    if !recovering.diagnostics.is_empty() {
        let mut diagnostics = recovering.diagnostics;
        diagnostics.extend(recovering.warnings);
        return ProgramCheckOutcome {
            checked: None,
            diagnostics,
        };
    }

    if let Some(contract) = contract {
        let options = ContractOptions::new(contract);
        match linked.check_profile_with_contract(policy, profile, options) {
            Ok(checked) => {
                let mut diagnostics = checked.warnings.clone();
                diagnostics.extend(checked.flow_contract().diagnostics.iter().cloned());
                ProgramCheckOutcome {
                    checked: Some(checked),
                    diagnostics,
                }
            }
            Err(failure) => {
                let mut diagnostics = Vec::new();
                if let Some(report) = failure.report {
                    diagnostics.extend(report.diagnostics);
                }
                if diagnostics.is_empty() {
                    diagnostics.push(failure.diagnostic);
                }
                ProgramCheckOutcome {
                    checked: None,
                    diagnostics,
                }
            }
        }
    } else {
        let diagnostics = recovering.warnings;
        ProgramCheckOutcome {
            checked: recovering.checked,
            diagnostics,
        }
    }
}

/// Runs full incremental workspace diagnostics (parse, module link, policy, type/authority/DOM,
/// and flow contract when present), memoized in `cache`.
pub fn diagnose(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    include_warnings: bool,
) -> DiagnoseResult {
    let effective_files = snapshot.effective_files();
    let entry = snapshot.resolved_entry();
    let policy_raw = snapshot.effective_policy();
    let contract_raw = snapshot.effective_flow_contract();
    let cache_key = ProgramCacheKey::compute(
        entry.as_deref(),
        snapshot.profile(),
        &effective_files,
        policy_raw,
        contract_raw,
    );
    if let Some(cached) = cache.get_diagnostics(&cache_key, include_warnings) {
        return cached;
    }

    let result = snapshot.limits().run(|| {
        diagnose_uncached(
            snapshot,
            cache,
            &effective_files,
            entry.as_deref(),
            policy_raw,
            contract_raw,
            include_warnings,
        )
    });
    cache.insert_diagnostics(cache_key, include_warnings, result.clone());
    result
}

fn diagnose_uncached(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    effective_files: &BTreeMap<String, String>,
    entry: Option<&str>,
    policy_raw: Option<&str>,
    contract_raw: Option<&str>,
    include_warnings: bool,
) -> DiagnoseResult {
    let mut source_map: BTreeMap<String, SourceFile> = BTreeMap::new();
    let mut raw_diagnostics: Vec<Diagnostic> = Vec::new();
    let mut any_parse_error = false;

    for (path, content) in effective_files {
        if is_source_path(path) {
            let parsed = cache.get_or_parse_file(path, content, parse_file_for_ide);
            source_map.insert(path.clone(), parsed.source.clone());
            if !parsed.parse_diagnostics.is_empty() {
                any_parse_error = true;
                raw_diagnostics.extend(parsed.parse_diagnostics.iter().cloned());
            }
        } else {
            source_map.insert(path.clone(), SourceFile::new(path.clone(), content));
        }
    }

    // Parse policy JSON if present.
    let parsed_policy: Option<Policy> = match policy_raw {
        Some(raw) => match Policy::from_json(raw) {
            Ok(p) => Some(p),
            Err(mut diag) => {
                diag.source = Some(snapshot.policy_path().unwrap_or("policy.json").to_owned());
                raw_diagnostics.push(diag);
                None
            }
        },
        None => None,
    };

    // Parse flow contract JSON if present.
    let parsed_contract: Option<Contract> = match contract_raw {
        Some(raw) => match flow_contract::parse(raw) {
            Ok(c) => Some(c),
            Err(err) => {
                let mut diag = Diagnostic::new(err.code.name(), err.to_string(), 1, 1);
                diag.source = Some(
                    snapshot
                        .flow_contract_path()
                        .unwrap_or("flow.contract.json")
                        .to_owned(),
                );
                raw_diagnostics.push(diag);
                None
            }
        },
        None => None,
    };

    // Link and check using multi-error recovery when an entry exists.
    if let Some(entry_path) = entry {
        let wodget_sources: BTreeMap<String, String> = effective_files
            .iter()
            .filter(|(p, _)| is_source_path(p))
            .map(|(p, c)| (p.clone(), c.clone()))
            .collect();
        let (maybe_linked, link_diags) = modules::link_recovering(entry_path, &wodget_sources);
        for diag in link_diags {
            let duplicate = raw_diagnostics.iter().any(|existing| {
                existing.code == diag.code
                    && existing.source == diag.source
                    && existing.line == diag.line
                    && existing.column == diag.column
                    && existing.message == diag.message
            });
            if !duplicate {
                raw_diagnostics.push(diag);
            }
        }
        if let Some(linked) = maybe_linked
            && let Some(policy) = &parsed_policy
        {
            let contract_for_check = if any_parse_error {
                None
            } else {
                parsed_contract.as_ref()
            };
            let outcome =
                check_program_for_ide(&linked, policy, snapshot.profile(), contract_for_check);
            raw_diagnostics.extend(outcome.diagnostics);
        }
    }

    // Build symbol index for enrichment & quick fixes.
    let index = crate::ide::symbols::build_workspace_index(snapshot, cache);
    let symbol_pool = collect_symbol_pool(&index);
    let default_file = entry
        .map(str::to_owned)
        .or_else(|| effective_files.keys().next().cloned())
        .unwrap_or_default();

    let mut enriched: Vec<IdeDiagnostic> = Vec::new();
    for diag in raw_diagnostics {
        let severity = match diag.severity {
            Severity::Error => IdeSeverity::Error,
            Severity::Warning => IdeSeverity::Warning,
        };
        if !include_warnings && severity == IdeSeverity::Warning {
            continue;
        }
        let file = diag
            .source
            .as_deref()
            .filter(|s| *s != "input.ifc")
            .unwrap_or(&default_file)
            .to_owned();
        let sf = source_map.get(&file);
        let span = diagnostic_span(&diag, sf);
        let related = diag
            .related
            .iter()
            .map(|r| {
                let rfile = r
                    .source
                    .as_deref()
                    .filter(|s| *s != "input.ifc")
                    .unwrap_or(&file)
                    .to_owned();
                let rsf = source_map.get(&rfile);
                let rspan = match (rsf, r.range) {
                    (Some(src), Some(range)) => IdeSpan::from_byte_range(src, range),
                    (Some(src), None) => IdeSpan::point_in_source(src, r.line, r.column),
                    (None, _) => IdeSpan::from_ast_span(
                        Span {
                            line: r.line,
                            column: r.column,
                            file: r.file,
                            range: r.range,
                            generated: false,
                        },
                        None,
                    ),
                };
                RelatedLocation {
                    file: rfile,
                    span: rspan,
                    message: r.message.clone(),
                }
            })
            .collect();

        let (expected, actual) = extract_expected_actual(&diag.message);
        let candidates = suggest_candidates(&diag.code, &diag.message, &symbol_pool);
        let mut ide_diag = IdeDiagnostic {
            code: diag.code,
            severity,
            file,
            span,
            message: diag.message,
            related,
            expected,
            actual,
            candidates,
            quick_fixes: Vec::new(),
        };
        ide_diag.quick_fixes =
            quickfix::suggest_quick_fixes(&ide_diag, &source_map, &index, snapshot);
        enriched.push(ide_diag);
    }

    enriched.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_line.cmp(&b.span.start_line))
            .then(a.span.start_col.cmp(&b.span.start_col))
            .then(a.code.cmp(&b.code))
    });

    let error_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Error)
        .count();
    let warning_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Warning)
        .count();

    DiagnoseResult {
        valid: error_count == 0,
        error_count,
        warning_count,
        diagnostics: enriched,
    }
}

pub(crate) fn diagnostic_span(diag: &Diagnostic, sf: Option<&SourceFile>) -> IdeSpan {
    if let Some(src) = sf {
        if let Some(range) = diag.range {
            return IdeSpan::from_byte_range(src, range);
        }
        return IdeSpan::point_in_source(src, diag.line, diag.column);
    }
    IdeSpan::from_ast_span(
        Span {
            line: diag.line,
            column: diag.column,
            file: diag.file,
            range: diag.range,
            generated: diag.generated,
        },
        None,
    )
}

fn extract_expected_actual(message: &str) -> (Option<String>, Option<String>) {
    // Parse common compiler patterns like "expected X, got Y" or "expected X, found Y".
    for sep in [", got ", ", found ", "; got ", "; found "] {
        if let Some(exp_idx) = message.find("expected ") {
            let after_exp = &message[exp_idx + "expected ".len()..];
            if let Some(sep_idx) = after_exp.find(sep) {
                let expected = after_exp[..sep_idx].trim().trim_matches('`').to_owned();
                let tail = after_exp[sep_idx + sep.len()..].trim();
                let actual = tail
                    .split([';', '.', '\n'])
                    .next()
                    .unwrap_or(tail)
                    .trim()
                    .trim_matches('`')
                    .to_owned();
                if !expected.is_empty() && !actual.is_empty() {
                    return (Some(expected), Some(actual));
                }
            }
        }
    }
    (None, None)
}

fn suggest_candidates(code: &str, message: &str, pool: &SymbolPool) -> Vec<String> {
    let needle = extract_mentioned_token(message);
    let Some(needle) = needle else {
        return Vec::new();
    };
    let lower_msg = message.to_ascii_lowercase();
    if code.contains("TAG") || lower_msg.contains("tag") || lower_msg.contains("element") {
        let html = all_html_tags();
        let svg = all_svg_tags();
        let combined: Vec<&str> = html
            .iter()
            .map(String::as_str)
            .chain(svg.iter().map(String::as_str))
            .chain(pool.components.iter().map(String::as_str))
            .collect();
        return rank_candidates(&needle, combined, 5);
    }
    if lower_msg.contains("capability") || lower_msg.contains("operation") {
        let combined: Vec<&str> = pool
            .capabilities
            .iter()
            .map(String::as_str)
            .chain(pool.operations.iter().map(String::as_str))
            .collect();
        return rank_candidates(&needle, combined, 5);
    }
    if lower_msg.contains("field") {
        return rank_candidates(&needle, pool.fields.iter().map(String::as_str), 5);
    }
    if lower_msg.contains("store") || lower_msg.contains("data") {
        return rank_candidates(&needle, pool.stores.iter().map(String::as_str), 5);
    }
    rank_candidates(&needle, pool.all.iter().map(String::as_str), 5)
}

/// Flattened name pools used for edit-distance candidate ranking.
#[derive(Default)]
pub(crate) struct SymbolPool {
    pub all: Vec<String>,
    pub capabilities: Vec<String>,
    pub operations: Vec<String>,
    pub stores: Vec<String>,
    pub fields: Vec<String>,
    pub components: Vec<String>,
}

/// Extracts an identifier mentioned in a compiler diagnostic message.
pub(crate) fn extract_mentioned_token(message: &str) -> Option<String> {
    // 1. Backtick-quoted identifier.
    if let Some(start) = message.find('`') {
        let rest = &message[start + 1..];
        if let Some(end) = rest.find('`') {
            let tok = rest[..end].trim();
            if !tok.is_empty() && !tok.contains(' ') {
                return Some(tok.to_owned());
            }
        }
    }
    // 2. Common compiler phrases: "unknown X <ident>", "undeclared X <ident>", "missing X <ident>".
    for prefix in [
        "unknown identifier ",
        "unknown symbol ",
        "unknown capability ",
        "unknown operation ",
        "unknown field ",
        "unknown store ",
        "unknown actor ",
        "unknown component ",
        "unknown type ",
        "unknown tag ",
        "unknown element ",
        "unknown action ",
        "unknown variant ",
        "unknown ",
        "undeclared ",
        "cannot find ",
        "disallowed tag ",
        "unsupported tag ",
        "missing capability ",
        "not granted ",
        "does not use ",
        "ungranted capability ",
    ] {
        let lower = message.to_ascii_lowercase();
        if let Some(idx) = lower.find(prefix) {
            let rest = &message[idx + prefix.len()..];
            let token: String = rest
                .trim_start_matches(['`', '"', '\'', '<', ':'])
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-' | '.'))
                .collect();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    // 3. Colon suffix like "unknown capability: foo".
    if let Some((_, tail)) = message.rsplit_once(':') {
        let token: String = tail
            .trim()
            .trim_matches(['`', '"', '\'', '.'])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-'))
            .collect();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

fn looks_like_module(source: &str) -> bool {
    source
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("//"))
        .is_some_and(|l| l.starts_with("module "))
}

/// Line-based declaration fallback scanner when a file has syntax errors.
fn scan_fallback_declarations(source: &SourceFile) -> Vec<FallbackDecl> {
    let mut decls = Vec::new();
    let mut current_owner: Option<String> = None;
    let mut owner_brace_depth: i32 = 0;

    for (line_idx, raw_line) in source.text().lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.starts_with("//") || trimmed.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = trimmed
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(c, '{' | '}' | '(' | ')' | ':' | ';' | ',' | '<' | '>')
            })
            .filter(|t| !t.is_empty())
            .collect();

        let matched = match tokens.as_slice() {
            ["headless", "actor", name, ..] => Some(("actor", *name, true)),
            ["actor", name, ..] => Some(("actor", *name, true)),
            ["data", name, ..] => Some(("store", *name, true)),
            ["component", name, ..] => Some(("component", *name, true)),
            ["record", name, ..] => Some(("record", *name, true)),
            ["union", name, ..] => Some(("union", *name, true)),
            ["capability", name, ..] => Some(("capability", *name, false)),
            ["operation", name, ..] => Some(("operation", *name, false)),
            ["function", name, ..] => Some(("function", *name, false)),
            ["action", name, ..] => Some(("action", *name, false)),
            ["state", name, ..] => Some(("state", *name, false)),
            ["derive", name, ..] => Some(("derived", *name, false)),
            ["resource", name, ..] => Some(("resource", *name, false)),
            _ => None,
        };

        if let Some((kind, name, opens_owner)) = matched {
            let col = raw_line
                .find(name)
                .map_or(1, |b| raw_line[..b].chars().count() + 1);
            let span = if let Some(start) = source.offset(line_no, col) {
                let end = (start + name.len()).min(source.text().len());
                IdeSpan::from_byte_range(source, crate::language::source::ByteRange { start, end })
            } else {
                IdeSpan::point_in_source(source, line_no, col)
            };
            let owner = if opens_owner {
                None
            } else {
                current_owner.clone()
            };
            decls.push(FallbackDecl {
                kind: kind.to_owned(),
                name: name.to_owned(),
                owner,
                span,
            });
            if opens_owner {
                current_owner = Some(name.to_owned());
                owner_brace_depth = 0;
            }
        }

        if current_owner.is_some() {
            for ch in trimmed.chars() {
                if ch == '{' {
                    owner_brace_depth += 1;
                } else if ch == '}' {
                    owner_brace_depth -= 1;
                    if owner_brace_depth <= 0 {
                        current_owner = None;
                        owner_brace_depth = 0;
                        break;
                    }
                }
            }
        }
    }
    decls
}

/// Collects layout slot names recursively from `Program::layout_nodes`.
pub(crate) fn collect_layout_slots(nodes: &[LayoutNode], out: &mut Vec<(String, Span)>) {
    for node in nodes {
        match node {
            LayoutNode::ActorSlot { name, span } => out.push((name.clone(), *span)),
            LayoutNode::Element { children, .. } => collect_layout_slots(children, out),
            LayoutNode::Text { .. } => {}
        }
    }
}

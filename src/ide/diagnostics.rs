//! Incremental diagnostics engine with clean recovery-adapter seams (spec Section 2.2 & 4.1A).

use crate::{
    Diagnostic, Severity,
    ast::{LayoutNode, Program, Span},
    backends::web::profile::Profile,
    check::{Checked, ContractOptions, Policy},
    flow_contract::{
        self, Contract, RestrictionAllow, RestrictionFrom, RuleStatus, analysis::RuleReport,
    },
    ide::{
        cache::{AnalysisCache, ProgramCacheKey},
        dom_vocab::{all_html_tags, all_svg_tags},
        flow::explain_rule_on_checked,
        quickfix::{self, FlowViolationContext},
        snapshot::WorkspaceSnapshot,
        symbols::collect_symbol_pool,
        types::{
            DiagnoseResult, IdeDiagnostic, IdeSeverity, IdeSpan, RelatedLocation,
            compute_diagnostic_id, rank_candidates,
        },
    },
    language::{
        modules::{self, LinkedProgram},
        parser,
        source::{SourceFile, is_source_path},
    },
};
use std::{collections::BTreeMap, sync::Arc};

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

/// Raw compiler diagnostic paired with optional structured flow-contract violation witness.
pub(crate) struct RawDiagnostic {
    pub diagnostic: Diagnostic,
    pub flow_violation: Option<FlowViolationContext>,
}

impl RawDiagnostic {
    fn plain(diagnostic: Diagnostic) -> Self {
        Self {
            diagnostic,
            flow_violation: None,
        }
    }
}

/// Outcome of [`check_program_for_ide`].
pub(crate) struct ProgramCheckOutcome<'a> {
    #[allow(dead_code)]
    pub checked: Option<Checked<'a>>,
    pub diagnostics: Vec<RawDiagnostic>,
    pub flow_contract_checked: bool,
}

fn is_candidate_inline_single_allow_only(contract: &Contract, rule: &RuleReport) -> bool {
    rule.allow.is_some()
        && !rule.grouped
        && contract.restrictions().iter().any(|r| {
            r.id == rule.id
                && matches!(&r.from, RestrictionFrom::Single(src) if src == &rule.from)
                && matches!(r.allow, RestrictionAllow::Inline(_))
        })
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
        let mut diagnostics: Vec<RawDiagnostic> = recovering
            .diagnostics
            .into_iter()
            .map(RawDiagnostic::plain)
            .collect();
        diagnostics.extend(recovering.warnings.into_iter().map(RawDiagnostic::plain));
        return ProgramCheckOutcome {
            checked: None,
            diagnostics,
            flow_contract_checked: false,
        };
    }

    if let Some(contract) = contract {
        let options = ContractOptions::new(contract);
        match linked.check_profile_with_contract(policy, profile, options) {
            Ok(checked) => {
                let mut diagnostics: Vec<RawDiagnostic> = checked
                    .warnings
                    .iter()
                    .cloned()
                    .map(RawDiagnostic::plain)
                    .collect();
                diagnostics.extend(
                    checked
                        .flow_contract()
                        .diagnostics
                        .iter()
                        .cloned()
                        .map(RawDiagnostic::plain),
                );
                ProgramCheckOutcome {
                    checked: Some(checked),
                    diagnostics,
                    flow_contract_checked: true,
                }
            }
            Err(failure) => {
                let mut diagnostics: Vec<RawDiagnostic> = recovering
                    .warnings
                    .into_iter()
                    .map(RawDiagnostic::plain)
                    .collect();
                let flow_contract_checked = failure.report.is_some();
                if let Some(report) = failure.report {
                    // `report.diagnostics` emits one `FLOW_CONTRACT_VIOLATION` per violated
                    // rule in the exact same sorted `(rule.id, rule.from)` order as `report.rules`.
                    let violated_rules: Vec<&RuleReport> = report
                        .rules
                        .iter()
                        .filter(|r| r.status == RuleStatus::Violated)
                        .collect();
                    let checked_for_explain = recovering
                        .checked
                        .or_else(|| linked.check_profile(policy, profile).ok());
                    let mut violation_idx = 0usize;
                    for diag in report.diagnostics {
                        let flow_violation = if diag.code == "FLOW_CONTRACT_VIOLATION" {
                            let rule_opt = violated_rules.get(violation_idx).copied();
                            violation_idx += 1;
                            if let (Some(rule), Some(checked)) =
                                (rule_opt, checked_for_explain.as_ref())
                                && is_candidate_inline_single_allow_only(contract, rule)
                            {
                                explain_rule_on_checked(
                                    &linked.program,
                                    checked,
                                    policy,
                                    profile,
                                    contract,
                                    &rule.id,
                                    Some(&rule.from),
                                )
                                .ok()
                                .flatten()
                                .map(|explanation| {
                                    FlowViolationContext {
                                        contract: contract.clone(),
                                        explanation,
                                    }
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        diagnostics.push(RawDiagnostic {
                            diagnostic: diag,
                            flow_violation,
                        });
                    }
                }
                if diagnostics
                    .iter()
                    .all(|d| d.diagnostic.severity != Severity::Error)
                {
                    diagnostics.push(RawDiagnostic::plain(failure.diagnostic));
                }
                ProgramCheckOutcome {
                    checked: None,
                    diagnostics,
                    flow_contract_checked,
                }
            }
        }
    } else {
        let diagnostics = recovering
            .warnings
            .into_iter()
            .map(RawDiagnostic::plain)
            .collect();
        ProgramCheckOutcome {
            checked: recovering.checked,
            diagnostics,
            flow_contract_checked: false,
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
            &cache_key.fingerprint,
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

#[allow(clippy::too_many_arguments)]
fn diagnose_uncached(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    snapshot_fingerprint: &str,
    effective_files: &BTreeMap<String, String>,
    entry: Option<&str>,
    policy_raw: Option<&str>,
    contract_raw: Option<&str>,
    include_warnings: bool,
) -> DiagnoseResult {
    let mut source_map: BTreeMap<String, SourceFile> = BTreeMap::new();
    let mut parsed_files: BTreeMap<String, Arc<ParsedFileData>> = BTreeMap::new();
    let mut raw_diagnostics: Vec<RawDiagnostic> = Vec::new();
    let mut any_parse_error = false;

    for (path, content) in effective_files {
        if is_source_path(path) {
            let parsed = cache.get_or_parse_file(path, content, parse_file_for_ide);
            source_map.insert(path.clone(), parsed.source.clone());
            if !parsed.parse_diagnostics.is_empty() {
                any_parse_error = true;
                raw_diagnostics.extend(
                    parsed
                        .parse_diagnostics
                        .iter()
                        .cloned()
                        .map(RawDiagnostic::plain),
                );
            }
            parsed_files.insert(path.clone(), parsed);
        } else {
            source_map.insert(path.clone(), SourceFile::new(path.clone(), content));
        }
    }

    let wodget_sources: BTreeMap<String, String> = effective_files
        .iter()
        .filter(|(p, _)| is_source_path(p))
        .map(|(p, c)| (p.clone(), c.clone()))
        .collect();
    let has_source_files = !wodget_sources.is_empty();
    let entry_missing_from_sources = entry.is_some_and(|e| !wodget_sources.contains_key(e));
    let all_library_files =
        has_source_files && !entry_missing_from_sources && parsed_files.values().all(|p| p.library);

    // Parse policy JSON if present.
    let parsed_policy: Option<Policy> = match policy_raw {
        Some(raw) => match Policy::from_json(raw) {
            Ok(p) => Some(p),
            Err(mut diag) => {
                diag.source = Some(snapshot.policy_path().unwrap_or("policy.json").to_owned());
                raw_diagnostics.push(RawDiagnostic::plain(diag));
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
                raw_diagnostics.push(RawDiagnostic::plain(diag));
                None
            }
        },
        None => None,
    };

    let push_dedup_diag = |raw_diagnostics: &mut Vec<RawDiagnostic>, diag: Diagnostic| {
        let duplicate = raw_diagnostics.iter().any(|existing| {
            existing.diagnostic.code == diag.code
                && existing.diagnostic.source == diag.source
                && existing.diagnostic.line == diag.line
                && existing.diagnostic.column == diag.column
                && existing.diagnostic.message == diag.message
        });
        if !duplicate {
            raw_diagnostics.push(RawDiagnostic::plain(diag));
        }
    };

    let mut semantic_checks_run = false;
    let mut checks_skipped: Vec<String> = Vec::new();

    if entry.is_none() {
        // Empty workspace or workspace with no `.wodget`/`.ifc` entry source files.
        let mut diag = Diagnostic::new(
            "ENTRY_MISSING",
            "no `.wodget` or `.ifc` entry source file found in workspace",
            1,
            1,
        );
        diag.source = Some(String::new());
        raw_diagnostics.push(RawDiagnostic::plain(diag));
        checks_skipped.push("module_link".to_owned());
        checks_skipped.push("semantic_and_policy_checks".to_owned());
        if contract_raw.is_some() {
            checks_skipped.push("flow_contract".to_owned());
        }
    } else if all_library_files {
        // Standalone library-only workspace: run parse and module-link checks across all
        // library modules without emitting a spurious `POLICY_MISSING` or entry-`MODULE_KIND`
        // error, while explicitly recording that policy/app semantic checks were skipped.
        for lib_path in wodget_sources.keys() {
            let (_, link_diags) = modules::link_recovering(lib_path, &wodget_sources);
            for diag in link_diags {
                if diag.code == "MODULE_KIND" && diag.source.as_deref() == Some(lib_path.as_str()) {
                    continue;
                }
                push_dedup_diag(&mut raw_diagnostics, diag);
            }
        }
        checks_skipped.push("policy_and_app_checks".to_owned());
        if contract_raw.is_some() {
            checks_skipped.push("flow_contract".to_owned());
        }
    } else if let Some(entry_path) = entry {
        let (maybe_linked, link_diags) = modules::link_recovering(entry_path, &wodget_sources);
        for diag in link_diags {
            push_dedup_diag(&mut raw_diagnostics, diag);
        }

        if policy_raw.is_none() && has_source_files && !entry_missing_from_sources {
            let mut diag = Diagnostic::new(
                "POLICY_MISSING",
                "policy JSON is missing; semantic, type, authority, and flow-contract checks were skipped",
                1,
                1,
            );
            diag.source = Some(entry_path.to_owned());
            raw_diagnostics.push(RawDiagnostic::plain(diag));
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
            semantic_checks_run = true;
            raw_diagnostics.extend(outcome.diagnostics);
            if contract_raw.is_some() && !outcome.flow_contract_checked {
                checks_skipped.push("flow_contract".to_owned());
            }
        } else {
            checks_skipped.push("semantic_and_policy_checks".to_owned());
            if contract_raw.is_some() {
                checks_skipped.push("flow_contract".to_owned());
            }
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
    for raw in raw_diagnostics {
        let diag = raw.diagnostic;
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
            diagnostic_id: String::new(),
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
        ide_diag.quick_fixes = quickfix::suggest_quick_fixes(
            &ide_diag,
            &source_map,
            &index,
            snapshot,
            raw.flow_violation.as_ref(),
        );
        enriched.push(ide_diag);
    }

    enriched.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.span.start_line.cmp(&b.span.start_line))
            .then(a.span.start_col.cmp(&b.span.start_col))
            .then(a.span.start_byte.cmp(&b.span.start_byte))
            .then(a.span.end_byte.cmp(&b.span.end_byte))
            .then(a.severity.cmp(&b.severity))
            .then(a.code.cmp(&b.code))
            .then(a.message.cmp(&b.message))
    });

    // Assign deterministic, snapshot-bound diagnostic IDs after canonical sorting.
    let mut occurrence_counts: BTreeMap<
        (String, IdeSeverity, String, usize, usize, String),
        usize,
    > = BTreeMap::new();
    for diag in &mut enriched {
        let key = (
            diag.file.clone(),
            diag.severity,
            diag.code.clone(),
            diag.span.start_byte,
            diag.span.end_byte,
            diag.message.clone(),
        );
        let occ = *occurrence_counts
            .entry(key)
            .and_modify(|c| *c += 1)
            .or_insert(0);
        diag.diagnostic_id = compute_diagnostic_id(
            snapshot_fingerprint,
            &diag.file,
            diag.severity,
            &diag.code,
            diag.span,
            &diag.message,
            occ,
        );
    }

    let error_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Error)
        .count();
    let warning_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Warning)
        .count();

    DiagnoseResult {
        valid: error_count == 0 && (semantic_checks_run || all_library_files),
        semantic_checks_run,
        checks_skipped,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_app() -> &'static str {
        r#"app "Minimal" {
  layout workspace;
  actor main {
    state label: text = "hello";
    view {
      <section><p>{label}</p></section>
    }
  }
}
"#
    }

    fn minimal_policy() -> &'static str {
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {
    "main": { "reads": [], "uses": [] }
  }
}"#
    }

    #[test]
    fn empty_workspace_reports_entry_missing_and_never_valid() {
        let snap = WorkspaceSnapshot::new();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(!res.valid);
        assert!(!res.semantic_checks_run);
        assert!(res.checks_skipped.contains(&"module_link".to_owned()));
        assert!(
            res.checks_skipped
                .contains(&"semantic_and_policy_checks".to_owned())
        );
        assert!(res.diagnostics.iter().any(|d| d.code == "ENTRY_MISSING"));
        assert!(res.error_count >= 1);
    }

    #[test]
    fn policy_only_workspace_without_sources_reports_entry_missing() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_policy(Some("policy.json"), minimal_policy())
            .unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(!res.valid);
        assert!(!res.semantic_checks_run);
        assert!(res.diagnostics.iter().any(|d| d.code == "ENTRY_MISSING"));
    }

    #[test]
    fn app_without_policy_emits_policy_missing_and_is_not_valid() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", minimal_app()).unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(!res.valid);
        assert!(!res.semantic_checks_run);
        assert!(
            res.checks_skipped
                .contains(&"semantic_and_policy_checks".to_owned())
        );
        let pm = res
            .diagnostics
            .iter()
            .find(|d| d.code == "POLICY_MISSING")
            .expect("expected POLICY_MISSING diagnostic");
        assert_eq!(pm.file, "app.wodget");
        assert_eq!(pm.severity, IdeSeverity::Error);
    }

    #[test]
    fn app_without_policy_still_preserves_parse_and_link_diagnostics() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "app.wodget",
            r#"app "Broken" {
  import { Ghost } from "./missing.wodget";
  layout workspace;
  actor main {
    view { <section><p>hi</p></section> }
  }
}
"#,
        )
        .unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(!res.valid);
        assert!(!res.semantic_checks_run);
        assert!(res.diagnostics.iter().any(|d| d.code == "MODULE_NOT_FOUND"));
        assert!(res.diagnostics.iter().any(|d| d.code == "POLICY_MISSING"));
    }

    #[test]
    fn app_with_malformed_policy_marks_semantic_checks_skipped() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", minimal_app()).unwrap();
        snap.set_policy(Some("policy.json"), "{ not valid json")
            .unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(!res.valid);
        assert!(!res.semantic_checks_run);
        assert!(
            res.checks_skipped
                .contains(&"semantic_and_policy_checks".to_owned())
        );
        assert!(res.diagnostics.iter().any(|d| d.code == "POLICY"));
        assert!(!res.diagnostics.iter().any(|d| d.code == "POLICY_MISSING"));
    }

    #[test]
    fn app_with_valid_policy_runs_semantic_checks_and_reports_valid() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", minimal_app()).unwrap();
        snap.set_policy(Some("policy.json"), minimal_policy())
            .unwrap();
        let mut cache = AnalysisCache::new();
        let res = diagnose(&snap, &mut cache, true);
        assert!(res.valid, "diagnostics: {:?}", res.diagnostics);
        assert!(res.semantic_checks_run);
        assert!(res.checks_skipped.is_empty());
        assert_eq!(res.error_count, 0);
    }

    #[test]
    fn library_only_workspace_validates_parse_and_links_without_policy() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "ui/icon.wodget",
            r#"module {
  export component Icon {
    prop label: text;
    view { <span>{label}</span> }
  }
}
"#,
        )
        .unwrap();
        snap.set_file(
            "ui/badge.wodget",
            r#"module {
  import { Icon } from "./icon.wodget";
  export component Badge {
    prop title: text;
    view { <div><Icon label={title}></Icon></div> }
  }
}
"#,
        )
        .unwrap();

        let mut cache = AnalysisCache::new();
        let clean = diagnose(&snap, &mut cache, true);
        assert!(clean.valid, "diagnostics: {:?}", clean.diagnostics);
        assert!(!clean.semantic_checks_run);
        assert_eq!(clean.checks_skipped, vec!["policy_and_app_checks"]);
        assert!(!clean.diagnostics.iter().any(|d| d.code == "POLICY_MISSING"));
        assert!(!clean.diagnostics.iter().any(|d| d.code == "MODULE_KIND"));

        // Breaking a library import still produces link diagnostics without POLICY_MISSING.
        snap.set_overlay(
            "ui/badge.wodget",
            r#"module {
  import { Missing } from "./nope.wodget";
  export component Badge {
    prop title: text;
    view { <div><span>{title}</span></div> }
  }
}
"#,
        )
        .unwrap();
        let broken = diagnose(&snap, &mut cache, true);
        assert!(!broken.valid);
        assert!(!broken.semantic_checks_run);
        assert_eq!(broken.checks_skipped, vec!["policy_and_app_checks"]);
        assert!(
            broken
                .diagnostics
                .iter()
                .any(|d| d.code == "MODULE_NOT_FOUND")
        );
        assert!(
            !broken
                .diagnostics
                .iter()
                .any(|d| d.code == "POLICY_MISSING")
        );
    }

    #[test]
    fn diagnostic_ids_are_deterministic_unique_and_snapshot_bound() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file(
            "app.wodget",
            r#"app "TwoCaps" {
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
"#,
        )
        .unwrap();
        snap.set_policy(
            Some("policy.json"),
            r#"{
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
}"#,
        )
        .unwrap();

        let mut cache = AnalysisCache::new();
        let d1 = diagnose(&snap, &mut cache, true);
        let d2 = diagnose(&snap, &mut cache, true);
        let d_no_warn = diagnose(&snap, &mut cache, false);

        assert!(d1.diagnostics.len() >= 2);
        assert_eq!(d1.diagnostics, d2.diagnostics);

        let ids: Vec<&str> = d1
            .diagnostics
            .iter()
            .map(|d| d.diagnostic_id.as_str())
            .collect();
        assert!(
            ids.iter()
                .all(|id| id.starts_with("diag_") && id.len() == 21)
        );
        let unique: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "diagnostic IDs must be unique");

        // Error IDs must match regardless of `include_warnings`.
        let err_ids_with_warn: Vec<&str> = d1
            .diagnostics
            .iter()
            .filter(|d| d.severity == IdeSeverity::Error)
            .map(|d| d.diagnostic_id.as_str())
            .collect();
        let err_ids_no_warn: Vec<&str> = d_no_warn
            .diagnostics
            .iter()
            .filter(|d| d.severity == IdeSeverity::Error)
            .map(|d| d.diagnostic_id.as_str())
            .collect();
        assert_eq!(err_ids_with_warn, err_ids_no_warn);

        // Changing any file changes the snapshot fingerprint and diagnostic IDs.
        snap.set_overlay(
            "app.wodget",
            format!("{}\n", snap.effective_file("app.wodget").unwrap()),
        )
        .unwrap();
        let d3 = diagnose(&snap, &mut cache, true);
        assert_ne!(
            d3.diagnostics[0].diagnostic_id,
            d1.diagnostics[0].diagnostic_id
        );
    }
}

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
        cache::{AnalysisCache, ProgramCacheKey, sha256_hex},
        dom_vocab::{all_html_tags, all_svg_tags},
        flow::prepare_flow_analysis_on_checked,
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
                    let has_eligible_violation = violated_rules
                        .iter()
                        .any(|rule| is_candidate_inline_single_allow_only(contract, rule));
                    let mut prepared_flow = if has_eligible_violation {
                        let checked_for_explain = recovering
                            .checked
                            .or_else(|| linked.check_profile(policy, profile).ok());
                        checked_for_explain.as_ref().and_then(|checked| {
                            prepare_flow_analysis_on_checked(
                                &linked.program,
                                checked,
                                policy,
                                profile,
                                contract,
                            )
                            .ok()
                        })
                    } else {
                        None
                    };
                    let shared_contract =
                        prepared_flow.is_some().then(|| Arc::new(contract.clone()));
                    let mut violation_idx = 0usize;
                    for diag in report.diagnostics {
                        let flow_violation = if diag.code == "FLOW_CONTRACT_VIOLATION" {
                            let rule_opt = violated_rules.get(violation_idx).copied();
                            violation_idx += 1;
                            if let (Some(rule), Some(prepared), Some(contract_arc)) =
                                (rule_opt, prepared_flow.as_mut(), shared_contract.as_ref())
                                && is_candidate_inline_single_allow_only(contract, rule)
                            {
                                prepared
                                    .explain_rule(&rule.id, Some(&rule.from))
                                    .ok()
                                    .flatten()
                                    .map(|explanation| FlowViolationContext {
                                        contract: Arc::clone(contract_arc),
                                        explanation,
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
    diagnose_with_options(snapshot, cache, include_warnings, Default::default(), false)
}

/// Review the same effective sources as normal diagnostics. Never cache
/// optional reports or allow request-specific gates to affect the next edit.
pub fn diagnose_with_options(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    include_warnings: bool,
    options: crate::check::CheckOptions,
    report: bool,
) -> DiagnoseResult {
    let cacheable = !report && options == crate::check::CheckOptions::default();
    let effective_files = snapshot.effective_files();
    let entry = snapshot.resolved_entry();
    let policy_raw = snapshot.effective_policy();
    let contract_raw = snapshot.effective_flow_contract();
    let policy_path = snapshot.effective_policy_path();
    let contract_path = snapshot.effective_flow_contract_path();
    let base_key = ProgramCacheKey::compute(
        entry.as_deref(),
        snapshot.profile(),
        &effective_files,
        policy_raw,
        contract_raw,
    );
    let cache_key = ProgramCacheKey {
        fingerprint: sha256_hex(
            format!(
                "{}\0PP:{}\0CP:{}",
                base_key.fingerprint,
                policy_path.unwrap_or(""),
                contract_path.unwrap_or("")
            )
            .as_bytes(),
        ),
    };
    if cacheable && let Some(cached) = cache.get_diagnostics(&cache_key, include_warnings) {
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
            options,
            report,
        )
    });
    if cacheable {
        cache.insert_diagnostics(cache_key, include_warnings, result.clone());
    }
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
    options: crate::check::CheckOptions,
    report: bool,
) -> DiagnoseResult {
    let mut a11y_report = None;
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
                diag.source = Some(
                    snapshot
                        .effective_policy_path()
                        .unwrap_or("policy.json")
                        .to_owned(),
                );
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
                        .effective_flow_contract_path()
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
    let mut strict_css_checked = false;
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
        let link_diags_clean = link_diags.is_empty();
        for diag in link_diags {
            push_dedup_diag(&mut raw_diagnostics, diag);
        }

        // Strict CSS depends on linked styles and layout, independent of the
        // policy, type checker and flow contract. Use the compiler's validator
        // even when a later check cannot produce a Checked program.
        if options.strict_css
            && link_diags_clean
            && let Some(linked) = &maybe_linked
        {
            strict_css_checked = true;
            if let Err(err) = crate::css::strict::validate_program(&linked.program) {
                push_dedup_diag(&mut raw_diagnostics, err.locate(&linked.program.sources));
            }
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
            // Workspace diagnostics include other apps and unfinished buffers.
            // Only the entry's dependency graph determines ledger eligibility.
            if report
                && link_diags_clean
                && let Some(checked) = &outcome.checked
                && linked.manifest.files.iter().all(|file| {
                    parsed_files
                        .get(&file.path)
                        .is_some_and(|p| p.parse_diagnostics.is_empty())
                })
            {
                let mut ledger = checked.a11y_ledger().clone();
                ledger.finalize_for_mode(options.require_wcag_aa);
                a11y_report = Some(ledger);
            }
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
        if !include_warnings
            && severity == IdeSeverity::Warning
            && (!options.require_wcag_aa || diag.wcag_sc.is_empty())
        {
            continue;
        }
        // The parser's anonymous input name is also a legal module path.
        let file = diag
            .source
            .as_deref()
            .filter(|s| *s != "input.ifc" || source_map.contains_key(*s))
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
                    .filter(|s| *s != "input.ifc" || source_map.contains_key(*s))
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
            wcag_sc: diag.wcag_sc.clone(),
            quick_fix: diag.quick_fix.clone(),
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
        // Promotion is presentation policy. A fix must still target the same
        // snapshot and occurrence when revalidated by apply_quick_fix.
        if options.require_wcag_aa && !diag.wcag_sc.is_empty() {
            diag.severity = IdeSeverity::Error;
        }
    }

    let error_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Error)
        .count();
    let warning_count = enriched
        .iter()
        .filter(|d| d.severity == IdeSeverity::Warning)
        .count();

    if options.strict_css && !strict_css_checked {
        checks_skipped.push("strict_css".to_owned());
    }
    if report && a11y_report.is_none() {
        checks_skipped.push("a11y_report".to_owned());
    }
    DiagnoseResult {
        a11y_report,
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
            LayoutNode::ActorSlot { name, span, .. } => out.push((name.clone(), *span)),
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

    fn multi_violation_app() -> &'static str {
        r#"app "MultiViolations" {
  layout workspace;
  record Payload {
    f1: text;
    f2: text;
    f3: text;
    f4: text;
    f5: text;
    f6: text;
    safe: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Payload) -> Ack;
  actor intake {
    uses submit;
    state s1: text = "";
    state s2: text = "";
    state s3: text = "";
    state s4: text = "";
    state s5: text = "";
    state s6: text = "";
    action send() {
      let _r = await submit(Payload {
        f1: s1,
        f2: s2,
        f3: s3,
        f4: s4,
        f5: s5,
        f6: s6,
        safe: "ok"
      });
    }
    view {
      <section>
        <input input="s1" bind:value={s1}>
        <input input="s2" bind:value={s2}>
        <input input="s3" bind:value={s3}>
        <input input="s4" bind:value={s4}>
        <input input="s5" bind:value={s5}>
        <input input="s6" bind:value={s6}>
        <button on:click={send()}>Send</button>
      </section>
    }
  }
}
"#
    }

    fn multi_violation_policy() -> &'static str {
        r#"{
  "schema_version": 3,
  "records": {
    "Payload": {
      "f1": "text",
      "f2": "text",
      "f3": "text",
      "f4": "text",
      "f5": "text",
      "f6": "text",
      "safe": "text"
    },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Payload" },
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

    fn build_multi_violation_contract(rule_count: usize) -> String {
        let mut nodes = vec![serde_json::json!({
            "id": "allow_safe",
            "kind": "sink",
            "endpoint": {
                "kind": "capability_argument",
                "capability": "submit",
                "field_path": ["safe"]
            }
        })];
        let mut restrictions = Vec::new();
        for idx in 1..=rule_count {
            let src_id = format!("src_{idx}");
            nodes.push(serde_json::json!({
                "id": src_id,
                "kind": "source",
                "endpoint": {
                    "kind": "user_input",
                    "input": format!("actor:intake/s{idx}"),
                    "field_path": []
                }
            }));
            restrictions.push(serde_json::json!({
                "id": format!("rule_{idx}"),
                "from": src_id,
                "label": "allow_only",
                "allow": ["allow_safe"]
            }));
        }
        serde_json::to_string_pretty(&serde_json::json!({
            "schema_version": 2,
            "nodes": nodes,
            "edges": [],
            "restrictions": restrictions
        }))
        .unwrap()
    }

    #[test]
    fn flow_prep_counts_are_constant_between_one_and_six_violations_and_zero_on_cache_hit() {
        use crate::ide::flow::{flow_prep_counts, reset_flow_prep_counts};

        // 1. Cold diagnose with 1 violated single-source inline allow_only rule.
        let mut snap1 = WorkspaceSnapshot::new();
        snap1.set_file("app.wodget", multi_violation_app()).unwrap();
        snap1
            .set_policy(Some("policy.json"), multi_violation_policy())
            .unwrap();
        snap1
            .set_flow_contract(
                Some("flow.contract.json"),
                build_multi_violation_contract(1),
            )
            .unwrap();
        let mut cache1 = AnalysisCache::new();

        reset_flow_prep_counts();
        let res1 = diagnose(&snap1, &mut cache1, true);
        let counts_1 = flow_prep_counts();
        let vios1: Vec<&IdeDiagnostic> = res1
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(vios1.len(), 1);
        assert!(vios1[0].quick_fixes.iter().any(|f| f.kind == "quickfix"));
        assert_eq!(counts_1.site_collections, 1);
        assert_eq!(counts_1.graph_lowerings, 2);

        // 2. Cold diagnose with 6 violated single-source inline allow_only rules.
        let mut snap6 = WorkspaceSnapshot::new();
        snap6.set_file("app.wodget", multi_violation_app()).unwrap();
        snap6
            .set_policy(Some("policy.json"), multi_violation_policy())
            .unwrap();
        snap6
            .set_flow_contract(
                Some("flow.contract.json"),
                build_multi_violation_contract(6),
            )
            .unwrap();
        let mut cache6 = AnalysisCache::new();

        reset_flow_prep_counts();
        let res6 = diagnose(&snap6, &mut cache6, true);
        let counts_6 = flow_prep_counts();
        let vios6: Vec<&IdeDiagnostic> = res6
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(vios6.len(), 6);
        for (idx, vio) in vios6.iter().enumerate() {
            let expected_field = format!("f{}", idx + 1);
            let qf = vio
                .quick_fixes
                .iter()
                .find(|f| f.kind == "quickfix")
                .expect("every violated inline allow_only rule must receive a narrow quick fix");
            assert!(
                qf.title.contains(&expected_field),
                "rule {} quick fix `{}` should target `{expected_field}`",
                idx + 1,
                qf.title
            );
        }
        // Strictly constant bounded preparation counts independent of violation count (NOT 1 + V).
        assert_eq!(
            counts_6, counts_1,
            "6 violations must do the exact same prep count as 1 violation"
        );
        assert_eq!(counts_6.site_collections, 1);
        assert_eq!(counts_6.graph_lowerings, 2);

        // 3. Repeated identical diagnose hits AnalysisCache: 0 site collections, 0 lowerings.
        reset_flow_prep_counts();
        let res6_cached = diagnose(&snap6, &mut cache6, true);
        let counts_cached = flow_prep_counts();
        assert_eq!(res6_cached, res6);
        assert_eq!(counts_cached.site_collections, 0);
        assert_eq!(counts_cached.graph_lowerings, 0);

        // 4. Contract with NO eligible inline allow_only violation (only `forbid`) skips PreparedFlowAnalysis.
        let forbid_only = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "src_1", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s1", "field_path": [] } },
    { "id": "sink_f1", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["f1"] } }
  ],
  "edges": [
    { "id": "no_f1", "from": "src_1", "to": "sink_f1", "label": "forbid" }
  ],
  "restrictions": []
}"#;
        let mut snap_forbid = WorkspaceSnapshot::new();
        snap_forbid
            .set_file("app.wodget", multi_violation_app())
            .unwrap();
        snap_forbid
            .set_policy(Some("policy.json"), multi_violation_policy())
            .unwrap();
        snap_forbid
            .set_flow_contract(Some("flow.contract.json"), forbid_only)
            .unwrap();
        let mut cache_forbid = AnalysisCache::new();
        reset_flow_prep_counts();
        let res_forbid = diagnose(&snap_forbid, &mut cache_forbid, true);
        let counts_forbid = flow_prep_counts();
        assert!(
            res_forbid
                .diagnostics
                .iter()
                .any(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        );
        assert_eq!(counts_forbid.site_collections, 0);
        assert_eq!(counts_forbid.graph_lowerings, 1);
    }

    #[test]
    fn changing_source_policy_contract_and_transient_overlays_never_leaks_prepared_flow() {
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", multi_violation_app()).unwrap();
        snap.set_policy(Some("policy.json"), multi_violation_policy())
            .unwrap();
        snap.set_flow_contract(
            Some("flow.contract.json"),
            build_multi_violation_contract(2),
        )
        .unwrap();
        let mut engine = crate::ide::IdeEngine::new(snap);

        let base = engine.diagnose(true);
        let base_vios: Vec<&IdeDiagnostic> = base
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(base_vios.len(), 2);
        assert!(base_vios[0].quick_fixes[0].title.contains("f1"));
        assert!(base_vios[1].quick_fixes[0].title.contains("f2"));

        // 1. Transient SOURCE overlay: stop sending s1 to f1; only rule_2 should fail.
        let fixed_s1_app = multi_violation_app().replace("f1: s1,", "f1: \"safe\",");
        let mut src_overlay = BTreeMap::new();
        src_overlay.insert("app.wodget".to_owned(), fixed_s1_app.clone());
        let trans_src = engine
            .diagnose_with_overlays(None, Some(&src_overlay), None, None, true)
            .expect("transient source overlay");
        let trans_src_vios: Vec<&IdeDiagnostic> = trans_src
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(trans_src_vios.len(), 1);
        assert!(trans_src_vios[0].message.contains("rule_2"));
        assert!(trans_src_vios[0].quick_fixes[0].title.contains("f2"));

        // Base snapshot must be completely unaffected by the transient source overlay.
        let base_after_src = engine.diagnose(true);
        assert_eq!(base_after_src, base);

        // 2. Transient CONTRACT overlay: allow f2 in rule_2; only rule_1 should fail.
        let contract_allow_f2 = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "allow_safe", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["safe"] } },
    { "id": "allow_f2", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["f2"] } },
    { "id": "src_1", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s1", "field_path": [] } },
    { "id": "src_2", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/s2", "field_path": [] } }
  ],
  "edges": [],
  "restrictions": [
    { "id": "rule_1", "from": "src_1", "label": "allow_only", "allow": ["allow_safe"] },
    { "id": "rule_2", "from": "src_2", "label": "allow_only", "allow": ["allow_safe", "allow_f2"] }
  ]
}"#;
        let trans_contract = engine
            .diagnose_with_overlays(None, None, None, Some(contract_allow_f2), true)
            .expect("transient contract overlay");
        let trans_contract_vios: Vec<&IdeDiagnostic> = trans_contract
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(trans_contract_vios.len(), 1);
        assert!(trans_contract_vios[0].message.contains("rule_1"));
        assert!(trans_contract_vios[0].quick_fixes[0].title.contains("f1"));
        assert_eq!(engine.diagnose(true), base);

        // 3. Transient POLICY overlay: revoke `submit` grant -> semantic error, flow skipped, no stale witness.
        let revoked_policy =
            multi_violation_policy().replace("\"uses\": [\"submit\"]", "\"uses\": []");
        let trans_pol = engine
            .diagnose_with_overlays(None, None, Some(&revoked_policy), None, true)
            .expect("transient policy overlay");
        assert!(!trans_pol.valid);
        assert!(
            trans_pol
                .checks_skipped
                .contains(&"flow_contract".to_owned())
        );
        assert!(
            !trans_pol
                .diagnostics
                .iter()
                .any(|d| d.code == "FLOW_CONTRACT_VIOLATION")
        );
        assert_eq!(engine.diagnose(true), base);

        // 4. Permanent mutations in one session: mutate source, then contract, then policy.
        engine
            .snapshot_mut()
            .set_overlay("app.wodget", fixed_s1_app)
            .unwrap();
        let after_src_edit = engine.diagnose(true);
        let after_src_vios: Vec<&IdeDiagnostic> = after_src_edit
            .diagnostics
            .iter()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        assert_eq!(after_src_vios.len(), 1);
        assert!(after_src_vios[0].message.contains("rule_2"));
        assert!(after_src_vios[0].quick_fixes[0].title.contains("f2"));

        engine
            .snapshot_mut()
            .set_flow_contract_overlay(contract_allow_f2)
            .unwrap();
        let after_contract_edit = engine.diagnose(true);
        assert!(
            after_contract_edit.valid,
            "diagnostics after fixing s1 and allowing f2: {:?}",
            after_contract_edit.diagnostics
        );

        engine
            .snapshot_mut()
            .set_policy_overlay(revoked_policy)
            .unwrap();
        let after_policy_edit = engine.diagnose(true);
        assert!(!after_policy_edit.valid);
        assert!(
            after_policy_edit
                .checks_skipped
                .contains(&"flow_contract".to_owned())
        );
    }

    #[test]
    fn mixed_passed_violated_grouped_forbid_and_unsupported_match_explain_flow_violation_exactly() {
        use crate::ide::flow::explain_flow_violation;

        let app = r#"app "MixedRules" {
  layout workspace;
  record Payload {
    public_note: text;
    secret_a: text;
    secret_b: text;
  }
  record Ack {
    ok: bool;
  }
  capability submit mutation(Payload) -> Ack;
  capability notify mutation(Payload) -> Ack;
  component UnshownFrame {
    slot body();
    view { <p>hidden</p> }
  }
  actor intake {
    uses submit, notify;
    state ok_in: text = "";
    state a_in: text = "";
    state occ_in: text = "";
    state grp_in: text = "";
    state ghost_in: text = "";
    action send() {
      let _r1 = await submit(Payload {
        public_note: ok_in,
        secret_a: a_in,
        secret_b: grp_in
      });
    }
    action trigger_notify() {
      if (occ_in == "go") {
        let _r2 = await notify(Payload {
          public_note: "const",
          secret_a: "const",
          secret_b: "const"
        });
      }
    }
    view {
      <section>
        <input input="ok_in" bind:value={ok_in}>
        <input input="a_in" bind:value={a_in}>
        <input input="occ_in" bind:value={occ_in}>
        <input input="grp_in" bind:value={grp_in}>
        <UnshownFrame><fill name="body"><input input="ghost_in" bind:value={ghost_in}></fill></UnshownFrame>
        <button on:click={send()}>Send</button>
        <button on:click={trigger_notify()}>Notify</button>
      </section>
    }
  }
}
"#;
        let policy = r#"{
  "schema_version": 3,
  "records": {
    "Payload": { "public_note": "text", "secret_a": "text", "secret_b": "text" },
    "Ack": { "ok": "bool" }
  },
  "data": {},
  "capabilities": {},
  "operations": {
    "submit": {
      "kind": "mutation",
      "input": { "record": "Payload" },
      "output": { "record": "Ack" },
      "binding": "submit_api"
    },
    "notify": {
      "kind": "mutation",
      "input": { "record": "Payload" },
      "output": { "record": "Ack" },
      "binding": "notify_api"
    }
  },
  "providers": {
    "submit_api": { "transport": "json", "path": "/api/submit" },
    "notify_api": { "transport": "json", "path": "/api/notify" }
  },
  "actors": {
    "intake": { "reads": [], "uses": ["submit", "notify"] }
  }
}"#;
        let contract = r#"{
  "schema_version": 2,
  "nodes": [
    { "id": "ok_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ok_in", "field_path": [] } },
    { "id": "a_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/a_in", "field_path": [] } },
    { "id": "occ_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/occ_in", "field_path": [] } },
    { "id": "grp_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/grp_in", "field_path": [] } },
    { "id": "ghost_src", "kind": "source", "endpoint": { "kind": "user_input", "input": "actor:intake/ghost_in", "field_path": [] } },
    { "id": "allow_public", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["public_note"] } },
    { "id": "forbid_secret_a", "kind": "sink", "endpoint": { "kind": "capability_argument", "capability": "submit", "field_path": ["secret_a"] } }
  ],
  "edges": [
    { "id": "e_forbid_a", "from": "a_src", "to": "forbid_secret_a", "label": "forbid" }
  ],
  "restrictions": [
    { "id": "a_passed", "from": "ok_src", "label": "allow_only", "allow": ["allow_public"] },
    { "id": "b_vio_field", "from": "a_src", "label": "allow_only", "allow": [] },
    { "id": "c_vio_occ", "from": "occ_src", "label": "allow_only", "allow": [] },
    { "id": "d_grouped", "from": ["ok_src", "grp_src"], "label": "allow_only", "allow": ["allow_public"] },
    { "id": "f_unsupported", "from": "ghost_src", "label": "allow_only", "allow": ["allow_public"] }
  ]
}"#;
        let mut snap = WorkspaceSnapshot::new();
        snap.set_file("app.wodget", app).unwrap();
        snap.set_policy(Some("policy.json"), policy).unwrap();
        snap.set_flow_contract(Some("flow.contract.json"), contract)
            .unwrap();
        let mut cache = AnalysisCache::new();

        let diag_res = diagnose(&snap, &mut cache, true);
        let flow_diags: Vec<&IdeDiagnostic> = diag_res
            .diagnostics
            .iter()
            .filter(|d| d.code.starts_with("FLOW_CONTRACT_"))
            .collect();

        // Expect 4 violations (b_vio_field, c_vio_occ, d_grouped[grp_src], e_forbid_a) + 1 unsupported (f_unsupported).
        let vio_diags: Vec<&IdeDiagnostic> = flow_diags
            .iter()
            .copied()
            .filter(|d| d.code == "FLOW_CONTRACT_VIOLATION")
            .collect();
        let unsup_diags: Vec<&IdeDiagnostic> = flow_diags
            .iter()
            .copied()
            .filter(|d| d.code == "FLOW_CONTRACT_UNSUPPORTED")
            .collect();
        assert_eq!(vio_diags.len(), 4, "violations: {vio_diags:?}");
        assert_eq!(unsup_diags.len(), 1, "unsupported: {unsup_diags:?}");
        assert!(unsup_diags[0].message.contains("f_unsupported"));
        assert!(
            !unsup_diags[0]
                .quick_fixes
                .iter()
                .any(|f| f.kind == "quickfix")
        );

        // Verify parity between diagnose quick fixes and individual explain_flow_violation calls.
        let exp_passed = explain_flow_violation(&snap, &mut cache, "a_passed", Some("ok_src"))
            .expect("explain passed");
        assert_eq!(exp_passed.status, "passed");

        let exp_field = explain_flow_violation(&snap, &mut cache, "b_vio_field", Some("a_src"))
            .expect("explain field violation");
        assert_eq!(exp_field.status, "violated");
        assert_eq!(exp_field.dependency.as_deref(), Some("value"));
        assert_eq!(exp_field.classification.as_deref(), Some("payload"));
        assert_eq!(
            exp_field.sink_description.as_deref(),
            Some("capability_argument submit [secret_a]")
        );
        let diag_field = vio_diags
            .iter()
            .find(|d| d.message.contains("rule b_vio_field "))
            .expect("b_vio_field diagnostic");
        assert!(diag_field.message.contains("value dependency"));
        let fix_field = diag_field
            .quick_fixes
            .iter()
            .find(|f| f.kind == "quickfix")
            .expect("b_vio_field quick fix");
        let parsed_field_fix =
            flow_contract::parse(&fix_field.edits.edits[0].new_text).expect("valid fix contract");
        let b_rule = parsed_field_fix
            .restrictions()
            .iter()
            .find(|r| r.id == "b_vio_field")
            .expect("b_vio_field restriction");
        let b_allow = b_rule.effective_allow(&parsed_field_fix);
        assert_eq!(b_allow.len(), 1, "expected exactly 1 narrow allow entry");
        assert_eq!(
            parsed_field_fix
                .node(&b_allow[0])
                .expect("allowed narrow field node")
                .endpoint,
            flow_contract::Endpoint::CapabilityArgument {
                capability: "submit".into(),
                field_path: vec![flow_contract::Segment::Field("secret_a".into())],
            }
        );
        let rem_field = exp_field
            .remediations
            .iter()
            .find(|r| r.kind == "contract_allow_only")
            .and_then(|r| r.json_snippet.as_ref())
            .expect("explain_flow_violation remediation snippet");
        assert_eq!(rem_field["node"]["endpoint"]["kind"], "capability_argument");
        assert_eq!(rem_field["node"]["endpoint"]["capability"], "submit");
        assert_eq!(
            rem_field["node"]["endpoint"]["field_path"],
            serde_json::json!(["secret_a"])
        );

        let exp_occ = explain_flow_violation(&snap, &mut cache, "c_vio_occ", Some("occ_src"))
            .expect("explain occurrence violation");
        assert_eq!(exp_occ.status, "violated");
        assert_eq!(exp_occ.dependency.as_deref(), Some("control"));
        assert_eq!(
            exp_occ.classification.as_deref(),
            Some("capability_occurrence")
        );
        assert_eq!(
            exp_occ.sink_description.as_deref(),
            Some("capability_occurrence notify")
        );
        let diag_occ = vio_diags
            .iter()
            .find(|d| d.message.contains("rule c_vio_occ "))
            .expect("c_vio_occ diagnostic");
        assert!(diag_occ.message.contains("control dependency"));
        let fix_occ = diag_occ
            .quick_fixes
            .iter()
            .find(|f| f.kind == "quickfix")
            .expect("c_vio_occ quick fix");
        let parsed_occ_fix =
            flow_contract::parse(&fix_occ.edits.edits[0].new_text).expect("valid occ contract");
        assert_eq!(
            parsed_occ_fix
                .node("allow_occ_notify")
                .expect("occurrence node")
                .endpoint,
            flow_contract::Endpoint::CapabilityOccurrence {
                capability: "notify".into(),
            }
        );
        let rem_occ = exp_occ
            .remediations
            .iter()
            .find(|r| r.kind == "contract_allow_occurrence")
            .and_then(|r| r.json_snippet.as_ref())
            .expect("explain_flow_violation occurrence snippet");
        assert_eq!(rem_occ["node"]["endpoint"]["kind"], "capability_occurrence");
        assert_eq!(rem_occ["node"]["endpoint"]["capability"], "notify");

        // Grouped and forbid violations must NOT emit quick fixes in diagnose, while still explaining cleanly.
        let diag_grouped = vio_diags
            .iter()
            .find(|d| d.message.contains("rule d_grouped "))
            .expect("d_grouped diagnostic");
        assert!(
            !diag_grouped
                .quick_fixes
                .iter()
                .any(|f| f.kind == "quickfix")
        );
        let exp_grouped = explain_flow_violation(&snap, &mut cache, "d_grouped", Some("grp_src"))
            .expect("explain grouped");
        assert_eq!(exp_grouped.status, "violated");
        assert_eq!(exp_grouped.dependency.as_deref(), Some("value"));
        assert_eq!(
            exp_grouped.sink_description.as_deref(),
            Some("capability_argument submit [secret_b]")
        );

        let diag_forbid = vio_diags
            .iter()
            .find(|d| d.message.contains("rule e_forbid_a "))
            .expect("e_forbid_a diagnostic");
        assert!(!diag_forbid.quick_fixes.iter().any(|f| f.kind == "quickfix"));
        let exp_forbid = explain_flow_violation(&snap, &mut cache, "e_forbid_a", Some("a_src"))
            .expect("explain forbid");
        assert_eq!(exp_forbid.status, "violated");
        assert_eq!(exp_forbid.dependency.as_deref(), Some("value"));

        let exp_unsup =
            explain_flow_violation(&snap, &mut cache, "f_unsupported", Some("ghost_src"))
                .expect("explain unsupported");
        assert_eq!(exp_unsup.status, "unsupported");
    }
}

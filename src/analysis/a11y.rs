//! Static WCAG 2.2 AA accessibility checker (Tier 1) and deterministic
//! 3-tier WCAG compliance ledger (`wcag-ledger.json`, Tier 1 + Tier 2 browser
//! results slot + Tier 3 human-review checklist).
//!
//! Pure deterministic analysis with zero browser or filesystem IO.

use crate::{
    Diagnostic, Severity,
    ast::{self, LayoutNode, Span, Value},
    check::Checked,
    ir,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub use super::a11y_contrast::{ContrastWorkStats, DEFAULT_CONTRAST_WORK_BUDGET};
use super::a11y_keyboard::{
    CompositeAncestor, CompositeControllers, ast_click_effects, ast_composite_ancestor,
    ast_has_reachable_focus, ast_key_handler_summary, collect_ast_composite_controllers,
    collect_ir_composite_controllers, evaluate_clickable_non_interactive, ir_click_effects,
    ir_composite_ancestor, ir_has_reachable_focus, ir_key_handler_summary,
};
use super::a11y_names::{
    AstIdTargets, AstNameEnv, IrIdTargets, IrNameEnv, LabelTargets, NameQuality, NameResult,
    ast_accessible_name, ast_aria_labelledby_name, ast_attr_name, ast_expr_name, ast_label_name,
    ast_svg_label, collect_ast_id_targets, collect_ast_label_targets, collect_ir_id_targets,
    collect_ir_label_targets, ir_accessible_name, ir_aria_labelledby_name, ir_attr_name,
    ir_expr_name, ir_label_name, ir_svg_label,
};

/// Canonical metadata for each of the 11 Tier 1 static WCAG 2.2 AA rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleSpec {
    pub code: &'static str,
    pub wcag_sc: &'static [&'static str],
    pub level: &'static str,
    pub summary: &'static str,
}

pub const ALL_RULES: &[RuleSpec] = &[
    RuleSpec {
        code: "A11Y_IMG_ALT",
        wcag_sc: &["1.1.1"],
        level: "A",
        summary: "<img> must declare alt text or explicit decorative mark (alt=\"\" + aria-hidden=\"true\")",
    },
    RuleSpec {
        code: "A11Y_SVG_LABEL",
        wcag_sc: &["1.1.1"],
        level: "A",
        summary: "<svg> must declare aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
    },
    RuleSpec {
        code: "A11Y_CONTROL_LABEL",
        wcag_sc: &["1.3.1", "3.3.2", "4.1.2"],
        level: "A",
        summary: "<input>, <select>, and <textarea> must associate with <label> or aria-label/aria-labelledby",
    },
    RuleSpec {
        code: "A11Y_INTERACTIVE_NAME",
        wcag_sc: &["2.4.4", "4.1.2"],
        level: "A",
        summary: "<button> and <a> must have a statically non-empty accessible name",
    },
    RuleSpec {
        code: "A11Y_TABLE_HEADER",
        wcag_sc: &["1.3.1"],
        level: "A",
        summary: "Data <table> must include <th> elements with valid scope",
    },
    RuleSpec {
        code: "A11Y_HEADING_ORDER",
        wcag_sc: &["1.3.1"],
        level: "A",
        summary: "Static heading hierarchy must not skip levels",
    },
    RuleSpec {
        code: "A11Y_CLICKABLE_NON_INTERACTIVE",
        wcag_sc: &["2.1.1", "4.1.2"],
        level: "A",
        summary: "Non-interactive elements with on:click must use native <button>, <a>, or an accessible composite role",
    },
    RuleSpec {
        code: "A11Y_POSITIVE_TABINDEX",
        wcag_sc: &["2.4.3"],
        level: "A",
        summary: "Positive tabindex values (> 0) disrupt natural keyboard focus order",
    },
    RuleSpec {
        code: "A11Y_ARIA_VOCAB",
        wcag_sc: &["4.1.2"],
        level: "A",
        summary: "role and aria-* names/values must match wodget-dom-vocab without conflicting native semantics",
    },
    RuleSpec {
        code: "A11Y_PAGE_METADATA",
        wcag_sc: &["2.4.1", "2.4.2", "3.1.1"],
        level: "A",
        summary: "Application must declare a non-empty title, document language, and <main> landmark",
    },
    RuleSpec {
        code: "A11Y_TOKEN_CONTRAST",
        wcag_sc: &["1.4.3", "1.4.11"],
        level: "AA",
        summary: "Static design token foreground/background pairs must satisfy >= 4.5:1 (normal text) or >= 3.0:1 (large text / UI borders) across light and dark themes",
    },
];

/// Machine-readable 3-tier WCAG 2.2 AA compliance ledger (`wcag-ledger.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WcagLedger {
    pub schema_version: u32,
    pub standard: String,
    pub app_title: String,
    pub locale: String,
    #[serde(default)]
    pub document: crate::check::DocumentPolicy,
    pub require_wcag_aa: bool,
    pub tier1_static: Tier1StaticReport,
    pub tier2_browser: Tier2BrowserReport,
    pub tier3_human_review: Tier3HumanReviewChecklist,
}

impl WcagLedger {
    /// Finalizes `require_wcag_aa` and per-finding severity (`"error"` in strict
    /// mode, `"warning"` in default mode) consistently across CLI and
    /// programmatic entry points while leaving all diagnostic codes, counts,
    /// spans, WCAG mappings, and unresolved status intact.
    pub fn finalize_for_mode(&mut self, require_wcag_aa: bool) {
        self.require_wcag_aa = require_wcag_aa;
        let sev = if require_wcag_aa { "error" } else { "warning" };
        for finding in &mut self.tier1_static.diagnostics {
            finding.severity = sev.to_owned();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier1StaticReport {
    pub passed: bool,
    pub violation_count: usize,
    pub rules: Vec<Tier1RuleSummary>,
    pub diagnostics: Vec<A11yFinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier1RuleSummary {
    pub code: String,
    pub wcag_sc: Vec<String>,
    pub level: String,
    pub status: String,
    pub violations: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct A11yFinding {
    pub code: String,
    pub severity: String,
    pub wcag_sc: Vec<String>,
    pub message: String,
    pub quick_fix: String,
    pub actor: String,
    pub branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub line: usize,
    pub column: usize,
}

/// Explicit status for an individual Tier 2 browser accessibility check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier2CheckStatus {
    Pass,
    Fail,
    Partial,
    Unresolved,
    NotRun,
}

impl Tier2CheckStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Partial => "partial",
            Self::Unresolved => "unresolved",
            Self::NotRun => "not_run",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier2BrowserReport {
    pub status: String,
    pub checks: Vec<Tier2BrowserCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier2BrowserCheck {
    pub id: String,
    pub wcag_sc: Vec<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier3HumanReviewChecklist {
    pub alt_texts: Vec<HumanReviewItem>,
    pub headings: Vec<HumanReviewHeading>,
    pub link_labels: Vec<HumanReviewItem>,
    pub error_copy: Vec<HumanReviewItem>,
    pub composite_widgets: Vec<HumanReviewWidget>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_contrast: Vec<UnresolvedContrastReview>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_names: Vec<UnresolvedNameReview>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedNameReview {
    pub code: String,
    pub wcag_sc: Vec<String>,
    pub actor: String,
    pub branch: String,
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub line: usize,
    pub column: usize,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedContrastReview {
    pub scheme: String,
    pub subject: String,
    pub foreground: String,
    pub background: String,
    pub reason: String,
    pub wcag_sc: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReviewItem {
    pub actor: String,
    pub branch: String,
    pub tag: String,
    pub text: String,
    pub dynamic: bool,
    pub wcag_sc: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReviewHeading {
    pub actor: String,
    pub branch: String,
    pub level: u8,
    pub text: String,
    pub dynamic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReviewWidget {
    pub actor: String,
    pub branch: String,
    pub tag: String,
    pub role: String,
    pub label: String,
}

impl Tier2BrowserReport {
    pub fn not_run() -> Self {
        Self {
            status: Tier2CheckStatus::NotRun.as_str().into(),
            checks: vec![
                Tier2BrowserCheck {
                    id: "WCAG_1_4_4_RESIZE_TEXT_200".into(),
                    wcag_sc: vec!["1.4.4".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_1_4_10_REFLOW_320".into(),
                    wcag_sc: vec!["1.4.10".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_1_4_3_COMPUTED_CONTRAST".into(),
                    wcag_sc: vec!["1.4.3".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_4_7_FOCUS_VISIBLE".into(),
                    wcag_sc: vec!["2.4.7".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_4_11_FOCUS_NOT_OBSCURED".into(),
                    wcag_sc: vec!["2.4.11".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_5_8_TARGET_SIZE_24PX".into(),
                    wcag_sc: vec!["2.5.8".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_4_1_3_STATUS_MESSAGES".into(),
                    wcag_sc: vec!["4.1.3".into()],
                    status: Tier2CheckStatus::NotRun.as_str().into(),
                    scope: None,
                    conditions: None,
                    details: None,
                },
            ],
        }
    }

    /// Updates or inserts a named Tier 2 check with an explicit status (`pass`,
    /// `fail`, `partial`, `unresolved`, or `not_run`) plus scope/conditions
    /// metadata and recomputes the aggregate Tier 2 status.
    ///
    /// Aggregate rollup never reports `"pass"` when any check is `"fail"`,
    /// `"unresolved"`, `"partial"`, or `"not_run"`.
    pub fn record_status(
        &mut self,
        id: &str,
        status: Tier2CheckStatus,
        scope: Option<String>,
        conditions: Option<String>,
        details: impl Into<String>,
    ) {
        let details = Some(details.into());
        if let Some(entry) = self.checks.iter_mut().find(|c| c.id == id) {
            entry.status = status.as_str().to_owned();
            entry.scope = scope;
            entry.conditions = conditions;
            entry.details = details;
        } else {
            self.checks.push(Tier2BrowserCheck {
                id: id.to_owned(),
                wcag_sc: infer_tier2_wcag_sc(id),
                status: status.as_str().to_owned(),
                scope,
                conditions,
                details,
            });
        }
        self.recompute_status();
    }

    /// Updates a named Tier 2 check as `"pass"` or `"fail"` and recomputes
    /// the aggregate Tier 2 status.
    pub fn record_check(&mut self, id: &str, passed: bool, details: impl Into<String>) {
        let status = if passed {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        };
        self.record_status(id, status, None, None, details);
    }

    fn recompute_status(&mut self) {
        if self.checks.iter().any(|c| c.status == "fail") {
            self.status = Tier2CheckStatus::Fail.as_str().into();
        } else if self.checks.iter().all(|c| c.status == "not_run") {
            self.status = Tier2CheckStatus::NotRun.as_str().into();
        } else if !self.checks.is_empty() && self.checks.iter().all(|c| c.status == "pass") {
            self.status = Tier2CheckStatus::Pass.as_str().into();
        } else if self.checks.iter().any(|c| c.status == "unresolved") {
            self.status = Tier2CheckStatus::Unresolved.as_str().into();
        } else {
            self.status = Tier2CheckStatus::Partial.as_str().into();
        }
    }
}

fn infer_tier2_wcag_sc(id: &str) -> Vec<String> {
    if let Some(rest) = id.strip_prefix("WCAG_") {
        let mut parts = rest.split('_');
        if let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next())
            && !a.is_empty()
            && !b.is_empty()
            && !c.is_empty()
            && a.bytes().all(|x| x.is_ascii_digit())
            && b.bytes().all(|x| x.is_ascii_digit())
            && c.bytes().all(|x| x.is_ascii_digit())
        {
            return vec![format!("{a}.{b}.{c}")];
        }
    }
    Vec::new()
}

/// Runs all 11 static WCAG 2.2 AA rules against a checked program and returns
/// its deterministic 3-tier [`WcagLedger`].
pub fn analyse_checked(checked: &Checked<'_>, locale: &str, require_wcag_aa: bool) -> WcagLedger {
    let (_, ledger) = analyse_ir(&checked.program, &checked.ir, locale, require_wcag_aa);
    ledger
}

/// Runs all 11 static WCAG 2.2 AA rules against a checked program with an
/// explicit contrast-resolution work budget and returns both the ledger and
/// deterministic [`ContrastWorkStats`].
pub fn analyse_checked_with_contrast_budget(
    checked: &Checked<'_>,
    locale: &str,
    require_wcag_aa: bool,
    contrast_budget: usize,
) -> (WcagLedger, ContrastWorkStats) {
    let (_, ledger, stats) = analyse_ir_with_contrast_budget(
        &checked.program,
        &checked.ir,
        locale,
        require_wcag_aa,
        contrast_budget,
    );
    (ledger, stats)
}

const HEADING_NONE_MASK: u8 = 1 << 0;

fn ir_const_bool(expr: &ir::Expr) -> Option<bool> {
    match &expr.kind {
        ir::ExprKind::Literal(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn ast_const_bool(expr: &ast::Expr) -> Option<bool> {
    match &expr.kind {
        ast::ExprKind::Literal(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

/// Runs all 11 static WCAG 2.2 AA rules on lowered typed IR + layout + tokens.
pub fn analyse_ir(
    program: &ast::Program,
    ir_program: &ir::Program,
    locale: &str,
    require_wcag_aa: bool,
) -> (Vec<Diagnostic>, WcagLedger) {
    let (diags, ledger, _) = analyse_ir_with_contrast_budget(
        program,
        ir_program,
        locale,
        require_wcag_aa,
        DEFAULT_CONTRAST_WORK_BUDGET,
    );
    (diags, ledger)
}

/// Runs all 11 static WCAG 2.2 AA rules on lowered typed IR with an explicit
/// deterministic contrast-resolution work budget, returning work counters.
pub fn analyse_ir_with_contrast_budget(
    program: &ast::Program,
    ir_program: &ir::Program,
    locale: &str,
    require_wcag_aa: bool,
    contrast_budget: usize,
) -> (Vec<Diagnostic>, WcagLedger, ContrastWorkStats) {
    let mut ctx = Collector::new(program, require_wcag_aa);
    let mut has_main = false;
    let mut heading_mask = HEADING_NONE_MASK;
    let mut visited_surfaces: BTreeSet<(usize, usize)> = BTreeSet::new();

    // 1. Walk static layout in composed document order, resolving each
    //    `<actor-slot name="..." />` to its checked actor surface(s) in place
    //    so heading hierarchy flows layout -> slot surface -> subsequent layout.
    ctx.walk_layout_ir(
        &program.layout_nodes,
        ir_program,
        &mut visited_surfaces,
        &mut has_main,
        &mut heading_mask,
    );

    // 2. Walk default-layout actor views and any surfaces not referenced in layout_nodes.
    for (actor_idx, actor) in ir_program.actors.iter().enumerate() {
        let env = IrNameEnv::from_actor(actor);
        if !actor.view.is_empty() {
            let id_targets = collect_ir_id_targets(
                &actor.view,
                &[],
                &env,
                &ir_program.functions,
                true,
                &expr_ref_key_ir,
            );
            let labels = collect_ir_label_targets(
                &actor.view,
                &[],
                &id_targets,
                &env,
                &ir_program.functions,
                &expr_ref_key_ir,
            );
            let controllers = collect_ir_composite_controllers(
                &actor.view,
                &[],
                &actor.actions,
                &ir_program.functions,
                &expr_ref_key_ir,
            );
            ctx.walk_ir_nodes(
                &actor.view,
                actor,
                &ir_program.functions,
                "view",
                &[],
                &id_targets,
                &env,
                &labels,
                &controllers,
                &[],
                None,
                &mut has_main,
                &mut heading_mask,
            );
        }
        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
            if !visited_surfaces.insert((actor_idx, surface_idx)) {
                continue;
            }
            let id_targets = collect_ir_id_targets(
                &surface.view,
                &[],
                &env,
                &ir_program.functions,
                true,
                &expr_ref_key_ir,
            );
            let labels = collect_ir_label_targets(
                &surface.view,
                &[],
                &id_targets,
                &env,
                &ir_program.functions,
                &expr_ref_key_ir,
            );
            let controllers = collect_ir_composite_controllers(
                &surface.view,
                &[],
                &actor.actions,
                &ir_program.functions,
                &expr_ref_key_ir,
            );
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ir_nodes(
                &surface.view,
                actor,
                &ir_program.functions,
                &branch,
                &[],
                &id_targets,
                &env,
                &labels,
                &controllers,
                &[],
                None,
                &mut has_main,
                &mut heading_mask,
            );
        }
    }

    // 3. Page metadata (2.4.1, 2.4.2, 3.1.1).
    ctx.check_page_metadata(program, has_main);

    // 4. Static design token & CSS cascade contrast across light & dark themes (1.4.3, 1.4.11).
    let contrast_outcome =
        super::a11y_contrast::analyse_contrast_ir(program, ir_program, contrast_budget);
    let stats = ctx.apply_contrast_outcome(contrast_outcome);

    let (diags, ledger) = ctx.finish(program, locale);
    (diags, ledger, stats)
}

/// Runs all 11 static WCAG 2.2 AA rules directly on a parsed AST [`ast::Program`]
/// (useful for linting before native profile admission rejects invalid HTML/ARIA
/// or positive tabindex).
pub fn analyse_ast(
    program: &ast::Program,
    locale: &str,
    require_wcag_aa: bool,
) -> (Vec<Diagnostic>, WcagLedger) {
    let (diags, ledger, _) = analyse_ast_with_contrast_budget(
        program,
        locale,
        require_wcag_aa,
        DEFAULT_CONTRAST_WORK_BUDGET,
    );
    (diags, ledger)
}

/// Runs all 11 static WCAG 2.2 AA rules on a parsed AST [`ast::Program`] with an
/// explicit deterministic contrast-resolution work budget.
pub fn analyse_ast_with_contrast_budget(
    program: &ast::Program,
    locale: &str,
    require_wcag_aa: bool,
    contrast_budget: usize,
) -> (Vec<Diagnostic>, WcagLedger, ContrastWorkStats) {
    let mut ctx = Collector::new(program, require_wcag_aa);
    let mut has_main = false;
    let mut heading_mask = HEADING_NONE_MASK;
    let mut visited_surfaces: BTreeSet<(usize, usize)> = BTreeSet::new();

    ctx.walk_layout_ast(
        &program.layout_nodes,
        program,
        &mut visited_surfaces,
        &mut has_main,
        &mut heading_mask,
    );

    for component in &program.components {
        let mut comp_heading = HEADING_NONE_MASK;
        let env = AstNameEnv::from_component(component);
        let id_targets = collect_ast_id_targets(&component.view, &env, true, &expr_ref_key_ast);
        let labels =
            collect_ast_label_targets(&component.view, &id_targets, &env, &expr_ref_key_ast);
        let declared_refs: BTreeSet<String> = component
            .references
            .iter()
            .map(|r| r.name.clone())
            .collect();
        let controllers = collect_ast_composite_controllers(
            &component.view,
            &component.actions,
            &program.functions,
            &declared_refs,
            &expr_ref_key_ast,
        );
        let owner = format!("component:{}", component.name);
        ctx.walk_ast_nodes(
            &component.view,
            &owner,
            &component.actions,
            &program.functions,
            &declared_refs,
            "view",
            &id_targets,
            &env,
            &labels,
            &controllers,
            &[],
            None,
            &mut has_main,
            &mut comp_heading,
        );
    }

    for (actor_idx, actor) in program.actors.iter().enumerate() {
        let declared_refs: BTreeSet<String> =
            actor.references.iter().map(|r| r.name.clone()).collect();
        let env = AstNameEnv::from_actor(actor);
        if !actor.view.is_empty() {
            let id_targets = collect_ast_id_targets(&actor.view, &env, true, &expr_ref_key_ast);
            let labels =
                collect_ast_label_targets(&actor.view, &id_targets, &env, &expr_ref_key_ast);
            let controllers = collect_ast_composite_controllers(
                &actor.view,
                &actor.actions,
                &program.functions,
                &declared_refs,
                &expr_ref_key_ast,
            );
            ctx.walk_ast_nodes(
                &actor.view,
                &actor.name,
                &actor.actions,
                &program.functions,
                &declared_refs,
                "view",
                &id_targets,
                &env,
                &labels,
                &controllers,
                &[],
                None,
                &mut has_main,
                &mut heading_mask,
            );
        }
        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
            if !visited_surfaces.insert((actor_idx, surface_idx)) {
                continue;
            }
            let id_targets = collect_ast_id_targets(&surface.view, &env, true, &expr_ref_key_ast);
            let labels =
                collect_ast_label_targets(&surface.view, &id_targets, &env, &expr_ref_key_ast);
            let controllers = collect_ast_composite_controllers(
                &surface.view,
                &actor.actions,
                &program.functions,
                &declared_refs,
                &expr_ref_key_ast,
            );
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ast_nodes(
                &surface.view,
                &actor.name,
                &actor.actions,
                &program.functions,
                &declared_refs,
                &branch,
                &id_targets,
                &env,
                &labels,
                &controllers,
                &[],
                None,
                &mut has_main,
                &mut heading_mask,
            );
        }
    }

    ctx.check_page_metadata(program, has_main);
    let contrast_outcome = super::a11y_contrast::analyse_contrast_ast(program, contrast_budget);
    let stats = ctx.apply_contrast_outcome(contrast_outcome);
    let (diags, ledger) = ctx.finish(program, locale);
    (diags, ledger, stats)
}

// (Scoped `LabelTargets` moved to `src/analysis/a11y_names.rs`.)

fn format_scope_path(scope_path: &[usize]) -> String {
    if scope_path.is_empty() {
        return "root".to_owned();
    }
    let mut out = String::from("s");
    for id in scope_path {
        out.push('/');
        out.push_str(&id.to_string());
    }
    out
}

fn canonical_value_key(v: &Value) -> String {
    match v {
        Value::Text(s) => format!("t:{s:?}"),
        Value::Number(n) => format!("n:{}", n.to_bits()),
        Value::Bool(b) => format!("b:{b}"),
        Value::Null => "null".to_owned(),
        Value::List(items) => {
            let inner: Vec<String> = items.iter().map(canonical_value_key).collect();
            format!("list:[{}]", inner.join(","))
        }
        Value::Object(fields) => {
            let inner: Vec<String> = fields
                .iter()
                .map(|(k, val)| format!("{k}:{}", canonical_value_key(val)))
                .collect();
            format!("obj:{{{}}}", inner.join(","))
        }
    }
}

fn canonical_ir_expr_key(expr: &ir::Expr, scope_path: &[usize], depth: usize) -> Option<String> {
    if depth > 32 {
        return None;
    }
    match &expr.kind {
        ir::ExprKind::Literal(v) => Some(format!("lit({})", canonical_value_key(v))),
        ir::ExprKind::Source(source_ref) => Some(format!("src({source_ref:?})")),
        ir::ExprKind::Derived { index, name } => Some(format!("der({index},{name})")),
        ir::ExprKind::Field(base, f) => {
            let b = canonical_ir_expr_key(base, scope_path, depth + 1)?;
            Some(format!("fld({b},{f})"))
        }
        ir::ExprKind::Reference {
            owner,
            declaration,
            key,
        } => {
            let owner_part = match owner.as_deref() {
                Some(o) => format!("own({})", canonical_ir_expr_key(o, scope_path, depth + 1)?),
                None => format!("scope({})", format_scope_path(scope_path)),
            };
            let key_part = match key.as_deref() {
                Some(k) => format!("[{}]", canonical_ir_expr_key(k, scope_path, depth + 1)?),
                None => String::new(),
            };
            Some(format!("ref({owner_part},{declaration}{key_part})"))
        }
        ir::ExprKind::Binary(op, l, r) => {
            let lk = canonical_ir_expr_key(l, scope_path, depth + 1)?;
            let rk = canonical_ir_expr_key(r, scope_path, depth + 1)?;
            Some(format!("bin({op:?},{lk},{rk})"))
        }
        ir::ExprKind::Unary(op, x) => {
            let xk = canonical_ir_expr_key(x, scope_path, depth + 1)?;
            Some(format!("un({op:?},{xk})"))
        }
        ir::ExprKind::Call(name, args) => {
            let mut parts = Vec::with_capacity(args.len());
            for a in args {
                parts.push(canonical_ir_expr_key(a, scope_path, depth + 1)?);
            }
            Some(format!("call({name},{})", parts.join(",")))
        }
        _ => None,
    }
}

fn expr_ref_key_ir(expr: &ir::Expr, scope_path: &[usize]) -> Option<String> {
    canonical_ir_expr_key(expr, scope_path, 0)
}

fn canonical_ast_expr_key(expr: &ast::Expr, depth: usize) -> Option<String> {
    if depth > 32 {
        return None;
    }
    match &expr.kind {
        ast::ExprKind::Name(n) => Some(format!("name({n})")),
        ast::ExprKind::Literal(v) => Some(format!("lit({})", canonical_value_key(v))),
        ast::ExprKind::Field(base, f) => {
            let b = canonical_ast_expr_key(base, depth + 1)?;
            Some(format!("fld({b},{f})"))
        }
        ast::ExprKind::Index(base, idx) => {
            let b = canonical_ast_expr_key(base, depth + 1)?;
            let k = canonical_ast_expr_key(idx, depth + 1)?;
            Some(format!("idx({b},{k})"))
        }
        ast::ExprKind::Binary(op, l, r) => {
            let lk = canonical_ast_expr_key(l, depth + 1)?;
            let rk = canonical_ast_expr_key(r, depth + 1)?;
            Some(format!("bin({op:?},{lk},{rk})"))
        }
        ast::ExprKind::Unary(op, x) => {
            let xk = canonical_ast_expr_key(x, depth + 1)?;
            Some(format!("un({op:?},{xk})"))
        }
        ast::ExprKind::Call(name, args) => {
            let mut parts = Vec::with_capacity(args.len());
            for a in args {
                parts.push(canonical_ast_expr_key(a, depth + 1)?);
            }
            Some(format!("call({name},{})", parts.join(",")))
        }
        _ => None,
    }
}

fn expr_ref_key_ast(expr: &ast::Expr) -> Option<String> {
    canonical_ast_expr_key(expr, 0)
}

// (`collect_ir_label_targets*` and `collect_ast_label_targets*` moved to `src/analysis/a11y_names.rs`.)

struct Collector<'a> {
    generated_main: bool,
    sources: &'a BTreeMap<usize, crate::language::source::SourceFile>,
    require_wcag_aa: bool,
    diagnostics: Vec<Diagnostic>,
    findings: Vec<A11yFinding>,
    unresolved_contrast_count: usize,
    unresolved_name_counts: BTreeMap<&'static str, usize>,
    review: Tier3HumanReviewChecklist,
}

impl<'a> Collector<'a> {
    fn new(program: &'a ast::Program, require_wcag_aa: bool) -> Self {
        Self {
            generated_main: program.layout_nodes.is_empty(),
            sources: &program.sources,
            require_wcag_aa,
            diagnostics: Vec::new(),
            findings: Vec::new(),
            unresolved_contrast_count: 0,
            unresolved_name_counts: BTreeMap::new(),
            review: Tier3HumanReviewChecklist::default(),
        }
    }

    fn check_main(&mut self, span: Span, actor: &str, branch: &str, has_main: &mut bool) {
        if self.generated_main {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1"],
                "actor main landmark is nested inside the generated main landmark",
                "Use a div or section here. The default layout already supplies main.",
                span,
                actor,
                branch,
            );
        } else if *has_main {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1"],
                "custom layout contains multiple main landmarks",
                "Keep one main landmark and use a div or section for other regions.",
                span,
                actor,
                branch,
            );
        }
        *has_main = true;
    }

    #[allow(clippy::too_many_arguments)]
    fn record_unresolved_name(
        &mut self,
        code: &'static str,
        wcag_sc: &'static [&'static str],
        tag: &str,
        reason: impl Into<String>,
        span: Span,
        actor: &str,
        branch: &str,
    ) {
        let diag = Diagnostic::warning(code, "", span).locate(self.sources);
        *self.unresolved_name_counts.entry(code).or_insert(0) += 1;
        self.review.unresolved_names.push(UnresolvedNameReview {
            code: code.to_owned(),
            wcag_sc: wcag_sc.iter().map(|s| (*s).to_owned()).collect(),
            actor: actor.to_owned(),
            branch: branch.to_owned(),
            tag: tag.to_owned(),
            source: diag.source.clone(),
            line: diag.line,
            column: diag.column,
            reason: reason.into(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        code: &'static str,
        wcag_sc: &'static [&'static str],
        message: impl Into<String>,
        quick_fix: impl Into<String>,
        span: Span,
        actor: &str,
        branch: &str,
    ) {
        let message = message.into();
        let quick_fix = quick_fix.into();
        let mut diag = if self.require_wcag_aa {
            Diagnostic::new(code, &message, 0, 0).at_span(span)
        } else {
            Diagnostic::warning(code, &message, span)
        };
        diag = diag
            .with_wcag(wcag_sc)
            .with_quick_fix(&quick_fix)
            .locate(self.sources);
        let severity = match diag.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
        .to_owned();
        self.findings.push(A11yFinding {
            code: code.to_owned(),
            severity,
            wcag_sc: wcag_sc.iter().map(|s| (*s).to_owned()).collect(),
            message,
            quick_fix,
            actor: actor.to_owned(),
            branch: branch.to_owned(),
            source: diag.source.clone(),
            line: diag.line,
            column: diag.column,
        });
        self.diagnostics.push(diag);
    }

    fn check_layout_element(
        &mut self,
        tag: &str,
        attributes: &[(String, String)],
        children: &[LayoutNode],
        span: Span,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
        let attrs: BTreeMap<&str, &str> = attributes
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        if tag == "main" || attrs.get("role").copied() == Some("main") {
            self.check_main(span, "layout", "layout", has_main);
        }
        self.check_aria_and_tabindex_static(tag, &attrs, span, "layout", "layout");
        if let Some(level) = wodget_dom_vocab::heading_level(tag) {
            self.check_heading_level(level, *last_heading, span, "layout", "layout");
            *last_heading = 1 << level;
            let text = collect_layout_text(children);
            self.review.headings.push(HumanReviewHeading {
                actor: "layout".into(),
                branch: "layout".into(),
                level,
                text,
                dynamic: false,
            });
        }
        if tag == "img" {
            let alt = attrs.get("alt").copied();
            let hidden = is_decorative_static(&attrs);
            match alt {
                None => self.emit(
                    "A11Y_IMG_ALT",
                    &["1.1.1"],
                    "<img> is missing an `alt` attribute",
                    "Add descriptive alt=\"...\" text, or mark decorative images with alt=\"\" and aria-hidden=\"true\".",
                    span,
                    "layout",
                    "layout",
                ),
                Some("") if !hidden => self.emit(
                    "A11Y_IMG_ALT",
                    &["1.1.1"],
                    "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                    "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                    span,
                    "layout",
                    "layout",
                ),
                Some(text) if !text.is_empty() => {
                    self.review.alt_texts.push(HumanReviewItem {
                        actor: "layout".into(),
                        branch: "layout".into(),
                        tag: "img".into(),
                        text: text.to_owned(),
                        dynamic: false,
                        wcag_sc: vec!["1.1.1".into()],
                    });
                }
                _ => {}
            }
        }
    }

    fn walk_layout_ir(
        &mut self,
        nodes: &[LayoutNode],
        ir_program: &ir::Program,
        visited_surfaces: &mut BTreeSet<(usize, usize)>,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
        for node in nodes {
            match node {
                LayoutNode::Element {
                    tag,
                    attributes,
                    children,
                    span,
                } => {
                    self.check_layout_element(
                        tag,
                        attributes,
                        children,
                        *span,
                        has_main,
                        last_heading,
                    );
                    self.walk_layout_ir(
                        children,
                        ir_program,
                        visited_surfaces,
                        has_main,
                        last_heading,
                    );
                }
                LayoutNode::ActorSlot { name, .. } => {
                    for (actor_idx, actor) in ir_program.actors.iter().enumerate() {
                        let env = IrNameEnv::from_actor(actor);
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                let id_targets = collect_ir_id_targets(
                                    &surface.view,
                                    &[],
                                    &env,
                                    &ir_program.functions,
                                    true,
                                    &expr_ref_key_ir,
                                );
                                let labels = collect_ir_label_targets(
                                    &surface.view,
                                    &[],
                                    &id_targets,
                                    &env,
                                    &ir_program.functions,
                                    &expr_ref_key_ir,
                                );
                                let controllers = collect_ir_composite_controllers(
                                    &surface.view,
                                    &[],
                                    &actor.actions,
                                    &ir_program.functions,
                                    &expr_ref_key_ir,
                                );
                                let branch = format!("surface:{}", surface.slot);
                                self.walk_ir_nodes(
                                    &surface.view,
                                    actor,
                                    &ir_program.functions,
                                    &branch,
                                    &[],
                                    &id_targets,
                                    &env,
                                    &labels,
                                    &controllers,
                                    &[],
                                    None,
                                    has_main,
                                    last_heading,
                                );
                            }
                        }
                    }
                }
                LayoutNode::Text { .. } => {}
            }
        }
    }

    fn walk_layout_ast(
        &mut self,
        nodes: &[LayoutNode],
        program: &ast::Program,
        visited_surfaces: &mut BTreeSet<(usize, usize)>,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
        for node in nodes {
            match node {
                LayoutNode::Element {
                    tag,
                    attributes,
                    children,
                    span,
                } => {
                    self.check_layout_element(
                        tag,
                        attributes,
                        children,
                        *span,
                        has_main,
                        last_heading,
                    );
                    self.walk_layout_ast(
                        children,
                        program,
                        visited_surfaces,
                        has_main,
                        last_heading,
                    );
                }
                LayoutNode::ActorSlot { name, .. } => {
                    for (actor_idx, actor) in program.actors.iter().enumerate() {
                        let env = AstNameEnv::from_actor(actor);
                        let declared_refs: BTreeSet<String> =
                            actor.references.iter().map(|r| r.name.clone()).collect();
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                let id_targets = collect_ast_id_targets(
                                    &surface.view,
                                    &env,
                                    true,
                                    &expr_ref_key_ast,
                                );
                                let labels = collect_ast_label_targets(
                                    &surface.view,
                                    &id_targets,
                                    &env,
                                    &expr_ref_key_ast,
                                );
                                let controllers = collect_ast_composite_controllers(
                                    &surface.view,
                                    &actor.actions,
                                    &program.functions,
                                    &declared_refs,
                                    &expr_ref_key_ast,
                                );
                                let branch = format!("surface:{}", surface.slot);
                                self.walk_ast_nodes(
                                    &surface.view,
                                    &actor.name,
                                    &actor.actions,
                                    &program.functions,
                                    &declared_refs,
                                    &branch,
                                    &id_targets,
                                    &env,
                                    &labels,
                                    &controllers,
                                    &[],
                                    None,
                                    has_main,
                                    last_heading,
                                );
                            }
                        }
                    }
                }
                LayoutNode::Text { .. } => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_ir_nodes(
        &mut self,
        nodes: &[ir::Node],
        actor_ir: &ir::Actor,
        functions: &[ir::Function],
        branch: &str,
        scope_path: &[usize],
        id_targets: &IrIdTargets<'_>,
        env: &IrNameEnv,
        labels: &LabelTargets,
        controllers: &CompositeControllers,
        composite_ancestors: &[CompositeAncestor],
        in_label: Option<&NameResult>,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
        let actor = actor_ir.name.as_str();
        for node in nodes {
            match node {
                ir::Node::Element {
                    span,
                    tag,
                    attributes,
                    events,
                    dynamic,
                    children,
                    ..
                } => {
                    let attrs: BTreeMap<&str, &str> = attributes
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    if tag == "main" || attrs.get("role").copied() == Some("main") {
                        self.check_main(*span, actor, branch, has_main);
                    }

                    // Rule 8: A11Y_POSITIVE_TABINDEX (static + constant dynamic)
                    // Rule 9: A11Y_ARIA_VOCAB (validated directly against wodget-dom-vocab)
                    self.check_aria_and_tabindex_static(tag, &attrs, *span, actor, branch);
                    for (name, expr) in dynamic {
                        if name == "tabindex"
                            && let ir::ExprKind::Literal(Value::Number(n)) = &expr.kind
                            && *n > 0.0
                        {
                            self.emit(
                                "A11Y_POSITIVE_TABINDEX",
                                &["2.4.3"],
                                format!(
                                    "positive tabindex={n} on <{tag}> disrupts natural focus order"
                                ),
                                "Change tabindex to 0 or -1, or remove it.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                        if name.starts_with("aria-")
                            && !wodget_dom_vocab::is_allowed_aria_attr(name)
                        {
                            self.emit(
                                "A11Y_ARIA_VOCAB",
                                &["4.1.2"],
                                format!("unknown ARIA attribute `{name}` on <{tag}> (not in wodget-dom-vocab)"),
                                "Use an admitted aria-* attribute from wodget-dom-vocab or remove it.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    // Rule 1: A11Y_IMG_ALT
                    if tag == "img" {
                        let static_alt = attrs.get("alt").copied();
                        let dynamic_alt = dynamic.get("alt");
                        let decorative = is_decorative_static(&attrs);
                        if static_alt.is_none() && dynamic_alt.is_none() {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> is missing an `alt` attribute",
                                "Add descriptive alt=\"...\" text, or mark decorative images with alt=\"\" and aria-hidden=\"true\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative {
                            if let Some(s) = static_alt {
                                if s.trim().is_empty() {
                                    self.emit(
                                        "A11Y_IMG_ALT",
                                        &["1.1.1"],
                                        "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                                        "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                } else {
                                    self.review.alt_texts.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "img".into(),
                                        text: s.trim().to_owned(),
                                        dynamic: false,
                                        wcag_sc: vec!["1.1.1".into()],
                                    });
                                }
                            } else if let Some(expr) = dynamic_alt {
                                let res = ir_expr_name(expr, env, 0);
                                match res.quality {
                                    NameQuality::NonEmpty => {
                                        self.review.alt_texts.push(HumanReviewItem {
                                            actor: actor.to_owned(),
                                            branch: branch.to_owned(),
                                            tag: "img".into(),
                                            text: res.text,
                                            dynamic: true,
                                            wcag_sc: vec!["1.1.1".into()],
                                        });
                                    }
                                    NameQuality::Empty => {
                                        self.emit(
                                            "A11Y_IMG_ALT",
                                            &["1.1.1"],
                                            "<img> dynamic `alt` resolves to empty text on a reachable render path without aria-hidden=\"true\"",
                                            "Provide non-empty alt text on every reachable branch, or mark decorative images with aria-hidden=\"true\".",
                                            *span,
                                            actor,
                                            branch,
                                        );
                                    }
                                    NameQuality::Unresolved => {
                                        self.record_unresolved_name(
                                            "A11Y_IMG_ALT",
                                            &["1.1.1"],
                                            "img",
                                            res.reason.unwrap_or_else(|| {
                                                "dynamic <img> alt expression cannot be statically proven non-empty".into()
                                            }),
                                            *span,
                                            actor,
                                            branch,
                                        );
                                        self.review.alt_texts.push(HumanReviewItem {
                                            actor: actor.to_owned(),
                                            branch: branch.to_owned(),
                                            tag: "img".into(),
                                            text: res.text,
                                            dynamic: true,
                                            wcag_sc: vec!["1.1.1".into()],
                                        });
                                    }
                                }
                            }
                        }
                    }

                    // Rule 2: A11Y_SVG_LABEL
                    if tag == "svg" {
                        let decorative = is_decorative_static(&attrs);
                        if !decorative {
                            let res = ir_svg_label(
                                &attrs,
                                dynamic,
                                children,
                                scope_path,
                                id_targets,
                                env,
                                &expr_ref_key_ir,
                            );
                            match res.quality {
                                NameQuality::NonEmpty => {
                                    self.review.alt_texts.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "svg".into(),
                                        text: res.text,
                                        dynamic: res.dynamic,
                                        wcag_sc: vec!["1.1.1".into()],
                                    });
                                }
                                NameQuality::Empty => {
                                    self.emit(
                                        "A11Y_SVG_LABEL",
                                        &["1.1.1"],
                                        "<svg> must declare non-empty aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                        "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                                NameQuality::Unresolved => {
                                    self.record_unresolved_name(
                                        "A11Y_SVG_LABEL",
                                        &["1.1.1"],
                                        "svg",
                                        res.reason.unwrap_or_else(|| {
                                            "<svg> label cannot be statically proven non-empty"
                                                .into()
                                        }),
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                            }
                        }
                    }

                    // Rule 3: A11Y_CONTROL_LABEL
                    if wodget_dom_vocab::is_form_control_tag(tag) {
                        let input_type = attrs.get("type").copied().unwrap_or("text");
                        let exempt = tag == "input"
                            && matches!(input_type, "hidden" | "submit" | "button" | "reset");
                        if !exempt {
                            let mut combined = in_label
                                .cloned()
                                .unwrap_or_else(|| NameResult::empty(false));
                            if let Some(&id) = attrs.get("id")
                                && let Some(lbl) = labels.static_for_ids.get(id)
                            {
                                combined = combined.combine_any(lbl);
                            }
                            if let Some(ref_key) = dynamic
                                .get("ref")
                                .and_then(|e| expr_ref_key_ir(e, scope_path))
                                && let Some(lbl) = labels.dynamic_for_refs.get(&ref_key)
                            {
                                combined = combined.combine_any(lbl);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let mut visited = BTreeSet::new();
                                if let Some(&id) = attrs.get("id") {
                                    visited.insert(format!("id:{id}"));
                                }
                                if let Some(ref_expr) = dynamic.get("ref")
                                    && let Some(key) = expr_ref_key_ir(ref_expr, scope_path)
                                {
                                    visited.insert(format!("ref:{key}"));
                                }
                                let lb = ir_aria_labelledby_name(
                                    &attrs,
                                    dynamic,
                                    scope_path,
                                    id_targets,
                                    &expr_ref_key_ir,
                                    &mut visited,
                                    0,
                                );
                                combined = combined.combine_any(&lb);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let al = ir_attr_name(&attrs, dynamic, "aria-label", env);
                                combined = combined.combine_any(&al);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let title = ir_attr_name(&attrs, dynamic, "title", env);
                                combined = combined.combine_any(&title);
                            }
                            match combined.quality {
                                NameQuality::NonEmpty => {}
                                NameQuality::Empty => {
                                    self.emit(
                                        "A11Y_CONTROL_LABEL",
                                        &["1.3.1", "3.3.2", "4.1.2"],
                                        format!("<{tag}> form control has no associated non-empty <label>, aria-label, or aria-labelledby"),
                                        "Insert a <label for=\"...\"> element with text, wrap the control in <label>, or add aria-label=\"...\".",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                                NameQuality::Unresolved => {
                                    self.record_unresolved_name(
                                        "A11Y_CONTROL_LABEL",
                                        &["1.3.1", "3.3.2", "4.1.2"],
                                        tag,
                                        combined.reason.unwrap_or_else(|| {
                                            format!("<{tag}> label expression cannot be statically proven non-empty")
                                        }),
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                            }
                        }
                    }

                    // Rule 4: A11Y_INTERACTIVE_NAME
                    if matches!(tag.as_str(), "button" | "a") {
                        let name_res = ir_accessible_name(
                            &attrs,
                            dynamic,
                            children,
                            scope_path,
                            id_targets,
                            env,
                            &expr_ref_key_ir,
                        );
                        match name_res.quality {
                            NameQuality::NonEmpty => {
                                if tag == "a" {
                                    self.review.link_labels.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "a".into(),
                                        text: name_res.text,
                                        dynamic: name_res.dynamic,
                                        wcag_sc: vec!["2.4.4".into()],
                                    });
                                }
                            }
                            NameQuality::Empty => {
                                self.emit(
                                    "A11Y_INTERACTIVE_NAME",
                                    &["2.4.4", "4.1.2"],
                                    format!("<{tag}> has no accessible name (empty text and no non-empty aria-label/aria-labelledby)"),
                                    format!("Add visible text content or aria-label=\"...\" on <{tag}>."),
                                    *span,
                                    actor,
                                    branch,
                                );
                            }
                            NameQuality::Unresolved => {
                                self.record_unresolved_name(
                                    "A11Y_INTERACTIVE_NAME",
                                    &["2.4.4", "4.1.2"],
                                    tag,
                                    name_res.reason.unwrap_or_else(|| {
                                        format!("<{tag}> accessible name cannot be statically proven non-empty")
                                    }),
                                    *span,
                                    actor,
                                    branch,
                                );
                                if tag == "a" {
                                    self.review.link_labels.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "a".into(),
                                        text: name_res.text,
                                        dynamic: true,
                                        wcag_sc: vec!["2.4.4".into()],
                                    });
                                }
                            }
                        }
                    }

                    // Rule 5: A11Y_TABLE_HEADER
                    if tag == "table"
                        && !matches!(attrs.get("role").copied(), Some("presentation" | "none"))
                    {
                        let mut th_spans = Vec::new();
                        let guaranteed_th = collect_ir_table_headers(children, &mut th_spans);
                        if !guaranteed_th {
                            self.emit(
                                "A11Y_TABLE_HEADER",
                                &["1.3.1"],
                                "data <table> has no guaranteed <th> header cells on every render path",
                                "Add <thead> with <th scope=\"col\"> (or <th scope=\"row\">) headers unconditionally.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                        for (th_span, scope) in th_spans {
                            let valid_scope = matches!(
                                scope.as_deref(),
                                Some("col" | "row" | "colgroup" | "rowgroup")
                            );
                            if !valid_scope {
                                self.emit(
                                    "A11Y_TABLE_HEADER",
                                    &["1.3.1"],
                                    "<th> header cell is missing a valid `scope` attribute (col, row, colgroup, rowgroup)",
                                    "Add scope=\"col\" or scope=\"row\" to <th>.",
                                    th_span,
                                    actor,
                                    branch,
                                );
                            }
                        }
                    }

                    // Rule 6: A11Y_HEADING_ORDER
                    if let Some(level) = wodget_dom_vocab::heading_level(tag) {
                        self.check_heading_level(level, *last_heading, *span, actor, branch);
                        *last_heading = 1 << level;
                        let h_res = ir_accessible_name(
                            &attrs,
                            dynamic,
                            children,
                            scope_path,
                            id_targets,
                            env,
                            &expr_ref_key_ir,
                        );
                        self.review.headings.push(HumanReviewHeading {
                            actor: actor.to_owned(),
                            branch: branch.to_owned(),
                            level,
                            text: h_res.text,
                            dynamic: h_res.dynamic,
                        });
                    }

                    // Rule 7: A11Y_CLICKABLE_NON_INTERACTIVE (P1-03: require semantics +
                    // reachable keyboard focus + positive-polarity key activation
                    // matching on:click's effect, or genuine managed composite focus &
                    // keyboard handling).
                    if events.contains_key("click")
                        && !wodget_dom_vocab::is_interactive_html_tag(tag)
                    {
                        let role = attrs.get("role").copied();
                        let reachable_focus = ir_has_reachable_focus(&attrs, dynamic);
                        let click_effects = ir_click_effects(events, &actor_ir.actions);
                        let key_summary =
                            ir_key_handler_summary(events, &actor_ir.actions, functions);
                        let verdict = evaluate_clickable_non_interactive(
                            tag,
                            role,
                            reachable_focus,
                            &click_effects,
                            &key_summary,
                            composite_ancestors,
                        );
                        if verdict.uncertain_review {
                            self.review.composite_widgets.push(HumanReviewWidget {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: tag.clone(),
                                role: role.unwrap_or("custom-clickable").to_owned(),
                                label: "uncertain keyboard handler - verify Enter/Space/Arrow activation and focus movement manually".into(),
                            });
                        }
                        if let Some(reason) = verdict.error_message {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                reason,
                                format!("Convert <{tag}> to native <button type=\"button\"> or <a>, or provide reachable keyboard focus and positive Enter/Space/Arrow keyboard activation matching on:click."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    // Collect Tier 3 human-review error/status copy & composite widgets.
                    self.record_review_signals_ir(
                        tag, &attrs, dynamic, children, scope_path, id_targets, env, actor, branch,
                    );

                    let next_in_label: Option<NameResult> = if tag == "label" {
                        let own = ir_label_name(
                            &attrs,
                            dynamic,
                            children,
                            scope_path,
                            id_targets,
                            env,
                            &expr_ref_key_ir,
                        );
                        Some(match in_label {
                            Some(prev) => prev.combine_any(&own),
                            None => own,
                        })
                    } else {
                        in_label.cloned()
                    };

                    let mut next_ancestors = composite_ancestors.to_vec();
                    if let Some(anc) = ir_composite_ancestor(
                        tag,
                        &attrs,
                        dynamic,
                        events,
                        scope_path,
                        &actor_ir.actions,
                        functions,
                        controllers,
                        &expr_ref_key_ir,
                    ) {
                        next_ancestors.push(anc);
                    }

                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        scope_path,
                        id_targets,
                        env,
                        labels,
                        controllers,
                        &next_ancestors,
                        next_in_label.as_ref(),
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::If {
                    condition, yes, no, ..
                } => match ir_const_bool(condition) {
                    Some(true) => {
                        self.walk_ir_nodes(
                            yes,
                            actor_ir,
                            functions,
                            branch,
                            scope_path,
                            id_targets,
                            env,
                            labels,
                            controllers,
                            composite_ancestors,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    Some(false) => {
                        self.walk_ir_nodes(
                            no,
                            actor_ir,
                            functions,
                            branch,
                            scope_path,
                            id_targets,
                            env,
                            labels,
                            controllers,
                            composite_ancestors,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    None => {
                        let mut yes_heading = *last_heading;
                        let mut no_heading = *last_heading;
                        let mut yes_main = *has_main;
                        let mut no_main = *has_main;
                        let yes_ids = id_targets.union_with(&collect_ir_id_targets(
                            yes,
                            scope_path,
                            env,
                            functions,
                            true,
                            &expr_ref_key_ir,
                        ));
                        let no_ids = id_targets.union_with(&collect_ir_id_targets(
                            no,
                            scope_path,
                            env,
                            functions,
                            true,
                            &expr_ref_key_ir,
                        ));
                        let yes_labels = labels.union_with(&collect_ir_label_targets(
                            yes,
                            scope_path,
                            &yes_ids,
                            env,
                            functions,
                            &expr_ref_key_ir,
                        ));
                        let no_labels = labels.union_with(&collect_ir_label_targets(
                            no,
                            scope_path,
                            &no_ids,
                            env,
                            functions,
                            &expr_ref_key_ir,
                        ));
                        let yes_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                            yes,
                            scope_path,
                            &actor_ir.actions,
                            functions,
                            &expr_ref_key_ir,
                        ));
                        let no_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                            no,
                            scope_path,
                            &actor_ir.actions,
                            functions,
                            &expr_ref_key_ir,
                        ));
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ir_nodes(
                            yes,
                            actor_ir,
                            functions,
                            &yes_branch,
                            scope_path,
                            &yes_ids,
                            env,
                            &yes_labels,
                            &yes_ctrls,
                            composite_ancestors,
                            in_label,
                            &mut yes_main,
                            &mut yes_heading,
                        );
                        self.walk_ir_nodes(
                            no,
                            actor_ir,
                            functions,
                            &no_branch,
                            scope_path,
                            &no_ids,
                            env,
                            &no_labels,
                            &no_ctrls,
                            composite_ancestors,
                            in_label,
                            &mut no_main,
                            &mut no_heading,
                        );
                        *has_main = yes_main && no_main;
                        *last_heading = yes_heading | no_heading;
                    }
                },
                ir::Node::Each {
                    items,
                    name,
                    children,
                    ..
                } => {
                    // `Each` allocates a fresh `scopeId` per row in `patch.rs:29`, so static
                    // `id`/`for`/`aria-labelledby` targets start fresh inside the row (`P2-02`)!
                    let row_env = env.with_each_binding(name, items, functions);
                    let row_ids_local = collect_ir_id_targets(
                        children,
                        scope_path,
                        &row_env,
                        functions,
                        true,
                        &expr_ref_key_ir,
                    );
                    let mut row_ids = id_targets.with_fresh_static(row_ids_local.static_ids);
                    for (k, v) in row_ids_local.dynamic_refs {
                        row_ids.dynamic_refs.entry(k).or_default().extend(v);
                    }
                    let row_labels_local = collect_ir_label_targets(
                        children,
                        scope_path,
                        &row_ids,
                        &row_env,
                        functions,
                        &expr_ref_key_ir,
                    );
                    let each_labels = labels.with_fresh_static(
                        row_labels_local.static_for_ids,
                        &row_labels_local.dynamic_for_refs,
                    );
                    let each_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                        children,
                        scope_path,
                        &actor_ir.actions,
                        functions,
                        &expr_ref_key_ir,
                    ));
                    // Compute finite 7-bit heading fixpoint across 0, 1, 2+ iterations
                    // before walking `children` once (catching cross-iteration skips
                    // without emitting duplicate diagnostics or Tier 3 headings).
                    let mut loop_entry = *last_heading;
                    for _ in 0..8 {
                        let after = heading_mask_transfer_ir(children, loop_entry);
                        let next = loop_entry | after;
                        if next == loop_entry {
                            break;
                        }
                        loop_entry = next;
                    }
                    let mut loop_main = *has_main;
                    let mut loop_heading = loop_entry;
                    let loop_branch = format!("{branch}/each");
                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        &loop_branch,
                        scope_path,
                        &row_ids,
                        &row_env,
                        &each_labels,
                        &each_ctrls,
                        composite_ancestors,
                        in_label,
                        &mut loop_main,
                        &mut loop_heading,
                    );
                    *last_heading = loop_entry | loop_heading;
                }
                ir::Node::Fragment { children, .. } => {
                    // `Fragment` allocates a fresh `scopeId` in `dom.rs:67`: isolate static IDs!
                    let frag_ids_local = collect_ir_id_targets(
                        children,
                        scope_path,
                        env,
                        functions,
                        true,
                        &expr_ref_key_ir,
                    );
                    let mut frag_ids = id_targets.with_fresh_static(frag_ids_local.static_ids);
                    for (k, v) in frag_ids_local.dynamic_refs {
                        frag_ids.dynamic_refs.entry(k).or_default().extend(v);
                    }
                    let frag_labels_local = collect_ir_label_targets(
                        children,
                        scope_path,
                        &frag_ids,
                        env,
                        functions,
                        &expr_ref_key_ir,
                    );
                    let frag_labels = labels.with_fresh_static(
                        frag_labels_local.static_for_ids,
                        &frag_labels_local.dynamic_for_refs,
                    );
                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        scope_path,
                        &frag_ids,
                        env,
                        &frag_labels,
                        controllers,
                        composite_ancestors,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::Scope {
                    instance,
                    props,
                    reference_aliases,
                    children,
                    ..
                } => {
                    // `Node::Scope` allocates a fresh `scopeId` in `dom.rs:67`: static IDs
                    // NEVER cross component boundaries (`P2-02`)! Only explicitly exported
                    // `reference_aliases` translate dynamic `ref` targets across the boundary.
                    let mut child_scope = scope_path.to_vec();
                    child_scope.push(instance.0);
                    let child_env = env.with_scope_props(props);
                    let mut scope_ids = collect_ir_id_targets(
                        children,
                        &child_scope,
                        &child_env,
                        functions,
                        true,
                        &expr_ref_key_ir,
                    );
                    for alias in reference_aliases {
                        if let (Some(cons_k), Some(exp_k)) = (
                            expr_ref_key_ir(&alias.consumer, scope_path),
                            expr_ref_key_ir(&alias.exported, &child_scope),
                        ) && let Some(entries) = id_targets.dynamic_refs.get(&cons_k)
                        {
                            scope_ids
                                .dynamic_refs
                                .entry(exp_k)
                                .or_default()
                                .extend(entries.clone());
                        }
                    }
                    let mut scope_labels = collect_ir_label_targets(
                        children,
                        &child_scope,
                        &scope_ids,
                        &child_env,
                        functions,
                        &expr_ref_key_ir,
                    );
                    // Translate parent `<label for={child_exported_ref}>` into child scope via alias.
                    for alias in reference_aliases {
                        if let (Some(cons_k), Some(exp_k)) = (
                            expr_ref_key_ir(&alias.consumer, scope_path),
                            expr_ref_key_ir(&alias.exported, &child_scope),
                        ) && let Some(v) = labels.dynamic_for_refs.get(&cons_k)
                        {
                            scope_labels
                                .dynamic_for_refs
                                .entry(exp_k)
                                .and_modify(|e| *e = e.combine_any(v))
                                .or_insert_with(|| v.clone());
                        }
                    }
                    let mut scope_ctrls = collect_ir_composite_controllers(
                        children,
                        &child_scope,
                        &actor_ir.actions,
                        functions,
                        &expr_ref_key_ir,
                    );
                    for alias in reference_aliases {
                        if let (Some(cons_k), Some(exp_k)) = (
                            expr_ref_key_ir(&alias.consumer, scope_path),
                            expr_ref_key_ir(&alias.exported, &child_scope),
                        ) && let Some(v) = controllers.dynamic_control_refs.get(&cons_k)
                        {
                            scope_ctrls
                                .dynamic_control_refs
                                .entry(exp_k)
                                .and_modify(|e| e.merge(v))
                                .or_insert_with(|| v.clone());
                        }
                    }
                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        &child_scope,
                        &scope_ids,
                        &child_env,
                        &scope_labels,
                        &scope_ctrls,
                        composite_ancestors,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::Slot { fallback, .. } => {
                    let fb_ids = id_targets.union_with(&collect_ir_id_targets(
                        fallback,
                        scope_path,
                        env,
                        functions,
                        true,
                        &expr_ref_key_ir,
                    ));
                    let fb_labels = labels.union_with(&collect_ir_label_targets(
                        fallback,
                        scope_path,
                        &fb_ids,
                        env,
                        functions,
                        &expr_ref_key_ir,
                    ));
                    let fb_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                        fallback,
                        scope_path,
                        &actor_ir.actions,
                        functions,
                        &expr_ref_key_ir,
                    ));
                    let mut fb_main = *has_main;
                    let mut fb_heading = *last_heading;
                    let fb_branch = format!("{branch}/slot-fallback");
                    self.walk_ir_nodes(
                        fallback,
                        actor_ir,
                        functions,
                        &fb_branch,
                        scope_path,
                        &fb_ids,
                        env,
                        &fb_labels,
                        &fb_ctrls,
                        composite_ancestors,
                        in_label,
                        &mut fb_main,
                        &mut fb_heading,
                    );
                    *last_heading |= fb_heading;
                }
                ir::Node::Text { .. } | ir::Node::Host { .. } => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_ast_nodes(
        &mut self,
        nodes: &[ast::Node],
        actor: &str,
        actions: &[ast::Action],
        functions: &[ast::Function],
        declared_refs: &BTreeSet<String>,
        branch: &str,
        id_targets: &AstIdTargets<'_>,
        env: &AstNameEnv,
        labels: &LabelTargets,
        controllers: &CompositeControllers,
        composite_ancestors: &[CompositeAncestor],
        in_label: Option<&NameResult>,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
        for node in nodes {
            match node {
                ast::Node::Element {
                    span,
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    let is_component = tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                    if is_component || tag == "slot" || tag == "fill" {
                        self.walk_ast_nodes(
                            children,
                            actor,
                            actions,
                            functions,
                            declared_refs,
                            branch,
                            id_targets,
                            env,
                            labels,
                            controllers,
                            composite_ancestors,
                            in_label,
                            has_main,
                            last_heading,
                        );
                        continue;
                    }
                    let mut attrs: BTreeMap<&str, &str> = BTreeMap::new();
                    let mut dyn_attrs: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                    let mut click_action: Option<&str> = None;
                    let mut key_events: Vec<(&str, &str, &[ast::Expr])> = Vec::new();
                    for attr in attributes {
                        match attr {
                            ast::Attribute::Static { name, value, .. } => {
                                attrs.insert(name.as_str(), value.as_str());
                            }
                            ast::Attribute::Dynamic { name, value, .. } => {
                                dyn_attrs.insert(name.as_str(), value);
                            }
                            ast::Attribute::Event {
                                event,
                                action,
                                arguments,
                                ..
                            } => {
                                if event == "click" {
                                    click_action = Some(action.as_str());
                                }
                                if event == "keydown" || event == "textkeydown" {
                                    key_events.push((
                                        event.as_str(),
                                        action.as_str(),
                                        arguments.as_slice(),
                                    ));
                                }
                            }
                            ast::Attribute::Bind { .. } | ast::Attribute::Types { .. } => {}
                        }
                    }

                    if tag == "main" || attrs.get("role").copied() == Some("main") {
                        self.check_main(*span, actor, branch, has_main);
                    }

                    self.check_aria_and_tabindex_static(tag, &attrs, *span, actor, branch);
                    for (name, expr) in &dyn_attrs {
                        if *name == "tabindex"
                            && let ast::ExprKind::Literal(Value::Number(n)) = &expr.kind
                            && *n > 0.0
                        {
                            self.emit(
                                "A11Y_POSITIVE_TABINDEX",
                                &["2.4.3"],
                                format!(
                                    "positive tabindex={n} on <{tag}> disrupts natural focus order"
                                ),
                                "Change tabindex to 0 or -1, or remove it.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                        if name.starts_with("aria-")
                            && !wodget_dom_vocab::is_allowed_aria_attr(name)
                        {
                            self.emit(
                                "A11Y_ARIA_VOCAB",
                                &["4.1.2"],
                                format!("unknown ARIA attribute `{name}` on <{tag}> (not in wodget-dom-vocab)"),
                                "Use an admitted aria-* attribute from wodget-dom-vocab or remove it.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    if tag == "img" {
                        let static_alt = attrs.get("alt").copied();
                        let dynamic_alt = dyn_attrs.get("alt").copied();
                        let decorative = is_decorative_static(&attrs);
                        if static_alt.is_none() && dynamic_alt.is_none() {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> is missing an `alt` attribute",
                                "Add descriptive alt=\"...\" text, or mark decorative images with alt=\"\" and aria-hidden=\"true\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative {
                            if let Some(s) = static_alt {
                                if s.trim().is_empty() {
                                    self.emit(
                                        "A11Y_IMG_ALT",
                                        &["1.1.1"],
                                        "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                                        "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                } else {
                                    self.review.alt_texts.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "img".into(),
                                        text: s.trim().to_owned(),
                                        dynamic: false,
                                        wcag_sc: vec!["1.1.1".into()],
                                    });
                                }
                            } else if let Some(expr) = dynamic_alt {
                                let res = ast_expr_name(expr, env, 0);
                                match res.quality {
                                    NameQuality::NonEmpty => {
                                        self.review.alt_texts.push(HumanReviewItem {
                                            actor: actor.to_owned(),
                                            branch: branch.to_owned(),
                                            tag: "img".into(),
                                            text: res.text,
                                            dynamic: true,
                                            wcag_sc: vec!["1.1.1".into()],
                                        });
                                    }
                                    NameQuality::Empty => {
                                        self.emit(
                                            "A11Y_IMG_ALT",
                                            &["1.1.1"],
                                            "<img> dynamic `alt` resolves to empty text on a reachable render path without aria-hidden=\"true\"",
                                            "Provide non-empty alt text on every reachable branch, or mark decorative images with aria-hidden=\"true\".",
                                            *span,
                                            actor,
                                            branch,
                                        );
                                    }
                                    NameQuality::Unresolved => {
                                        self.record_unresolved_name(
                                            "A11Y_IMG_ALT",
                                            &["1.1.1"],
                                            "img",
                                            res.reason.unwrap_or_else(|| {
                                                "dynamic <img> alt expression cannot be statically proven non-empty".into()
                                            }),
                                            *span,
                                            actor,
                                            branch,
                                        );
                                    }
                                }
                            }
                        }
                    }

                    if tag == "svg" {
                        let decorative = is_decorative_static(&attrs);
                        if !decorative {
                            let res = ast_svg_label(
                                &attrs,
                                &dyn_attrs,
                                children,
                                id_targets,
                                env,
                                &expr_ref_key_ast,
                            );
                            match res.quality {
                                NameQuality::NonEmpty => {
                                    self.review.alt_texts.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "svg".into(),
                                        text: res.text,
                                        dynamic: res.dynamic,
                                        wcag_sc: vec!["1.1.1".into()],
                                    });
                                }
                                NameQuality::Empty => {
                                    self.emit(
                                        "A11Y_SVG_LABEL",
                                        &["1.1.1"],
                                        "<svg> must declare non-empty aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                        "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                                NameQuality::Unresolved => {
                                    self.record_unresolved_name(
                                        "A11Y_SVG_LABEL",
                                        &["1.1.1"],
                                        "svg",
                                        res.reason.unwrap_or_else(|| {
                                            "<svg> label cannot be statically proven non-empty"
                                                .into()
                                        }),
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                            }
                        }
                    }

                    if wodget_dom_vocab::is_form_control_tag(tag) {
                        let input_type = attrs.get("type").copied().unwrap_or("text");
                        let exempt = tag == "input"
                            && matches!(input_type, "hidden" | "submit" | "button" | "reset");
                        if !exempt {
                            let mut combined = in_label
                                .cloned()
                                .unwrap_or_else(|| NameResult::empty(false));
                            if let Some(&id) = attrs.get("id")
                                && let Some(lbl) = labels.static_for_ids.get(id)
                            {
                                combined = combined.combine_any(lbl);
                            }
                            if let Some(ref_key) =
                                dyn_attrs.get("ref").and_then(|e| expr_ref_key_ast(e))
                                && let Some(lbl) = labels.dynamic_for_refs.get(&ref_key)
                            {
                                combined = combined.combine_any(lbl);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let mut visited = BTreeSet::new();
                                if let Some(&id) = attrs.get("id") {
                                    visited.insert(format!("id:{id}"));
                                }
                                if let Some(&ref_expr) = dyn_attrs.get("ref")
                                    && let Some(key) = expr_ref_key_ast(ref_expr)
                                {
                                    visited.insert(format!("ref:{key}"));
                                }
                                let lb = ast_aria_labelledby_name(
                                    &attrs,
                                    &dyn_attrs,
                                    id_targets,
                                    &expr_ref_key_ast,
                                    &mut visited,
                                    0,
                                );
                                combined = combined.combine_any(&lb);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let al = ast_attr_name(&attrs, &dyn_attrs, "aria-label", env);
                                combined = combined.combine_any(&al);
                            }
                            if combined.quality != NameQuality::NonEmpty {
                                let title = ast_attr_name(&attrs, &dyn_attrs, "title", env);
                                combined = combined.combine_any(&title);
                            }
                            match combined.quality {
                                NameQuality::NonEmpty => {}
                                NameQuality::Empty => {
                                    self.emit(
                                        "A11Y_CONTROL_LABEL",
                                        &["1.3.1", "3.3.2", "4.1.2"],
                                        format!("<{tag}> form control has no associated non-empty <label>, aria-label, or aria-labelledby"),
                                        "Insert a <label for=\"...\"> element with text, wrap the control in <label>, or add aria-label=\"...\".",
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                                NameQuality::Unresolved => {
                                    self.record_unresolved_name(
                                        "A11Y_CONTROL_LABEL",
                                        &["1.3.1", "3.3.2", "4.1.2"],
                                        tag,
                                        combined.reason.unwrap_or_else(|| {
                                            format!("<{tag}> label expression cannot be statically proven non-empty")
                                        }),
                                        *span,
                                        actor,
                                        branch,
                                    );
                                }
                            }
                        }
                    }

                    if matches!(tag.as_str(), "button" | "a") {
                        let name_res = ast_accessible_name(
                            &attrs,
                            &dyn_attrs,
                            children,
                            id_targets,
                            env,
                            &expr_ref_key_ast,
                        );
                        match name_res.quality {
                            NameQuality::NonEmpty => {
                                if tag == "a" {
                                    self.review.link_labels.push(HumanReviewItem {
                                        actor: actor.to_owned(),
                                        branch: branch.to_owned(),
                                        tag: "a".into(),
                                        text: name_res.text,
                                        dynamic: name_res.dynamic,
                                        wcag_sc: vec!["2.4.4".into()],
                                    });
                                }
                            }
                            NameQuality::Empty => {
                                self.emit(
                                    "A11Y_INTERACTIVE_NAME",
                                    &["2.4.4", "4.1.2"],
                                    format!("<{tag}> has no accessible name (empty text and no non-empty aria-label/aria-labelledby)"),
                                    format!("Add visible text content or aria-label=\"...\" on <{tag}>."),
                                    *span,
                                    actor,
                                    branch,
                                );
                            }
                            NameQuality::Unresolved => {
                                self.record_unresolved_name(
                                    "A11Y_INTERACTIVE_NAME",
                                    &["2.4.4", "4.1.2"],
                                    tag,
                                    name_res.reason.unwrap_or_else(|| {
                                        format!("<{tag}> accessible name cannot be statically proven non-empty")
                                    }),
                                    *span,
                                    actor,
                                    branch,
                                );
                            }
                        }
                    }

                    if tag == "table"
                        && !matches!(attrs.get("role").copied(), Some("presentation" | "none"))
                    {
                        let mut th_spans = Vec::new();
                        let guaranteed_th = collect_ast_table_headers(children, &mut th_spans);
                        if !guaranteed_th {
                            self.emit(
                                "A11Y_TABLE_HEADER",
                                &["1.3.1"],
                                "data <table> has no guaranteed <th> header cells on every render path",
                                "Add <thead> with <th scope=\"col\"> (or <th scope=\"row\">) headers unconditionally.",
                                *span,
                                actor,
                                branch,
                            );
                        }
                        for (th_span, scope) in th_spans {
                            let valid_scope = matches!(
                                scope.as_deref(),
                                Some("col" | "row" | "colgroup" | "rowgroup")
                            );
                            if !valid_scope {
                                self.emit(
                                    "A11Y_TABLE_HEADER",
                                    &["1.3.1"],
                                    "<th> header cell is missing a valid `scope` attribute (col, row, colgroup, rowgroup)",
                                    "Add scope=\"col\" or scope=\"row\" to <th>.",
                                    th_span,
                                    actor,
                                    branch,
                                );
                            }
                        }
                    }

                    if let Some(level) = wodget_dom_vocab::heading_level(tag) {
                        self.check_heading_level(level, *last_heading, *span, actor, branch);
                        *last_heading = 1 << level;
                        let h_res = ast_accessible_name(
                            &attrs,
                            &dyn_attrs,
                            children,
                            id_targets,
                            env,
                            &expr_ref_key_ast,
                        );
                        self.review.headings.push(HumanReviewHeading {
                            actor: actor.to_owned(),
                            branch: branch.to_owned(),
                            level,
                            text: h_res.text,
                            dynamic: h_res.dynamic,
                        });
                    }

                    if click_action.is_some() && !wodget_dom_vocab::is_interactive_html_tag(tag) {
                        let role = attrs.get("role").copied();
                        let reachable_focus = ast_has_reachable_focus(&attrs, &dyn_attrs);
                        let click_effects = ast_click_effects(click_action, actions, declared_refs);
                        let key_summary =
                            ast_key_handler_summary(&key_events, actions, functions, declared_refs);
                        let verdict = evaluate_clickable_non_interactive(
                            tag,
                            role,
                            reachable_focus,
                            &click_effects,
                            &key_summary,
                            composite_ancestors,
                        );
                        if verdict.uncertain_review {
                            self.review.composite_widgets.push(HumanReviewWidget {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: tag.clone(),
                                role: role.unwrap_or("custom-clickable").to_owned(),
                                label: "uncertain keyboard handler - verify Enter/Space/Arrow activation and focus movement manually".into(),
                            });
                        }
                        if let Some(reason) = verdict.error_message {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                reason,
                                format!("Convert <{tag}> to native <button type=\"button\"> or <a>, or provide reachable keyboard focus and positive Enter/Space/Arrow keyboard activation matching on:click."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    let next_in_label: Option<NameResult> = if tag == "label" {
                        let own = ast_label_name(
                            &attrs,
                            &dyn_attrs,
                            children,
                            id_targets,
                            env,
                            &expr_ref_key_ast,
                        );
                        Some(match in_label {
                            Some(prev) => prev.combine_any(&own),
                            None => own,
                        })
                    } else {
                        in_label.cloned()
                    };

                    let mut next_ancestors = composite_ancestors.to_vec();
                    if let Some(anc) = ast_composite_ancestor(
                        tag,
                        &attrs,
                        &dyn_attrs,
                        &key_events,
                        actions,
                        functions,
                        declared_refs,
                        controllers,
                        &expr_ref_key_ast,
                    ) {
                        next_ancestors.push(anc);
                    }

                    self.walk_ast_nodes(
                        children,
                        actor,
                        actions,
                        functions,
                        declared_refs,
                        branch,
                        id_targets,
                        env,
                        labels,
                        controllers,
                        &next_ancestors,
                        next_in_label.as_ref(),
                        has_main,
                        last_heading,
                    );
                }
                ast::Node::If {
                    condition, yes, no, ..
                } => match ast_const_bool(condition) {
                    Some(true) => {
                        self.walk_ast_nodes(
                            yes,
                            actor,
                            actions,
                            functions,
                            declared_refs,
                            branch,
                            id_targets,
                            env,
                            labels,
                            controllers,
                            composite_ancestors,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    Some(false) => {
                        self.walk_ast_nodes(
                            no,
                            actor,
                            actions,
                            functions,
                            declared_refs,
                            branch,
                            id_targets,
                            env,
                            labels,
                            controllers,
                            composite_ancestors,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    None => {
                        let mut yes_heading = *last_heading;
                        let mut no_heading = *last_heading;
                        let mut yes_main = *has_main;
                        let mut no_main = *has_main;
                        let yes_ids = id_targets.union_with(&collect_ast_id_targets(
                            yes,
                            env,
                            true,
                            &expr_ref_key_ast,
                        ));
                        let no_ids = id_targets.union_with(&collect_ast_id_targets(
                            no,
                            env,
                            true,
                            &expr_ref_key_ast,
                        ));
                        let yes_labels = labels.union_with(&collect_ast_label_targets(
                            yes,
                            &yes_ids,
                            env,
                            &expr_ref_key_ast,
                        ));
                        let no_labels = labels.union_with(&collect_ast_label_targets(
                            no,
                            &no_ids,
                            env,
                            &expr_ref_key_ast,
                        ));
                        let yes_ctrls = controllers.union_with(&collect_ast_composite_controllers(
                            yes,
                            actions,
                            functions,
                            declared_refs,
                            &expr_ref_key_ast,
                        ));
                        let no_ctrls = controllers.union_with(&collect_ast_composite_controllers(
                            no,
                            actions,
                            functions,
                            declared_refs,
                            &expr_ref_key_ast,
                        ));
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ast_nodes(
                            yes,
                            actor,
                            actions,
                            functions,
                            declared_refs,
                            &yes_branch,
                            &yes_ids,
                            env,
                            &yes_labels,
                            &yes_ctrls,
                            composite_ancestors,
                            in_label,
                            &mut yes_main,
                            &mut yes_heading,
                        );
                        self.walk_ast_nodes(
                            no,
                            actor,
                            actions,
                            functions,
                            declared_refs,
                            &no_branch,
                            &no_ids,
                            env,
                            &no_labels,
                            &no_ctrls,
                            composite_ancestors,
                            in_label,
                            &mut no_main,
                            &mut no_heading,
                        );
                        *has_main = yes_main && no_main;
                        *last_heading = yes_heading | no_heading;
                    }
                },
                ast::Node::Each {
                    items,
                    name,
                    children,
                    ..
                } => {
                    let row_env = env.with_each_binding(name, items);
                    let row_ids_local =
                        collect_ast_id_targets(children, &row_env, true, &expr_ref_key_ast);
                    let mut row_ids = id_targets.with_fresh_static(row_ids_local.static_ids);
                    for (k, v) in row_ids_local.dynamic_refs {
                        row_ids.dynamic_refs.entry(k).or_default().extend(v);
                    }
                    let row_labels_local =
                        collect_ast_label_targets(children, &row_ids, &row_env, &expr_ref_key_ast);
                    let each_labels = labels.with_fresh_static(
                        row_labels_local.static_for_ids,
                        &row_labels_local.dynamic_for_refs,
                    );
                    let each_ctrls = controllers.union_with(&collect_ast_composite_controllers(
                        children,
                        actions,
                        functions,
                        declared_refs,
                        &expr_ref_key_ast,
                    ));
                    let mut loop_entry = *last_heading;
                    for _ in 0..8 {
                        let after = heading_mask_transfer_ast(children, loop_entry);
                        let next = loop_entry | after;
                        if next == loop_entry {
                            break;
                        }
                        loop_entry = next;
                    }
                    let mut loop_main = *has_main;
                    let mut loop_heading = loop_entry;
                    let loop_branch = format!("{branch}/each");
                    self.walk_ast_nodes(
                        children,
                        actor,
                        actions,
                        functions,
                        declared_refs,
                        &loop_branch,
                        &row_ids,
                        &row_env,
                        &each_labels,
                        &each_ctrls,
                        composite_ancestors,
                        in_label,
                        &mut loop_main,
                        &mut loop_heading,
                    );
                    *last_heading = loop_entry | loop_heading;
                }
                ast::Node::Outlet { children, .. } => {
                    self.walk_ast_nodes(
                        children,
                        actor,
                        actions,
                        functions,
                        declared_refs,
                        branch,
                        id_targets,
                        env,
                        labels,
                        controllers,
                        composite_ancestors,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ast::Node::Text { .. } => {}
            }
        }
    }

    fn check_aria_and_tabindex_static(
        &mut self,
        tag: &str,
        attrs: &BTreeMap<&str, &str>,
        span: Span,
        actor: &str,
        branch: &str,
    ) {
        // Rule 8: A11Y_POSITIVE_TABINDEX
        if let Some(&tab) = attrs.get("tabindex")
            && tab.trim().parse::<i32>().is_ok_and(|n| n > 0)
        {
            self.emit(
                "A11Y_POSITIVE_TABINDEX",
                &["2.4.3"],
                format!("positive tabindex=\"{tab}\" on <{tag}> disrupts natural focus order"),
                "Change tabindex to \"0\" or \"-1\", or remove it.",
                span,
                actor,
                branch,
            );
        }

        // Rule 9: A11Y_ARIA_VOCAB (direct validation against crates/wodget-dom-vocab)
        let input_type = attrs.get("type").copied();
        if let Some(&role) = attrs.get("role") {
            if !wodget_dom_vocab::is_valid_aria_role(role) {
                self.emit(
                    "A11Y_ARIA_VOCAB",
                    &["4.1.2"],
                    format!("invalid ARIA role=\"{role}\" on <{tag}> (not in wodget-dom-vocab)"),
                    "Use a valid ARIA role from wodget-dom-vocab or remove the role attribute.",
                    span,
                    actor,
                    branch,
                );
            } else if wodget_dom_vocab::role_conflicts_with_native_tag(tag, input_type, role) {
                self.emit(
                    "A11Y_ARIA_VOCAB",
                    &["4.1.2"],
                    format!("role=\"{role}\" conflicts with native <{tag}> semantics"),
                    format!(
                        "Remove conflicting role=\"{role}\" or use a matching native HTML element."
                    ),
                    span,
                    actor,
                    branch,
                );
            }
        }
        for (&name, &val) in attrs {
            if !name.starts_with("aria-") {
                continue;
            }
            if !wodget_dom_vocab::is_allowed_aria_attr(name) {
                self.emit(
                    "A11Y_ARIA_VOCAB",
                    &["4.1.2"],
                    format!("unknown ARIA attribute `{name}` on <{tag}> (not in wodget-dom-vocab)"),
                    "Remove the invalid ARIA attribute or fix its spelling.",
                    span,
                    actor,
                    branch,
                );
            } else if !wodget_dom_vocab::aria_attr_accepts_value(name, val) {
                self.emit(
                    "A11Y_ARIA_VOCAB",
                    &["4.1.2"],
                    format!("invalid value `{val}` for `{name}` on <{tag}>"),
                    format!("Set `{name}` to a valid ARIA value per wodget-dom-vocab."),
                    span,
                    actor,
                    branch,
                );
            }
        }
    }

    fn check_heading_level(
        &mut self,
        level: u8,
        prev_mask: u8,
        span: Span,
        actor: &str,
        branch: &str,
    ) {
        // Check if ANY reachable previous heading level in 1..=6 skips a level before `level`.
        for prev_level in 1..=6u8 {
            if (prev_mask & (1 << prev_level)) != 0 && level > prev_level + 1 {
                let expected = prev_level + 1;
                self.emit(
                    "A11Y_HEADING_ORDER",
                    &["1.3.1"],
                    format!("heading <h{level}> skips heading level(s) after <h{prev_level}>"),
                    format!("Change <h{level}> to <h{expected}> so heading levels do not skip."),
                    span,
                    actor,
                    branch,
                );
                break;
            }
        }
    }

    fn check_page_metadata(&mut self, program: &ast::Program, has_main: bool) {
        if program.title.trim().is_empty() {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1", "2.4.2", "3.1.1"],
                "application is missing a non-empty page title",
                "Provide a descriptive title string in `app \"My Title\" { ... }`.",
                program.span,
                "app",
                "metadata",
            );
        }
        if program
            .document
            .as_ref()
            .is_some_and(|d| d.language().trim().is_empty())
        {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1", "2.4.2", "3.1.1"],
                "document language (<html lang>) is empty",
                "Set document.language in the application policy.",
                program.span,
                "app",
                "metadata",
            );
        }
        // When `layout_nodes` is empty, the compiler's own HTML envelope emits
        // `<main id="app">`. When a custom static layout shell is authored,
        // require an explicit `<main>` landmark in the layout or views.
        if !program.layout_nodes.is_empty() && !has_main {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1", "2.4.2", "3.1.1"],
                "custom layout shell is missing a <main> landmark",
                "Wrap the primary content region in a <main> element.",
                program.span,
                "layout",
                "metadata",
            );
        }
    }

    fn apply_contrast_outcome(
        &mut self,
        outcome: super::a11y_contrast::ContrastOutcome,
    ) -> ContrastWorkStats {
        for em in outcome.emissions {
            self.emit(
                "A11Y_TOKEN_CONTRAST",
                &["1.4.3", "1.4.11"],
                em.message,
                em.quick_fix,
                em.span,
                &em.actor,
                &em.branch,
            );
        }
        self.unresolved_contrast_count += outcome.unresolved.len();
        self.review.unresolved_contrast.extend(outcome.unresolved);
        outcome.stats
    }

    #[allow(clippy::too_many_arguments)]
    fn record_review_signals_ir(
        &mut self,
        tag: &str,
        attrs: &BTreeMap<&str, &str>,
        dynamic: &BTreeMap<String, ir::Expr>,
        children: &[ir::Node],
        scope_path: &[usize],
        id_targets: &IrIdTargets<'_>,
        env: &IrNameEnv,
        actor: &str,
        branch: &str,
    ) {
        let role = attrs.get("role").copied();
        let is_live = attrs.get("aria-live").is_some_and(|v| *v != "off")
            || matches!(role, Some("alert" | "status" | "log"))
            || attrs.contains_key("aria-errormessage")
            || dynamic.contains_key("aria-errormessage")
            || attrs.get("aria-invalid") == Some(&"true");
        if is_live {
            let name_res = ir_accessible_name(
                attrs,
                dynamic,
                children,
                scope_path,
                id_targets,
                env,
                &expr_ref_key_ir,
            );
            self.review.error_copy.push(HumanReviewItem {
                actor: actor.to_owned(),
                branch: branch.to_owned(),
                tag: tag.to_owned(),
                text: name_res.text,
                dynamic: name_res.dynamic,
                wcag_sc: vec!["3.3.1".into(), "3.3.3".into(), "4.1.3".into()],
            });
        }

        let composite_role = if tag == "dialog" {
            Some(role.unwrap_or("dialog"))
        } else if tag == "details" {
            Some("disclosure")
        } else if matches!(
            role,
            Some(
                "dialog"
                    | "alertdialog"
                    | "tablist"
                    | "menu"
                    | "menubar"
                    | "combobox"
                    | "listbox"
                    | "tree"
                    | "grid"
            )
        ) {
            role
        } else {
            None
        };
        if let Some(widget_role) = composite_role {
            let label = attrs
                .get("aria-label")
                .copied()
                .or_else(|| attrs.get("aria-labelledby").copied())
                .unwrap_or_else(|| {
                    if dynamic.contains_key("aria-label") || dynamic.contains_key("aria-labelledby")
                    {
                        "{dynamic}"
                    } else {
                        "(unlabeled)"
                    }
                });
            self.review.composite_widgets.push(HumanReviewWidget {
                actor: actor.to_owned(),
                branch: branch.to_owned(),
                tag: tag.to_owned(),
                role: widget_role.to_owned(),
                label: label.to_owned(),
            });
        }
    }

    fn finish(self, program: &ast::Program, locale: &str) -> (Vec<Diagnostic>, WcagLedger) {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.findings {
            *counts.entry(f.code.as_str()).or_insert(0) += 1;
        }
        let total_unresolved_names: usize = self.unresolved_name_counts.values().sum();
        let rules = ALL_RULES
            .iter()
            .map(|spec| {
                let violations = counts.get(spec.code).copied().unwrap_or(0);
                let has_unresolved = (spec.code == "A11Y_TOKEN_CONTRAST"
                    && self.unresolved_contrast_count > 0)
                    || self
                        .unresolved_name_counts
                        .get(spec.code)
                        .copied()
                        .unwrap_or(0)
                        > 0;
                let status = if violations > 0 {
                    "fail"
                } else if has_unresolved {
                    "unresolved"
                } else {
                    "pass"
                };
                Tier1RuleSummary {
                    code: spec.code.to_owned(),
                    wcag_sc: spec.wcag_sc.iter().map(|s| (*s).to_owned()).collect(),
                    level: spec.level.to_owned(),
                    status: status.to_owned(),
                    violations,
                }
            })
            .collect();
        let violation_count = self.findings.len();
        let ledger = WcagLedger {
            schema_version: 1,
            standard: "WCAG 2.2 AA".into(),
            app_title: program.title.clone(),
            locale: locale.to_owned(),
            document: program.document.clone().unwrap_or_default(),
            require_wcag_aa: self.require_wcag_aa,
            tier1_static: Tier1StaticReport {
                passed: violation_count == 0
                    && self.unresolved_contrast_count == 0
                    && total_unresolved_names == 0,
                violation_count,
                rules,
                diagnostics: self.findings,
            },
            tier2_browser: Tier2BrowserReport::not_run(),
            tier3_human_review: self.review,
        };
        (self.diagnostics, ledger)
    }
}

fn is_decorative_static(attrs: &BTreeMap<&str, &str>) -> bool {
    attrs.get("aria-hidden").copied() == Some("true")
        || matches!(attrs.get("role").copied(), Some("presentation" | "none"))
}

fn collect_layout_text(nodes: &[LayoutNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            LayoutNode::Text { value, .. } => out.push_str(value),
            LayoutNode::Element { children, .. } => out.push_str(&collect_layout_text(children)),
            LayoutNode::ActorSlot { .. } => {}
        }
    }
    out.trim().to_owned()
}

fn collect_ir_table_headers(nodes: &[ir::Node], out: &mut Vec<(Span, Option<String>)>) -> bool {
    let mut guaranteed = false;
    for node in nodes {
        match node {
            ir::Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "table" {
                    continue; // nested table checked on its own visit
                }
                if tag == "th" {
                    out.push((*span, attributes.get("scope").cloned()));
                    guaranteed = true;
                }
                if collect_ir_table_headers(children, out) {
                    guaranteed = true;
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    if collect_ir_table_headers(yes, out) {
                        guaranteed = true;
                    }
                }
                Some(false) => {
                    if collect_ir_table_headers(no, out) {
                        guaranteed = true;
                    }
                }
                None => {
                    let y = collect_ir_table_headers(yes, out);
                    let n = collect_ir_table_headers(no, out);
                    if y && n {
                        guaranteed = true;
                    }
                }
            },
            ir::Node::Each { children, .. } => {
                // Collect every `<th>` for `scope` validation, but do not treat a
                // possibly-empty loop as guaranteeing table headers.
                let _ = collect_ir_table_headers(children, out);
            }
            ir::Node::Scope { children, .. } | ir::Node::Fragment { children, .. } => {
                if collect_ir_table_headers(children, out) {
                    guaranteed = true;
                }
            }
            ir::Node::Slot { fallback, .. } => {
                let _ = collect_ir_table_headers(fallback, out);
            }
            ir::Node::Text { .. } | ir::Node::Host { .. } => {}
        }
    }
    guaranteed
}

fn collect_ast_table_headers(nodes: &[ast::Node], out: &mut Vec<(Span, Option<String>)>) -> bool {
    let mut guaranteed = false;
    for node in nodes {
        match node {
            ast::Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "table" {
                    continue;
                }
                if tag == "th" {
                    let scope = attributes.iter().find_map(|a| match a {
                        ast::Attribute::Static { name, value, .. } if name == "scope" => {
                            Some(value.clone())
                        }
                        _ => None,
                    });
                    out.push((*span, scope));
                    guaranteed = true;
                }
                if collect_ast_table_headers(children, out) {
                    guaranteed = true;
                }
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    if collect_ast_table_headers(yes, out) {
                        guaranteed = true;
                    }
                }
                Some(false) => {
                    if collect_ast_table_headers(no, out) {
                        guaranteed = true;
                    }
                }
                None => {
                    let y = collect_ast_table_headers(yes, out);
                    let n = collect_ast_table_headers(no, out);
                    if y && n {
                        guaranteed = true;
                    }
                }
            },
            ast::Node::Each { children, .. } => {
                let _ = collect_ast_table_headers(children, out);
            }
            ast::Node::Outlet { children, .. } => {
                if collect_ast_table_headers(children, out) {
                    guaranteed = true;
                }
            }
            ast::Node::Text { .. } => {}
        }
    }
    guaranteed
}

// (Static CSS contrast engine moved to `src/analysis/a11y_contrast.rs`.)

fn heading_mask_transfer_ir(nodes: &[ir::Node], mut mask: u8) -> u8 {
    for node in nodes {
        match node {
            ir::Node::Element { tag, children, .. } => {
                if let Some(level) = wodget_dom_vocab::heading_level(tag) {
                    mask = 1 << level;
                }
                mask = heading_mask_transfer_ir(children, mask);
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => mask = heading_mask_transfer_ir(yes, mask),
                Some(false) => mask = heading_mask_transfer_ir(no, mask),
                None => {
                    mask = heading_mask_transfer_ir(yes, mask) | heading_mask_transfer_ir(no, mask);
                }
            },
            ir::Node::Each { children, .. } => {
                let mut cur = mask;
                for _ in 0..8 {
                    let next = cur | heading_mask_transfer_ir(children, cur);
                    if next == cur {
                        break;
                    }
                    cur = next;
                }
                mask = cur;
            }
            ir::Node::Fragment { children, .. } | ir::Node::Scope { children, .. } => {
                mask = heading_mask_transfer_ir(children, mask);
            }
            ir::Node::Slot { fallback, .. } => {
                mask |= heading_mask_transfer_ir(fallback, mask);
            }
            ir::Node::Text { .. } | ir::Node::Host { .. } => {}
        }
    }
    mask
}

fn heading_mask_transfer_ast(nodes: &[ast::Node], mut mask: u8) -> u8 {
    for node in nodes {
        match node {
            ast::Node::Element { tag, children, .. } => {
                if let Some(level) = wodget_dom_vocab::heading_level(tag) {
                    mask = 1 << level;
                }
                mask = heading_mask_transfer_ast(children, mask);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => mask = heading_mask_transfer_ast(yes, mask),
                Some(false) => mask = heading_mask_transfer_ast(no, mask),
                None => {
                    mask =
                        heading_mask_transfer_ast(yes, mask) | heading_mask_transfer_ast(no, mask);
                }
            },
            ast::Node::Each { children, .. } => {
                let mut cur = mask;
                for _ in 0..8 {
                    let next = cur | heading_mask_transfer_ast(children, cur);
                    if next == cur {
                        break;
                    }
                    cur = next;
                }
                mask = cur;
            }
            ast::Node::Outlet { children, .. } => {
                mask = heading_mask_transfer_ast(children, mask);
            }
            ast::Node::Text { .. } => {}
        }
    }
    mask
}

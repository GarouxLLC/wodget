//! Static WCAG 2.2 AA accessibility checker (Tier 1) and deterministic
//! 3-tier WCAG compliance ledger (`wcag-ledger.json`, Tier 1 + Tier 2 browser
//! results slot + Tier 3 human-review checklist).
//!
//! Pure deterministic analysis with zero browser or filesystem IO.

use crate::{
    Diagnostic, Severity,
    ast::{self, LayoutNode, RgbColor, Span, Value},
    backends::web::styles::tokens,
    check::Checked,
    ir,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

    /// Updates a named Tier 2 check with an explicit status (`pass`, `fail`,
    /// `partial`, `unresolved`, or `not_run`) plus scope/conditions metadata
    /// and recomputes the aggregate Tier 2 status.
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
        if let Some(entry) = self.checks.iter_mut().find(|c| c.id == id) {
            entry.status = status.as_str().to_owned();
            entry.scope = scope;
            entry.conditions = conditions;
            entry.details = Some(details.into());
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

/// Runs all 11 static WCAG 2.2 AA rules against a checked program and returns
/// its deterministic 3-tier [`WcagLedger`].
pub fn analyse_checked(checked: &Checked<'_>, locale: &str, require_wcag_aa: bool) -> WcagLedger {
    let (_, ledger) = analyse_ir(&checked.program, &checked.ir, locale, require_wcag_aa);
    ledger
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
        if !actor.view.is_empty() {
            let labels = collect_ir_label_targets(&actor.view, &[]);
            let controllers = collect_ir_composite_controllers(
                &actor.view,
                &[],
                &actor.actions,
                &ir_program.functions,
            );
            ctx.walk_ir_nodes(
                &actor.view,
                actor,
                &ir_program.functions,
                "view",
                &[],
                &labels,
                &controllers,
                &[],
                false,
                &mut has_main,
                &mut heading_mask,
            );
        }
        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
            if !visited_surfaces.insert((actor_idx, surface_idx)) {
                continue;
            }
            let labels = collect_ir_label_targets(&surface.view, &[]);
            let controllers = collect_ir_composite_controllers(
                &surface.view,
                &[],
                &actor.actions,
                &ir_program.functions,
            );
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ir_nodes(
                &surface.view,
                actor,
                &ir_program.functions,
                &branch,
                &[],
                &labels,
                &controllers,
                &[],
                false,
                &mut has_main,
                &mut heading_mask,
            );
        }
    }

    // 3. Page metadata (2.4.1, 2.4.2, 3.1.1).
    ctx.check_page_metadata(program, locale, has_main);

    // 4. Static design token contrast across light & dark themes (1.4.3, 1.4.11).
    ctx.check_token_contrast(program);

    ctx.finish(program, locale)
}

/// Runs all 11 static WCAG 2.2 AA rules directly on a parsed AST [`ast::Program`]
/// (useful for linting before native profile admission rejects invalid HTML/ARIA
/// or positive tabindex).
pub fn analyse_ast(
    program: &ast::Program,
    locale: &str,
    require_wcag_aa: bool,
) -> (Vec<Diagnostic>, WcagLedger) {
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
        let labels = collect_ast_label_targets(&component.view);
        let controllers = collect_ast_composite_controllers(
            &component.view,
            &component.actions,
            &program.functions,
        );
        let owner = format!("component:{}", component.name);
        ctx.walk_ast_nodes(
            &component.view,
            &owner,
            &component.actions,
            &program.functions,
            "view",
            &labels,
            &controllers,
            &[],
            false,
            &mut has_main,
            &mut comp_heading,
        );
    }

    for (actor_idx, actor) in program.actors.iter().enumerate() {
        if !actor.view.is_empty() {
            let labels = collect_ast_label_targets(&actor.view);
            let controllers =
                collect_ast_composite_controllers(&actor.view, &actor.actions, &program.functions);
            ctx.walk_ast_nodes(
                &actor.view,
                &actor.name,
                &actor.actions,
                &program.functions,
                "view",
                &labels,
                &controllers,
                &[],
                false,
                &mut has_main,
                &mut heading_mask,
            );
        }
        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
            if !visited_surfaces.insert((actor_idx, surface_idx)) {
                continue;
            }
            let labels = collect_ast_label_targets(&surface.view);
            let controllers = collect_ast_composite_controllers(
                &surface.view,
                &actor.actions,
                &program.functions,
            );
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ast_nodes(
                &surface.view,
                &actor.name,
                &actor.actions,
                &program.functions,
                &branch,
                &labels,
                &controllers,
                &[],
                false,
                &mut has_main,
                &mut heading_mask,
            );
        }
    }

    ctx.check_page_metadata(program, locale, has_main);
    ctx.check_token_contrast(program);
    ctx.finish(program, locale)
}

#[derive(Clone, Default)]
struct LabelTargets {
    static_for_ids: BTreeSet<String>,
    dynamic_for_refs: BTreeSet<String>,
}

impl LabelTargets {
    fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.static_for_ids
            .extend(other.static_for_ids.iter().cloned());
        out.dynamic_for_refs
            .extend(other.dynamic_for_refs.iter().cloned());
        out
    }

    fn intersect_with(&self, other: &Self) -> Self {
        Self {
            static_for_ids: self
                .static_for_ids
                .intersection(&other.static_for_ids)
                .cloned()
                .collect(),
            dynamic_for_refs: self
                .dynamic_for_refs
                .intersection(&other.dynamic_for_refs)
                .cloned()
                .collect(),
        }
    }
}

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

fn collect_ir_label_targets_into(nodes: &[ir::Node], scope_path: &[usize], out: &mut LabelTargets) {
    for node in nodes {
        match node {
            ir::Node::Element {
                tag,
                attributes,
                dynamic,
                children,
                ..
            } => {
                if tag == "label" {
                    let attrs_ref: BTreeMap<&str, &str> = attributes
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    if ir_label_guarantees_name(&attrs_ref, dynamic, children) {
                        if let Some(id) = attributes.get("for")
                            && !id.is_empty()
                        {
                            out.static_for_ids.insert(id.clone());
                        }
                        if let Some(expr) = dynamic.get("for")
                            && let Some(key) = expr_ref_key_ir(expr, scope_path)
                        {
                            out.dynamic_for_refs.insert(key);
                        }
                    }
                }
                collect_ir_label_targets_into(children, scope_path, out);
            }
            ir::Node::Fragment { children, .. } => {
                collect_ir_label_targets_into(children, scope_path, out);
            }
            ir::Node::Scope {
                instance,
                reference_aliases,
                children,
                ..
            } => {
                // Keep component-local refs isolated per component instance (`UseId`)
                // so sibling instances never cross-satisfy each other's `<label for=...>`.
                // Exported ref aliases are translated explicitly across the boundary.
                let mut child_scope = scope_path.to_vec();
                child_scope.push(instance.0);
                let child_labels = collect_ir_label_targets(children, &child_scope);
                out.static_for_ids
                    .extend(child_labels.static_for_ids.iter().cloned());
                for alias in reference_aliases {
                    if let (Some(exp_k), Some(cons_k)) = (
                        expr_ref_key_ir(&alias.exported, &child_scope),
                        expr_ref_key_ir(&alias.consumer, scope_path),
                    ) && child_labels.dynamic_for_refs.contains(&exp_k)
                    {
                        out.dynamic_for_refs.insert(cons_k);
                    }
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => collect_ir_label_targets_into(yes, scope_path, out),
                Some(false) => collect_ir_label_targets_into(no, scope_path, out),
                None => {
                    let both = collect_ir_label_targets(yes, scope_path)
                        .intersect_with(&collect_ir_label_targets(no, scope_path));
                    out.static_for_ids.extend(both.static_for_ids);
                    out.dynamic_for_refs.extend(both.dynamic_for_refs);
                }
            },
            ir::Node::Each { .. }
            | ir::Node::Slot { .. }
            | ir::Node::Text { .. }
            | ir::Node::Host { .. } => {}
        }
    }
}

fn collect_ir_label_targets(nodes: &[ir::Node], scope_path: &[usize]) -> LabelTargets {
    let mut out = LabelTargets::default();
    collect_ir_label_targets_into(nodes, scope_path, &mut out);
    out
}

fn collect_ast_label_targets_into(nodes: &[ast::Node], out: &mut LabelTargets) {
    for node in nodes {
        match node {
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "label" {
                    let mut attrs_ref: BTreeMap<&str, &str> = BTreeMap::new();
                    let mut dyn_ref: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                    for attr in attributes {
                        match attr {
                            ast::Attribute::Static { name, value, .. } => {
                                attrs_ref.insert(name.as_str(), value.as_str());
                            }
                            ast::Attribute::Dynamic { name, value, .. } => {
                                dyn_ref.insert(name.as_str(), value);
                            }
                            _ => {}
                        }
                    }
                    if ast_label_guarantees_name(&attrs_ref, &dyn_ref, children) {
                        if let Some(&id) = attrs_ref.get("for")
                            && !id.is_empty()
                        {
                            out.static_for_ids.insert(id.to_owned());
                        }
                        if let Some(&expr) = dyn_ref.get("for")
                            && let Some(key) = expr_ref_key_ast(expr)
                        {
                            out.dynamic_for_refs.insert(key);
                        }
                    }
                }
                if tag != "slot" {
                    collect_ast_label_targets_into(children, out);
                }
            }
            ast::Node::Outlet { children, .. } => {
                collect_ast_label_targets_into(children, out);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => collect_ast_label_targets_into(yes, out),
                Some(false) => collect_ast_label_targets_into(no, out),
                None => {
                    let both = collect_ast_label_targets(yes)
                        .intersect_with(&collect_ast_label_targets(no));
                    out.static_for_ids.extend(both.static_for_ids);
                    out.dynamic_for_refs.extend(both.dynamic_for_refs);
                }
            },
            ast::Node::Each { .. } | ast::Node::Text { .. } => {}
        }
    }
}

fn collect_ast_label_targets(nodes: &[ast::Node]) -> LabelTargets {
    let mut out = LabelTargets::default();
    collect_ast_label_targets_into(nodes, &mut out);
    out
}

struct Collector<'a> {
    sources: &'a BTreeMap<usize, crate::language::source::SourceFile>,
    require_wcag_aa: bool,
    diagnostics: Vec<Diagnostic>,
    findings: Vec<A11yFinding>,
    unresolved_contrast_count: usize,
    review: Tier3HumanReviewChecklist,
}

impl<'a> Collector<'a> {
    fn new(program: &'a ast::Program, require_wcag_aa: bool) -> Self {
        Self {
            sources: &program.sources,
            require_wcag_aa,
            diagnostics: Vec::new(),
            findings: Vec::new(),
            unresolved_contrast_count: 0,
            review: Tier3HumanReviewChecklist::default(),
        }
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
            *has_main = true;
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
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                let labels = collect_ir_label_targets(&surface.view, &[]);
                                let controllers = collect_ir_composite_controllers(
                                    &surface.view,
                                    &[],
                                    &actor.actions,
                                    &ir_program.functions,
                                );
                                let branch = format!("surface:{}", surface.slot);
                                self.walk_ir_nodes(
                                    &surface.view,
                                    actor,
                                    &ir_program.functions,
                                    &branch,
                                    &[],
                                    &labels,
                                    &controllers,
                                    &[],
                                    false,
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
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                let labels = collect_ast_label_targets(&surface.view);
                                let controllers = collect_ast_composite_controllers(
                                    &surface.view,
                                    &actor.actions,
                                    &program.functions,
                                );
                                let branch = format!("surface:{}", surface.slot);
                                self.walk_ast_nodes(
                                    &surface.view,
                                    &actor.name,
                                    &actor.actions,
                                    &program.functions,
                                    &branch,
                                    &labels,
                                    &controllers,
                                    &[],
                                    false,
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
        labels: &LabelTargets,
        controllers: &CompositeControllers,
        composite_ancestors: &[CompositeAncestor],
        in_label: bool,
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
                        *has_main = true;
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
                        let dynamic_alt = dynamic.contains_key("alt");
                        let decorative = is_decorative_static(&attrs);
                        if static_alt.is_none() && !dynamic_alt {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> is missing an `alt` attribute",
                                "Add descriptive alt=\"...\" text, or mark decorative images with alt=\"\" and aria-hidden=\"true\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if static_alt == Some("") && !decorative {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                                "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative {
                            self.review.alt_texts.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "img".into(),
                                text: static_alt.unwrap_or("{dynamic}").to_owned(),
                                dynamic: dynamic_alt,
                                wcag_sc: vec!["1.1.1".into()],
                            });
                        }
                    }

                    // Rule 2: A11Y_SVG_LABEL
                    if tag == "svg" {
                        let decorative = is_decorative_static(&attrs);
                        let (lbl_ok, lbl_text, lbl_dyn) = ir_svg_label(&attrs, dynamic, children);
                        if !decorative && !lbl_ok {
                            self.emit(
                                "A11Y_SVG_LABEL",
                                &["1.1.1"],
                                "<svg> must declare aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative && lbl_ok {
                            self.review.alt_texts.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "svg".into(),
                                text: lbl_text,
                                dynamic: lbl_dyn,
                                wcag_sc: vec!["1.1.1".into()],
                            });
                        }
                    }

                    // Rule 3: A11Y_CONTROL_LABEL
                    if wodget_dom_vocab::is_form_control_tag(tag) {
                        let input_type = attrs.get("type").copied().unwrap_or("text");
                        let exempt = tag == "input"
                            && matches!(input_type, "hidden" | "submit" | "button" | "reset");
                        if !exempt {
                            let id_matched = attrs
                                .get("id")
                                .is_some_and(|id| labels.static_for_ids.contains(*id));
                            let ref_matched = dynamic
                                .get("ref")
                                .and_then(|e| expr_ref_key_ir(e, scope_path))
                                .is_some_and(|k| labels.dynamic_for_refs.contains(&k));
                            let aria_labeled =
                                ir_attr_guarantees_name(&attrs, dynamic, "aria-label").0
                                    || ir_attr_guarantees_name(&attrs, dynamic, "aria-labelledby")
                                        .0
                                    || ir_attr_guarantees_name(&attrs, dynamic, "title").0;
                            if !(in_label || id_matched || ref_matched || aria_labeled) {
                                self.emit(
                                    "A11Y_CONTROL_LABEL",
                                    &["1.3.1", "3.3.2", "4.1.2"],
                                    format!("<{tag}> form control has no associated <label>, aria-label, or aria-labelledby"),
                                    "Insert a <label for=\"...\"> element, wrap the control in <label>, or add aria-label=\"...\".",
                                    *span,
                                    actor,
                                    branch,
                                );
                            }
                        }
                    }

                    // Rule 4: A11Y_INTERACTIVE_NAME
                    if matches!(tag.as_str(), "button" | "a") {
                        let (has_name, name_text, is_dyn) =
                            ir_accessible_name(&attrs, dynamic, children);
                        if !has_name {
                            self.emit(
                                "A11Y_INTERACTIVE_NAME",
                                &["2.4.4", "4.1.2"],
                                format!("<{tag}> has no accessible name (empty text and no aria-label/aria-labelledby)"),
                                format!("Add visible text content or aria-label=\"...\" on <{tag}>."),
                                *span,
                                actor,
                                branch,
                            );
                        } else if tag == "a" {
                            self.review.link_labels.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "a".into(),
                                text: name_text,
                                dynamic: is_dyn,
                                wcag_sc: vec!["2.4.4".into()],
                            });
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
                        let (_, text, is_dyn) = ir_accessible_name(&attrs, dynamic, children);
                        self.review.headings.push(HumanReviewHeading {
                            actor: actor.to_owned(),
                            branch: branch.to_owned(),
                            level,
                            text,
                            dynamic: is_dyn,
                        });
                    }

                    // Rule 7: A11Y_CLICKABLE_NON_INTERACTIVE (P1-02: require semantics +
                    // reachable keyboard focus + role-appropriate keyboard activation, or
                    // genuine managed composite focus & keyboard handling).
                    if events.contains_key("click")
                        && !wodget_dom_vocab::is_interactive_html_tag(tag)
                    {
                        let role = attrs.get("role").copied();
                        let reachable_focus = ir_has_reachable_focus(&attrs, dynamic);
                        let key_stats =
                            ir_element_key_handler_stats(events, &actor_ir.actions, functions);
                        if let Some(reason) = evaluate_clickable_non_interactive(
                            tag,
                            role,
                            reachable_focus,
                            key_stats,
                            composite_ancestors,
                        ) {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                reason,
                                format!("Convert <{tag}> to native <button type=\"button\"> or <a>, or provide reachable keyboard focus and role-appropriate Enter/Space/Arrow keyboard activation."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    // Collect Tier 3 human-review error/status copy & composite widgets.
                    self.record_review_signals_ir(tag, &attrs, dynamic, children, actor, branch);

                    let next_in_label = in_label
                        || (tag == "label" && ir_label_guarantees_name(&attrs, dynamic, children));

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
                    ) {
                        next_ancestors.push(anc);
                    }

                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        scope_path,
                        labels,
                        controllers,
                        &next_ancestors,
                        next_in_label,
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
                        let yes_labels =
                            labels.union_with(&collect_ir_label_targets(yes, scope_path));
                        let no_labels =
                            labels.union_with(&collect_ir_label_targets(no, scope_path));
                        let yes_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                            yes,
                            scope_path,
                            &actor_ir.actions,
                            functions,
                        ));
                        let no_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                            no,
                            scope_path,
                            &actor_ir.actions,
                            functions,
                        ));
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ir_nodes(
                            yes,
                            actor_ir,
                            functions,
                            &yes_branch,
                            scope_path,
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
                ir::Node::Each { children, .. } => {
                    let each_labels =
                        labels.union_with(&collect_ir_label_targets(children, scope_path));
                    let each_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                        children,
                        scope_path,
                        &actor_ir.actions,
                        functions,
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
                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        scope_path,
                        labels,
                        controllers,
                        composite_ancestors,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::Scope {
                    instance,
                    reference_aliases,
                    children,
                    ..
                } => {
                    let mut child_scope = scope_path.to_vec();
                    child_scope.push(instance.0);
                    let mut scope_labels = collect_ir_label_targets(children, &child_scope);
                    scope_labels
                        .static_for_ids
                        .extend(labels.static_for_ids.iter().cloned());
                    // Translate parent `<label for={child_exported_ref}>` into child scope via alias.
                    for alias in reference_aliases {
                        if let (Some(cons_k), Some(exp_k)) = (
                            expr_ref_key_ir(&alias.consumer, scope_path),
                            expr_ref_key_ir(&alias.exported, &child_scope),
                        ) && labels.dynamic_for_refs.contains(&cons_k)
                        {
                            scope_labels.dynamic_for_refs.insert(exp_k);
                        }
                    }
                    let mut scope_ctrls = collect_ir_composite_controllers(
                        children,
                        &child_scope,
                        &actor_ir.actions,
                        functions,
                    );
                    scope_ctrls
                        .static_control_ids
                        .extend(controllers.static_control_ids.iter().cloned());
                    for alias in reference_aliases {
                        if let (Some(cons_k), Some(exp_k)) = (
                            expr_ref_key_ir(&alias.consumer, scope_path),
                            expr_ref_key_ir(&alias.exported, &child_scope),
                        ) && controllers.dynamic_control_refs.contains(&cons_k)
                        {
                            scope_ctrls.dynamic_control_refs.insert(exp_k);
                        }
                    }
                    self.walk_ir_nodes(
                        children,
                        actor_ir,
                        functions,
                        branch,
                        &child_scope,
                        &scope_labels,
                        &scope_ctrls,
                        composite_ancestors,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::Slot { fallback, .. } => {
                    let fb_labels =
                        labels.union_with(&collect_ir_label_targets(fallback, scope_path));
                    let fb_ctrls = controllers.union_with(&collect_ir_composite_controllers(
                        fallback,
                        scope_path,
                        &actor_ir.actions,
                        functions,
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
        branch: &str,
        labels: &LabelTargets,
        controllers: &CompositeControllers,
        composite_ancestors: &[CompositeAncestor],
        in_label: bool,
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
                            branch,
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
                    let mut has_click = false;
                    let mut key_events: Vec<(&str, &[ast::Expr])> = Vec::new();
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
                                    has_click = true;
                                }
                                if event == "keydown" || event == "textkeydown" {
                                    key_events.push((action.as_str(), arguments.as_slice()));
                                }
                            }
                            ast::Attribute::Bind { .. } | ast::Attribute::Types { .. } => {}
                        }
                    }

                    if tag == "main" || attrs.get("role").copied() == Some("main") {
                        *has_main = true;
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
                        let dynamic_alt = dyn_attrs.contains_key("alt");
                        let decorative = is_decorative_static(&attrs);
                        if static_alt.is_none() && !dynamic_alt {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> is missing an `alt` attribute",
                                "Add descriptive alt=\"...\" text, or mark decorative images with alt=\"\" and aria-hidden=\"true\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if static_alt == Some("") && !decorative {
                            self.emit(
                                "A11Y_IMG_ALT",
                                &["1.1.1"],
                                "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                                "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative {
                            self.review.alt_texts.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "img".into(),
                                text: static_alt.unwrap_or("{dynamic}").to_owned(),
                                dynamic: dynamic_alt,
                                wcag_sc: vec!["1.1.1".into()],
                            });
                        }
                    }

                    if tag == "svg" {
                        let decorative = is_decorative_static(&attrs);
                        let (lbl_ok, lbl_text, lbl_dyn) =
                            ast_svg_label(&attrs, &dyn_attrs, children);
                        if !decorative && !lbl_ok {
                            self.emit(
                                "A11Y_SVG_LABEL",
                                &["1.1.1"],
                                "<svg> must declare aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative && lbl_ok {
                            self.review.alt_texts.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "svg".into(),
                                text: lbl_text,
                                dynamic: lbl_dyn,
                                wcag_sc: vec!["1.1.1".into()],
                            });
                        }
                    }

                    if wodget_dom_vocab::is_form_control_tag(tag) {
                        let input_type = attrs.get("type").copied().unwrap_or("text");
                        let exempt = tag == "input"
                            && matches!(input_type, "hidden" | "submit" | "button" | "reset");
                        if !exempt {
                            let id_matched = attrs
                                .get("id")
                                .is_some_and(|id| labels.static_for_ids.contains(*id));
                            let ref_matched = dyn_attrs
                                .get("ref")
                                .and_then(|e| expr_ref_key_ast(e))
                                .is_some_and(|k| labels.dynamic_for_refs.contains(&k));
                            let aria_labeled =
                                ast_attr_guarantees_name(&attrs, &dyn_attrs, "aria-label").0
                                    || ast_attr_guarantees_name(
                                        &attrs,
                                        &dyn_attrs,
                                        "aria-labelledby",
                                    )
                                    .0
                                    || ast_attr_guarantees_name(&attrs, &dyn_attrs, "title").0;
                            if !(in_label || id_matched || ref_matched || aria_labeled) {
                                self.emit(
                                    "A11Y_CONTROL_LABEL",
                                    &["1.3.1", "3.3.2", "4.1.2"],
                                    format!("<{tag}> form control has no associated <label>, aria-label, or aria-labelledby"),
                                    "Insert a <label for=\"...\"> element, wrap the control in <label>, or add aria-label=\"...\".",
                                    *span,
                                    actor,
                                    branch,
                                );
                            }
                        }
                    }

                    if matches!(tag.as_str(), "button" | "a") {
                        let (has_name, name_text, is_dyn) =
                            ast_accessible_name(&attrs, &dyn_attrs, children);
                        if !has_name {
                            self.emit(
                                "A11Y_INTERACTIVE_NAME",
                                &["2.4.4", "4.1.2"],
                                format!("<{tag}> has no accessible name (empty text and no aria-label/aria-labelledby)"),
                                format!("Add visible text content or aria-label=\"...\" on <{tag}>."),
                                *span,
                                actor,
                                branch,
                            );
                        } else if tag == "a" {
                            self.review.link_labels.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "a".into(),
                                text: name_text,
                                dynamic: is_dyn,
                                wcag_sc: vec!["2.4.4".into()],
                            });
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
                        let (_, text, is_dyn) = ast_accessible_name(&attrs, &dyn_attrs, children);
                        self.review.headings.push(HumanReviewHeading {
                            actor: actor.to_owned(),
                            branch: branch.to_owned(),
                            level,
                            text,
                            dynamic: is_dyn,
                        });
                    }

                    if has_click && !wodget_dom_vocab::is_interactive_html_tag(tag) {
                        let role = attrs.get("role").copied();
                        let reachable_focus = ast_has_reachable_focus(&attrs, &dyn_attrs);
                        let key_stats =
                            ast_element_key_handler_stats(&key_events, actions, functions);
                        if let Some(reason) = evaluate_clickable_non_interactive(
                            tag,
                            role,
                            reachable_focus,
                            key_stats,
                            composite_ancestors,
                        ) {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                reason,
                                format!("Convert <{tag}> to native <button type=\"button\"> or <a>, or provide reachable keyboard focus and role-appropriate Enter/Space/Arrow keyboard activation."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    let next_in_label = in_label
                        || (tag == "label"
                            && ast_label_guarantees_name(&attrs, &dyn_attrs, children));

                    let mut next_ancestors = composite_ancestors.to_vec();
                    if let Some(anc) = ast_composite_ancestor(
                        tag,
                        &attrs,
                        &dyn_attrs,
                        &key_events,
                        actions,
                        functions,
                        controllers,
                    ) {
                        next_ancestors.push(anc);
                    }

                    self.walk_ast_nodes(
                        children,
                        actor,
                        actions,
                        functions,
                        branch,
                        labels,
                        controllers,
                        &next_ancestors,
                        next_in_label,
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
                            branch,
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
                            branch,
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
                        let yes_labels = labels.union_with(&collect_ast_label_targets(yes));
                        let no_labels = labels.union_with(&collect_ast_label_targets(no));
                        let yes_ctrls = controllers.union_with(&collect_ast_composite_controllers(
                            yes, actions, functions,
                        ));
                        let no_ctrls = controllers
                            .union_with(&collect_ast_composite_controllers(no, actions, functions));
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ast_nodes(
                            yes,
                            actor,
                            actions,
                            functions,
                            &yes_branch,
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
                            &no_branch,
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
                ast::Node::Each { children, .. } => {
                    let each_labels = labels.union_with(&collect_ast_label_targets(children));
                    let each_ctrls = controllers.union_with(&collect_ast_composite_controllers(
                        children, actions, functions,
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
                        &loop_branch,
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
                        branch,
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

    fn check_page_metadata(&mut self, program: &ast::Program, locale: &str, has_main: bool) {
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
        if locale.trim().is_empty() {
            self.emit(
                "A11Y_PAGE_METADATA",
                &["2.4.1", "2.4.2", "3.1.1"],
                "document language (<html lang>) is empty",
                "Set a valid BCP-47 locale (e.g. \"en-US\") in the application policy.",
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

    fn check_token_contrast(&mut self, program: &ast::Program) {
        let has_custom_props = !program.tokens.is_empty()
            || program.styles.iter().any(|style| {
                style.keyframes.is_none()
                    && style.parameter.is_none()
                    && style
                        .properties
                        .iter()
                        .any(|(k, v)| k.starts_with("--") || tokens::has_var_reference(v))
            });
        if !has_custom_props {
            return;
        }

        let has_dark_tokens = program.tokens.iter().any(|b| !b.dark.is_empty());
        let mut light_token_spans: BTreeMap<String, Span> = BTreeMap::new();
        for block in &program.tokens {
            for tok in &block.light {
                light_token_spans.insert(tok.name.clone(), tok.span);
            }
        }
        let style_meta: Vec<StyleContrastMeta> = program
            .styles
            .iter()
            .map(classify_style_contrast_meta)
            .collect();
        let has_dark_styles = style_meta.iter().any(|m| {
            matches!(
                m.scheme_filter,
                SchemeFilter::DarkOnly | SchemeFilter::LightOnly
            )
        });

        let mut scope_names: BTreeMap<String, String> = BTreeMap::new();
        for comp in &program.components {
            scope_names.insert(
                crate::backends::web::styles::scoped::scope_token("component", &comp.name),
                format!("component:{}", comp.name),
            );
        }
        for actor in &program.actors {
            scope_names.insert(
                crate::backends::web::styles::scoped::scope_token("actor", &actor.name),
                format!("actor:{}", actor.name),
            );
        }

        let mut schemes = vec![ColorScheme::Light];
        if has_dark_tokens || has_dark_styles {
            schemes.push(ColorScheme::Dark);
        }

        // Semantic token pairs in each color scheme (`--text` on `--bg`/`--surface`,
        // `--border` on `--bg`/`--surface`, `--accent` on `--bg`).
        let semantic_pairs: &[(&str, &str, f64, &str)] = &[
            ("--text", "--bg", 4.5, "normal text (1.4.3)"),
            ("--text", "--surface", 4.5, "normal text (1.4.3)"),
            ("--text-muted", "--bg", 4.5, "normal text (1.4.3)"),
            ("--text-muted", "--surface", 4.5, "normal text (1.4.3)"),
            ("--muted", "--bg", 4.5, "normal text (1.4.3)"),
            ("--muted", "--surface", 4.5, "normal text (1.4.3)"),
            ("--border", "--bg", 3.0, "UI border (1.4.11)"),
            ("--border", "--surface", 3.0, "UI border (1.4.11)"),
            ("--accent", "--bg", 3.0, "UI accent (1.4.11)"),
            ("--accent-text", "--accent", 4.5, "accent text (1.4.3)"),
        ];

        let mut seen_unresolved: BTreeSet<(String, String, String, String)> = BTreeSet::new();
        let mut record_unresolved = |review: &mut Tier3HumanReviewChecklist,
                                     unresolved_count: &mut usize,
                                     scheme_name: &str,
                                     subject: String,
                                     foreground: String,
                                     background: String,
                                     reason: String,
                                     wcag_sc: Vec<String>| {
            let key = (
                scheme_name.to_owned(),
                subject.clone(),
                foreground.clone(),
                background.clone(),
            );
            if seen_unresolved.insert(key) {
                *unresolved_count += 1;
                review.unresolved_contrast.push(UnresolvedContrastReview {
                    scheme: scheme_name.to_owned(),
                    subject,
                    foreground,
                    background,
                    reason,
                    wcag_sc,
                });
            }
        };

        for scheme in schemes {
            let scheme_name = scheme.as_str();

            // Layer 0: Unconditional `:root` / `html` / `body` custom-property
            // environment for this color scheme (tokens overlaid with global
            // unconditional root style declarations in cascade order).
            let mut root_raw: BTreeMap<String, (String, Span)> = BTreeMap::new();
            for block in &program.tokens {
                for tok in &block.light {
                    root_raw.insert(tok.name.clone(), (tok.value.clone(), tok.span));
                }
            }
            if scheme == ColorScheme::Dark {
                for block in &program.tokens {
                    for tok in &block.dark {
                        root_raw.insert(tok.name.clone(), (tok.value.clone(), tok.span));
                    }
                }
            }
            let mut root_cond_overrides: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (style, meta) in program.styles.iter().zip(&style_meta) {
                if style.keyframes.is_some()
                    || style.parameter.is_some()
                    || !meta.active_in(scheme)
                    || meta.scope_key != ContrastScopeKey::Global
                    || !meta.is_pure_root
                {
                    continue;
                }
                for (idx, (k, v)) in style.properties.iter().enumerate() {
                    if !k.starts_with("--") {
                        continue;
                    }
                    let span = style.property_spans.get(idx).copied().unwrap_or(style.span);
                    if meta.is_conditional {
                        root_cond_overrides
                            .entry(k.clone())
                            .or_default()
                            .push(v.clone());
                    } else {
                        root_raw.insert(k.clone(), (v.clone(), span));
                    }
                }
            }

            // Compute Layer 0 (`:root`) effective color values respecting CSS
            // computed-value semantics (aliases on `:root` evaluate strictly
            // against `:root`, never against descendant local overrides).
            let mut root_computed: BTreeMap<String, ResolvedColor> = BTreeMap::new();
            let mut root_static_colors: BTreeMap<String, RgbColor> = BTreeMap::new();
            let root_names: BTreeSet<String> = root_raw
                .keys()
                .chain(root_cond_overrides.keys())
                .cloned()
                .collect();
            for name in &root_names {
                let mut active = BTreeSet::new();
                let res = resolve_root_var(name, &root_raw, &root_cond_overrides, 0, &mut active);
                if let ResolvedColor::Static(rgb) = res {
                    root_static_colors.insert(name.clone(), rgb);
                }
                root_computed.insert(name.clone(), res);
            }

            // 1. Semantic token pairs on Layer 0 (`:root`).
            if !program.tokens.is_empty() {
                for &(fg_name, bg_name, min_ratio, kind) in semantic_pairs {
                    let fg_present = root_computed.contains_key(fg_name);
                    let bg_present = root_computed.contains_key(bg_name);
                    if !(fg_present && bg_present) {
                        continue;
                    }
                    let fg_res = &root_computed[fg_name];
                    let bg_res = &root_computed[bg_name];
                    match (fg_res, bg_res) {
                        (ResolvedColor::Static(fg), ResolvedColor::Static(bg)) => {
                            let ratio = tokens::contrast_ratio(*fg, *bg);
                            if ratio + 1e-9 < min_ratio {
                                let span = root_raw
                                    .get(fg_name)
                                    .map(|(_, s)| *s)
                                    .or_else(|| light_token_spans.get(fg_name).copied())
                                    .unwrap_or(program.span);
                                let hint = suggest_contrast_fix(
                                    fg_name,
                                    *bg,
                                    min_ratio,
                                    &root_static_colors,
                                );
                                self.emit(
                                    "A11Y_TOKEN_CONTRAST",
                                    &["1.4.3", "1.4.11"],
                                    format!(
                                        "{scheme_name} theme token `{fg_name}` ({}) on `{bg_name}` ({}) has contrast {ratio:.2}:1, below {min_ratio:.1}:1 for {kind}",
                                        tokens::format_hex(*fg),
                                        tokens::format_hex(*bg),
                                    ),
                                    hint,
                                    span,
                                    "tokens",
                                    scheme_name,
                                );
                            }
                        }
                        _ => {
                            let fg_raw_s = root_raw
                                .get(fg_name)
                                .map(|(v, _)| v.as_str())
                                .unwrap_or("(conditional)");
                            let bg_raw_s = root_raw
                                .get(bg_name)
                                .map(|(v, _)| v.as_str())
                                .unwrap_or("(conditional)");
                            let reason = match (fg_res, bg_res) {
                                (ResolvedColor::Ambiguous(r), _)
                                | (_, ResolvedColor::Ambiguous(r))
                                | (ResolvedColor::Unresolved(r), _)
                                | (_, ResolvedColor::Unresolved(r)) => r.clone(),
                                _ => format!(
                                    "static color could not be resolved for `{fg_name}` / `{bg_name}` in {scheme_name} theme"
                                ),
                            };
                            record_unresolved(
                                &mut self.review,
                                &mut self.unresolved_contrast_count,
                                scheme_name,
                                format!("tokens {fg_name} on {bg_name}"),
                                format!("{fg_name}: {fg_raw_s}"),
                                format!("{bg_name}: {bg_raw_s}"),
                                reason,
                                vec!["1.4.3".into(), "1.4.11".into()],
                            );
                        }
                    }
                }
            }

            // 2. Per-rule contrast evaluation incorporating same-rule, same-selector,
            //    global root, scoped, dark/light, conditional, and alias/fallback
            //    custom-property overrides while preserving CSS computed-value
            //    inheritance semantics and scope isolation across components/actors.
            for (rule_idx, (style, meta)) in program.styles.iter().zip(&style_meta).enumerate() {
                if style.keyframes.is_some()
                    || style.parameter.is_some()
                    || matches!(style.scope, Some(ast::StyleScope::Containment { .. }))
                    || !meta.active_in(scheme)
                {
                    continue;
                }

                let find_last_prop = |names: &[&str]| -> Option<(&str, Span)> {
                    style
                        .properties
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, (k, _))| names.contains(&k.as_str()))
                        .map(|(i, (_, v))| {
                            (
                                v.as_str(),
                                style.property_spans.get(i).copied().unwrap_or(style.span),
                            )
                        })
                };

                let bg_prop = find_last_prop(&["background-color", "background"]);
                let fg_prop = find_last_prop(&["color"]);
                let border_prop = find_last_prop(&["border-color", "border"]);

                let bg_uses_var = bg_prop.is_some_and(|(v, _)| tokens::has_var_reference(v));
                let fg_uses_var = fg_prop.is_some_and(|(v, _)| tokens::has_var_reference(v));
                let border_uses_var =
                    border_prop.is_some_and(|(v, _)| tokens::has_var_reference(v));

                if !(fg_prop.is_some() && bg_prop.is_some() && (fg_uses_var || bg_uses_var))
                    && !(border_prop.is_some()
                        && bg_prop.is_some()
                        && (border_uses_var || bg_uses_var))
                {
                    continue;
                }

                let rule_env = build_rule_contrast_env(
                    rule_idx,
                    program,
                    &style_meta,
                    scheme,
                    &root_computed,
                    &root_raw,
                );
                let scope_actor = describe_style_scope(style.scope.as_ref(), &scope_names);
                let branch_label = if meta.is_conditional {
                    format!("{scheme_name}/conditional")
                } else {
                    scheme_name.to_owned()
                };

                if let (Some((fg_raw, fg_span)), Some((bg_raw, _))) = (fg_prop, bg_prop)
                    && (fg_uses_var || bg_uses_var)
                {
                    let fg_res = rule_env.resolve_color_expr(fg_raw);
                    let bg_res = rule_env.resolve_background_expr(bg_raw);
                    match (fg_res, bg_res) {
                        (ResolvedColor::Static(fg_color), ResolvedColor::Static(bg_color)) => {
                            let large = is_large_text_rule(&style.properties);
                            let min_ratio = if large { 3.0 } else { 4.5 };
                            let ratio = tokens::contrast_ratio(fg_color, bg_color);
                            if ratio + 1e-9 < min_ratio {
                                let hint = suggest_contrast_fix(
                                    fg_raw,
                                    bg_color,
                                    min_ratio,
                                    &root_static_colors,
                                );
                                self.emit(
                                    "A11Y_TOKEN_CONTRAST",
                                    &["1.4.3", "1.4.11"],
                                    format!(
                                        "{scheme_name} theme selector `{}` text ({}) on background ({}) has contrast {ratio:.2}:1, below {min_ratio:.1}:1",
                                        style.selector,
                                        tokens::format_hex(fg_color),
                                        tokens::format_hex(bg_color),
                                    ),
                                    hint,
                                    fg_span,
                                    &scope_actor,
                                    &branch_label,
                                );
                            }
                        }
                        (fg_r, bg_r) => {
                            let reason = match (fg_r, bg_r) {
                                (ResolvedColor::Ambiguous(r), _)
                                | (_, ResolvedColor::Ambiguous(r))
                                | (ResolvedColor::Unresolved(r), _)
                                | (_, ResolvedColor::Unresolved(r)) => r,
                                _ => format!(
                                    "effective text/background contrast for `{}` could not be statically resolved in {scheme_name} theme",
                                    style.selector
                                ),
                            };
                            record_unresolved(
                                &mut self.review,
                                &mut self.unresolved_contrast_count,
                                scheme_name,
                                format!(
                                    "selector `{}` ({scope_actor}) text contrast",
                                    style.selector
                                ),
                                fg_raw.to_owned(),
                                bg_raw.to_owned(),
                                reason,
                                vec!["1.4.3".into()],
                            );
                        }
                    }
                }

                if let (Some((b_raw, b_span)), Some((bg_raw, _))) = (border_prop, bg_prop)
                    && (border_uses_var || bg_uses_var)
                {
                    let b_res = rule_env.resolve_border_expr(b_raw);
                    let bg_res = rule_env.resolve_background_expr(bg_raw);
                    match (b_res, bg_res) {
                        (ResolvedColor::Static(b_color), ResolvedColor::Static(bg_color)) => {
                            let ratio = tokens::contrast_ratio(b_color, bg_color);
                            if ratio + 1e-9 < 3.0 {
                                let hint =
                                    suggest_contrast_fix(b_raw, bg_color, 3.0, &root_static_colors);
                                self.emit(
                                    "A11Y_TOKEN_CONTRAST",
                                    &["1.4.3", "1.4.11"],
                                    format!(
                                        "{scheme_name} theme selector `{}` border ({}) on background ({}) has contrast {ratio:.2}:1, below 3.0:1 (1.4.11)",
                                        style.selector,
                                        tokens::format_hex(b_color),
                                        tokens::format_hex(bg_color),
                                    ),
                                    hint,
                                    b_span,
                                    &scope_actor,
                                    &branch_label,
                                );
                            }
                        }
                        (b_r, bg_r) => {
                            let reason = match (b_r, bg_r) {
                                (ResolvedColor::Ambiguous(r), _)
                                | (_, ResolvedColor::Ambiguous(r))
                                | (ResolvedColor::Unresolved(r), _)
                                | (_, ResolvedColor::Unresolved(r)) => r,
                                _ => format!(
                                    "effective border/background contrast for `{}` could not be statically resolved in {scheme_name} theme",
                                    style.selector
                                ),
                            };
                            record_unresolved(
                                &mut self.review,
                                &mut self.unresolved_contrast_count,
                                scheme_name,
                                format!(
                                    "selector `{}` ({scope_actor}) border contrast",
                                    style.selector
                                ),
                                b_raw.to_owned(),
                                bg_raw.to_owned(),
                                reason,
                                vec!["1.4.11".into()],
                            );
                        }
                    }
                }
            }
        }
    }

    fn record_review_signals_ir(
        &mut self,
        tag: &str,
        attrs: &BTreeMap<&str, &str>,
        dynamic: &BTreeMap<String, ir::Expr>,
        children: &[ir::Node],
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
            let (_, text, is_dyn) = ir_accessible_name(attrs, dynamic, children);
            self.review.error_copy.push(HumanReviewItem {
                actor: actor.to_owned(),
                branch: branch.to_owned(),
                tag: tag.to_owned(),
                text,
                dynamic: is_dyn,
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
        let rules = ALL_RULES
            .iter()
            .map(|spec| {
                let violations = counts.get(spec.code).copied().unwrap_or(0);
                let status = if violations > 0 {
                    "fail"
                } else if spec.code == "A11Y_TOKEN_CONTRAST" && self.unresolved_contrast_count > 0 {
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
            require_wcag_aa: self.require_wcag_aa,
            tier1_static: Tier1StaticReport {
                passed: violation_count == 0 && self.unresolved_contrast_count == 0,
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

fn ir_attr_guarantees_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    attr_name: &str,
) -> (bool, String, bool) {
    if let Some(&val) = attrs.get(attr_name)
        && !val.trim().is_empty()
    {
        return (true, val.trim().to_owned(), false);
    }
    if let Some(expr) = dynamic.get(attr_name) {
        let (ok, t, _) = ir_expr_guarantees_name(expr, 0);
        if ok {
            let label = if t.is_empty() {
                format!("{{dynamic {attr_name}}}")
            } else {
                t
            };
            return (true, label, true);
        }
    }
    (false, String::new(), false)
}

fn ast_attr_guarantees_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    attr_name: &str,
) -> (bool, String, bool) {
    if let Some(&val) = attrs.get(attr_name)
        && !val.trim().is_empty()
    {
        return (true, val.trim().to_owned(), false);
    }
    if let Some(expr) = dynamic.get(attr_name) {
        let (ok, t, _) = ast_expr_guarantees_name(expr, 0);
        if ok {
            let label = if t.is_empty() {
                format!("{{dynamic {attr_name}}}")
            } else {
                t
            };
            return (true, label, true);
        }
    }
    (false, String::new(), false)
}

fn ir_svg_label(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
) -> (bool, String, bool) {
    let aria_label = ir_attr_guarantees_name(attrs, dynamic, "aria-label");
    if aria_label.0 {
        return aria_label;
    }
    let labelledby = ir_attr_guarantees_name(attrs, dynamic, "aria-labelledby");
    if labelledby.0 {
        return (true, "{aria-labelledby}".into(), true);
    }
    for n in children {
        if let ir::Node::Element {
            tag,
            children: title_children,
            ..
        } = n
            && tag == "title"
        {
            let res = ir_nodes_guarantee_name(title_children, 0);
            if res.0 {
                return res;
            }
        }
    }
    (false, String::new(), false)
}

fn ast_svg_label(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
) -> (bool, String, bool) {
    let aria_label = ast_attr_guarantees_name(attrs, dynamic, "aria-label");
    if aria_label.0 {
        return aria_label;
    }
    let labelledby = ast_attr_guarantees_name(attrs, dynamic, "aria-labelledby");
    if labelledby.0 {
        return (true, "{aria-labelledby}".into(), true);
    }
    for n in children {
        if let ast::Node::Element {
            tag,
            children: title_children,
            ..
        } = n
            && tag == "title"
        {
            let res = ast_nodes_guarantee_name(title_children, 0);
            if res.0 {
                return res;
            }
        }
    }
    (false, String::new(), false)
}

fn ir_expr_guarantees_name(expr: &ir::Expr, depth: usize) -> (bool, String, bool) {
    if depth > 32 {
        return (true, "{dynamic}".into(), true);
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Text(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty(), trimmed.to_owned(), false)
        }
        ir::ExprKind::Literal(Value::Number(n)) => (true, n.to_string(), false),
        ir::ExprKind::Literal(Value::Bool(b)) => (true, b.to_string(), false),
        ir::ExprKind::Literal(Value::List(items)) => (
            !items.is_empty(),
            if items.is_empty() {
                String::new()
            } else {
                "{list}".into()
            },
            false,
        ),
        ir::ExprKind::Literal(Value::Null) => (false, String::new(), false),
        ir::ExprKind::List(items) => {
            let ok = items
                .iter()
                .any(|item| ir_expr_guarantees_name(item, depth + 1).0);
            (ok, if ok { "{list}".into() } else { String::new() }, true)
        }
        ir::ExprKind::Let { body, .. } => ir_expr_guarantees_name(body, depth + 1),
        ir::ExprKind::If(_, yes, no) => {
            let (y_ok, y_text, _) = ir_expr_guarantees_name(yes, depth + 1);
            let (n_ok, n_text, _) = ir_expr_guarantees_name(no, depth + 1);
            let label = match (y_text.is_empty(), n_text.is_empty()) {
                (false, false) => format!("{y_text} | {n_text}"),
                (false, true) => y_text,
                (true, false) => n_text,
                (true, true) => "{dynamic}".into(),
            };
            (y_ok && n_ok, label, true)
        }
        ir::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return (false, String::new(), true);
            }
            let mut all_ok = true;
            let mut sample = String::new();
            for arm in arms {
                let (ok, t, _) = ir_expr_guarantees_name(&arm.body, depth + 1);
                if !ok {
                    all_ok = false;
                }
                if sample.is_empty() && !t.is_empty() {
                    sample = t;
                }
            }
            if sample.is_empty() {
                sample = "{dynamic}".into();
            }
            (all_ok, sample, true)
        }
        _ => (true, "{dynamic}".into(), true),
    }
}

fn ir_nodes_guarantee_name(nodes: &[ir::Node], depth: usize) -> (bool, String, bool) {
    if depth > 64 {
        return (false, String::new(), false);
    }
    let mut guaranteed = false;
    let mut parts: Vec<String> = Vec::new();
    let mut has_dynamic = false;
    for node in nodes {
        match node {
            ir::Node::Text { value } => {
                let (ok, t, dyn_flag) = ir_expr_guarantees_name(value, 0);
                if ok {
                    guaranteed = true;
                }
                if !t.is_empty() {
                    parts.push(t);
                }
                if dyn_flag {
                    has_dynamic = true;
                }
            }
            ir::Node::Element {
                tag,
                attributes,
                dynamic,
                children,
                ..
            } => {
                if attributes.get("aria-hidden").map(String::as_str) == Some("true") {
                    continue;
                }
                if tag == "img" {
                    if let Some(alt) = attributes.get("alt")
                        && !alt.trim().is_empty()
                    {
                        guaranteed = true;
                        parts.push(alt.trim().to_owned());
                    } else if let Some(expr) = dynamic.get("alt") {
                        let (ok, t, _) = ir_expr_guarantees_name(expr, 0);
                        if ok {
                            guaranteed = true;
                        }
                        if !t.is_empty() {
                            parts.push(t);
                        }
                        has_dynamic = true;
                    }
                } else if let Some(lbl) = attributes.get("aria-label")
                    && !lbl.trim().is_empty()
                {
                    guaranteed = true;
                    parts.push(lbl.trim().to_owned());
                } else if let Some(expr) = dynamic.get("aria-label") {
                    let (ok, t, _) = ir_expr_guarantees_name(expr, 0);
                    if ok {
                        guaranteed = true;
                    }
                    if !t.is_empty() {
                        parts.push(t);
                    }
                    has_dynamic = true;
                }
                let (c_ok, c_text, c_dyn) = ir_nodes_guarantee_name(children, depth + 1);
                if c_ok {
                    guaranteed = true;
                }
                if !c_text.is_empty() {
                    parts.push(c_text);
                }
                if c_dyn {
                    has_dynamic = true;
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    let (y_ok, y_text, y_dyn) = ir_nodes_guarantee_name(yes, depth + 1);
                    if y_ok {
                        guaranteed = true;
                    }
                    if !y_text.is_empty() {
                        parts.push(y_text);
                    }
                    if y_dyn {
                        has_dynamic = true;
                    }
                }
                Some(false) => {
                    let (n_ok, n_text, n_dyn) = ir_nodes_guarantee_name(no, depth + 1);
                    if n_ok {
                        guaranteed = true;
                    }
                    if !n_text.is_empty() {
                        parts.push(n_text);
                    }
                    if n_dyn {
                        has_dynamic = true;
                    }
                }
                None => {
                    let (y_ok, y_text, y_dyn) = ir_nodes_guarantee_name(yes, depth + 1);
                    let (n_ok, n_text, n_dyn) = ir_nodes_guarantee_name(no, depth + 1);
                    // Conditional content guarantees an accessible name ONLY when EVERY
                    // reachable branch provides one.
                    if y_ok && n_ok {
                        guaranteed = true;
                    }
                    if !y_text.is_empty() {
                        parts.push(y_text);
                    } else if !n_text.is_empty() {
                        parts.push(n_text);
                    }
                    if y_dyn || n_dyn {
                        has_dynamic = true;
                    }
                }
            },
            ir::Node::Each { .. } => {
                // An `#each` loop may render zero items, so it cannot alone guarantee
                // an accessible name.
            }
            ir::Node::Scope { children, .. } | ir::Node::Fragment { children, .. } => {
                let (c_ok, c_text, c_dyn) = ir_nodes_guarantee_name(children, depth + 1);
                if c_ok {
                    guaranteed = true;
                }
                if !c_text.is_empty() {
                    parts.push(c_text);
                }
                if c_dyn {
                    has_dynamic = true;
                }
            }
            ir::Node::Slot { fallback, .. } => {
                let (f_ok, f_text, _) = ir_nodes_guarantee_name(fallback, depth + 1);
                if f_ok {
                    guaranteed = true;
                }
                if !f_text.is_empty() {
                    parts.push(f_text);
                }
                has_dynamic = true;
            }
            ir::Node::Host { .. } => {
                guaranteed = true;
                has_dynamic = true;
            }
        }
    }
    let mut text = parts.join(" ");
    if text.is_empty() && guaranteed {
        text = "{dynamic}".into();
    }
    (guaranteed, text, has_dynamic)
}

fn ir_accessible_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
) -> (bool, String, bool) {
    let aria_label = ir_attr_guarantees_name(attrs, dynamic, "aria-label");
    if aria_label.0 {
        return aria_label;
    }
    let labelledby = ir_attr_guarantees_name(attrs, dynamic, "aria-labelledby");
    if labelledby.0 {
        return (true, "{aria-labelledby}".into(), true);
    }
    let title = ir_attr_guarantees_name(attrs, dynamic, "title");
    if title.0 {
        return title;
    }
    ir_nodes_guarantee_name(children, 0)
}

fn ast_expr_guarantees_name(expr: &ast::Expr, depth: usize) -> (bool, String, bool) {
    if depth > 32 {
        return (true, "{dynamic}".into(), true);
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Text(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty(), trimmed.to_owned(), false)
        }
        ast::ExprKind::Literal(Value::Number(n)) => (true, n.to_string(), false),
        ast::ExprKind::Literal(Value::Bool(b)) => (true, b.to_string(), false),
        ast::ExprKind::Literal(Value::List(items)) => (
            !items.is_empty(),
            if items.is_empty() {
                String::new()
            } else {
                "{list}".into()
            },
            false,
        ),
        ast::ExprKind::Literal(Value::Null) => (false, String::new(), false),
        ast::ExprKind::List(items) => {
            let ok = items
                .iter()
                .any(|item| ast_expr_guarantees_name(item, depth + 1).0);
            (ok, if ok { "{list}".into() } else { String::new() }, true)
        }
        ast::ExprKind::If(_, yes, no) => {
            let (y_ok, y_text, _) = ast_expr_guarantees_name(yes, depth + 1);
            let (n_ok, n_text, _) = ast_expr_guarantees_name(no, depth + 1);
            let label = match (y_text.is_empty(), n_text.is_empty()) {
                (false, false) => format!("{y_text} | {n_text}"),
                (false, true) => y_text,
                (true, false) => n_text,
                (true, true) => "{dynamic}".into(),
            };
            (y_ok && n_ok, label, true)
        }
        ast::ExprKind::Match { arms, .. } => {
            if arms.is_empty() {
                return (false, String::new(), true);
            }
            let mut all_ok = true;
            let mut sample = String::new();
            for arm in arms {
                let (ok, t, _) = ast_expr_guarantees_name(&arm.body, depth + 1);
                if !ok {
                    all_ok = false;
                }
                if sample.is_empty() && !t.is_empty() {
                    sample = t;
                }
            }
            if sample.is_empty() {
                sample = "{dynamic}".into();
            }
            (all_ok, sample, true)
        }
        _ => (true, "{dynamic}".into(), true),
    }
}

fn ast_nodes_guarantee_name(nodes: &[ast::Node], depth: usize) -> (bool, String, bool) {
    if depth > 64 {
        return (false, String::new(), false);
    }
    let mut guaranteed = false;
    let mut parts: Vec<String> = Vec::new();
    let mut has_dynamic = false;
    for node in nodes {
        match node {
            ast::Node::Text { value } => {
                let (ok, t, dyn_flag) = ast_expr_guarantees_name(value, 0);
                if ok {
                    guaranteed = true;
                }
                if !t.is_empty() {
                    parts.push(t);
                }
                if dyn_flag {
                    has_dynamic = true;
                }
            }
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" {
                    let (f_ok, f_text, _) = ast_nodes_guarantee_name(children, depth + 1);
                    if f_ok {
                        guaranteed = true;
                    }
                    if !f_text.is_empty() {
                        parts.push(f_text);
                    }
                    has_dynamic = true;
                    continue;
                }
                let hidden = attributes.iter().any(|a| {
                    matches!(a, ast::Attribute::Static { name, value, .. } if name == "aria-hidden" && value == "true")
                });
                if hidden {
                    continue;
                }
                for a in attributes {
                    match a {
                        ast::Attribute::Static { name, value, .. }
                            if (tag == "img" && name == "alt" || name == "aria-label")
                                && !value.trim().is_empty() =>
                        {
                            guaranteed = true;
                            parts.push(value.trim().to_owned());
                        }
                        ast::Attribute::Dynamic { name, value, .. }
                            if (tag == "img" && name == "alt") || name == "aria-label" =>
                        {
                            let (ok, t, _) = ast_expr_guarantees_name(value, 0);
                            if ok {
                                guaranteed = true;
                            }
                            if !t.is_empty() {
                                parts.push(t);
                            }
                            has_dynamic = true;
                        }
                        _ => {}
                    }
                }
                let (c_ok, c_text, c_dyn) = ast_nodes_guarantee_name(children, depth + 1);
                if c_ok {
                    guaranteed = true;
                }
                if !c_text.is_empty() {
                    parts.push(c_text);
                }
                if c_dyn {
                    has_dynamic = true;
                }
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    let (y_ok, y_text, y_dyn) = ast_nodes_guarantee_name(yes, depth + 1);
                    if y_ok {
                        guaranteed = true;
                    }
                    if !y_text.is_empty() {
                        parts.push(y_text);
                    }
                    if y_dyn {
                        has_dynamic = true;
                    }
                }
                Some(false) => {
                    let (n_ok, n_text, n_dyn) = ast_nodes_guarantee_name(no, depth + 1);
                    if n_ok {
                        guaranteed = true;
                    }
                    if !n_text.is_empty() {
                        parts.push(n_text);
                    }
                    if n_dyn {
                        has_dynamic = true;
                    }
                }
                None => {
                    let (y_ok, y_text, y_dyn) = ast_nodes_guarantee_name(yes, depth + 1);
                    let (n_ok, n_text, n_dyn) = ast_nodes_guarantee_name(no, depth + 1);
                    if y_ok && n_ok {
                        guaranteed = true;
                    }
                    if !y_text.is_empty() {
                        parts.push(y_text);
                    } else if !n_text.is_empty() {
                        parts.push(n_text);
                    }
                    if y_dyn || n_dyn {
                        has_dynamic = true;
                    }
                }
            },
            ast::Node::Each { .. } => {
                // Loop may execute zero times.
            }
            ast::Node::Outlet { children, .. } => {
                let (c_ok, c_text, c_dyn) = ast_nodes_guarantee_name(children, depth + 1);
                if c_ok {
                    guaranteed = true;
                }
                if !c_text.is_empty() {
                    parts.push(c_text);
                }
                if c_dyn {
                    has_dynamic = true;
                }
            }
        }
    }
    let mut text = parts.join(" ");
    if text.is_empty() && guaranteed {
        text = "{dynamic}".into();
    }
    (guaranteed, text, has_dynamic)
}

fn ast_accessible_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
) -> (bool, String, bool) {
    let aria_label = ast_attr_guarantees_name(attrs, dynamic, "aria-label");
    if aria_label.0 {
        return aria_label;
    }
    let labelledby = ast_attr_guarantees_name(attrs, dynamic, "aria-labelledby");
    if labelledby.0 {
        return (true, "{aria-labelledby}".into(), true);
    }
    let title = ast_attr_guarantees_name(attrs, dynamic, "title");
    if title.0 {
        return title;
    }
    ast_nodes_guarantee_name(children, 0)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorScheme {
    Light,
    Dark,
}

impl ColorScheme {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SchemeFilter {
    Both,
    LightOnly,
    DarkOnly,
    Impossible,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ContrastScopeKey {
    Global,
    Token(String),
    ActorIsolated {
        slots: Vec<String>,
        compartment: Option<String>,
        token: Option<String>,
    },
}

struct StyleContrastMeta {
    scheme_filter: SchemeFilter,
    is_conditional: bool,
    is_pure_root: bool,
    norm_selector: String,
    scope_key: ContrastScopeKey,
    cond_signature: (Vec<String>, Vec<String>),
}

impl StyleContrastMeta {
    fn active_in(&self, scheme: ColorScheme) -> bool {
        matches!(
            (self.scheme_filter, scheme),
            (SchemeFilter::Both, _)
                | (SchemeFilter::LightOnly, ColorScheme::Light)
                | (SchemeFilter::DarkOnly, ColorScheme::Dark)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ResolvedColor {
    Static(RgbColor),
    Ambiguous(String),
    Unresolved(String),
}

fn normalize_selector_key(selector: &str) -> String {
    selector.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_pure_root_selector(selector: &str) -> bool {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split(',').all(|part| {
        matches!(
            part.trim().to_ascii_lowercase().as_str(),
            ":root" | "html" | "body"
        )
    })
}

fn classify_style_contrast_meta(style: &ast::Style) -> StyleContrastMeta {
    let mut requires_light = false;
    let mut requires_dark = false;
    let mut has_other_media = false;
    let mut other_media_conds = Vec::new();

    for cond in &style.media {
        let stripped = cond.trim().strip_prefix("only ").unwrap_or(cond.trim());
        for raw_part in stripped.split(" and ") {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some(inner) = part.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                && let Some((feat, val)) = inner.split_once(':')
                && feat.trim().eq_ignore_ascii_case("prefers-color-scheme")
            {
                match val.trim().to_ascii_lowercase().as_str() {
                    "light" => requires_light = true,
                    "dark" => requires_dark = true,
                    _ => {
                        has_other_media = true;
                        other_media_conds.push(part.to_owned());
                    }
                }
                continue;
            }
            has_other_media = true;
            other_media_conds.push(part.to_owned());
        }
    }

    let scheme_filter = match (requires_light, requires_dark) {
        (false, false) => SchemeFilter::Both,
        (true, false) => SchemeFilter::LightOnly,
        (false, true) => SchemeFilter::DarkOnly,
        (true, true) => SchemeFilter::Impossible,
    };
    let is_conditional = has_other_media || !style.container.is_empty();
    let scope_key = match &style.scope {
        None => ContrastScopeKey::Global,
        Some(ast::StyleScope::Token(t)) => ContrastScopeKey::Token(t.clone()),
        Some(ast::StyleScope::ActorIsolated {
            slots,
            compartment,
            token,
        }) => ContrastScopeKey::ActorIsolated {
            slots: slots.clone(),
            compartment: compartment.clone(),
            token: token.clone(),
        },
        Some(ast::StyleScope::Containment {
            slots, compartment, ..
        }) => ContrastScopeKey::ActorIsolated {
            slots: slots.clone(),
            compartment: compartment.clone(),
            token: None,
        },
    };
    StyleContrastMeta {
        scheme_filter,
        is_conditional,
        is_pure_root: is_pure_root_selector(&style.selector),
        norm_selector: normalize_selector_key(&style.selector),
        scope_key,
        cond_signature: (other_media_conds, style.container.clone()),
    }
}

fn describe_style_scope(
    scope: Option<&ast::StyleScope>,
    scope_names: &BTreeMap<String, String>,
) -> String {
    match scope {
        None => "style".into(),
        Some(ast::StyleScope::Token(tok)) => scope_names
            .get(tok)
            .cloned()
            .unwrap_or_else(|| format!("scoped:{tok}")),
        Some(ast::StyleScope::ActorIsolated {
            slots,
            compartment,
            token,
        }) => {
            if let Some(tok) = token
                && let Some(name) = scope_names.get(tok)
            {
                return name.clone();
            }
            if !slots.is_empty() {
                format!("actor-slot:{}", slots.join(","))
            } else if let Some(comp) = compartment {
                format!("actor:{comp}")
            } else {
                "actor".into()
            }
        }
        Some(ast::StyleScope::Containment { .. }) => "actor".into(),
    }
}

fn resolve_root_expr(
    raw: &str,
    root_raw: &BTreeMap<String, (String, Span)>,
    root_cond_overrides: &BTreeMap<String, Vec<String>>,
    depth: usize,
    active: &mut BTreeSet<String>,
) -> ResolvedColor {
    if depth > crate::limits::css_variable_depth() {
        return ResolvedColor::Unresolved("CSS variable resolution exceeded depth limit".into());
    }
    let trimmed = raw.trim();
    if let Some(c) = tokens::parse_static_color(trimmed) {
        return ResolvedColor::Static(c);
    }
    if let Some((var_name, fallback)) = tokens::parse_single_var_call(trimmed) {
        if !active.insert(var_name.to_owned()) {
            return ResolvedColor::Unresolved(format!(
                "cyclic CSS custom property reference `{var_name}`"
            ));
        }
        let res = if root_raw.contains_key(var_name) || root_cond_overrides.contains_key(var_name) {
            resolve_root_var_inner(var_name, root_raw, root_cond_overrides, depth + 1, active)
        } else if let Some(fb) = fallback {
            resolve_root_expr(fb, root_raw, root_cond_overrides, depth + 1, active)
        } else {
            ResolvedColor::Unresolved(format!("undefined CSS custom property `{var_name}`"))
        };
        active.remove(var_name);
        return res;
    }
    ResolvedColor::Unresolved(format!(
        "non-opaque or unsupported static color `{trimmed}`"
    ))
}

fn resolve_root_var(
    var_name: &str,
    root_raw: &BTreeMap<String, (String, Span)>,
    root_cond_overrides: &BTreeMap<String, Vec<String>>,
    depth: usize,
    active: &mut BTreeSet<String>,
) -> ResolvedColor {
    if !active.insert(var_name.to_owned()) {
        return ResolvedColor::Unresolved(format!(
            "cyclic CSS custom property reference `{var_name}`"
        ));
    }
    let res = resolve_root_var_inner(var_name, root_raw, root_cond_overrides, depth, active);
    active.remove(var_name);
    res
}

fn resolve_root_var_inner(
    var_name: &str,
    root_raw: &BTreeMap<String, (String, Span)>,
    root_cond_overrides: &BTreeMap<String, Vec<String>>,
    depth: usize,
    active: &mut BTreeSet<String>,
) -> ResolvedColor {
    let base = match root_raw.get(var_name) {
        Some((val, _)) => resolve_root_expr(val, root_raw, root_cond_overrides, depth + 1, active),
        None => {
            return ResolvedColor::Ambiguous(format!(
                "custom property `{var_name}` is only defined conditionally on :root"
            ));
        }
    };
    if let Some(cond_vals) = root_cond_overrides.get(var_name) {
        for cv in cond_vals {
            let cond_res = resolve_root_expr(cv, root_raw, root_cond_overrides, depth + 1, active);
            if cond_res != base {
                return ResolvedColor::Ambiguous(format!(
                    "custom property `{var_name}` has a conditional @media/@container override on :root"
                ));
            }
        }
    }
    base
}

struct RuleContrastEnv<'a> {
    local_defs: BTreeMap<String, String>,
    cond_same_selector: BTreeMap<String, Vec<String>>,
    other_selector_same_scope: BTreeMap<String, Vec<String>>,
    root_computed: &'a BTreeMap<String, ResolvedColor>,
    root_raw: &'a BTreeMap<String, (String, Span)>,
}

fn build_rule_contrast_env<'a>(
    rule_idx: usize,
    program: &ast::Program,
    metas: &[StyleContrastMeta],
    scheme: ColorScheme,
    root_computed: &'a BTreeMap<String, ResolvedColor>,
    root_raw: &'a BTreeMap<String, (String, Span)>,
) -> RuleContrastEnv<'a> {
    let target_meta = &metas[rule_idx];
    let mut local_defs = BTreeMap::new();
    let mut cond_same_selector: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut other_selector_same_scope: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for (idx, (other_style, other_meta)) in program.styles.iter().zip(metas).enumerate() {
        if other_style.keyframes.is_some()
            || other_style.parameter.is_some()
            || matches!(other_style.scope, Some(ast::StyleScope::Containment { .. }))
            || !other_meta.active_in(scheme)
            || other_meta.scope_key != target_meta.scope_key
        {
            continue;
        }
        // Global pure-root rules are already folded into Layer 0 (`root_computed`).
        if other_meta.scope_key == ContrastScopeKey::Global && other_meta.is_pure_root {
            continue;
        }
        let same_selector = other_meta.norm_selector == target_meta.norm_selector;
        for (k, v) in &other_style.properties {
            if !k.starts_with("--") {
                continue;
            }
            if same_selector {
                if !other_meta.is_conditional
                    || (target_meta.is_conditional
                        && (idx == rule_idx
                            || other_meta.cond_signature == target_meta.cond_signature))
                {
                    local_defs.insert(k.clone(), v.clone());
                } else {
                    cond_same_selector
                        .entry(k.clone())
                        .or_default()
                        .push(v.clone());
                }
            } else {
                other_selector_same_scope
                    .entry(k.clone())
                    .or_default()
                    .push(v.clone());
            }
        }
    }

    RuleContrastEnv {
        local_defs,
        cond_same_selector,
        other_selector_same_scope,
        root_computed,
        root_raw,
    }
}

impl RuleContrastEnv<'_> {
    fn resolve_color_expr(&self, raw: &str) -> ResolvedColor {
        let mut active = BTreeSet::new();
        self.resolve_expr_inner(raw, 0, &mut active)
    }

    fn resolve_background_expr(&self, raw: &str) -> ResolvedColor {
        let trimmed = raw.trim();
        let direct = self.resolve_color_expr(trimmed);
        if matches!(
            direct,
            ResolvedColor::Static(_) | ResolvedColor::Ambiguous(_)
        ) {
            return direct;
        }
        // Check single balanced word (e.g. `var( --bg )`) vs multi-token / gradient shorthand.
        if let Ok(words) = crate::backends::web::styles::balanced_words(trimmed)
            && words.len() == 1
        {
            return self.resolve_color_expr(words[0]);
        }
        ResolvedColor::Unresolved(format!(
            "unsupported or non-opaque background `{trimmed}` for static contrast"
        ))
    }

    fn resolve_border_expr(&self, raw: &str) -> ResolvedColor {
        let trimmed = raw.trim();
        let direct = self.resolve_color_expr(trimmed);
        if matches!(
            direct,
            ResolvedColor::Static(_) | ResolvedColor::Ambiguous(_)
        ) {
            return direct;
        }
        if let Ok(words) = crate::backends::web::styles::balanced_words(trimmed)
            && let Some(&last) = words.last()
            && (words.len() >= 3
                || tokens::has_var_reference(last)
                || tokens::parse_static_color(last).is_some())
        {
            return self.resolve_color_expr(last);
        }
        ResolvedColor::Unresolved(format!(
            "unsupported or non-opaque border color `{trimmed}` for static contrast"
        ))
    }

    fn resolve_expr_inner(
        &self,
        raw: &str,
        depth: usize,
        active: &mut BTreeSet<String>,
    ) -> ResolvedColor {
        if depth > crate::limits::css_variable_depth() {
            return ResolvedColor::Unresolved(
                "CSS variable resolution exceeded depth limit".into(),
            );
        }
        let trimmed = raw.trim();
        if let Some(c) = tokens::parse_static_color(trimmed) {
            return ResolvedColor::Static(c);
        }
        if let Some((var_name, fallback)) = tokens::parse_single_var_call(trimmed) {
            if !active.insert(var_name.to_owned()) {
                return ResolvedColor::Unresolved(format!(
                    "cyclic CSS custom property reference `{var_name}`"
                ));
            }
            let res = if let Some(local_val) = self.local_defs.get(var_name) {
                // Locally declared on this rule's element: evaluates against
                // `local_defs` (falling back to inherited `:root` values).
                let base = self.resolve_expr_inner(local_val, depth + 1, active);
                if let Some(cond_vals) = self.cond_same_selector.get(var_name) {
                    let mut out = base.clone();
                    for cv in cond_vals {
                        let c_res = self.resolve_expr_inner(cv, depth + 1, active);
                        if c_res != base {
                            out = ResolvedColor::Ambiguous(format!(
                                "conditional @media/@container rule overrides `{var_name}` on matching selector"
                            ));
                            break;
                        }
                    }
                    out
                } else {
                    base
                }
            } else {
                // Inherited custom property (not declared on this element):
                // CSS inherits the ancestor's ALREADY-COMPUTED value (`root_computed`),
                // NOT re-evaluating the ancestor's `var(...)` against this element's
                // local overrides!
                let base_opt = self.root_computed.get(var_name).cloned();
                let mut ambiguous_reason: Option<String> = None;

                if let Some(cond_vals) = self.cond_same_selector.get(var_name) {
                    for cv in cond_vals {
                        let c_res = self.resolve_expr_inner(cv, depth + 1, active);
                        if base_opt.as_ref() != Some(&c_res) {
                            ambiguous_reason = Some(format!(
                                "conditional @media/@container rule overrides `{var_name}` on matching selector"
                            ));
                            break;
                        }
                    }
                }
                if ambiguous_reason.is_none()
                    && let Some(other_vals) = self.other_selector_same_scope.get(var_name)
                {
                    let empty_cond = BTreeMap::new();
                    for ov in other_vals {
                        let mut ov_active = BTreeSet::new();
                        let o_res = resolve_root_expr(
                            ov,
                            self.root_raw,
                            &empty_cond,
                            depth + 1,
                            &mut ov_active,
                        );
                        if base_opt.as_ref() != Some(&o_res) {
                            ambiguous_reason = Some(format!(
                                "another rule in the same CSS scope overrides `{var_name}`; effective inherited value depends on DOM structure"
                            ));
                            break;
                        }
                    }
                }

                if let Some(reason) = ambiguous_reason {
                    ResolvedColor::Ambiguous(reason)
                } else if let Some(inherited) = base_opt {
                    inherited
                } else if let Some(fb) = fallback {
                    self.resolve_expr_inner(fb, depth + 1, active)
                } else {
                    ResolvedColor::Unresolved(format!("undefined CSS custom property `{var_name}`"))
                }
            };
            active.remove(var_name);
            return res;
        }
        ResolvedColor::Unresolved(format!(
            "non-opaque or unsupported static color `{trimmed}`"
        ))
    }
}

fn is_large_text_rule(props: &[(String, String)]) -> bool {
    let font_px = props
        .iter()
        .rev()
        .find(|(k, _)| k == "font-size")
        .and_then(|(_, v)| {
            let v = v.trim();
            if let Some(px) = v.strip_suffix("px") {
                px.parse::<f64>().ok()
            } else if let Some(rem) = v.strip_suffix("rem") {
                rem.parse::<f64>().ok().map(|r| r * 16.0)
            } else if let Some(pt) = v.strip_suffix("pt") {
                pt.parse::<f64>().ok().map(|p| p * 4.0 / 3.0)
            } else {
                None
            }
        });
    let bold = props
        .iter()
        .rev()
        .find(|(k, _)| k == "font-weight")
        .is_some_and(|(_, v)| {
            let v = v.trim();
            v == "bold" || v.parse::<u16>().is_ok_and(|w| w >= 700)
        });
    match font_px {
        Some(px) if px >= 24.0 => true,
        Some(px) if bold && px >= 18.66 => true,
        _ => false,
    }
}

fn suggest_contrast_fix(
    fg_label: &str,
    bg: RgbColor,
    min_ratio: f64,
    theme: &BTreeMap<String, RgbColor>,
) -> String {
    let best = theme
        .iter()
        .filter_map(|(name, &color)| {
            let r = tokens::contrast_ratio(color, bg);
            (r + 1e-9 >= min_ratio).then_some((name, color, r))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2));
    if let Some((name, color, ratio)) = best {
        format!(
            "Replace `{fg_label}` with compliant token `{name}` ({}, contrast {ratio:.2}:1 >= {min_ratio:.1}:1), or adjust lightness.",
            tokens::format_hex(color)
        )
    } else if tokens::relative_luminance(bg) > 0.5 {
        format!("Darken `{fg_label}` to achieve at least {min_ratio:.1}:1 contrast.")
    } else {
        format!("Lighten `{fg_label}` to achieve at least {min_ratio:.1}:1 contrast.")
    }
}

// ============================================================================
// P2-04: Label accessible-name content verification (excluding wrapped controls)
// ============================================================================

fn is_hidden_from_label_ir(attrs: &BTreeMap<String, String>) -> bool {
    if attrs.get("aria-hidden").map(String::as_str) == Some("true") {
        return true;
    }
    if let Some(h) = attrs.get("hidden") {
        return !h.eq_ignore_ascii_case("false");
    }
    false
}

fn is_hidden_from_label_ast(attributes: &[ast::Attribute]) -> bool {
    attributes.iter().any(|a| match a {
        ast::Attribute::Static { name, value, .. } => {
            (name == "aria-hidden" && value == "true")
                || (name == "hidden" && !value.eq_ignore_ascii_case("false"))
        }
        _ => false,
    })
}

fn ir_label_nodes_guarantee_name(nodes: &[ir::Node], depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    for node in nodes {
        match node {
            ir::Node::Text { value } => {
                if ir_expr_guarantees_name(value, 0).0 {
                    return true;
                }
            }
            ir::Node::Element {
                tag,
                attributes,
                dynamic,
                children,
                ..
            } => {
                if is_hidden_from_label_ir(attributes) {
                    continue;
                }
                // Never count a wrapped form control's own value, placeholder,
                // aria-label, or `<option>` children as its `<label>` text!
                if wodget_dom_vocab::is_form_control_tag(tag) {
                    continue;
                }
                if tag == "img" {
                    if attributes
                        .get("alt")
                        .is_some_and(|alt| !alt.trim().is_empty())
                    {
                        return true;
                    }
                    if let Some(expr) = dynamic.get("alt")
                        && ir_expr_guarantees_name(expr, 0).0
                    {
                        return true;
                    }
                } else if attributes
                    .get("aria-label")
                    .is_some_and(|lbl| !lbl.trim().is_empty())
                {
                    return true;
                } else if let Some(expr) = dynamic.get("aria-label")
                    && ir_expr_guarantees_name(expr, 0).0
                {
                    return true;
                }
                if ir_label_nodes_guarantee_name(children, depth + 1) {
                    return true;
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    if ir_label_nodes_guarantee_name(yes, depth + 1) {
                        return true;
                    }
                }
                Some(false) => {
                    if ir_label_nodes_guarantee_name(no, depth + 1) {
                        return true;
                    }
                }
                None => {
                    if ir_label_nodes_guarantee_name(yes, depth + 1)
                        && ir_label_nodes_guarantee_name(no, depth + 1)
                    {
                        return true;
                    }
                }
            },
            ir::Node::Each { .. } => {
                // Loop may render zero items and cannot alone guarantee label content.
            }
            ir::Node::Scope { children, .. } | ir::Node::Fragment { children, .. } => {
                if ir_label_nodes_guarantee_name(children, depth + 1) {
                    return true;
                }
            }
            ir::Node::Slot { fallback, .. } => {
                if ir_label_nodes_guarantee_name(fallback, depth + 1) {
                    return true;
                }
            }
            ir::Node::Host { .. } => {}
        }
    }
    false
}

fn ir_label_guarantees_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    children: &[ir::Node],
) -> bool {
    if attrs.get("aria-hidden").copied() == Some("true")
        || attrs
            .get("hidden")
            .is_some_and(|h| !h.eq_ignore_ascii_case("false"))
    {
        return false;
    }
    ir_attr_guarantees_name(attrs, dynamic, "aria-label").0
        || ir_attr_guarantees_name(attrs, dynamic, "aria-labelledby").0
        || ir_attr_guarantees_name(attrs, dynamic, "title").0
        || ir_label_nodes_guarantee_name(children, 0)
}

fn ast_label_nodes_guarantee_name(nodes: &[ast::Node], depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    for node in nodes {
        match node {
            ast::Node::Text { value } => {
                if ast_expr_guarantees_name(value, 0).0 {
                    return true;
                }
            }
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                if tag == "slot" {
                    if ast_label_nodes_guarantee_name(children, depth + 1) {
                        return true;
                    }
                    continue;
                }
                if is_hidden_from_label_ast(attributes) {
                    continue;
                }
                if wodget_dom_vocab::is_form_control_tag(tag) {
                    continue;
                }
                for a in attributes {
                    match a {
                        ast::Attribute::Static { name, value, .. }
                            if ((tag == "img" && name == "alt") || name == "aria-label")
                                && !value.trim().is_empty() =>
                        {
                            return true;
                        }
                        ast::Attribute::Dynamic { name, value, .. }
                            if ((tag == "img" && name == "alt") || name == "aria-label")
                                && ast_expr_guarantees_name(value, 0).0 =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                }
                if ast_label_nodes_guarantee_name(children, depth + 1) {
                    return true;
                }
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    if ast_label_nodes_guarantee_name(yes, depth + 1) {
                        return true;
                    }
                }
                Some(false) => {
                    if ast_label_nodes_guarantee_name(no, depth + 1) {
                        return true;
                    }
                }
                None => {
                    if ast_label_nodes_guarantee_name(yes, depth + 1)
                        && ast_label_nodes_guarantee_name(no, depth + 1)
                    {
                        return true;
                    }
                }
            },
            ast::Node::Each { .. } => {}
            ast::Node::Outlet { children, .. } => {
                if ast_label_nodes_guarantee_name(children, depth + 1) {
                    return true;
                }
            }
        }
    }
    false
}

fn ast_label_guarantees_name(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    children: &[ast::Node],
) -> bool {
    if attrs.get("aria-hidden").copied() == Some("true")
        || attrs
            .get("hidden")
            .is_some_and(|h| !h.eq_ignore_ascii_case("false"))
    {
        return false;
    }
    ast_attr_guarantees_name(attrs, dynamic, "aria-label").0
        || ast_attr_guarantees_name(attrs, dynamic, "aria-labelledby").0
        || ast_attr_guarantees_name(attrs, dynamic, "title").0
        || ast_label_nodes_guarantee_name(children, 0)
}

// ============================================================================
// P2-05: Pure finite 7-bit heading-mask transfer for repeated #each iterations
// ============================================================================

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

// ============================================================================
// P1-02: Keyboard operability & managed composite evidence (IR + AST)
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
struct KeyHandlerStats {
    present: bool,
    has_effect: bool,
    checks_enter: bool,
    checks_space: bool,
    checks_arrows: bool,
    checks_any_key: bool,
}

impl KeyHandlerStats {
    fn merge(&mut self, other: Self) {
        self.present |= other.present;
        self.has_effect |= other.has_effect;
        self.checks_enter |= other.checks_enter;
        self.checks_space |= other.checks_space;
        self.checks_arrows |= other.checks_arrows;
        self.checks_any_key |= other.checks_any_key;
    }

    fn record_key_literal(&mut self, key: &str) {
        self.checks_any_key = true;
        match key {
            "Enter" => self.checks_enter = true,
            " " | "Space" | "Spacebar" => self.checks_space = true,
            "ArrowDown" | "ArrowUp" | "ArrowLeft" | "ArrowRight" | "Home" | "End" => {
                self.checks_arrows = true;
            }
            _ => {}
        }
    }

    fn supports_composite_management(self, container_role: &str) -> bool {
        if !self.present || !self.has_effect {
            return false;
        }
        match container_role {
            "tablist" => self.checks_arrows,
            _ => self.checks_arrows && (self.checks_enter || self.checks_space),
        }
    }
}

#[derive(Clone, Debug)]
struct CompositeAncestor {
    role: String,
    managed_roving_keyboard: bool,
    managed_activedescendant: bool,
    container_key_stats: KeyHandlerStats,
}

#[derive(Clone, Default)]
struct CompositeControllers {
    /// Static `id`s controlled via `aria-controls` by a focusable widget that
    /// declares `aria-activedescendant` and verified composite keyboard handling.
    static_control_ids: BTreeSet<String>,
    /// Canonical `ref` keys controlled via `aria-controls` by such a widget.
    dynamic_control_refs: BTreeSet<String>,
}

impl CompositeControllers {
    fn union_with(&self, other: &Self) -> Self {
        let mut out = self.clone();
        out.static_control_ids
            .extend(other.static_control_ids.iter().cloned());
        out.dynamic_control_refs
            .extend(other.dynamic_control_refs.iter().cloned());
        out
    }

    fn intersect_with(&self, other: &Self) -> Self {
        Self {
            static_control_ids: self
                .static_control_ids
                .intersection(&other.static_control_ids)
                .cloned()
                .collect(),
            dynamic_control_refs: self
                .dynamic_control_refs
                .intersection(&other.dynamic_control_refs)
                .cloned()
                .collect(),
        }
    }
}

fn composite_container_matches_child(container_role: &str, child_role: &str) -> bool {
    match child_role {
        "option" => container_role == "listbox",
        "treeitem" => container_role == "tree",
        "menuitem" | "menuitemcheckbox" | "menuitemradio" => {
            matches!(container_role, "menu" | "menubar")
        }
        "tab" => container_role == "tablist",
        "gridcell" => matches!(container_role, "grid" | "treegrid"),
        _ => false,
    }
}

fn is_composite_container_role(role: &str) -> bool {
    matches!(
        role,
        "listbox" | "tree" | "menu" | "menubar" | "tablist" | "grid" | "treegrid"
    )
}

fn is_composite_child_role(role: &str) -> bool {
    matches!(
        role,
        "option"
            | "treeitem"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "gridcell"
    )
}

fn ir_const_number(expr: &ir::Expr, depth: usize) -> Option<f64> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Number(n)) => Some(*n),
        ir::ExprKind::Unary(ast::UnaryOp::Negate, inner) => {
            ir_const_number(inner, depth + 1).map(|n| -n)
        }
        _ => None,
    }
}

fn ir_tabindex_definitely_negative(expr: &ir::Expr, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    if let Some(n) = ir_const_number(expr, depth) {
        return n < 0.0;
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Text(s)) => s.trim().parse::<i32>().is_ok_and(|n| n < 0),
        ir::ExprKind::If(cond, yes, no) => match ir_const_bool(cond) {
            Some(true) => ir_tabindex_definitely_negative(yes, depth + 1),
            Some(false) => ir_tabindex_definitely_negative(no, depth + 1),
            None => {
                ir_tabindex_definitely_negative(yes, depth + 1)
                    && ir_tabindex_definitely_negative(no, depth + 1)
            }
        },
        ir::ExprKind::Match { arms, .. } => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| ir_tabindex_definitely_negative(&arm.body, depth + 1))
        }
        ir::ExprKind::Let { body, .. } => ir_tabindex_definitely_negative(body, depth + 1),
        _ => false,
    }
}

fn ast_const_number(expr: &ast::Expr, depth: usize) -> Option<f64> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Number(n)) => Some(*n),
        ast::ExprKind::Unary(ast::UnaryOp::Negate, inner) => {
            ast_const_number(inner, depth + 1).map(|n| -n)
        }
        _ => None,
    }
}

fn ast_tabindex_definitely_negative(expr: &ast::Expr, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    if let Some(n) = ast_const_number(expr, depth) {
        return n < 0.0;
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Text(s)) => s.trim().parse::<i32>().is_ok_and(|n| n < 0),
        ast::ExprKind::If(cond, yes, no) => match ast_const_bool(cond) {
            Some(true) => ast_tabindex_definitely_negative(yes, depth + 1),
            Some(false) => ast_tabindex_definitely_negative(no, depth + 1),
            None => {
                ast_tabindex_definitely_negative(yes, depth + 1)
                    && ast_tabindex_definitely_negative(no, depth + 1)
            }
        },
        ast::ExprKind::Match { arms, .. } => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| ast_tabindex_definitely_negative(&arm.body, depth + 1))
        }
        _ => false,
    }
}

fn ir_has_reachable_focus(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
) -> bool {
    if let Some(&tab) = attrs.get("tabindex")
        && tab.trim().parse::<i32>().is_ok_and(|n| n == 0)
    {
        return true;
    }
    if let Some(expr) = dynamic.get("tabindex") {
        return !ir_tabindex_definitely_negative(expr, 0);
    }
    false
}

fn ast_has_reachable_focus(
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
) -> bool {
    if let Some(&tab) = attrs.get("tabindex")
        && tab.trim().parse::<i32>().is_ok_and(|n| n == 0)
    {
        return true;
    }
    if let Some(expr) = dynamic.get("tabindex") {
        return !ast_tabindex_definitely_negative(expr, 0);
    }
    false
}

fn inspect_ir_expr_keys(
    expr: &ir::Expr,
    functions: &[ir::Function],
    stats: &mut KeyHandlerStats,
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    match &expr.kind {
        ir::ExprKind::Binary(op, lhs, rhs) => {
            if matches!(op, ast::BinaryOp::Equal | ast::BinaryOp::NotEqual) {
                if let ir::ExprKind::Literal(Value::Text(s)) = &lhs.kind {
                    stats.record_key_literal(s);
                }
                if let ir::ExprKind::Literal(Value::Text(s)) = &rhs.kind {
                    stats.record_key_literal(s);
                }
            }
            inspect_ir_expr_keys(lhs, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(rhs, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::Unary(_, inner)
        | ir::ExprKind::Field(inner, _)
        | ir::ExprKind::Length(inner) => {
            inspect_ir_expr_keys(inner, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::If(c, y, n) => {
            inspect_ir_expr_keys(c, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(y, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(n, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::Match { value, arms } => {
            inspect_ir_expr_keys(value, functions, stats, visited_fns, depth + 1);
            for arm in arms {
                inspect_ir_expr_keys(&arm.body, functions, stats, visited_fns, depth + 1);
            }
        }
        ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                inspect_ir_expr_keys(v, functions, stats, visited_fns, depth + 1);
            }
            inspect_ir_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::Call(_, args) | ir::ExprKind::List(args) => {
            for a in args {
                inspect_ir_expr_keys(a, functions, stats, visited_fns, depth + 1);
            }
        }
        ir::ExprKind::UserCall { name, arguments } => {
            for a in arguments {
                inspect_ir_expr_keys(a, functions, stats, visited_fns, depth + 1);
            }
            if visited_fns.insert(name.clone()) {
                if let Some(func) = functions.iter().find(|f| f.name == *name) {
                    inspect_ir_expr_keys(&func.body, functions, stats, visited_fns, depth + 1);
                }
                visited_fns.remove(name);
            }
        }
        ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                inspect_ir_expr_keys(v, functions, stats, visited_fns, depth + 1);
            }
        }
        ir::ExprKind::Transform { items, body, .. } => {
            inspect_ir_expr_keys(items, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            inspect_ir_expr_keys(items, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(initial, functions, stats, visited_fns, depth + 1);
            inspect_ir_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            inspect_ir_expr_keys(items, functions, stats, visited_fns, depth + 1);
            if let Some(o) = other {
                inspect_ir_expr_keys(o, functions, stats, visited_fns, depth + 1);
            }
            inspect_ir_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        _ => {}
    }
}

fn inspect_ir_stmts_keys(
    stmts: &[ir::Statement],
    functions: &[ir::Function],
    stats: &mut KeyHandlerStats,
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > 24 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ir::Statement::Set { value, .. }
            | ir::Statement::Update { value, .. }
            | ir::Statement::Invoke {
                argument: value, ..
            }
            | ir::Statement::InvokeUpdate { value, .. }
            | ir::Statement::Await {
                argument: value, ..
            } => {
                stats.has_effect = true;
                inspect_ir_expr_keys(value, functions, stats, visited_fns, depth + 1);
            }
            ir::Statement::Emit {
                argument,
                arguments,
                ..
            } => {
                stats.has_effect = true;
                inspect_ir_expr_keys(argument, functions, stats, visited_fns, depth + 1);
                for a in arguments {
                    inspect_ir_expr_keys(a, functions, stats, visited_fns, depth + 1);
                }
            }
            ir::Statement::ResourceCommand { .. }
            | ir::Statement::Invalidate { .. }
            | ir::Statement::Refresh(_, _)
            | ir::Statement::Cancel(_, _)
            | ir::Statement::CancelAction(_, _) => {
                stats.has_effect = true;
            }
            ir::Statement::For { items, body, .. } => {
                inspect_ir_expr_keys(items, functions, stats, visited_fns, depth + 1);
                inspect_ir_stmts_keys(body, functions, stats, visited_fns, depth + 1);
            }
            ir::Statement::If {
                condition, yes, no, ..
            } => {
                inspect_ir_expr_keys(condition, functions, stats, visited_fns, depth + 1);
                inspect_ir_stmts_keys(yes, functions, stats, visited_fns, depth + 1);
                inspect_ir_stmts_keys(no, functions, stats, visited_fns, depth + 1);
            }
            ir::Statement::Match { value, arms, .. } => {
                inspect_ir_expr_keys(value, functions, stats, visited_fns, depth + 1);
                for arm in arms {
                    inspect_ir_stmts_keys(&arm.body, functions, stats, visited_fns, depth + 1);
                }
            }
        }
    }
}

fn ir_element_key_handler_stats(
    events: &BTreeMap<String, ir::Event>,
    actions: &[ir::Action],
    functions: &[ir::Function],
) -> KeyHandlerStats {
    let mut total = KeyHandlerStats::default();
    let mut visited_fns = BTreeSet::new();
    for key_ev in ["keydown", "textkeydown"] {
        if let Some(ev) = events.get(key_ev) {
            total.present = true;
            for arg in &ev.arguments {
                inspect_ir_expr_keys(arg, functions, &mut total, &mut visited_fns, 0);
            }
            if let Some(action) = actions.iter().find(|a| a.name == ev.action) {
                inspect_ir_stmts_keys(&action.body, functions, &mut total, &mut visited_fns, 0);
            }
        }
    }
    total
}

fn inspect_ast_expr_keys(
    expr: &ast::Expr,
    functions: &[ast::Function],
    stats: &mut KeyHandlerStats,
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > 20 {
        return;
    }
    match &expr.kind {
        ast::ExprKind::Binary(op, lhs, rhs) => {
            if matches!(op, ast::BinaryOp::Equal | ast::BinaryOp::NotEqual) {
                if let ast::ExprKind::Literal(Value::Text(s)) = &lhs.kind {
                    stats.record_key_literal(s);
                }
                if let ast::ExprKind::Literal(Value::Text(s)) = &rhs.kind {
                    stats.record_key_literal(s);
                }
            }
            inspect_ast_expr_keys(lhs, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(rhs, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::Unary(_, inner) | ast::ExprKind::Field(inner, _) => {
            inspect_ast_expr_keys(inner, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::Index(base, idx) => {
            inspect_ast_expr_keys(base, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(idx, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::If(c, y, n) => {
            inspect_ast_expr_keys(c, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(y, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(n, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::Match { value, arms } => {
            inspect_ast_expr_keys(value, functions, stats, visited_fns, depth + 1);
            for arm in arms {
                inspect_ast_expr_keys(&arm.body, functions, stats, visited_fns, depth + 1);
            }
        }
        ast::ExprKind::Call(name, args) => {
            for a in args {
                inspect_ast_expr_keys(a, functions, stats, visited_fns, depth + 1);
            }
            if visited_fns.insert(name.clone()) {
                if let Some(func) = functions.iter().find(|f| f.name == *name) {
                    inspect_ast_expr_keys(&func.body, functions, stats, visited_fns, depth + 1);
                }
                visited_fns.remove(name);
            }
        }
        ast::ExprKind::List(items) => {
            for a in items {
                inspect_ast_expr_keys(a, functions, stats, visited_fns, depth + 1);
            }
        }
        ast::ExprKind::Record(_, fields) | ast::ExprKind::Patch(_, fields) => {
            for (_, v) in fields {
                inspect_ast_expr_keys(v, functions, stats, visited_fns, depth + 1);
            }
        }
        ast::ExprKind::Variant { value: Some(v), .. } => {
            inspect_ast_expr_keys(v, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::AssociatedCall { arguments, .. } => {
            for a in arguments {
                inspect_ast_expr_keys(a, functions, stats, visited_fns, depth + 1);
            }
        }
        ast::ExprKind::Transform { items, body, .. } => {
            inspect_ast_expr_keys(items, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            inspect_ast_expr_keys(items, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(initial, functions, stats, visited_fns, depth + 1);
            inspect_ast_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        ast::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            inspect_ast_expr_keys(items, functions, stats, visited_fns, depth + 1);
            if let Some(o) = other {
                inspect_ast_expr_keys(o, functions, stats, visited_fns, depth + 1);
            }
            inspect_ast_expr_keys(body, functions, stats, visited_fns, depth + 1);
        }
        _ => {}
    }
}

fn inspect_ast_stmts_keys(
    stmts: &[ast::Statement],
    functions: &[ast::Function],
    stats: &mut KeyHandlerStats,
    visited_fns: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > 20 {
        return;
    }
    for stmt in stmts {
        match stmt {
            ast::Statement::Set { value, .. }
            | ast::Statement::Update { value, .. }
            | ast::Statement::Invoke {
                argument: value, ..
            }
            | ast::Statement::InvokeUpdate { value, .. }
            | ast::Statement::Await {
                argument: value, ..
            }
            | ast::Statement::Emit {
                argument: value, ..
            } => {
                stats.has_effect = true;
                inspect_ast_expr_keys(value, functions, stats, visited_fns, depth + 1);
            }
            ast::Statement::Deliver {
                argument,
                arguments,
                ..
            } => {
                stats.has_effect = true;
                inspect_ast_expr_keys(argument, functions, stats, visited_fns, depth + 1);
                for a in arguments {
                    inspect_ast_expr_keys(a, functions, stats, visited_fns, depth + 1);
                }
            }
            ast::Statement::ResourceCommand { .. }
            | ast::Statement::Invalidate { .. }
            | ast::Statement::Refresh(_, _)
            | ast::Statement::Cancel(_, _)
            | ast::Statement::CancelAction(_, _) => {
                stats.has_effect = true;
            }
            ast::Statement::For { items, body, .. } => {
                inspect_ast_expr_keys(items, functions, stats, visited_fns, depth + 1);
                inspect_ast_stmts_keys(body, functions, stats, visited_fns, depth + 1);
            }
            ast::Statement::If {
                condition, yes, no, ..
            } => {
                inspect_ast_expr_keys(condition, functions, stats, visited_fns, depth + 1);
                inspect_ast_stmts_keys(yes, functions, stats, visited_fns, depth + 1);
                inspect_ast_stmts_keys(no, functions, stats, visited_fns, depth + 1);
            }
            ast::Statement::Match { value, arms, .. } => {
                inspect_ast_expr_keys(value, functions, stats, visited_fns, depth + 1);
                for arm in arms {
                    inspect_ast_stmts_keys(&arm.body, functions, stats, visited_fns, depth + 1);
                }
            }
        }
    }
}

fn ast_element_key_handler_stats(
    key_events: &[(&str, &[ast::Expr])],
    actions: &[ast::Action],
    functions: &[ast::Function],
) -> KeyHandlerStats {
    let mut total = KeyHandlerStats::default();
    let mut visited_fns = BTreeSet::new();
    for &(action_name, args) in key_events {
        total.present = true;
        for arg in args {
            inspect_ast_expr_keys(arg, functions, &mut total, &mut visited_fns, 0);
        }
        if let Some(action) = actions.iter().find(|a| a.name == action_name) {
            inspect_ast_stmts_keys(&action.body, functions, &mut total, &mut visited_fns, 0);
        }
    }
    total
}

fn collect_ir_composite_controllers_into(
    nodes: &[ir::Node],
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
    out: &mut CompositeControllers,
) {
    for node in nodes {
        match node {
            ir::Node::Element {
                tag,
                attributes,
                events,
                dynamic,
                children,
                ..
            } => {
                let attrs_ref: BTreeMap<&str, &str> = attributes
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let focusable = wodget_dom_vocab::is_interactive_html_tag(tag)
                    || ir_has_reachable_focus(&attrs_ref, dynamic);
                let has_activedescendant = attributes.contains_key("aria-activedescendant")
                    || dynamic.contains_key("aria-activedescendant");
                if focusable && has_activedescendant {
                    let stats = ir_element_key_handler_stats(events, actions, functions);
                    if stats.supports_composite_management("listbox") {
                        if let Some(ctrl_id) = attributes.get("aria-controls") {
                            for id in ctrl_id.split_whitespace() {
                                if !id.is_empty() {
                                    out.static_control_ids.insert(id.to_owned());
                                }
                            }
                        }
                        if let Some(expr) = dynamic.get("aria-controls")
                            && let Some(key) = expr_ref_key_ir(expr, scope_path)
                        {
                            out.dynamic_control_refs.insert(key);
                        }
                    }
                }
                collect_ir_composite_controllers_into(
                    children, scope_path, actions, functions, out,
                );
            }
            ir::Node::Fragment { children, .. } => {
                collect_ir_composite_controllers_into(
                    children, scope_path, actions, functions, out,
                );
            }
            ir::Node::Scope {
                instance,
                reference_aliases,
                children,
                ..
            } => {
                let mut child_scope = scope_path.to_vec();
                child_scope.push(instance.0);
                let child =
                    collect_ir_composite_controllers(children, &child_scope, actions, functions);
                out.static_control_ids
                    .extend(child.static_control_ids.iter().cloned());
                for alias in reference_aliases {
                    if let (Some(exp_k), Some(cons_k)) = (
                        expr_ref_key_ir(&alias.exported, &child_scope),
                        expr_ref_key_ir(&alias.consumer, scope_path),
                    ) && child.dynamic_control_refs.contains(&exp_k)
                    {
                        out.dynamic_control_refs.insert(cons_k);
                    }
                }
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => {
                    collect_ir_composite_controllers_into(yes, scope_path, actions, functions, out)
                }
                Some(false) => {
                    collect_ir_composite_controllers_into(no, scope_path, actions, functions, out)
                }
                None => {
                    let both =
                        collect_ir_composite_controllers(yes, scope_path, actions, functions)
                            .intersect_with(&collect_ir_composite_controllers(
                                no, scope_path, actions, functions,
                            ));
                    out.static_control_ids.extend(both.static_control_ids);
                    out.dynamic_control_refs.extend(both.dynamic_control_refs);
                }
            },
            ir::Node::Each { .. }
            | ir::Node::Slot { .. }
            | ir::Node::Text { .. }
            | ir::Node::Host { .. } => {}
        }
    }
}

fn collect_ir_composite_controllers(
    nodes: &[ir::Node],
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
) -> CompositeControllers {
    let mut out = CompositeControllers::default();
    collect_ir_composite_controllers_into(nodes, scope_path, actions, functions, &mut out);
    out
}

fn collect_ast_composite_controllers_into(
    nodes: &[ast::Node],
    actions: &[ast::Action],
    functions: &[ast::Function],
    out: &mut CompositeControllers,
) {
    for node in nodes {
        match node {
            ast::Node::Element {
                tag,
                attributes,
                children,
                ..
            } => {
                let mut attrs_ref: BTreeMap<&str, &str> = BTreeMap::new();
                let mut dyn_ref: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                let mut key_events: Vec<(&str, &[ast::Expr])> = Vec::new();
                for attr in attributes {
                    match attr {
                        ast::Attribute::Static { name, value, .. } => {
                            attrs_ref.insert(name.as_str(), value.as_str());
                        }
                        ast::Attribute::Dynamic { name, value, .. } => {
                            dyn_ref.insert(name.as_str(), value);
                        }
                        ast::Attribute::Event {
                            event,
                            action,
                            arguments,
                            ..
                        } if event == "keydown" || event == "textkeydown" => {
                            key_events.push((action.as_str(), arguments.as_slice()));
                        }
                        _ => {}
                    }
                }
                let focusable = wodget_dom_vocab::is_interactive_html_tag(tag)
                    || ast_has_reachable_focus(&attrs_ref, &dyn_ref);
                let has_activedescendant = attrs_ref.contains_key("aria-activedescendant")
                    || dyn_ref.contains_key("aria-activedescendant");
                if focusable && has_activedescendant {
                    let stats = ast_element_key_handler_stats(&key_events, actions, functions);
                    if stats.supports_composite_management("listbox") {
                        if let Some(&ctrl_id) = attrs_ref.get("aria-controls") {
                            for id in ctrl_id.split_whitespace() {
                                if !id.is_empty() {
                                    out.static_control_ids.insert(id.to_owned());
                                }
                            }
                        }
                        if let Some(&expr) = dyn_ref.get("aria-controls")
                            && let Some(key) = expr_ref_key_ast(expr)
                        {
                            out.dynamic_control_refs.insert(key);
                        }
                    }
                }
                if tag != "slot" {
                    collect_ast_composite_controllers_into(children, actions, functions, out);
                }
            }
            ast::Node::Outlet { children, .. } => {
                collect_ast_composite_controllers_into(children, actions, functions, out);
            }
            ast::Node::If {
                condition, yes, no, ..
            } => match ast_const_bool(condition) {
                Some(true) => {
                    collect_ast_composite_controllers_into(yes, actions, functions, out);
                }
                Some(false) => {
                    collect_ast_composite_controllers_into(no, actions, functions, out);
                }
                None => {
                    let both = collect_ast_composite_controllers(yes, actions, functions)
                        .intersect_with(&collect_ast_composite_controllers(no, actions, functions));
                    out.static_control_ids.extend(both.static_control_ids);
                    out.dynamic_control_refs.extend(both.dynamic_control_refs);
                }
            },
            ast::Node::Each { .. } | ast::Node::Text { .. } => {}
        }
    }
}

fn collect_ast_composite_controllers(
    nodes: &[ast::Node],
    actions: &[ast::Action],
    functions: &[ast::Function],
) -> CompositeControllers {
    let mut out = CompositeControllers::default();
    collect_ast_composite_controllers_into(nodes, actions, functions, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn ir_composite_ancestor(
    tag: &str,
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<String, ir::Expr>,
    events: &BTreeMap<String, ir::Event>,
    scope_path: &[usize],
    actions: &[ir::Action],
    functions: &[ir::Function],
    controllers: &CompositeControllers,
) -> Option<CompositeAncestor> {
    let role = attrs.get("role").copied()?;
    if !is_composite_container_role(role) {
        return None;
    }
    let key_stats = ir_element_key_handler_stats(events, actions, functions);
    let managed_roving_keyboard = key_stats.supports_composite_management(role);
    let focusable =
        wodget_dom_vocab::is_interactive_html_tag(tag) || ir_has_reachable_focus(attrs, dynamic);
    let own_activedescendant = focusable
        && (attrs.contains_key("aria-activedescendant")
            || dynamic.contains_key("aria-activedescendant"))
        && managed_roving_keyboard;
    let id_controlled = attrs
        .get("id")
        .is_some_and(|id| controllers.static_control_ids.contains(*id));
    let ref_controlled = dynamic
        .get("ref")
        .and_then(|e| expr_ref_key_ir(e, scope_path))
        .is_some_and(|k| controllers.dynamic_control_refs.contains(&k));
    Some(CompositeAncestor {
        role: role.to_owned(),
        managed_roving_keyboard,
        managed_activedescendant: own_activedescendant || id_controlled || ref_controlled,
        container_key_stats: key_stats,
    })
}

fn ast_composite_ancestor(
    tag: &str,
    attrs: &BTreeMap<&str, &str>,
    dynamic: &BTreeMap<&str, &ast::Expr>,
    key_events: &[(&str, &[ast::Expr])],
    actions: &[ast::Action],
    functions: &[ast::Function],
    controllers: &CompositeControllers,
) -> Option<CompositeAncestor> {
    let role = attrs.get("role").copied()?;
    if !is_composite_container_role(role) {
        return None;
    }
    let key_stats = ast_element_key_handler_stats(key_events, actions, functions);
    let managed_roving_keyboard = key_stats.supports_composite_management(role);
    let focusable =
        wodget_dom_vocab::is_interactive_html_tag(tag) || ast_has_reachable_focus(attrs, dynamic);
    let own_activedescendant = focusable
        && (attrs.contains_key("aria-activedescendant")
            || dynamic.contains_key("aria-activedescendant"))
        && managed_roving_keyboard;
    let id_controlled = attrs
        .get("id")
        .is_some_and(|id| controllers.static_control_ids.contains(*id));
    let ref_controlled = dynamic
        .get("ref")
        .and_then(|e| expr_ref_key_ast(e))
        .is_some_and(|k| controllers.dynamic_control_refs.contains(&k));
    Some(CompositeAncestor {
        role: role.to_owned(),
        managed_roving_keyboard,
        managed_activedescendant: own_activedescendant || id_controlled || ref_controlled,
        container_key_stats: key_stats,
    })
}

/// Evaluates `A11Y_CLICKABLE_NON_INTERACTIVE` for a non-interactive HTML element
/// with `on:click`. Returns `None` when keyboard operability is statically
/// established, or `Some(message)` explaining the specific missing requirement.
fn evaluate_clickable_non_interactive(
    tag: &str,
    role: Option<&str>,
    reachable_focus: bool,
    key_stats: KeyHandlerStats,
    composite_ancestors: &[CompositeAncestor],
) -> Option<String> {
    let Some(role) = role else {
        return Some(format!(
            "non-interactive <{tag}> handles on:click without native button/link semantics or an interactive ARIA role"
        ));
    };

    if is_composite_child_role(role) {
        let matching = composite_ancestors
            .iter()
            .rev()
            .find(|a| composite_container_matches_child(&a.role, role));
        let Some(anc) = matching else {
            return Some(format!(
                "non-interactive <{tag} role=\"{role}\"> handles on:click outside a keyboard-managed composite container"
            ));
        };
        if anc.managed_activedescendant {
            return None;
        }
        let mut combined_keys = anc.container_key_stats;
        combined_keys.merge(key_stats);
        let roving_ok = reachable_focus
            && (anc.managed_roving_keyboard
                || combined_keys.supports_composite_management(&anc.role));
        if roving_ok {
            return None;
        }
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> inside role=\"{}\" lacks verified keyboard focus management (roving tabindex or aria-activedescendant) and composite keyboard handling",
            anc.role
        ));
    }

    if !matches!(
        role,
        "button" | "link" | "checkbox" | "radio" | "switch" | "row"
    ) {
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> handles on:click without interactive widget semantics"
        ));
    }

    if !reachable_focus {
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> handles on:click without reachable keyboard focus (tabindex=\"0\" or roving tabindex)"
        ));
    }

    if !key_stats.present {
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> handles on:click with focusability but no on:keydown keyboard activation handler"
        ));
    }

    if !key_stats.has_effect {
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> has a no-op on:keydown handler that cannot activate the control"
        ));
    }

    let activation_ok = match role {
        "button" => key_stats.checks_enter && key_stats.checks_space,
        "link" => key_stats.checks_enter,
        "checkbox" | "switch" => key_stats.checks_space,
        "radio" => key_stats.checks_space || key_stats.checks_arrows,
        "row" => key_stats.checks_enter || key_stats.checks_space || key_stats.checks_arrows,
        _ => false,
    };
    if !activation_ok {
        return Some(format!(
            "non-interactive <{tag} role=\"{role}\"> on:keydown handler does not statically verify required keyboard activation keys for role=\"{role}\""
        ));
    }

    None
}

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
            status: "not_run".into(),
            checks: vec![
                Tier2BrowserCheck {
                    id: "WCAG_1_4_4_RESIZE_TEXT_200".into(),
                    wcag_sc: vec!["1.4.4".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_1_4_10_REFLOW_320".into(),
                    wcag_sc: vec!["1.4.10".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_1_4_3_COMPUTED_CONTRAST".into(),
                    wcag_sc: vec!["1.4.3".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_4_7_FOCUS_VISIBLE".into(),
                    wcag_sc: vec!["2.4.7".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_4_11_FOCUS_NOT_OBSCURED".into(),
                    wcag_sc: vec!["2.4.11".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_2_5_8_TARGET_SIZE_24PX".into(),
                    wcag_sc: vec!["2.5.8".into()],
                    status: "not_run".into(),
                    details: None,
                },
                Tier2BrowserCheck {
                    id: "WCAG_4_1_3_STATUS_MESSAGES".into(),
                    wcag_sc: vec!["4.1.3".into()],
                    status: "not_run".into(),
                    details: None,
                },
            ],
        }
    }

    /// Updates a named Tier 2 check result and recomputes the overall Tier 2 status.
    pub fn record_check(&mut self, id: &str, passed: bool, details: impl Into<String>) {
        let status = if passed { "pass" } else { "fail" }.to_owned();
        let details = Some(details.into());
        if let Some(entry) = self.checks.iter_mut().find(|c| c.id == id) {
            entry.status = status;
            entry.details = details;
        }
        if self.checks.iter().any(|c| c.status == "fail") {
            self.status = "fail".into();
        } else if self.checks.iter().all(|c| c.status == "pass") {
            self.status = "pass".into();
        } else if self.checks.iter().any(|c| c.status == "pass") {
            self.status = "partial".into();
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

    // 1. Static layout shell nodes.
    ctx.walk_layout(&program.layout_nodes, &mut has_main, &mut heading_mask);

    // 2. Every actor and every view / surface branch.
    for actor in &ir_program.actors {
        let mut actor_heading = heading_mask;
        if !actor.view.is_empty() {
            let labels = collect_ir_label_targets(&actor.view);
            ctx.walk_ir_nodes(
                &actor.view,
                &actor.name,
                "view",
                &labels,
                false,
                &mut has_main,
                &mut actor_heading,
            );
        }
        for surface in &actor.surfaces {
            let mut surface_heading = heading_mask;
            let labels = collect_ir_label_targets(&surface.view);
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ir_nodes(
                &surface.view,
                &actor.name,
                &branch,
                &labels,
                false,
                &mut has_main,
                &mut surface_heading,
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

    ctx.walk_layout(&program.layout_nodes, &mut has_main, &mut heading_mask);

    for component in &program.components {
        let mut comp_heading = HEADING_NONE_MASK;
        let labels = collect_ast_label_targets(&component.view);
        let owner = format!("component:{}", component.name);
        ctx.walk_ast_nodes(
            &component.view,
            &owner,
            "view",
            &labels,
            false,
            &mut has_main,
            &mut comp_heading,
        );
    }

    for actor in &program.actors {
        let mut actor_heading = heading_mask;
        if !actor.view.is_empty() {
            let labels = collect_ast_label_targets(&actor.view);
            ctx.walk_ast_nodes(
                &actor.view,
                &actor.name,
                "view",
                &labels,
                false,
                &mut has_main,
                &mut actor_heading,
            );
        }
        for surface in &actor.surfaces {
            let mut surface_heading = heading_mask;
            let labels = collect_ast_label_targets(&surface.view);
            let branch = format!("surface:{}", surface.slot);
            ctx.walk_ast_nodes(
                &surface.view,
                &actor.name,
                &branch,
                &labels,
                false,
                &mut has_main,
                &mut surface_heading,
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

fn expr_ref_key_ir(expr: &ir::Expr) -> Option<String> {
    match &expr.kind {
        ir::ExprKind::Reference {
            owner,
            declaration,
            key,
        } => {
            let owner_k = owner
                .as_deref()
                .and_then(expr_ref_key_ir)
                .unwrap_or_default();
            let has_key = if key.is_some() { "[]" } else { "" };
            Some(format!("ref:{owner_k}:{declaration}{has_key}"))
        }
        ir::ExprKind::Source(source_ref) => Some(format!("src:{source_ref:?}")),
        ir::ExprKind::Field(base, f) => expr_ref_key_ir(base).map(|b| format!("{b}.{f}")),
        _ => None,
    }
}

fn expr_ref_key_ast(expr: &ast::Expr) -> Option<String> {
    match &expr.kind {
        ast::ExprKind::Name(n) => Some(n.clone()),
        ast::ExprKind::Field(base, f) => expr_ref_key_ast(base).map(|b| format!("{b}.{f}")),
        ast::ExprKind::Index(base, _) => expr_ref_key_ast(base).map(|b| format!("{b}[]")),
        _ => None,
    }
}

fn collect_ir_label_targets_into(nodes: &[ir::Node], out: &mut LabelTargets) {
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
                    if let Some(id) = attributes.get("for")
                        && !id.is_empty()
                    {
                        out.static_for_ids.insert(id.clone());
                    }
                    if let Some(expr) = dynamic.get("for")
                        && let Some(key) = expr_ref_key_ir(expr)
                    {
                        out.dynamic_for_refs.insert(key);
                    }
                }
                collect_ir_label_targets_into(children, out);
            }
            ir::Node::Fragment { children, .. } | ir::Node::Scope { children, .. } => {
                collect_ir_label_targets_into(children, out);
            }
            ir::Node::If {
                condition, yes, no, ..
            } => match ir_const_bool(condition) {
                Some(true) => collect_ir_label_targets_into(yes, out),
                Some(false) => collect_ir_label_targets_into(no, out),
                None => {
                    let both =
                        collect_ir_label_targets(yes).intersect_with(&collect_ir_label_targets(no));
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

fn collect_ir_label_targets(nodes: &[ir::Node]) -> LabelTargets {
    let mut out = LabelTargets::default();
    collect_ir_label_targets_into(nodes, &mut out);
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
                    for attr in attributes {
                        match attr {
                            ast::Attribute::Static { name, value, .. }
                                if name == "for" && !value.is_empty() =>
                            {
                                out.static_for_ids.insert(value.clone());
                            }
                            ast::Attribute::Dynamic { name, value, .. } if name == "for" => {
                                if let Some(key) = expr_ref_key_ast(value) {
                                    out.dynamic_for_refs.insert(key);
                                }
                            }
                            _ => {}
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
    review: Tier3HumanReviewChecklist,
}

impl<'a> Collector<'a> {
    fn new(program: &'a ast::Program, require_wcag_aa: bool) -> Self {
        Self {
            sources: &program.sources,
            require_wcag_aa,
            diagnostics: Vec::new(),
            findings: Vec::new(),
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

    fn walk_layout(&mut self, nodes: &[LayoutNode], has_main: &mut bool, last_heading: &mut u8) {
        for node in nodes {
            if let LayoutNode::Element {
                tag,
                attributes,
                children,
                span,
            } = node
            {
                let attrs: BTreeMap<&str, &str> = attributes
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                if tag == "main" || attrs.get("role").copied() == Some("main") {
                    *has_main = true;
                }
                self.check_aria_and_tabindex_static(tag, &attrs, *span, "layout", "layout");
                if let Some(level) = wodget_dom_vocab::heading_level(tag) {
                    self.check_heading_level(level, *last_heading, *span, "layout", "layout");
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
                            *span,
                            "layout",
                            "layout",
                        ),
                        Some("") if !hidden => self.emit(
                            "A11Y_IMG_ALT",
                            &["1.1.1"],
                            "<img> has empty alt=\"\" without explicit decorative aria-hidden=\"true\" or role=\"presentation\"",
                            "Add aria-hidden=\"true\" for decorative images, or provide descriptive alt text.",
                            *span,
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
                self.walk_layout(children, has_main, last_heading);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_ir_nodes(
        &mut self,
        nodes: &[ir::Node],
        actor: &str,
        branch: &str,
        labels: &LabelTargets,
        in_label: bool,
        has_main: &mut bool,
        last_heading: &mut u8,
    ) {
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
                        let has_label = attrs
                            .get("aria-label")
                            .is_some_and(|v| !v.trim().is_empty())
                            || dynamic.contains_key("aria-label")
                            || attrs.contains_key("aria-labelledby")
                            || dynamic.contains_key("aria-labelledby")
                            || ir_has_title_child(children);
                        if !decorative && !has_label {
                            self.emit(
                                "A11Y_SVG_LABEL",
                                &["1.1.1"],
                                "<svg> must declare aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                *span,
                                actor,
                                branch,
                            );
                        } else if !decorative && has_label {
                            self.review.alt_texts.push(HumanReviewItem {
                                actor: actor.to_owned(),
                                branch: branch.to_owned(),
                                tag: "svg".into(),
                                text: attrs
                                    .get("aria-label")
                                    .copied()
                                    .unwrap_or("{dynamic}")
                                    .to_owned(),
                                dynamic: dynamic.contains_key("aria-label")
                                    || dynamic.contains_key("aria-labelledby"),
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
                                .and_then(expr_ref_key_ir)
                                .is_some_and(|k| labels.dynamic_for_refs.contains(&k));
                            let aria_labeled = attrs
                                .get("aria-label")
                                .is_some_and(|v| !v.trim().is_empty())
                                || dynamic.contains_key("aria-label")
                                || attrs.contains_key("aria-labelledby")
                                || dynamic.contains_key("aria-labelledby")
                                || attrs.get("title").is_some_and(|v| !v.trim().is_empty());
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

                    // Rule 7: A11Y_CLICKABLE_NON_INTERACTIVE
                    if events.contains_key("click")
                        && !wodget_dom_vocab::is_interactive_html_tag(tag)
                    {
                        let role = attrs.get("role").copied();
                        let composite_managed = matches!(
                            role,
                            Some(
                                "option"
                                    | "treeitem"
                                    | "menuitem"
                                    | "menuitemcheckbox"
                                    | "menuitemradio"
                                    | "tab"
                                    | "gridcell"
                            )
                        );
                        let keyboard_accessible_role = matches!(
                            role,
                            Some("button" | "link" | "checkbox" | "radio" | "switch" | "row")
                        ) && (events.contains_key("keydown")
                            || attrs.contains_key("tabindex")
                            || dynamic.contains_key("tabindex"));
                        if !composite_managed && !keyboard_accessible_role {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                format!("non-interactive <{tag}> handles on:click without native button/link semantics"),
                                format!("Convert <{tag}> to <button type=\"button\"> or <a>, or use an accessible primitive."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    // Collect Tier 3 human-review error/status copy & composite widgets.
                    self.record_review_signals_ir(tag, &attrs, dynamic, children, actor, branch);

                    self.walk_ir_nodes(
                        children,
                        actor,
                        branch,
                        labels,
                        in_label || tag == "label",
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
                            actor,
                            branch,
                            labels,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    Some(false) => {
                        self.walk_ir_nodes(
                            no,
                            actor,
                            branch,
                            labels,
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
                        let yes_labels = labels.union_with(&collect_ir_label_targets(yes));
                        let no_labels = labels.union_with(&collect_ir_label_targets(no));
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ir_nodes(
                            yes,
                            actor,
                            &yes_branch,
                            &yes_labels,
                            in_label,
                            &mut yes_main,
                            &mut yes_heading,
                        );
                        self.walk_ir_nodes(
                            no,
                            actor,
                            &no_branch,
                            &no_labels,
                            in_label,
                            &mut no_main,
                            &mut no_heading,
                        );
                        *has_main = yes_main && no_main;
                        *last_heading = yes_heading | no_heading;
                    }
                },
                ir::Node::Each { children, .. } => {
                    let each_labels = labels.union_with(&collect_ir_label_targets(children));
                    let mut loop_main = *has_main;
                    let mut loop_heading = *last_heading;
                    let loop_branch = format!("{branch}/each");
                    self.walk_ir_nodes(
                        children,
                        actor,
                        &loop_branch,
                        &each_labels,
                        in_label,
                        &mut loop_main,
                        &mut loop_heading,
                    );
                    *last_heading |= loop_heading;
                }
                ir::Node::Fragment { children, .. } | ir::Node::Scope { children, .. } => {
                    self.walk_ir_nodes(
                        children,
                        actor,
                        branch,
                        labels,
                        in_label,
                        has_main,
                        last_heading,
                    );
                }
                ir::Node::Slot { fallback, .. } => {
                    let fb_labels = labels.union_with(&collect_ir_label_targets(fallback));
                    let mut fb_main = *has_main;
                    let mut fb_heading = *last_heading;
                    let fb_branch = format!("{branch}/slot-fallback");
                    self.walk_ir_nodes(
                        fallback,
                        actor,
                        &fb_branch,
                        &fb_labels,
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
        branch: &str,
        labels: &LabelTargets,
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
                            branch,
                            labels,
                            in_label,
                            has_main,
                            last_heading,
                        );
                        continue;
                    }
                    let mut attrs: BTreeMap<&str, &str> = BTreeMap::new();
                    let mut dyn_attrs: BTreeMap<&str, &ast::Expr> = BTreeMap::new();
                    let mut has_click = false;
                    let mut has_keydown = false;
                    for attr in attributes {
                        match attr {
                            ast::Attribute::Static { name, value, .. } => {
                                attrs.insert(name.as_str(), value.as_str());
                            }
                            ast::Attribute::Dynamic { name, value, .. } => {
                                dyn_attrs.insert(name.as_str(), value);
                            }
                            ast::Attribute::Event { event, .. } => {
                                if event == "click" {
                                    has_click = true;
                                }
                                if event == "keydown" || event == "textkeydown" {
                                    has_keydown = true;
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
                        let has_label = attrs
                            .get("aria-label")
                            .is_some_and(|v| !v.trim().is_empty())
                            || dyn_attrs.contains_key("aria-label")
                            || attrs.contains_key("aria-labelledby")
                            || dyn_attrs.contains_key("aria-labelledby")
                            || ast_has_title_child(children);
                        if !decorative && !has_label {
                            self.emit(
                                "A11Y_SVG_LABEL",
                                &["1.1.1"],
                                "<svg> must declare aria-label, aria-labelledby, <title>, or aria-hidden=\"true\"",
                                "Add aria-hidden=\"true\" for decorative icon SVGs, or add aria-label=\"...\".",
                                *span,
                                actor,
                                branch,
                            );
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
                            let aria_labeled = attrs
                                .get("aria-label")
                                .is_some_and(|v| !v.trim().is_empty())
                                || dyn_attrs.contains_key("aria-label")
                                || attrs.contains_key("aria-labelledby")
                                || dyn_attrs.contains_key("aria-labelledby")
                                || attrs.get("title").is_some_and(|v| !v.trim().is_empty());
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
                        let composite_managed = matches!(
                            role,
                            Some(
                                "option"
                                    | "treeitem"
                                    | "menuitem"
                                    | "menuitemcheckbox"
                                    | "menuitemradio"
                                    | "tab"
                                    | "gridcell"
                            )
                        );
                        let keyboard_accessible_role = matches!(
                            role,
                            Some("button" | "link" | "checkbox" | "radio" | "switch" | "row")
                        ) && (has_keydown
                            || attrs.contains_key("tabindex")
                            || dyn_attrs.contains_key("tabindex"));
                        if !composite_managed && !keyboard_accessible_role {
                            self.emit(
                                "A11Y_CLICKABLE_NON_INTERACTIVE",
                                &["2.1.1", "4.1.2"],
                                format!("non-interactive <{tag}> handles on:click without native button/link semantics"),
                                format!("Convert <{tag}> to <button type=\"button\"> or <a>, or use an accessible primitive."),
                                *span,
                                actor,
                                branch,
                            );
                        }
                    }

                    self.walk_ast_nodes(
                        children,
                        actor,
                        branch,
                        labels,
                        in_label || tag == "label",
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
                            branch,
                            labels,
                            in_label,
                            has_main,
                            last_heading,
                        );
                    }
                    Some(false) => {
                        self.walk_ast_nodes(
                            no,
                            actor,
                            branch,
                            labels,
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
                        let yes_branch = format!("{branch}/if:then");
                        let no_branch = format!("{branch}/if:else");
                        self.walk_ast_nodes(
                            yes,
                            actor,
                            &yes_branch,
                            &yes_labels,
                            in_label,
                            &mut yes_main,
                            &mut yes_heading,
                        );
                        self.walk_ast_nodes(
                            no,
                            actor,
                            &no_branch,
                            &no_labels,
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
                    let mut loop_main = *has_main;
                    let mut loop_heading = *last_heading;
                    let loop_branch = format!("{branch}/each");
                    self.walk_ast_nodes(
                        children,
                        actor,
                        &loop_branch,
                        &each_labels,
                        in_label,
                        &mut loop_main,
                        &mut loop_heading,
                    );
                    *last_heading |= loop_heading;
                }
                ast::Node::Outlet { children, .. } => {
                    self.walk_ast_nodes(
                        children,
                        actor,
                        branch,
                        labels,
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
        if program.tokens.is_empty() {
            return;
        }
        let themes = tokens::resolve_themes(&program.tokens);
        type ThemeEntry<'b> = (
            &'static str,
            &'b BTreeMap<String, RgbColor>,
            &'b BTreeMap<String, Span>,
        );
        let mut theme_list: Vec<ThemeEntry<'_>> =
            vec![("light", &themes.light_colors, &themes.light_spans)];
        if themes.has_dark {
            theme_list.push(("dark", &themes.dark_colors, &themes.dark_spans));
        }

        // 1. Semantic token pairs in each color scheme (`--text` on `--bg`/`--surface`,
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

        for (scheme_name, colors, spans) in &theme_list {
            for &(fg_name, bg_name, min_ratio, kind) in semantic_pairs {
                if let (Some(&fg), Some(&bg)) = (colors.get(fg_name), colors.get(bg_name)) {
                    let ratio = tokens::contrast_ratio(fg, bg);
                    if ratio + 1e-9 < min_ratio {
                        let span = spans
                            .get(fg_name)
                            .or_else(|| themes.light_spans.get(fg_name))
                            .copied()
                            .unwrap_or(program.span);
                        let hint = suggest_contrast_fix(fg_name, bg, min_ratio, colors);
                        self.emit(
                            "A11Y_TOKEN_CONTRAST",
                            &["1.4.3", "1.4.11"],
                            format!(
                                "{scheme_name} theme token `{fg_name}` ({}) on `{bg_name}` ({}) has contrast {ratio:.2}:1, below {min_ratio:.1}:1 for {kind}",
                                tokens::format_hex(fg),
                                tokens::format_hex(bg),
                            ),
                            hint,
                            span,
                            "tokens",
                            scheme_name,
                        );
                    }
                }
            }

            // 2. Explicit CSS rules combining foreground `color` (or `border-color`/`border`)
            //    and `background`/`background-color` that resolve statically via tokens.
            for style in &program.styles {
                if style.keyframes.is_some() || style.parameter.is_some() {
                    continue;
                }
                let bg_val = style
                    .properties
                    .iter()
                    .rev()
                    .find(|(k, _)| matches!(k.as_str(), "background-color" | "background"))
                    .map(|(_, v)| v.as_str());
                let fg_val = style
                    .properties
                    .iter()
                    .rev()
                    .find(|(k, _)| k == "color")
                    .map(|(_, v)| v.as_str());
                let border_val = style
                    .properties
                    .iter()
                    .rev()
                    .find(|(k, _)| matches!(k.as_str(), "border-color" | "border"))
                    .map(|(_, v)| v.as_str());

                let resolved_bg = bg_val.and_then(|v| resolve_css_color(v, colors));
                let uses_token = |v: Option<&str>| v.is_some_and(|s| s.contains("var(--"));

                if let (Some(fg_raw), Some(bg_color)) = (fg_val, resolved_bg)
                    && (uses_token(fg_val) || uses_token(bg_val))
                    && let Some(fg_color) = resolve_css_color(fg_raw, colors)
                {
                    let large = is_large_text_rule(&style.properties);
                    let min_ratio = if large { 3.0 } else { 4.5 };
                    let ratio = tokens::contrast_ratio(fg_color, bg_color);
                    if ratio + 1e-9 < min_ratio {
                        let hint = suggest_contrast_fix(fg_raw, bg_color, min_ratio, colors);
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
                            style.span,
                            "style",
                            scheme_name,
                        );
                    }
                }

                if let (Some(b_raw), Some(bg_color)) = (border_val, resolved_bg)
                    && (uses_token(border_val) || uses_token(bg_val))
                    && let Some(b_color) = resolve_border_color(b_raw, colors)
                {
                    let ratio = tokens::contrast_ratio(b_color, bg_color);
                    if ratio + 1e-9 < 3.0 {
                        let hint = suggest_contrast_fix(b_raw, bg_color, 3.0, colors);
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
                            style.span,
                            "style",
                            scheme_name,
                        );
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
                Tier1RuleSummary {
                    code: spec.code.to_owned(),
                    wcag_sc: spec.wcag_sc.iter().map(|s| (*s).to_owned()).collect(),
                    level: spec.level.to_owned(),
                    status: if violations == 0 { "pass" } else { "fail" }.to_owned(),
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
                passed: violation_count == 0,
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

fn ir_has_title_child(nodes: &[ir::Node]) -> bool {
    nodes
        .iter()
        .any(|n| matches!(n, ir::Node::Element { tag, .. } if tag == "title"))
}

fn ast_has_title_child(nodes: &[ast::Node]) -> bool {
    nodes
        .iter()
        .any(|n| matches!(n, ast::Node::Element { tag, .. } if tag == "title"))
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
        ir::ExprKind::Literal(Value::Null) => (false, String::new(), false),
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
    if let Some(&label) = attrs.get("aria-label")
        && !label.trim().is_empty()
    {
        return (true, label.trim().to_owned(), false);
    }
    if let Some(expr) = dynamic.get("aria-label") {
        let (ok, t, _) = ir_expr_guarantees_name(expr, 0);
        if ok {
            return (
                true,
                if t.is_empty() {
                    "{dynamic aria-label}".into()
                } else {
                    t
                },
                true,
            );
        }
    }
    if attrs.contains_key("aria-labelledby") || dynamic.contains_key("aria-labelledby") {
        return (true, "{aria-labelledby}".into(), true);
    }
    if let Some(&title) = attrs.get("title")
        && !title.trim().is_empty()
    {
        return (true, title.trim().to_owned(), false);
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
        ast::ExprKind::Literal(Value::Null) => (false, String::new(), false),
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
    if let Some(&label) = attrs.get("aria-label")
        && !label.trim().is_empty()
    {
        return (true, label.trim().to_owned(), false);
    }
    if let Some(expr) = dynamic.get("aria-label") {
        let (ok, t, _) = ast_expr_guarantees_name(expr, 0);
        if ok {
            return (
                true,
                if t.is_empty() {
                    "{dynamic aria-label}".into()
                } else {
                    t
                },
                true,
            );
        }
    }
    if attrs.contains_key("aria-labelledby") || dynamic.contains_key("aria-labelledby") {
        return (true, "{aria-labelledby}".into(), true);
    }
    if let Some(&title) = attrs.get("title")
        && !title.trim().is_empty()
    {
        return (true, title.trim().to_owned(), false);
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

fn resolve_css_color(raw: &str, theme: &BTreeMap<String, RgbColor>) -> Option<RgbColor> {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix("var(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (var_name, fallback) = match inner.split_once(',') {
            Some((name, fb)) => (name.trim(), Some(fb.trim())),
            None => (inner.trim(), None),
        };
        return theme
            .get(var_name)
            .copied()
            .or_else(|| fallback.and_then(|fb| resolve_css_color(fb, theme)));
    }
    tokens::parse_static_color(trimmed)
}

fn resolve_border_color(raw: &str, theme: &BTreeMap<String, RgbColor>) -> Option<RgbColor> {
    if let Some(c) = resolve_css_color(raw, theme) {
        return Some(c);
    }
    // `border: 1px solid var(--border)` -> inspect last token
    raw.split_whitespace()
        .last()
        .and_then(|tok| resolve_css_color(tok, theme))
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

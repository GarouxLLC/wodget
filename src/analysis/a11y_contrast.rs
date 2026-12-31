//! Static CSS contrast analysis with real selector matching, specificity,
//! source order, scope/containment boundaries, two-layer root (`:root` vs
//! `body`) computed-value inheritance, memoization, and deterministic work
//! budgeting (`P1-02`, `P1-04`).

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    ast::{self, LayoutNode, RgbColor, Span, Value},
    backends::web::styles::{scoped, syntax, tokens},
    ir,
};

use super::a11y::UnresolvedContrastReview;

/// Default deterministic work budget (recursive resolution steps + candidate
/// evaluations) per analysis run.
pub const DEFAULT_CONTRAST_WORK_BUDGET: usize = 8_192;

/// Deterministic work counters returned by contrast analysis for testing and
/// auditability (`P1-04`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContrastWorkStats {
    pub resolution_steps: usize,
    pub cache_hits: usize,
    pub candidate_steps: usize,
    pub budget_exhausted: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ContrastEmission {
    pub message: String,
    pub quick_fix: String,
    pub span: Span,
    pub actor: String,
    pub branch: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ContrastOutcome {
    pub emissions: Vec<ContrastEmission>,
    pub unresolved: Vec<UnresolvedContrastReview>,
    pub stats: ContrastWorkStats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Specificity(u32, u32, u32);

impl Specificity {
    const ZERO: Self = Self(0, 0, 0);
    const ROOT_PSEUDO: Self = Self(0, 1, 0);

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1, self.2 + other.2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CascadeRank {
    specificity: Specificity,
    source_order: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AttrMatcher {
    Exists(String),
    Exact { name: String, value: String },
    Other(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CompoundSelector {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    attrs: Vec<AttrMatcher>,
    is_root: bool,
    negations: Vec<CompoundSelector>,
    has_dynamic_pseudo: bool,
    has_pseudo_element: bool,
    scope_token: Option<String>,
    slot_attr: Option<String>,
    compartment_attr: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComplexSelector {
    parts: Vec<(Option<Combinator>, CompoundSelector)>,
    specificity: Specificity,
    has_pseudo_element: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchResult {
    Always,
    Conditional,
    Never,
}

impl MatchResult {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Never, _) | (_, Self::Never) => Self::Never,
            (Self::Always, Self::Always) => Self::Always,
            _ => Self::Conditional,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Always, _) | (_, Self::Always) => Self::Always,
            (Self::Conditional, _) | (_, Self::Conditional) => Self::Conditional,
            (Self::Never, Self::Never) => Self::Never,
        }
    }
}

#[derive(Clone, Debug)]
enum ClassSet {
    /// Exact set of classes guaranteed on every branch and all possible classes.
    Exact {
        guaranteed: BTreeSet<String>,
        possible: BTreeSet<String>,
    },
    /// Contains static guaranteed classes plus an arbitrary unknown dynamic class expression.
    Unknown { guaranteed: BTreeSet<String> },
}

impl ClassSet {
    fn from_static(raw: Option<&str>) -> Self {
        let mut set = BTreeSet::new();
        if let Some(s) = raw {
            for cls in s.split_whitespace() {
                if !cls.is_empty() {
                    set.insert(cls.to_owned());
                }
            }
        }
        Self::Exact {
            guaranteed: set.clone(),
            possible: set,
        }
    }

    fn match_class(&self, cls: &str) -> MatchResult {
        match self {
            Self::Exact {
                guaranteed,
                possible,
            } => {
                if guaranteed.contains(cls) {
                    MatchResult::Always
                } else if possible.contains(cls) {
                    MatchResult::Conditional
                } else {
                    MatchResult::Never
                }
            }
            Self::Unknown { guaranteed } => {
                if guaranteed.contains(cls) {
                    MatchResult::Always
                } else {
                    MatchResult::Conditional
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ElemNode {
    tag: String,
    is_root: bool,
    static_id: Option<String>,
    has_dynamic_id: bool,
    classes: ClassSet,
    static_attrs: BTreeMap<String, String>,
    dynamic_attrs: BTreeSet<String>,
    scope_token: Option<String>,
}

impl ElemNode {
    fn html_root() -> Self {
        Self {
            tag: "html".into(),
            is_root: true,
            static_id: None,
            has_dynamic_id: false,
            classes: ClassSet::from_static(None),
            static_attrs: BTreeMap::new(),
            dynamic_attrs: BTreeSet::new(),
            scope_token: None,
        }
    }

    fn body() -> Self {
        Self {
            tag: "body".into(),
            is_root: false,
            static_id: None,
            has_dynamic_id: false,
            classes: ClassSet::from_static(None),
            static_attrs: BTreeMap::new(),
            dynamic_attrs: BTreeSet::new(),
            scope_token: None,
        }
    }

    fn actor_slot(slot_name: &str) -> Self {
        let mut static_attrs = BTreeMap::new();
        static_attrs.insert("data-wodget-slot".into(), slot_name.to_owned());
        Self {
            tag: "div".into(),
            is_root: false,
            static_id: None,
            has_dynamic_id: false,
            classes: ClassSet::from_static(None),
            static_attrs,
            dynamic_attrs: BTreeSet::new(),
            scope_token: None,
        }
    }

    fn actor_compartment(actor_name: &str) -> Self {
        let mut static_attrs = BTreeMap::new();
        static_attrs.insert("data-compartment".into(), actor_name.to_owned());
        Self {
            tag: "div".into(),
            is_root: false,
            static_id: None,
            has_dynamic_id: false,
            classes: ClassSet::from_static(None),
            static_attrs,
            dynamic_attrs: BTreeSet::new(),
            scope_token: None,
        }
    }
}

struct CompiledRule {
    rule_idx: usize,
    source_order: usize,
    raw_selector: String,
    scope_actor: String,
    scheme_filter: SchemeFilter,
    is_conditional: bool,
    selectors: Vec<ComplexSelector>,
    custom_props: Vec<(String, String, Span)>,
    color: Option<(String, Span)>,
    background: Option<(String, Span)>,
    border: Option<(String, Span)>,
    font_size: Option<String>,
    font_weight: Option<String>,
}

impl CompiledRule {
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
struct WinningProp {
    rank: CascadeRank,
    value: String,
    span: Span,
    selector: String,
    scope_actor: String,
    rule_idx: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CondProp {
    rank: CascadeRank,
    value: String,
    selector: String,
    reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct EnvId(usize);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct EnvKey {
    parent: Option<EnvId>,
    local_uncond: BTreeMap<String, String>,
    local_cond: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug)]
struct ContrastEnv {
    parent: Option<EnvId>,
    local_uncond: BTreeMap<String, WinningProp>,
    local_cond: BTreeMap<String, Vec<CondProp>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ResolvedColor {
    Static(RgbColor),
    Undefined(String),
    Ambiguous(String),
    Unresolved(String),
}

#[derive(Clone, Debug)]
struct ResolvedPaint {
    color: ResolvedColor,
    raw: String,
    span: Span,
    selector: String,
    scope_actor: String,
    uses_var: bool,
    is_conditional: bool,
}

#[derive(Clone, Debug)]
struct FontState {
    font_px: Option<f64>,
    bold: bool,
}

impl FontState {
    fn is_large(&self) -> bool {
        match self.font_px {
            Some(px) if px >= 24.0 => true,
            Some(px) if self.bold && px >= 18.66 => true,
            _ => false,
        }
    }

    fn apply(&self, font_size: Option<&str>, font_weight: Option<&str>) -> Self {
        let mut next = self.clone();
        if let Some(v) = font_size
            && let Some(px) = parse_font_size_px(v)
        {
            next.font_px = Some(px);
        }
        if let Some(v) = font_weight {
            let trimmed = v.trim();
            next.bold = trimmed.eq_ignore_ascii_case("bold")
                || trimmed.parse::<u16>().is_ok_and(|w| w >= 700);
        }
        next
    }
}

fn parse_font_size_px(v: &str) -> Option<f64> {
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
}

struct SchemeEvaluator<'a> {
    scheme: ColorScheme,
    rules: &'a [CompiledRule],
    envs: Vec<ContrastEnv>,
    env_intern: BTreeMap<EnvKey, EnvId>,
    var_memo: BTreeMap<(EnvId, String), ResolvedColor>,
    stats: &'a mut ContrastWorkStats,
    budget: usize,
    root_static_colors: BTreeMap<String, RgbColor>,
    visited_rules: BTreeSet<usize>,
    seen_emissions: BTreeSet<(String, usize, usize, Option<usize>, String, String)>,
    seen_unresolved: BTreeSet<(String, String, String, String)>,
    emissions: &'a mut Vec<ContrastEmission>,
    unresolved: &'a mut Vec<UnresolvedContrastReview>,
}

impl<'a> SchemeEvaluator<'a> {
    fn new(
        scheme: ColorScheme,
        rules: &'a [CompiledRule],
        stats: &'a mut ContrastWorkStats,
        budget: usize,
        emissions: &'a mut Vec<ContrastEmission>,
        unresolved: &'a mut Vec<UnresolvedContrastReview>,
    ) -> Self {
        Self {
            scheme,
            rules,
            envs: Vec::new(),
            env_intern: BTreeMap::new(),
            var_memo: BTreeMap::new(),
            stats,
            budget,
            root_static_colors: BTreeMap::new(),
            visited_rules: BTreeSet::new(),
            seen_emissions: BTreeSet::new(),
            seen_unresolved: BTreeSet::new(),
            emissions,
            unresolved,
        }
    }

    fn intern_env(
        &mut self,
        parent: Option<EnvId>,
        local_uncond: BTreeMap<String, WinningProp>,
        local_cond: BTreeMap<String, Vec<CondProp>>,
    ) -> EnvId {
        if local_uncond.is_empty()
            && local_cond.is_empty()
            && let Some(p) = parent
        {
            return p;
        }
        let key = EnvKey {
            parent,
            local_uncond: local_uncond
                .iter()
                .map(|(k, v)| (k.clone(), v.value.clone()))
                .collect(),
            local_cond: local_cond
                .iter()
                .map(|(k, vs)| {
                    let mut vals: Vec<String> = vs.iter().map(|c| c.value.clone()).collect();
                    vals.sort();
                    vals.dedup();
                    (k.clone(), vals)
                })
                .collect(),
        };
        if let Some(&id) = self.env_intern.get(&key) {
            return id;
        }
        let id = EnvId(self.envs.len());
        self.envs.push(ContrastEnv {
            parent,
            local_uncond,
            local_cond,
        });
        self.env_intern.insert(key, id);
        id
    }

    fn charge_resolution(&mut self) -> Result<(), ResolvedColor> {
        self.stats.resolution_steps += 1;
        if self.stats.resolution_steps + self.stats.candidate_steps > self.budget {
            self.stats.budget_exhausted = true;
            return Err(ResolvedColor::Unresolved(format!(
                "static CSS contrast analysis exceeded deterministic resolution budget ({} steps)",
                self.budget
            )));
        }
        Ok(())
    }

    fn charge_candidate(&mut self) -> Result<(), ResolvedColor> {
        self.stats.candidate_steps += 1;
        if self.stats.resolution_steps + self.stats.candidate_steps > self.budget {
            self.stats.budget_exhausted = true;
            return Err(ResolvedColor::Unresolved(format!(
                "static CSS contrast analysis exceeded deterministic resolution budget ({} steps)",
                self.budget
            )));
        }
        Ok(())
    }

    fn resolve_var_top(&mut self, env_id: EnvId, var_name: &str) -> ResolvedColor {
        let mut active = BTreeSet::new();
        let (res, _) = self.resolve_var(env_id, var_name, 0, &mut active);
        match res {
            ResolvedColor::Undefined(name) => {
                ResolvedColor::Unresolved(format!("undefined CSS custom property `{name}`"))
            }
            other => other,
        }
    }

    fn resolve_color_top(&mut self, env_id: EnvId, raw: &str) -> ResolvedColor {
        let mut active = BTreeSet::new();
        let (res, _) = self.resolve_expr(env_id, raw, 0, &mut active);
        match res {
            ResolvedColor::Undefined(name) => {
                ResolvedColor::Unresolved(format!("undefined CSS custom property `{name}`"))
            }
            other => other,
        }
    }

    fn resolve_background_top(&mut self, env_id: EnvId, raw: &str) -> Option<ResolvedColor> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        let direct = self.resolve_color_top(env_id, trimmed);
        if matches!(
            direct,
            ResolvedColor::Static(_) | ResolvedColor::Ambiguous(_)
        ) {
            return Some(direct);
        }
        if let Ok(words) = crate::backends::web::styles::balanced_words(trimmed)
            && words.len() == 1
        {
            let single = words[0].trim();
            if single.eq_ignore_ascii_case("transparent") || single.eq_ignore_ascii_case("none") {
                return None;
            }
            return Some(self.resolve_color_top(env_id, single));
        }
        if self.stats.budget_exhausted {
            return Some(direct);
        }
        Some(ResolvedColor::Unresolved(format!(
            "unsupported or non-opaque background `{trimmed}` for static contrast"
        )))
    }

    fn resolve_border_top(&mut self, env_id: EnvId, raw: &str) -> ResolvedColor {
        let trimmed = raw.trim();
        let direct = self.resolve_color_top(env_id, trimmed);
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
            return self.resolve_color_top(env_id, last);
        }
        if self.stats.budget_exhausted {
            return direct;
        }
        ResolvedColor::Unresolved(format!(
            "unsupported or non-opaque border color `{trimmed}` for static contrast"
        ))
    }

    /// Resolves `var_name` inside `env_id` respecting CSS computed-value
    /// inheritance:
    /// - If `var_name` is NOT declared locally on `env_id`, delegates strictly
    ///   to `env.parent` (never re-evaluating ancestor aliases against local
    ///   overrides on `env_id`).
    /// - Completed, non-cyclic, non-budget-exhausted results are memoized per
    ///   `(EnvId, var_name)` so diamond aliases and shared ancestors evaluate
    ///   each subproblem once.
    fn resolve_var(
        &mut self,
        env_id: EnvId,
        var_name: &str,
        depth: usize,
        active: &mut BTreeSet<(EnvId, String)>,
    ) -> (ResolvedColor, bool) {
        let memo_key = (env_id, var_name.to_owned());
        if let Some(cached) = self.var_memo.get(&memo_key) {
            self.stats.cache_hits += 1;
            return (cached.clone(), false);
        }
        if let Err(budget_err) = self.charge_resolution() {
            return (budget_err, false);
        }
        if depth > crate::limits::css_variable_depth() {
            return (
                ResolvedColor::Unresolved("CSS variable resolution exceeded depth limit".into()),
                true,
            );
        }

        let parent = self.envs[env_id.0].parent;
        let local_uncond_val = self.envs[env_id.0]
            .local_uncond
            .get(var_name)
            .map(|p| p.value.clone());
        let local_cond_vals: Vec<(String, String)> = self.envs[env_id.0]
            .local_cond
            .get(var_name)
            .map(|list| {
                let mut seen = BTreeSet::new();
                let mut out = Vec::new();
                for c in list {
                    if seen.insert(c.value.clone()) {
                        out.push((c.value.clone(), c.reason.clone()));
                    }
                }
                out
            })
            .unwrap_or_default();

        // Not declared locally on this element -> inherit ancestor's ALREADY-COMPUTED value.
        if local_uncond_val.is_none() && local_cond_vals.is_empty() {
            let (res, hit_incomplete) = match parent {
                Some(p) => self.resolve_var(p, var_name, depth, active),
                None => (ResolvedColor::Undefined(var_name.to_owned()), false),
            };
            if !hit_incomplete && !self.stats.budget_exhausted {
                self.var_memo.insert(memo_key, res.clone());
            }
            return (res, hit_incomplete);
        }

        // Declared locally (unconditionally and/or conditionally) on `env_id`.
        if !active.insert(memo_key.clone()) {
            return (
                ResolvedColor::Unresolved(format!(
                    "cyclic CSS custom property reference `{var_name}`"
                )),
                true,
            );
        }

        let (base, mut hit_incomplete) = match local_uncond_val {
            Some(val) => self.resolve_expr(env_id, &val, depth, active),
            None => match parent {
                Some(p) => self.resolve_var(p, var_name, depth, active),
                None => (ResolvedColor::Undefined(var_name.to_owned()), false),
            },
        };

        let mut final_res = base.clone();
        if !self.stats.budget_exhausted && !local_cond_vals.is_empty() {
            let mut distinct_seen: Vec<ResolvedColor> = vec![base.clone()];
            for (cand_val, cand_reason) in &local_cond_vals {
                if let Err(budget_err) = self.charge_candidate() {
                    final_res = budget_err;
                    break;
                }
                let (cand_res, c_incomplete) = self.resolve_expr(env_id, cand_val, depth, active);
                hit_incomplete |= c_incomplete;
                if self.stats.budget_exhausted {
                    final_res = cand_res;
                    break;
                }
                if !distinct_seen.contains(&cand_res) {
                    distinct_seen.push(cand_res);
                }
                if distinct_seen.len() > 1 || matches!(base, ResolvedColor::Undefined(_)) {
                    final_res = ResolvedColor::Ambiguous(format!(
                        "custom property `{var_name}` has conditional/ambiguous override ({cand_reason})"
                    ));
                    break;
                }
            }
        }

        active.remove(&memo_key);
        if !hit_incomplete && !self.stats.budget_exhausted {
            self.var_memo.insert(memo_key, final_res.clone());
        }
        (final_res, hit_incomplete)
    }

    fn resolve_expr(
        &mut self,
        env_id: EnvId,
        raw: &str,
        depth: usize,
        active: &mut BTreeSet<(EnvId, String)>,
    ) -> (ResolvedColor, bool) {
        if let Err(budget_err) = self.charge_resolution() {
            return (budget_err, false);
        }
        if depth > crate::limits::css_variable_depth() {
            return (
                ResolvedColor::Unresolved("CSS variable resolution exceeded depth limit".into()),
                true,
            );
        }
        let trimmed = raw.trim();
        if let Some(c) = tokens::parse_static_color(trimmed) {
            return (ResolvedColor::Static(c), false);
        }
        if let Some((var_name, fallback)) = tokens::parse_single_var_call(trimmed) {
            let (var_res, hit_incomplete) = self.resolve_var(env_id, var_name, depth + 1, active);
            if self.stats.budget_exhausted {
                return (var_res, hit_incomplete);
            }
            if matches!(var_res, ResolvedColor::Undefined(_))
                && let Some(fb) = fallback
            {
                let (fb_res, fb_incomplete) = self.resolve_expr(env_id, fb, depth + 1, active);
                return (fb_res, hit_incomplete || fb_incomplete);
            }
            return (var_res, hit_incomplete);
        }
        (
            ResolvedColor::Unresolved(format!(
                "non-opaque or unsupported static color `{trimmed}`"
            )),
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_low_contrast(
        &mut self,
        message: String,
        quick_fix: String,
        span: Span,
        actor: String,
        branch: String,
        fg_hex: String,
        bg_hex: String,
    ) {
        let key = (
            self.scheme.as_str().to_owned(),
            span.line,
            span.column,
            span.file,
            fg_hex,
            bg_hex,
        );
        if self.seen_emissions.insert(key) {
            self.emissions.push(ContrastEmission {
                message,
                quick_fix,
                span,
                actor,
                branch,
            });
        }
    }

    fn record_unresolved(
        &mut self,
        subject: String,
        foreground: String,
        background: String,
        reason: String,
        wcag_sc: Vec<String>,
    ) {
        let scheme_name = self.scheme.as_str();
        let key = (
            scheme_name.to_owned(),
            subject.clone(),
            foreground.clone(),
            background.clone(),
        );
        if self.seen_unresolved.insert(key) {
            self.unresolved.push(UnresolvedContrastReview {
                scheme: scheme_name.to_owned(),
                subject,
                foreground,
                background,
                reason,
                wcag_sc,
            });
        }
    }

    fn match_element_declarations(
        &mut self,
        stack: &[ElemNode],
        preceding_siblings: &[ElemNode],
    ) -> MatchedElementDecls {
        let mut out = MatchedElementDecls::default();
        let Some(target) = stack.last() else {
            return out;
        };

        for rule in self.rules {
            if !rule.active_in(self.scheme) {
                continue;
            }
            // Match each selector group in the rule and keep the highest-specificity
            // unconditional match and highest-specificity conditional match.
            let mut best_always: Option<Specificity> = None;
            let mut best_cond: Option<Specificity> = None;
            for sel in &rule.selectors {
                if sel.has_pseudo_element {
                    continue;
                }
                // Fast pre-filter on rightmost scope token / tag before charging candidate work.
                if let Some((_, last_comp)) = sel.parts.last() {
                    if let Some(req_tok) = &last_comp.scope_token
                        && target.scope_token.as_deref() != Some(req_tok.as_str())
                    {
                        continue;
                    }
                    if let Some(req_tag) = &last_comp.tag
                        && target.tag != *req_tag
                    {
                        continue;
                    }
                    if last_comp.is_root && !target.is_root {
                        continue;
                    }
                }
                let mut m = match_complex_selector(sel, stack, preceding_siblings);
                if rule.is_conditional && m == MatchResult::Always {
                    m = MatchResult::Conditional;
                }
                match m {
                    MatchResult::Always => {
                        best_always = Some(match best_always {
                            Some(prev) if prev >= sel.specificity => prev,
                            _ => sel.specificity,
                        });
                    }
                    MatchResult::Conditional => {
                        best_cond = Some(match best_cond {
                            Some(prev) if prev >= sel.specificity => prev,
                            _ => sel.specificity,
                        });
                    }
                    MatchResult::Never => {}
                }
            }

            if let Some(spec) = best_always {
                let rank = CascadeRank {
                    specificity: spec,
                    source_order: rule.source_order,
                };
                out.matched_rule_indices.push(rule.rule_idx);
                for (name, val, span) in &rule.custom_props {
                    let replace = out
                        .custom_uncond
                        .get(name)
                        .is_none_or(|prev| rank >= prev.rank);
                    if replace {
                        out.custom_uncond.insert(
                            name.clone(),
                            WinningProp {
                                rank,
                                value: val.clone(),
                                span: *span,
                                selector: rule.raw_selector.clone(),
                                scope_actor: rule.scope_actor.clone(),
                                rule_idx: Some(rule.rule_idx),
                            },
                        );
                    }
                }
                if let Some((val, span)) = &rule.color
                    && out.color_uncond.as_ref().is_none_or(|p| rank >= p.rank)
                {
                    out.color_uncond = Some(WinningProp {
                        rank,
                        value: val.clone(),
                        span: *span,
                        selector: rule.raw_selector.clone(),
                        scope_actor: rule.scope_actor.clone(),
                        rule_idx: Some(rule.rule_idx),
                    });
                }
                if let Some((val, span)) = &rule.background
                    && out.bg_uncond.as_ref().is_none_or(|p| rank >= p.rank)
                {
                    out.bg_uncond = Some(WinningProp {
                        rank,
                        value: val.clone(),
                        span: *span,
                        selector: rule.raw_selector.clone(),
                        scope_actor: rule.scope_actor.clone(),
                        rule_idx: Some(rule.rule_idx),
                    });
                }
                if let Some((val, span)) = &rule.border
                    && out.border_uncond.as_ref().is_none_or(|p| rank >= p.rank)
                {
                    out.border_uncond = Some(WinningProp {
                        rank,
                        value: val.clone(),
                        span: *span,
                        selector: rule.raw_selector.clone(),
                        scope_actor: rule.scope_actor.clone(),
                        rule_idx: Some(rule.rule_idx),
                    });
                }
                if let Some(fs) = &rule.font_size
                    && out.font_size.as_ref().is_none_or(|(r, _)| rank >= *r)
                {
                    out.font_size = Some((rank, fs.clone()));
                }
                if let Some(fw) = &rule.font_weight
                    && out.font_weight.as_ref().is_none_or(|(r, _)| rank >= *r)
                {
                    out.font_weight = Some((rank, fw.clone()));
                }
            }

            if let Some(spec) = best_cond {
                let rank = CascadeRank {
                    specificity: spec,
                    source_order: rule.source_order,
                };
                out.matched_rule_indices.push(rule.rule_idx);
                let reason = if rule.is_conditional {
                    format!("conditional @media/@container rule `{}`", rule.raw_selector)
                } else {
                    format!(
                        "conditional selector match on `{}` (dynamic class/state/pseudo)",
                        rule.raw_selector
                    )
                };
                for (name, val, _) in &rule.custom_props {
                    out.custom_cond
                        .entry(name.clone())
                        .or_default()
                        .push(CondProp {
                            rank,
                            value: val.clone(),
                            selector: rule.raw_selector.clone(),
                            reason: reason.clone(),
                        });
                }
                if let Some((val, _)) = &rule.color {
                    out.color_cond.push(CondProp {
                        rank,
                        value: val.clone(),
                        selector: rule.raw_selector.clone(),
                        reason: reason.clone(),
                    });
                }
                if let Some((val, _)) = &rule.background {
                    out.bg_cond.push(CondProp {
                        rank,
                        value: val.clone(),
                        selector: rule.raw_selector.clone(),
                        reason: reason.clone(),
                    });
                }
                if let Some((val, _)) = &rule.border {
                    out.border_cond.push(CondProp {
                        rank,
                        value: val.clone(),
                        selector: rule.raw_selector.clone(),
                        reason: reason.clone(),
                    });
                }
            }
        }

        // Filter out conditional custom properties strictly beaten in specificity/source
        // order by an unconditional declaration on the SAME element.
        for (name, cands) in &mut out.custom_cond {
            if let Some(win) = out.custom_uncond.get(name) {
                cands.retain(|c| c.rank >= win.rank);
            }
        }
        out.custom_cond.retain(|_, v| !v.is_empty());

        if let Some(win) = &out.color_uncond {
            out.color_cond.retain(|c| c.rank >= win.rank);
        }
        if let Some(win) = &out.bg_uncond {
            out.bg_cond.retain(|c| c.rank >= win.rank);
        }
        if let Some(win) = &out.border_uncond {
            out.border_cond.retain(|c| c.rank >= win.rank);
        }

        out
    }

    fn resolve_paint_with_cond(
        &mut self,
        env_id: EnvId,
        uncond: Option<&WinningProp>,
        conds: &[CondProp],
        inherited: Option<&ResolvedPaint>,
        kind: PaintKind,
    ) -> Option<ResolvedPaint> {
        let base_paint = match uncond {
            Some(win) => {
                let uses_var = tokens::has_var_reference(&win.value);
                let resolved_opt = match kind {
                    PaintKind::Color => Some(self.resolve_color_top(env_id, &win.value)),
                    PaintKind::Background => self.resolve_background_top(env_id, &win.value),
                    PaintKind::Border => Some(self.resolve_border_top(env_id, &win.value)),
                };
                match resolved_opt {
                    Some(color) => Some(ResolvedPaint {
                        color,
                        raw: win.value.clone(),
                        span: win.span,
                        selector: win.selector.clone(),
                        scope_actor: win.scope_actor.clone(),
                        uses_var,
                        is_conditional: false,
                    }),
                    None => inherited.cloned(),
                }
            }
            None => inherited.cloned(),
        };

        if conds.is_empty() {
            return base_paint;
        }

        let mut dedup_conds: Vec<&CondProp> = Vec::new();
        let mut seen_vals = BTreeSet::new();
        for c in conds {
            if seen_vals.insert(c.value.as_str()) {
                dedup_conds.push(c);
            }
        }

        let mut any_cond_var = false;
        let mut diff_reason: Option<String> = None;
        let mut cond_first_val = String::new();
        let mut cond_first_sel = String::new();
        for c in dedup_conds {
            if let Err(budget_err) = self.charge_candidate() {
                return Some(ResolvedPaint {
                    color: budget_err,
                    raw: c.value.clone(),
                    span: base_paint.as_ref().map_or(Span::default(), |p| p.span),
                    selector: c.selector.clone(),
                    scope_actor: base_paint
                        .as_ref()
                        .map_or_else(|| "style".into(), |p| p.scope_actor.clone()),
                    uses_var: true,
                    is_conditional: true,
                });
            }
            if tokens::has_var_reference(&c.value) {
                any_cond_var = true;
            }
            if cond_first_val.is_empty() {
                cond_first_val = c.value.clone();
                cond_first_sel = c.selector.clone();
            }
            let c_color = match kind {
                PaintKind::Color => Some(self.resolve_color_top(env_id, &c.value)),
                PaintKind::Background => self.resolve_background_top(env_id, &c.value),
                PaintKind::Border => Some(self.resolve_border_top(env_id, &c.value)),
            };
            if self.stats.budget_exhausted {
                return Some(ResolvedPaint {
                    color: c_color.unwrap_or_else(|| {
                        ResolvedColor::Unresolved(
                            "static CSS contrast analysis exceeded deterministic resolution budget"
                                .into(),
                        )
                    }),
                    raw: c.value.clone(),
                    span: base_paint.as_ref().map_or(Span::default(), |p| p.span),
                    selector: c.selector.clone(),
                    scope_actor: base_paint
                        .as_ref()
                        .map_or_else(|| "style".into(), |p| p.scope_actor.clone()),
                    uses_var: true,
                    is_conditional: true,
                });
            }
            match (&base_paint, c_color) {
                (Some(base), Some(cc)) if cc == base.color => {}
                (_, Some(_)) => {
                    diff_reason = Some(format!(
                        "{} overrides {} on matching element",
                        c.reason,
                        kind.as_str()
                    ));
                    break;
                }
                (Some(_), None) => {
                    diff_reason = Some(format!(
                        "{} conditionally clears {} to transparent",
                        c.reason,
                        kind.as_str()
                    ));
                    break;
                }
                (None, None) => {}
            }
        }

        if let Some(reason) = diff_reason {
            let mut out = base_paint.unwrap_or(ResolvedPaint {
                color: ResolvedColor::Ambiguous(reason.clone()),
                raw: cond_first_val,
                span: Span::default(),
                selector: cond_first_sel,
                scope_actor: "style".into(),
                uses_var: any_cond_var,
                is_conditional: true,
            });
            out.color = ResolvedColor::Ambiguous(reason);
            out.uses_var |= any_cond_var;
            out.is_conditional = true;
            Some(out)
        } else {
            base_paint
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_element_step(
        &mut self,
        stack: &[ElemNode],
        preceding_siblings: &[ElemNode],
        parent_env: EnvId,
        parent_color: Option<&ResolvedPaint>,
        parent_bg: Option<&ResolvedPaint>,
        parent_font: &FontState,
        has_direct_text: bool,
        actor_label: &str,
    ) -> (
        EnvId,
        Option<ResolvedPaint>,
        Option<ResolvedPaint>,
        FontState,
    ) {
        let matched = self.match_element_declarations(stack, preceding_siblings);
        for &idx in &matched.matched_rule_indices {
            self.visited_rules.insert(idx);
        }
        let env_id = self.intern_env(Some(parent_env), matched.custom_uncond, matched.custom_cond);
        let font = parent_font.apply(
            matched.font_size.as_ref().map(|(_, v)| v.as_str()),
            matched.font_weight.as_ref().map(|(_, v)| v.as_str()),
        );

        let declared_color = matched.color_uncond.is_some() || !matched.color_cond.is_empty();
        let declared_border = matched.border_uncond.is_some() || !matched.border_cond.is_empty();

        let eff_color = self.resolve_paint_with_cond(
            env_id,
            matched.color_uncond.as_ref(),
            &matched.color_cond,
            parent_color,
            PaintKind::Color,
        );
        let eff_bg = self.resolve_paint_with_cond(
            env_id,
            matched.bg_uncond.as_ref(),
            &matched.bg_cond,
            parent_bg,
            PaintKind::Background,
        );

        // Evaluate text contrast when this element declares `color` OR directly
        // renders text (so split ancestor `background` + inherited `color` on
        // descendant text is always checked), and at least one side uses a CSS
        // custom property (`var(--...)`). `seen_emissions` deduplicates siblings.
        if (declared_color || has_direct_text)
            && let (Some(fg), Some(bg)) = (&eff_color, &eff_bg)
            && (fg.uses_var || bg.uses_var)
        {
            self.check_text_pair(fg, bg, font.is_large(), actor_label);
        }

        if declared_border
            && let Some(bg) = &eff_bg
            && let Some(border) = self.resolve_paint_with_cond(
                env_id,
                matched.border_uncond.as_ref(),
                &matched.border_cond,
                None,
                PaintKind::Border,
            )
            && (border.uses_var || bg.uses_var)
        {
            self.check_border_pair(&border, bg, actor_label);
        }

        (env_id, eff_color, eff_bg, font)
    }

    fn check_text_pair(
        &mut self,
        fg: &ResolvedPaint,
        bg: &ResolvedPaint,
        large: bool,
        actor_label: &str,
    ) {
        let scheme_name = self.scheme.as_str();
        let branch_label = if fg.is_conditional || bg.is_conditional {
            format!("{scheme_name}/conditional")
        } else {
            scheme_name.to_owned()
        };
        let report_actor = if fg.scope_actor != "style" {
            fg.scope_actor.clone()
        } else {
            actor_label.to_owned()
        };
        match (&fg.color, &bg.color) {
            (ResolvedColor::Static(fg_c), ResolvedColor::Static(bg_c)) => {
                let min_ratio = if large { 3.0 } else { 4.5 };
                let ratio = tokens::contrast_ratio(*fg_c, *bg_c);
                if ratio + 1e-9 < min_ratio {
                    let fg_hex = tokens::format_hex(*fg_c);
                    let bg_hex = tokens::format_hex(*bg_c);
                    let hint =
                        suggest_contrast_fix(&fg.raw, *bg_c, min_ratio, &self.root_static_colors);
                    self.emit_low_contrast(
                        format!(
                            "{scheme_name} theme selector `{}` text ({fg_hex}) on background ({bg_hex}) has contrast {ratio:.2}:1, below {min_ratio:.1}:1",
                            fg.selector
                        ),
                        hint,
                        fg.span,
                        report_actor,
                        branch_label,
                        fg_hex,
                        bg_hex,
                    );
                }
            }
            (fg_r, bg_r) => {
                let reason = match (fg_r, bg_r) {
                    (ResolvedColor::Ambiguous(r), _)
                    | (_, ResolvedColor::Ambiguous(r))
                    | (ResolvedColor::Unresolved(r), _)
                    | (_, ResolvedColor::Unresolved(r)) => r.clone(),
                    _ => format!(
                        "effective text/background contrast for `{}` could not be statically resolved in {scheme_name} theme",
                        fg.selector
                    ),
                };
                self.record_unresolved(
                    format!("selector `{}` ({report_actor}) text contrast", fg.selector),
                    fg.raw.clone(),
                    bg.raw.clone(),
                    reason,
                    vec!["1.4.3".into()],
                );
            }
        }
    }

    fn check_border_pair(&mut self, border: &ResolvedPaint, bg: &ResolvedPaint, actor_label: &str) {
        let scheme_name = self.scheme.as_str();
        let branch_label = if border.is_conditional || bg.is_conditional {
            format!("{scheme_name}/conditional")
        } else {
            scheme_name.to_owned()
        };
        let report_actor = if border.scope_actor != "style" {
            border.scope_actor.clone()
        } else {
            actor_label.to_owned()
        };
        match (&border.color, &bg.color) {
            (ResolvedColor::Static(b_c), ResolvedColor::Static(bg_c)) => {
                let ratio = tokens::contrast_ratio(*b_c, *bg_c);
                if ratio + 1e-9 < 3.0 {
                    let b_hex = tokens::format_hex(*b_c);
                    let bg_hex = tokens::format_hex(*bg_c);
                    let hint =
                        suggest_contrast_fix(&border.raw, *bg_c, 3.0, &self.root_static_colors);
                    self.emit_low_contrast(
                        format!(
                            "{scheme_name} theme selector `{}` border ({b_hex}) on background ({bg_hex}) has contrast {ratio:.2}:1, below 3.0:1 (1.4.11)",
                            border.selector
                        ),
                        hint,
                        border.span,
                        report_actor,
                        branch_label,
                        b_hex,
                        bg_hex,
                    );
                }
            }
            (b_r, bg_r) => {
                let reason = match (b_r, bg_r) {
                    (ResolvedColor::Ambiguous(r), _)
                    | (_, ResolvedColor::Ambiguous(r))
                    | (ResolvedColor::Unresolved(r), _)
                    | (_, ResolvedColor::Unresolved(r)) => r.clone(),
                    _ => format!(
                        "effective border/background contrast for `{}` could not be statically resolved in {scheme_name} theme",
                        border.selector
                    ),
                };
                self.record_unresolved(
                    format!(
                        "selector `{}` ({report_actor}) border contrast",
                        border.selector
                    ),
                    border.raw.clone(),
                    bg.raw.clone(),
                    reason,
                    vec!["1.4.11".into()],
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_ir_nodes(
        &mut self,
        nodes: &[ir::Node],
        stack: &mut Vec<ElemNode>,
        parent_env: EnvId,
        parent_color: Option<&ResolvedPaint>,
        parent_bg: Option<&ResolvedPaint>,
        parent_font: &FontState,
        actor_label: &str,
    ) {
        let mut siblings: Vec<ElemNode> = Vec::new();
        for node in nodes {
            match node {
                ir::Node::Element {
                    tag,
                    attributes,
                    dynamic,
                    children,
                    ..
                } => {
                    let elem = elem_from_ir(tag, attributes, dynamic);
                    let has_direct_text =
                        children.iter().any(|c| matches!(c, ir::Node::Text { .. }));
                    stack.push(elem.clone());
                    let (env_id, eff_color, eff_bg, font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        has_direct_text,
                        actor_label,
                    );
                    self.walk_ir_nodes(
                        children,
                        stack,
                        env_id,
                        eff_color.as_ref(),
                        eff_bg.as_ref(),
                        &font,
                        actor_label,
                    );
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(elem);
                    }
                }
                ir::Node::If { yes, no, .. } => {
                    self.walk_ir_nodes(
                        yes,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                    self.walk_ir_nodes(
                        no,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                }
                ir::Node::Each { children, .. }
                | ir::Node::Fragment { children, .. }
                | ir::Node::Scope { children, .. } => {
                    self.walk_ir_nodes(
                        children,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                }
                ir::Node::Slot { fallback, .. } => {
                    self.walk_ir_nodes(
                        fallback,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                }
                ir::Node::Text { .. } | ir::Node::Host { .. } => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_layout_ir(
        &mut self,
        nodes: &[LayoutNode],
        ir_program: &ir::Program,
        visited_surfaces: &mut BTreeSet<(usize, usize)>,
        stack: &mut Vec<ElemNode>,
        parent_env: EnvId,
        parent_color: Option<&ResolvedPaint>,
        parent_bg: Option<&ResolvedPaint>,
        parent_font: &FontState,
    ) {
        let mut siblings: Vec<ElemNode> = Vec::new();
        for node in nodes {
            match node {
                LayoutNode::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    let elem = elem_from_layout(tag, attributes);
                    let has_direct_text = children
                        .iter()
                        .any(|c| matches!(c, LayoutNode::Text { .. }));
                    stack.push(elem.clone());
                    let (env_id, eff_color, eff_bg, font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        has_direct_text,
                        "layout",
                    );
                    self.walk_layout_ir(
                        children,
                        ir_program,
                        visited_surfaces,
                        stack,
                        env_id,
                        eff_color.as_ref(),
                        eff_bg.as_ref(),
                        &font,
                    );
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(elem);
                    }
                }
                LayoutNode::ActorSlot { name, .. } => {
                    let slot_elem = ElemNode::actor_slot(name);
                    stack.push(slot_elem.clone());
                    let (slot_env, slot_color, slot_bg, slot_font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        false,
                        &format!("slot:{name}"),
                    );
                    for (actor_idx, actor) in ir_program.actors.iter().enumerate() {
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                self.walk_ir_nodes(
                                    &surface.view,
                                    stack,
                                    slot_env,
                                    slot_color.as_ref(),
                                    slot_bg.as_ref(),
                                    &slot_font,
                                    &actor.name,
                                );
                            }
                        }
                    }
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(slot_elem);
                    }
                }
                LayoutNode::Text { .. } => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_ast_nodes(
        &mut self,
        nodes: &[ast::Node],
        program: &ast::Program,
        visited_components: &mut BTreeSet<String>,
        stack: &mut Vec<ElemNode>,
        parent_env: EnvId,
        parent_color: Option<&ResolvedPaint>,
        parent_bg: Option<&ResolvedPaint>,
        parent_font: &FontState,
        actor_label: &str,
    ) {
        let mut siblings: Vec<ElemNode> = Vec::new();
        for node in nodes {
            match node {
                ast::Node::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    let is_component = tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                    if is_component {
                        if let Some(comp) = program.components.iter().find(|c| c.name == *tag)
                            && visited_components.insert(comp.name.clone())
                        {
                            self.walk_ast_nodes(
                                &comp.view,
                                program,
                                visited_components,
                                stack,
                                parent_env,
                                parent_color,
                                parent_bg,
                                parent_font,
                                &format!("component:{}", comp.name),
                            );
                            visited_components.remove(&comp.name);
                        }
                        self.walk_ast_nodes(
                            children,
                            program,
                            visited_components,
                            stack,
                            parent_env,
                            parent_color,
                            parent_bg,
                            parent_font,
                            actor_label,
                        );
                        continue;
                    }
                    if tag == "slot" || tag == "fill" {
                        self.walk_ast_nodes(
                            children,
                            program,
                            visited_components,
                            stack,
                            parent_env,
                            parent_color,
                            parent_bg,
                            parent_font,
                            actor_label,
                        );
                        continue;
                    }
                    let elem = elem_from_ast(tag, attributes);
                    let has_direct_text =
                        children.iter().any(|c| matches!(c, ast::Node::Text { .. }));
                    stack.push(elem.clone());
                    let (env_id, eff_color, eff_bg, font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        has_direct_text,
                        actor_label,
                    );
                    self.walk_ast_nodes(
                        children,
                        program,
                        visited_components,
                        stack,
                        env_id,
                        eff_color.as_ref(),
                        eff_bg.as_ref(),
                        &font,
                        actor_label,
                    );
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(elem);
                    }
                }
                ast::Node::If { yes, no, .. } => {
                    self.walk_ast_nodes(
                        yes,
                        program,
                        visited_components,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                    self.walk_ast_nodes(
                        no,
                        program,
                        visited_components,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                }
                ast::Node::Each { children, .. } | ast::Node::Outlet { children, .. } => {
                    self.walk_ast_nodes(
                        children,
                        program,
                        visited_components,
                        stack,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        actor_label,
                    );
                }
                ast::Node::Text { .. } => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_layout_ast(
        &mut self,
        nodes: &[LayoutNode],
        program: &ast::Program,
        visited_surfaces: &mut BTreeSet<(usize, usize)>,
        stack: &mut Vec<ElemNode>,
        parent_env: EnvId,
        parent_color: Option<&ResolvedPaint>,
        parent_bg: Option<&ResolvedPaint>,
        parent_font: &FontState,
    ) {
        let mut siblings: Vec<ElemNode> = Vec::new();
        for node in nodes {
            match node {
                LayoutNode::Element {
                    tag,
                    attributes,
                    children,
                    ..
                } => {
                    let elem = elem_from_layout(tag, attributes);
                    let has_direct_text = children
                        .iter()
                        .any(|c| matches!(c, LayoutNode::Text { .. }));
                    stack.push(elem.clone());
                    let (env_id, eff_color, eff_bg, font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        has_direct_text,
                        "layout",
                    );
                    self.walk_layout_ast(
                        children,
                        program,
                        visited_surfaces,
                        stack,
                        env_id,
                        eff_color.as_ref(),
                        eff_bg.as_ref(),
                        &font,
                    );
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(elem);
                    }
                }
                LayoutNode::ActorSlot { name, .. } => {
                    let slot_elem = ElemNode::actor_slot(name);
                    stack.push(slot_elem.clone());
                    let (slot_env, slot_color, slot_bg, slot_font) = self.evaluate_element_step(
                        stack,
                        &siblings,
                        parent_env,
                        parent_color,
                        parent_bg,
                        parent_font,
                        false,
                        &format!("slot:{name}"),
                    );
                    for (actor_idx, actor) in program.actors.iter().enumerate() {
                        for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                            if surface.slot == *name
                                && visited_surfaces.insert((actor_idx, surface_idx))
                            {
                                let mut visited_comps = BTreeSet::new();
                                self.walk_ast_nodes(
                                    &surface.view,
                                    program,
                                    &mut visited_comps,
                                    stack,
                                    slot_env,
                                    slot_color.as_ref(),
                                    slot_bg.as_ref(),
                                    &slot_font,
                                    &actor.name,
                                );
                            }
                        }
                    }
                    stack.pop();
                    if siblings.len() < 16 {
                        siblings.push(slot_elem);
                    }
                }
                LayoutNode::Text { .. } => {}
            }
        }
    }

    /// Fallback check for rules that declare `color`+`background` (or `border`+`background`)
    /// using `var(--...)` but were not matched by any statically walked element
    /// (for example unrendered CSS utility classes).
    fn check_unvisited_rules(&mut self, body_env: EnvId, body_font: &FontState) {
        for rule in self.rules {
            if self.visited_rules.contains(&rule.rule_idx) || !rule.active_in(self.scheme) {
                continue;
            }
            let bg = match &rule.background {
                Some(b) => b,
                None => continue,
            };
            let bg_uses_var = tokens::has_var_reference(&bg.0);
            let check_fg = rule
                .color
                .as_ref()
                .is_some_and(|(v, _)| bg_uses_var || tokens::has_var_reference(v));
            let check_border = rule
                .border
                .as_ref()
                .is_some_and(|(v, _)| bg_uses_var || tokens::has_var_reference(v));
            if !check_fg && !check_border {
                continue;
            }
            let mut local_uncond = BTreeMap::new();
            for (k, v, span) in &rule.custom_props {
                local_uncond.insert(
                    k.clone(),
                    WinningProp {
                        rank: CascadeRank {
                            specificity: Specificity::ZERO,
                            source_order: rule.source_order,
                        },
                        value: v.clone(),
                        span: *span,
                        selector: rule.raw_selector.clone(),
                        scope_actor: rule.scope_actor.clone(),
                        rule_idx: Some(rule.rule_idx),
                    },
                );
            }
            let env_id = self.intern_env(Some(body_env), local_uncond, BTreeMap::new());
            let font = body_font.apply(rule.font_size.as_deref(), rule.font_weight.as_deref());
            let Some(bg_col) = self.resolve_background_top(env_id, &bg.0) else {
                continue;
            };
            let bg_paint = ResolvedPaint {
                color: bg_col,
                raw: bg.0.clone(),
                span: bg.1,
                selector: rule.raw_selector.clone(),
                scope_actor: rule.scope_actor.clone(),
                uses_var: bg_uses_var,
                is_conditional: rule.is_conditional,
            };
            if check_fg && let Some((fg_val, fg_span)) = &rule.color {
                let fg_paint = ResolvedPaint {
                    color: self.resolve_color_top(env_id, fg_val),
                    raw: fg_val.clone(),
                    span: *fg_span,
                    selector: rule.raw_selector.clone(),
                    scope_actor: rule.scope_actor.clone(),
                    uses_var: tokens::has_var_reference(fg_val),
                    is_conditional: rule.is_conditional,
                };
                self.check_text_pair(&fg_paint, &bg_paint, font.is_large(), &rule.scope_actor);
            }
            if check_border && let Some((b_val, b_span)) = &rule.border {
                let b_paint = ResolvedPaint {
                    color: self.resolve_border_top(env_id, b_val),
                    raw: b_val.clone(),
                    span: *b_span,
                    selector: rule.raw_selector.clone(),
                    scope_actor: rule.scope_actor.clone(),
                    uses_var: tokens::has_var_reference(b_val),
                    is_conditional: rule.is_conditional,
                };
                self.check_border_pair(&b_paint, &bg_paint, &rule.scope_actor);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PaintKind {
    Color,
    Background,
    Border,
}

impl PaintKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Background => "background",
            Self::Border => "border-color",
        }
    }
}

#[derive(Default)]
struct MatchedElementDecls {
    matched_rule_indices: Vec<usize>,
    custom_uncond: BTreeMap<String, WinningProp>,
    custom_cond: BTreeMap<String, Vec<CondProp>>,
    color_uncond: Option<WinningProp>,
    color_cond: Vec<CondProp>,
    bg_uncond: Option<WinningProp>,
    bg_cond: Vec<CondProp>,
    border_uncond: Option<WinningProp>,
    border_cond: Vec<CondProp>,
    font_size: Option<(CascadeRank, String)>,
    font_weight: Option<(CascadeRank, String)>,
}

/// Runs static CSS contrast analysis over a checked IR program.
pub(crate) fn analyse_contrast_ir(
    program: &ast::Program,
    ir_program: &ir::Program,
    budget: usize,
) -> ContrastOutcome {
    analyse_contrast_impl(program, Some(ir_program), budget)
}

/// Runs static CSS contrast analysis over a parsed AST program (lowering local
/// component/actor styles on a temporary clone when needed so scoped rules and
/// `data-w-s` stamps match emitted selectors).
pub(crate) fn analyse_contrast_ast(program: &ast::Program, budget: usize) -> ContrastOutcome {
    let needs_lower = program.components.iter().any(|c| !c.styles.is_empty())
        || program
            .actors
            .iter()
            .any(|a| !a.styles.is_empty() || a.isolated_style);
    if needs_lower {
        let mut lowered = program.clone();
        let _ = scoped::lower_program(&mut lowered);
        analyse_contrast_impl(&lowered, None, budget)
    } else {
        analyse_contrast_impl(program, None, budget)
    }
}

fn analyse_contrast_impl(
    program: &ast::Program,
    ir_program: Option<&ir::Program>,
    budget: usize,
) -> ContrastOutcome {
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
        return ContrastOutcome::default();
    }

    let mut scope_names: BTreeMap<String, String> = BTreeMap::new();
    for comp in &program.components {
        scope_names.insert(
            scoped::scope_token("component", &comp.name),
            format!("component:{}", comp.name),
        );
    }
    for actor in &program.actors {
        scope_names.insert(
            scoped::scope_token("actor", &actor.name),
            format!("actor:{}", actor.name),
        );
    }

    let compiled_rules = compile_rules(program, &scope_names);
    let has_dark_tokens = program.tokens.iter().any(|b| !b.dark.is_empty());
    let has_dark_styles = compiled_rules.iter().any(|r| {
        matches!(
            r.scheme_filter,
            SchemeFilter::DarkOnly | SchemeFilter::LightOnly
        )
    });
    let mut light_token_spans: BTreeMap<String, Span> = BTreeMap::new();
    for block in &program.tokens {
        for tok in &block.light {
            light_token_spans.insert(tok.name.clone(), tok.span);
        }
    }

    let mut schemes = vec![ColorScheme::Light];
    if has_dark_tokens || has_dark_styles {
        schemes.push(ColorScheme::Dark);
    }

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

    let mut outcome = ContrastOutcome::default();

    for scheme in schemes {
        let mut eval = SchemeEvaluator::new(
            scheme,
            &compiled_rules,
            &mut outcome.stats,
            budget,
            &mut outcome.emissions,
            &mut outcome.unresolved,
        );

        // Layer 0a (`:root` / `<html>`): `tokens {}` (`:root`, spec (0,1,0)) overlaid
        // with global rules matching `[<html>]` according to exact `(specificity, order)`.
        let mut root_uncond: BTreeMap<String, WinningProp> = BTreeMap::new();
        for block in &program.tokens {
            for tok in &block.light {
                root_uncond.insert(
                    tok.name.clone(),
                    WinningProp {
                        rank: CascadeRank {
                            specificity: Specificity::ROOT_PSEUDO,
                            source_order: 0,
                        },
                        value: tok.value.clone(),
                        span: tok.span,
                        selector: ":root".into(),
                        scope_actor: "tokens".into(),
                        rule_idx: None,
                    },
                );
            }
        }
        if scheme == ColorScheme::Dark {
            for block in &program.tokens {
                for tok in &block.dark {
                    root_uncond.insert(
                        tok.name.clone(),
                        WinningProp {
                            rank: CascadeRank {
                                specificity: Specificity::ROOT_PSEUDO,
                                source_order: 1,
                            },
                            value: tok.value.clone(),
                            span: tok.span,
                            selector: ":root".into(),
                            scope_actor: "tokens".into(),
                            rule_idx: None,
                        },
                    );
                }
            }
        }

        let html_stack = vec![ElemNode::html_root()];
        let html_matched = eval.match_element_declarations(&html_stack, &[]);
        for &idx in &html_matched.matched_rule_indices {
            eval.visited_rules.insert(idx);
        }
        for (name, prop) in html_matched.custom_uncond {
            if root_uncond
                .get(&name)
                .is_none_or(|prev| prop.rank >= prev.rank)
            {
                root_uncond.insert(name, prop);
            }
        }
        let mut root_cond = html_matched.custom_cond;
        for (name, cands) in &mut root_cond {
            if let Some(win) = root_uncond.get(name) {
                cands.retain(|c| c.rank >= win.rank);
            }
        }
        root_cond.retain(|_, v| !v.is_empty());

        let root_raw_vals: BTreeMap<String, (String, Span)> = root_uncond
            .iter()
            .map(|(k, v)| (k.clone(), (v.value.clone(), v.span)))
            .collect();
        let root_names: BTreeSet<String> = root_uncond
            .keys()
            .chain(root_cond.keys())
            .cloned()
            .collect();

        // Populate root static colors directly from concrete color tokens for
        // contrast quick-fix hints without burning resolution steps on unused
        // non-color tokens (e.g. typography strings).
        for (name, prop) in &root_uncond {
            if !root_cond.contains_key(name)
                && let Some(rgb) = tokens::parse_static_color(&prop.value)
            {
                eval.root_static_colors.insert(name.clone(), rgb);
            }
        }

        let root_env = eval.intern_env(None, root_uncond, root_cond);

        if !program.tokens.is_empty() {
            let scheme_name = scheme.as_str();
            for &(fg_name, bg_name, min_ratio, kind) in semantic_pairs {
                if !(root_names.contains(fg_name) && root_names.contains(bg_name)) {
                    continue;
                }
                let fg_res = eval.resolve_var_top(root_env, fg_name);
                let bg_res = eval.resolve_var_top(root_env, bg_name);
                if let ResolvedColor::Static(rgb) = fg_res {
                    eval.root_static_colors.insert(fg_name.to_owned(), rgb);
                }
                if let ResolvedColor::Static(rgb) = bg_res {
                    eval.root_static_colors.insert(bg_name.to_owned(), rgb);
                }
                match (fg_res, bg_res) {
                    (ResolvedColor::Static(fg), ResolvedColor::Static(bg)) => {
                        let ratio = tokens::contrast_ratio(fg, bg);
                        if ratio + 1e-9 < min_ratio {
                            let span = root_raw_vals
                                .get(fg_name)
                                .map(|(_, s)| *s)
                                .or_else(|| light_token_spans.get(fg_name).copied())
                                .unwrap_or(program.span);
                            let fg_hex = tokens::format_hex(fg);
                            let bg_hex = tokens::format_hex(bg);
                            let hint = suggest_contrast_fix(
                                fg_name,
                                bg,
                                min_ratio,
                                &eval.root_static_colors,
                            );
                            eval.emit_low_contrast(
                                format!(
                                    "{scheme_name} theme token `{fg_name}` ({fg_hex}) on `{bg_name}` ({bg_hex}) has contrast {ratio:.2}:1, below {min_ratio:.1}:1 for {kind}"
                                ),
                                hint,
                                span,
                                "tokens".into(),
                                scheme_name.into(),
                                fg_hex,
                                bg_hex,
                            );
                        }
                    }
                    (fg_r, bg_r) => {
                        let fg_raw_s = root_raw_vals
                            .get(fg_name)
                            .map(|(v, _)| v.as_str())
                            .unwrap_or("(conditional)");
                        let bg_raw_s = root_raw_vals
                            .get(bg_name)
                            .map(|(v, _)| v.as_str())
                            .unwrap_or("(conditional)");
                        let reason = match (fg_r, bg_r) {
                            (ResolvedColor::Ambiguous(r), _)
                            | (_, ResolvedColor::Ambiguous(r))
                            | (ResolvedColor::Unresolved(r), _)
                            | (_, ResolvedColor::Unresolved(r)) => r,
                            _ => format!(
                                "static color could not be resolved for `{fg_name}` / `{bg_name}` in {scheme_name} theme"
                            ),
                        };
                        eval.record_unresolved(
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

        let base_font = FontState {
            font_px: Some(16.0),
            bold: false,
        };
        let html_font = base_font.apply(
            html_matched.font_size.as_ref().map(|(_, v)| v.as_str()),
            html_matched.font_weight.as_ref().map(|(_, v)| v.as_str()),
        );
        let html_color = eval.resolve_paint_with_cond(
            root_env,
            html_matched.color_uncond.as_ref(),
            &html_matched.color_cond,
            None,
            PaintKind::Color,
        );
        let html_bg = eval.resolve_paint_with_cond(
            root_env,
            html_matched.bg_uncond.as_ref(),
            &html_matched.bg_cond,
            None,
            PaintKind::Background,
        );

        // Layer 0b (`<body>`, child of `<html>`): NEVER merged into `:root` so
        // root-computed aliases retain their `:root` computed values (`P1-02`).
        let mut dom_stack = vec![ElemNode::html_root(), ElemNode::body()];
        let (body_env, body_color, body_bg, body_font) = eval.evaluate_element_step(
            &dom_stack,
            &[],
            root_env,
            html_color.as_ref(),
            html_bg.as_ref(),
            &html_font,
            false,
            "body",
        );

        // Walk rendered DOM tree (IR or AST) in composed document order.
        if let Some(ir_prog) = ir_program {
            let mut visited_surfaces: BTreeSet<(usize, usize)> = BTreeSet::new();
            eval.walk_layout_ir(
                &program.layout_nodes,
                ir_prog,
                &mut visited_surfaces,
                &mut dom_stack,
                body_env,
                body_color.as_ref(),
                body_bg.as_ref(),
                &body_font,
            );
            for (actor_idx, actor) in ir_prog.actors.iter().enumerate() {
                if !actor.view.is_empty() {
                    let comp_elem = ElemNode::actor_compartment(&actor.name);
                    dom_stack.push(comp_elem);
                    let (comp_env, comp_color, comp_bg, comp_font) = eval.evaluate_element_step(
                        &dom_stack,
                        &[],
                        body_env,
                        body_color.as_ref(),
                        body_bg.as_ref(),
                        &body_font,
                        false,
                        &actor.name,
                    );
                    eval.walk_ir_nodes(
                        &actor.view,
                        &mut dom_stack,
                        comp_env,
                        comp_color.as_ref(),
                        comp_bg.as_ref(),
                        &comp_font,
                        &actor.name,
                    );
                    dom_stack.pop();
                }
                for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                    if !visited_surfaces.insert((actor_idx, surface_idx)) {
                        continue;
                    }
                    let slot_elem = ElemNode::actor_slot(&surface.slot);
                    dom_stack.push(slot_elem);
                    let (slot_env, slot_color, slot_bg, slot_font) = eval.evaluate_element_step(
                        &dom_stack,
                        &[],
                        body_env,
                        body_color.as_ref(),
                        body_bg.as_ref(),
                        &body_font,
                        false,
                        &actor.name,
                    );
                    eval.walk_ir_nodes(
                        &surface.view,
                        &mut dom_stack,
                        slot_env,
                        slot_color.as_ref(),
                        slot_bg.as_ref(),
                        &slot_font,
                        &actor.name,
                    );
                    dom_stack.pop();
                }
            }
        } else {
            let mut visited_surfaces: BTreeSet<(usize, usize)> = BTreeSet::new();
            eval.walk_layout_ast(
                &program.layout_nodes,
                program,
                &mut visited_surfaces,
                &mut dom_stack,
                body_env,
                body_color.as_ref(),
                body_bg.as_ref(),
                &body_font,
            );
            for (actor_idx, actor) in program.actors.iter().enumerate() {
                if !actor.view.is_empty() {
                    let comp_elem = ElemNode::actor_compartment(&actor.name);
                    dom_stack.push(comp_elem);
                    let (comp_env, comp_color, comp_bg, comp_font) = eval.evaluate_element_step(
                        &dom_stack,
                        &[],
                        body_env,
                        body_color.as_ref(),
                        body_bg.as_ref(),
                        &body_font,
                        false,
                        &actor.name,
                    );
                    let mut visited_comps = BTreeSet::new();
                    eval.walk_ast_nodes(
                        &actor.view,
                        program,
                        &mut visited_comps,
                        &mut dom_stack,
                        comp_env,
                        comp_color.as_ref(),
                        comp_bg.as_ref(),
                        &comp_font,
                        &actor.name,
                    );
                    dom_stack.pop();
                }
                for (surface_idx, surface) in actor.surfaces.iter().enumerate() {
                    if !visited_surfaces.insert((actor_idx, surface_idx)) {
                        continue;
                    }
                    let slot_elem = ElemNode::actor_slot(&surface.slot);
                    dom_stack.push(slot_elem);
                    let (slot_env, slot_color, slot_bg, slot_font) = eval.evaluate_element_step(
                        &dom_stack,
                        &[],
                        body_env,
                        body_color.as_ref(),
                        body_bg.as_ref(),
                        &body_font,
                        false,
                        &actor.name,
                    );
                    let mut visited_comps = BTreeSet::new();
                    eval.walk_ast_nodes(
                        &surface.view,
                        program,
                        &mut visited_comps,
                        &mut dom_stack,
                        slot_env,
                        slot_color.as_ref(),
                        slot_bg.as_ref(),
                        &slot_font,
                        &actor.name,
                    );
                    dom_stack.pop();
                }
            }
        }

        // Fallback for any CSS rule with `color`+`background` (or `border`+`background`)
        // using `var(...)` that did not match any statically rendered element.
        eval.check_unvisited_rules(body_env, &body_font);
    }

    outcome
}

fn compile_rules(
    program: &ast::Program,
    scope_names: &BTreeMap<String, String>,
) -> Vec<CompiledRule> {
    let mut out = Vec::new();
    for (rule_idx, style) in program.styles.iter().enumerate() {
        if style.keyframes.is_some()
            || style.parameter.is_some()
            || matches!(style.scope, Some(ast::StyleScope::Containment { .. }))
        {
            continue;
        }
        let (scheme_filter, is_conditional) = classify_media_and_container(style);
        if scheme_filter == SchemeFilter::Impossible {
            continue;
        }
        let emitted = scoped::rewrite_selector(&style.selector, style.scope.as_ref());
        let selectors = parse_selector_list(&emitted);
        if selectors.is_empty() {
            continue;
        }
        let mut custom_props = Vec::new();
        let mut color = None;
        let mut background = None;
        let mut border = None;
        let mut font_size = None;
        let mut font_weight = None;
        for (i, (k, v)) in style.properties.iter().enumerate() {
            let span = style.property_spans.get(i).copied().unwrap_or(style.span);
            if k.starts_with("--") {
                custom_props.push((k.clone(), v.clone(), span));
            } else if k == "color" {
                color = Some((v.clone(), span));
            } else if k == "background-color" || k == "background" {
                background = Some((v.clone(), span));
            } else if k == "border-color" || k == "border" {
                border = Some((v.clone(), span));
            } else if k == "font-size" {
                font_size = Some(v.clone());
            } else if k == "font-weight" {
                font_weight = Some(v.clone());
            }
        }
        if custom_props.is_empty()
            && color.is_none()
            && background.is_none()
            && border.is_none()
            && font_size.is_none()
            && font_weight.is_none()
        {
            continue;
        }
        out.push(CompiledRule {
            rule_idx,
            source_order: 2 + rule_idx,
            raw_selector: style.selector.clone(),
            scope_actor: describe_style_scope(style.scope.as_ref(), scope_names),
            scheme_filter,
            is_conditional,
            selectors,
            custom_props,
            color,
            background,
            border,
            font_size,
            font_weight,
        });
    }
    out
}

fn classify_media_and_container(style: &ast::Style) -> (SchemeFilter, bool) {
    let mut requires_light = false;
    let mut requires_dark = false;
    let mut has_other_media = false;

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
                    _ => has_other_media = true,
                }
                continue;
            }
            has_other_media = true;
        }
    }

    let scheme_filter = match (requires_light, requires_dark) {
        (false, false) => SchemeFilter::Both,
        (true, false) => SchemeFilter::LightOnly,
        (false, true) => SchemeFilter::DarkOnly,
        (true, true) => SchemeFilter::Impossible,
    };
    let is_conditional = has_other_media || !style.container.is_empty();
    (scheme_filter, is_conditional)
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
// Boundary-safe CSS selector parser & specificity calculator
// ============================================================================

fn parse_selector_list(selector: &str) -> Vec<ComplexSelector> {
    let groups = syntax::split(selector, ',').unwrap_or_else(|_| vec![selector]);
    let mut out = Vec::new();
    for group in groups {
        let trimmed = group.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(parsed) = parse_complex_selector(trimmed) {
            out.push(parsed);
        }
    }
    out
}

fn parse_complex_selector(selector: &str) -> Option<ComplexSelector> {
    let bytes = selector.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut parts: Vec<(Option<Combinator>, CompoundSelector)> = Vec::new();
    let mut total_spec = Specificity::ZERO;
    let mut has_pseudo_element = false;
    let mut pending_comb: Option<Combinator> = None;

    while i < len {
        let ws_start = i;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if matches!(bytes[i], b'>' | b'+' | b'~') {
            pending_comb = Some(match bytes[i] {
                b'>' => Combinator::Child,
                b'+' => Combinator::AdjacentSibling,
                _ => Combinator::GeneralSibling,
            });
            i += 1;
            continue;
        }
        if !parts.is_empty() && pending_comb.is_none() && ws_start < i {
            pending_comb = Some(Combinator::Descendant);
        }
        let comp_start = i;
        let mut depth_paren = 0usize;
        let mut depth_bracket = 0usize;
        let mut quote: Option<u8> = None;
        while i < len {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
                i += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                quote = Some(b);
                i += 1;
                continue;
            }
            match b {
                b'(' => depth_paren += 1,
                b')' => depth_paren = depth_paren.saturating_sub(1),
                b'[' => depth_bracket += 1,
                b']' => depth_bracket = depth_bracket.saturating_sub(1),
                _ if depth_paren == 0
                    && depth_bracket == 0
                    && (b.is_ascii_whitespace() || matches!(b, b'>' | b'+' | b'~')) =>
                {
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let comp_str = selector.get(comp_start..i)?;
        let (comp, spec) = parse_compound_selector(comp_str, 0)?;
        has_pseudo_element |= comp.has_pseudo_element;
        total_spec = total_spec.add(spec);
        parts.push((pending_comb.take(), comp));
    }

    if parts.is_empty() {
        return None;
    }
    Some(ComplexSelector {
        parts,
        specificity: total_spec,
        has_pseudo_element,
    })
}

fn parse_compound_selector(
    compound: &str,
    depth: usize,
) -> Option<(CompoundSelector, Specificity)> {
    let trimmed = compound.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut comp = CompoundSelector::default();
    let mut spec = Specificity::ZERO;
    let mut rest = trimmed;

    if let Some(tail) = rest.strip_prefix('*') {
        rest = tail;
    } else if rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        let tag = rest[..end].to_ascii_lowercase();
        comp.tag = Some(tag);
        spec.2 += 1;
        rest = &rest[end..];
    }

    while !rest.is_empty() {
        if let Some(after_dot) = rest.strip_prefix('.') {
            let end = after_dot
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(after_dot.len());
            if end == 0 {
                return None;
            }
            comp.classes.push(after_dot[..end].to_owned());
            spec.1 += 1;
            rest = &after_dot[end..];
        } else if let Some(after_hash) = rest.strip_prefix('#') {
            let end = after_hash
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(after_hash.len());
            if end == 0 {
                return None;
            }
            comp.ids.push(after_hash[..end].to_owned());
            spec.0 += 1;
            rest = &after_hash[end..];
        } else if let Some(after_open) = rest.strip_prefix('[') {
            let close = syntax::until(after_open, ']').ok()??;
            let inner = after_open[..close].trim();
            rest = &after_open[close + 1..];
            spec.1 += 1;
            if let Some((raw_name, raw_val)) = inner.split_once('=') {
                let is_op = raw_name.ends_with(['^', '$', '*', '~', '|']);
                let name = raw_name
                    .trim_end_matches(['^', '$', '*', '~', '|'])
                    .trim()
                    .to_ascii_lowercase();
                if is_op {
                    comp.attrs.push(AttrMatcher::Other(name));
                } else {
                    let v = raw_val.trim();
                    let unquoted = if (v.starts_with('"') && v.ends_with('"') && v.len() >= 2)
                        || (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2)
                    {
                        &v[1..v.len() - 1]
                    } else {
                        v
                    };
                    if name == "data-w-s" {
                        comp.scope_token = Some(unquoted.to_owned());
                    } else if name == "data-wodget-slot" {
                        comp.slot_attr = Some(unquoted.to_owned());
                    } else if name == "data-compartment" {
                        comp.compartment_attr = Some(unquoted.to_owned());
                    }
                    comp.attrs.push(AttrMatcher::Exact {
                        name,
                        value: unquoted.to_owned(),
                    });
                }
            } else {
                let name = inner.to_ascii_lowercase();
                comp.attrs.push(AttrMatcher::Exists(name));
            }
        } else if let Some(after_dcolon) = rest.strip_prefix("::") {
            let end = after_dcolon
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .unwrap_or(after_dcolon.len());
            rest = &after_dcolon[end..];
            if let Some(after_lparen) = rest.strip_prefix('(') {
                let close = syntax::until(after_lparen, ')').ok()??;
                rest = &after_lparen[close + 1..];
            }
            comp.has_pseudo_element = true;
            spec.2 += 1;
        } else {
            let after_colon = rest.strip_prefix(':')?;
            let end = after_colon
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                .unwrap_or(after_colon.len());
            let pseudo = after_colon[..end].to_ascii_lowercase();
            rest = &after_colon[end..];
            let arg = if let Some(after_lparen) = rest.strip_prefix('(') {
                let close = syntax::until(after_lparen, ')').ok()??;
                let inner = &after_lparen[..close];
                rest = &after_lparen[close + 1..];
                Some(inner)
            } else {
                None
            };
            if pseudo == "root" {
                comp.is_root = true;
                spec.1 += 1;
            } else if pseudo == "not"
                && depth < 4
                && let Some(inner) = arg
                && let Some((neg_comp, neg_spec)) = parse_compound_selector(inner, depth + 1)
            {
                comp.negations.push(neg_comp);
                spec = spec.add(neg_spec);
            } else {
                comp.has_dynamic_pseudo = true;
                spec.1 += 1;
            }
        }
    }

    Some((comp, spec))
}

fn match_compound(comp: &CompoundSelector, elem: &ElemNode) -> MatchResult {
    if comp.has_pseudo_element {
        return MatchResult::Never;
    }
    if comp.is_root && !elem.is_root {
        return MatchResult::Never;
    }
    if let Some(tag) = &comp.tag
        && elem.tag != *tag
    {
        return MatchResult::Never;
    }
    let mut res = MatchResult::Always;

    for id in &comp.ids {
        let m = if elem.static_id.as_deref() == Some(id.as_str()) {
            MatchResult::Always
        } else if elem.has_dynamic_id {
            MatchResult::Conditional
        } else {
            MatchResult::Never
        };
        res = res.and(m);
        if res == MatchResult::Never {
            return MatchResult::Never;
        }
    }

    for cls in &comp.classes {
        res = res.and(elem.classes.match_class(cls));
        if res == MatchResult::Never {
            return MatchResult::Never;
        }
    }

    for attr in &comp.attrs {
        let m = match attr {
            AttrMatcher::Exists(name) => {
                if elem.static_attrs.contains_key(name) {
                    MatchResult::Always
                } else if elem.dynamic_attrs.contains(name) {
                    MatchResult::Conditional
                } else {
                    MatchResult::Never
                }
            }
            AttrMatcher::Exact { name, value } => {
                if name == "class" {
                    if elem.static_attrs.get("class").map(String::as_str) == Some(value.as_str()) {
                        MatchResult::Always
                    } else if elem.dynamic_attrs.contains("class") {
                        MatchResult::Conditional
                    } else {
                        MatchResult::Never
                    }
                } else if let Some(actual) = elem.static_attrs.get(name) {
                    if actual == value {
                        MatchResult::Always
                    } else {
                        MatchResult::Never
                    }
                } else if elem.dynamic_attrs.contains(name) {
                    MatchResult::Conditional
                } else {
                    MatchResult::Never
                }
            }
            AttrMatcher::Other(name) => {
                if elem.static_attrs.contains_key(name) || elem.dynamic_attrs.contains(name) {
                    MatchResult::Conditional
                } else {
                    MatchResult::Never
                }
            }
        };
        res = res.and(m);
        if res == MatchResult::Never {
            return MatchResult::Never;
        }
    }

    for neg in &comp.negations {
        let m = match match_compound(neg, elem) {
            MatchResult::Always => MatchResult::Never,
            MatchResult::Never => MatchResult::Always,
            MatchResult::Conditional => MatchResult::Conditional,
        };
        res = res.and(m);
        if res == MatchResult::Never {
            return MatchResult::Never;
        }
    }

    if comp.has_dynamic_pseudo && res == MatchResult::Always {
        res = MatchResult::Conditional;
    }

    res
}

fn match_complex_selector(
    sel: &ComplexSelector,
    stack: &[ElemNode],
    preceding_siblings: &[ElemNode],
) -> MatchResult {
    if sel.parts.is_empty() || stack.is_empty() {
        return MatchResult::Never;
    }
    match_complex_at(
        &sel.parts,
        sel.parts.len() - 1,
        stack,
        stack.len() - 1,
        preceding_siblings,
    )
}

fn match_complex_at(
    parts: &[(Option<Combinator>, CompoundSelector)],
    part_idx: usize,
    stack: &[ElemNode],
    elem_idx: usize,
    preceding_siblings: &[ElemNode],
) -> MatchResult {
    let (comb, comp) = &parts[part_idx];
    let here = match_compound(comp, &stack[elem_idx]);
    if here == MatchResult::Never {
        return MatchResult::Never;
    }
    if part_idx == 0 {
        return here;
    }
    let Some(comb) = comb else {
        return MatchResult::Never;
    };
    let prev_res = match comb {
        Combinator::Child => {
            if elem_idx == 0 {
                MatchResult::Never
            } else {
                match_complex_at(parts, part_idx - 1, stack, elem_idx - 1, &[])
            }
        }
        Combinator::Descendant => {
            let mut best = MatchResult::Never;
            for anc_idx in (0..elem_idx).rev() {
                let r = match_complex_at(parts, part_idx - 1, stack, anc_idx, &[]);
                best = best.or(r);
                if best == MatchResult::Always {
                    break;
                }
            }
            best
        }
        Combinator::AdjacentSibling => {
            if elem_idx + 1 == stack.len() {
                if let Some(prev_sib) = preceding_siblings.last() {
                    let mut sib_stack = stack[..elem_idx].to_vec();
                    sib_stack.push(prev_sib.clone());
                    let prev_prev = &preceding_siblings[..preceding_siblings.len() - 1];
                    match_complex_at(parts, part_idx - 1, &sib_stack, elem_idx, prev_prev)
                } else {
                    MatchResult::Never
                }
            } else {
                MatchResult::Conditional
            }
        }
        Combinator::GeneralSibling => {
            if elem_idx + 1 == stack.len() {
                let mut best = MatchResult::Never;
                for sib_i in (0..preceding_siblings.len()).rev() {
                    let mut sib_stack = stack[..elem_idx].to_vec();
                    sib_stack.push(preceding_siblings[sib_i].clone());
                    let r = match_complex_at(
                        parts,
                        part_idx - 1,
                        &sib_stack,
                        elem_idx,
                        &preceding_siblings[..sib_i],
                    );
                    best = best.or(r);
                    if best == MatchResult::Always {
                        break;
                    }
                }
                best
            } else {
                MatchResult::Conditional
            }
        }
    };
    here.and(prev_res)
}

// ============================================================================
// Element construction from IR / AST / Layout nodes
// ============================================================================

fn extract_ir_class_expr(
    expr: &ir::Expr,
    depth: usize,
) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ir::ExprKind::Literal(Value::Text(s)) => {
            let set: BTreeSet<String> = s.split_whitespace().map(str::to_owned).collect();
            Some((set.clone(), set))
        }
        ir::ExprKind::If(_, yes, no) => {
            let (yg, yp) = extract_ir_class_expr(yes, depth + 1)?;
            let (ng, np) = extract_ir_class_expr(no, depth + 1)?;
            let guaranteed: BTreeSet<String> = yg.intersection(&ng).cloned().collect();
            let mut possible = yp;
            possible.extend(np);
            Some((guaranteed, possible))
        }
        ir::ExprKind::Match { arms, .. } if !arms.is_empty() => {
            let mut iter = arms.iter();
            let first = iter.next()?;
            let (mut guaranteed, mut possible) = extract_ir_class_expr(&first.body, depth + 1)?;
            for arm in iter {
                let (ag, ap) = extract_ir_class_expr(&arm.body, depth + 1)?;
                guaranteed = guaranteed.intersection(&ag).cloned().collect();
                possible.extend(ap);
            }
            Some((guaranteed, possible))
        }
        _ => None,
    }
}

fn extract_ast_class_expr(
    expr: &ast::Expr,
    depth: usize,
) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    if depth > 16 {
        return None;
    }
    match &expr.kind {
        ast::ExprKind::Literal(Value::Text(s)) => {
            let set: BTreeSet<String> = s.split_whitespace().map(str::to_owned).collect();
            Some((set.clone(), set))
        }
        ast::ExprKind::If(_, yes, no) => {
            let (yg, yp) = extract_ast_class_expr(yes, depth + 1)?;
            let (ng, np) = extract_ast_class_expr(no, depth + 1)?;
            let guaranteed: BTreeSet<String> = yg.intersection(&ng).cloned().collect();
            let mut possible = yp;
            possible.extend(np);
            Some((guaranteed, possible))
        }
        ast::ExprKind::Match { arms, .. } if !arms.is_empty() => {
            let mut iter = arms.iter();
            let first = iter.next()?;
            let (mut guaranteed, mut possible) = extract_ast_class_expr(&first.body, depth + 1)?;
            for arm in iter {
                let (ag, ap) = extract_ast_class_expr(&arm.body, depth + 1)?;
                guaranteed = guaranteed.intersection(&ag).cloned().collect();
                possible.extend(ap);
            }
            Some((guaranteed, possible))
        }
        _ => None,
    }
}

fn elem_from_ir(
    tag: &str,
    attributes: &BTreeMap<String, String>,
    dynamic: &BTreeMap<String, ir::Expr>,
) -> ElemNode {
    let mut static_classes: BTreeSet<String> = attributes
        .get("class")
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    let classes = if let Some(expr) = dynamic.get("class") {
        if let Some((g, p)) = extract_ir_class_expr(expr, 0) {
            static_classes.extend(g);
            let mut possible = static_classes.clone();
            possible.extend(p);
            ClassSet::Exact {
                guaranteed: static_classes,
                possible,
            }
        } else {
            ClassSet::Unknown {
                guaranteed: static_classes,
            }
        }
    } else {
        ClassSet::Exact {
            guaranteed: static_classes.clone(),
            possible: static_classes,
        }
    };
    let scope_token = attributes.get("data-w-s").cloned();
    let static_id = attributes.get("id").cloned();
    let has_dynamic_id = dynamic.contains_key("id");
    let dynamic_attrs: BTreeSet<String> = dynamic.keys().cloned().collect();
    ElemNode {
        tag: tag.to_ascii_lowercase(),
        is_root: false,
        static_id,
        has_dynamic_id,
        classes,
        static_attrs: attributes.clone(),
        dynamic_attrs,
        scope_token,
    }
}

fn elem_from_ast(tag: &str, attributes: &[ast::Attribute]) -> ElemNode {
    let mut static_attrs = BTreeMap::new();
    let mut dynamic_attrs = BTreeSet::new();
    let mut dyn_class: Option<&ast::Expr> = None;
    for attr in attributes {
        match attr {
            ast::Attribute::Static { name, value, .. } => {
                static_attrs.insert(name.clone(), value.clone());
            }
            ast::Attribute::Dynamic { name, value, .. } => {
                dynamic_attrs.insert(name.clone());
                if name == "class" {
                    dyn_class = Some(value);
                }
            }
            _ => {}
        }
    }
    let mut static_classes: BTreeSet<String> = static_attrs
        .get("class")
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    let classes = if let Some(expr) = dyn_class {
        if let Some((g, p)) = extract_ast_class_expr(expr, 0) {
            static_classes.extend(g);
            let mut possible = static_classes.clone();
            possible.extend(p);
            ClassSet::Exact {
                guaranteed: static_classes,
                possible,
            }
        } else {
            ClassSet::Unknown {
                guaranteed: static_classes,
            }
        }
    } else {
        ClassSet::Exact {
            guaranteed: static_classes.clone(),
            possible: static_classes,
        }
    };
    let scope_token = static_attrs.get("data-w-s").cloned();
    let static_id = static_attrs.get("id").cloned();
    let has_dynamic_id = dynamic_attrs.contains("id");
    ElemNode {
        tag: tag.to_ascii_lowercase(),
        is_root: false,
        static_id,
        has_dynamic_id,
        classes,
        static_attrs,
        dynamic_attrs,
        scope_token,
    }
}

fn elem_from_layout(tag: &str, attributes: &[(String, String)]) -> ElemNode {
    let mut static_attrs = BTreeMap::new();
    for (k, v) in attributes {
        static_attrs.insert(k.clone(), v.clone());
    }
    let classes = ClassSet::from_static(static_attrs.get("class").map(String::as_str));
    let scope_token = static_attrs.get("data-w-s").cloned();
    let static_id = static_attrs.get("id").cloned();
    ElemNode {
        tag: tag.to_ascii_lowercase(),
        is_root: false,
        static_id,
        has_dynamic_id: false,
        classes,
        static_attrs,
        dynamic_attrs: BTreeSet::new(),
        scope_token,
    }
}

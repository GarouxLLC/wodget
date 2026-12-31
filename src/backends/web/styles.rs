//! Bounded standard CSS subset. No URL-bearing values, escapes, imports, or
//! interpolation. Accepted declarations retain their native CSS meaning.
use crate::{Diagnostic, ast::Style};

fn error(message: &str) -> Diagnostic {
    Diagnostic::new("STYLE_VALUE", message, 1, 1)
}

pub(crate) mod animations;
mod colors;
pub(crate) mod graphics;
mod layout;
mod presentation;
pub(crate) mod profile;
pub mod scoped;
pub(crate) mod selectors;
pub mod strict;
pub(crate) mod syntax;
pub mod tokens;
mod typography;
pub(crate) fn font_shorthand_family(value: &str) -> Option<&str> {
    typography::family(value)
}
pub(crate) fn variable_references(value: &str) -> Result<Vec<String>, Diagnostic> {
    let mut references = vec![];
    syntax::value(value, 0, &mut references)?;
    Ok(references)
}

pub(crate) fn balanced_words(value: &str) -> Result<Vec<&str>, Diagnostic> {
    syntax::words(value)
}

/// Origin of a CSS custom-property definition across `tokens {}`, ordinary/scoped
/// `style {}` rules, and typed `@parameter` declarations.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CustomPropertySource {
    TokenLight,
    TokenDark,
    StyleRule,
    ScopedStyleRule,
    Parameter { unit: String },
}

/// Shared custom-property definition used consistently by variable-reference
/// validation, translate expansion checks, typed-parameter alias propagation,
/// and `--strict-css` indirection resolution.
#[derive(Clone, Debug)]
pub(crate) struct CustomPropertyDef {
    pub name: String,
    pub value: String,
    pub span: crate::ast::Span,
    pub source: CustomPropertySource,
}

/// Collects every custom-property definition (case-sensitive) across light and
/// dark `tokens {}` blocks, ordinary and scoped `style {}` rules, and typed
/// `@parameter` declarations.
pub(crate) fn collect_custom_properties(
    styles: &[Style],
    tokens: &[crate::ast::TokenBlock],
) -> Vec<CustomPropertyDef> {
    let mut defs = Vec::new();
    for block in tokens {
        for tok in &block.light {
            defs.push(CustomPropertyDef {
                name: tok.name.clone(),
                value: tok.value.clone(),
                span: tok.span,
                source: CustomPropertySource::TokenLight,
            });
        }
        for tok in &block.dark {
            defs.push(CustomPropertyDef {
                name: tok.name.clone(),
                value: tok.value.clone(),
                span: tok.span,
                source: CustomPropertySource::TokenDark,
            });
        }
    }
    for style in styles {
        if let Some(parameter) = &style.parameter {
            defs.push(CustomPropertyDef {
                name: parameter.name.clone(),
                value: format!("{}{}", parameter.initial, parameter.unit),
                span: style.selector_span,
                source: CustomPropertySource::Parameter {
                    unit: parameter.unit.clone(),
                },
            });
            continue;
        }
        let source = if style.scope.is_some() {
            CustomPropertySource::ScopedStyleRule
        } else {
            CustomPropertySource::StyleRule
        };
        for (i, (key, value)) in style.properties.iter().enumerate() {
            if key.starts_with("--") {
                defs.push(CustomPropertyDef {
                    name: key.clone(),
                    value: value.clone(),
                    span: style.property_spans.get(i).copied().unwrap_or(style.span),
                    source: source.clone(),
                });
            }
        }
    }
    defs
}

const TRANSLATE_LEN_0: u8 = 1 << 0;
const TRANSLATE_LEN_1: u8 = 1 << 1;
const TRANSLATE_LEN_4_PLUS: u8 = 1 << 4;
const TRANSLATE_PCT_0: u8 = 1 << 0;
const TRANSLATE_PCT_2_PLUS: u8 = 1 << 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TranslateSummary {
    /// Bit `k` in `0..=3` means expansion can produce `k` tokens;
    /// bit `4` means expansion can produce `>= 4` tokens.
    lens: u8,
    /// Bit `k` in `0..=1` means a static `%` can land at token index `k`;
    /// bit `2` means a static `%` can land at token index `>= 2`.
    static_pct: u8,
    /// Bit `k` in `0..=1` means a `%`-unit `@parameter` can land at token index `k`;
    /// bit `2` means a `%`-unit `@parameter` can land at token index `>= 2`.
    param_pct: u8,
    /// True if any token is outside the admitted `translate` token grammar.
    invalid_token: bool,
}

impl TranslateSummary {
    const fn empty() -> Self {
        Self {
            lens: TRANSLATE_LEN_0,
            static_pct: 0,
            param_pct: 0,
            invalid_token: false,
        }
    }

    const fn single(static_pct: bool, param_pct: bool) -> Self {
        Self {
            lens: TRANSLATE_LEN_1,
            static_pct: if static_pct { TRANSLATE_PCT_0 } else { 0 },
            param_pct: if param_pct { TRANSLATE_PCT_0 } else { 0 },
            invalid_token: false,
        }
    }

    const fn join(self, other: Self) -> Self {
        Self {
            lens: self.lens | other.lens,
            static_pct: self.static_pct | other.static_pct,
            param_pct: self.param_pct | other.param_pct,
            invalid_token: self.invalid_token | other.invalid_token,
        }
    }

    fn shift_pct(lens: u8, pct: u8) -> u8 {
        let mut out = 0u8;
        for len in 0..=4u8 {
            if lens & (1 << len) == 0 {
                continue;
            }
            for pos in 0..=2u8 {
                if pct & (1 << pos) != 0 {
                    out |= 1 << (len + pos).min(2);
                }
            }
        }
        out
    }

    fn concat(self, other: Self) -> Self {
        let mut lens = 0u8;
        for a in 0..=4u8 {
            if self.lens & (1 << a) == 0 {
                continue;
            }
            for b in 0..=4u8 {
                if other.lens & (1 << b) != 0 {
                    lens |= 1 << (a + b).min(4);
                }
            }
        }
        Self {
            lens,
            static_pct: self.static_pct | Self::shift_pct(self.lens, other.static_pct),
            param_pct: self.param_pct | Self::shift_pct(self.lens, other.param_pct),
            invalid_token: self.invalid_token | other.invalid_token,
        }
    }

    const fn rejects_static(self) -> bool {
        self.lens == 0
            || self.invalid_token
            || (self.static_pct & TRANSLATE_PCT_2_PLUS != 0)
            || (self.lens & TRANSLATE_LEN_4_PLUS != 0)
    }
}

fn split_pure_call(word: &str) -> Result<Option<(&str, &str)>, Diagnostic> {
    let Some((name, tail)) = word.split_once('(') else {
        return Ok(None);
    };
    if !word.ends_with(')') {
        return Ok(None);
    }
    let Some(end) = syntax::until(tail, ')')? else {
        return Ok(None);
    };
    if end + 1 != tail.len() {
        return Ok(None);
    }
    Ok(Some((name, &tail[..end])))
}

fn translate_word_summary(
    word: &str,
    env: Option<(
        &std::collections::BTreeMap<String, TranslateSummary>,
        &std::collections::BTreeSet<String>,
    )>,
) -> Result<TranslateSummary, Diagnostic> {
    if let Some((name, args)) = split_pure_call(word)? {
        if name == "var" {
            let (var_name, fallback) = match syntax::until(args, ',')? {
                Some(comma) => (args[..comma].trim(), Some(&args[comma + 1..])),
                None => (args.trim(), None),
            };
            let mut summary = match env {
                Some((summaries, defined)) if defined.contains(var_name) => {
                    summaries.get(var_name).copied().unwrap_or_default()
                }
                _ => TranslateSummary::single(false, false),
            };
            if let Some(fb) = fallback {
                summary = summary.join(translate_value_summary(fb, env)?);
            }
            return Ok(summary);
        }
        if matches!(name, "calc" | "min" | "max" | "clamp") {
            let mut static_pct = args.contains('%');
            let mut param_pct = false;
            if let Some((summaries, _)) = env {
                for reference in variable_references(args)? {
                    if let Some(s) = summaries.get(&reference) {
                        static_pct |= s.static_pct != 0;
                        param_pct |= s.param_pct != 0;
                    }
                }
            }
            return Ok(TranslateSummary::single(static_pct, param_pct));
        }
    }
    if signed_length(word) {
        return Ok(TranslateSummary::single(word.ends_with('%'), false));
    }
    if matches!(word, "none" | "inherit" | "initial" | "unset" | "revert") {
        return Ok(TranslateSummary::single(false, false));
    }
    let mut static_pct = if word.contains('%') {
        TRANSLATE_PCT_0
    } else {
        0
    };
    let mut param_pct = 0u8;
    if let Some((summaries, _)) = env {
        for reference in variable_references(word)? {
            if let Some(s) = summaries.get(&reference) {
                if s.static_pct != 0 {
                    static_pct |= TRANSLATE_PCT_0;
                }
                if s.param_pct != 0 {
                    param_pct |= TRANSLATE_PCT_0;
                }
            }
        }
    }
    Ok(TranslateSummary {
        lens: TRANSLATE_LEN_1,
        static_pct,
        param_pct,
        invalid_token: true,
    })
}

fn translate_value_summary(
    value: &str,
    env: Option<(
        &std::collections::BTreeMap<String, TranslateSummary>,
        &std::collections::BTreeSet<String>,
    )>,
) -> Result<TranslateSummary, Diagnostic> {
    let words = syntax::words(value)?;
    let mut acc = TranslateSummary::empty();
    for word in words {
        acc = acc.concat(translate_word_summary(word, env)?);
    }
    Ok(acc)
}

/// Ensures no static `%`, `%`-bearing `var()` fallback, design token, or `%`-unit
/// `@parameter` can land at expanded token index `>= 2` (the Z component) of
/// `translate`, including across multi-token static, token, or dynamic custom
/// property chains (both light and dark themes).
pub(crate) fn validate_translate(
    styles: &[Style],
    tokens: &[crate::ast::TokenBlock],
) -> Result<(), Diagnostic> {
    use std::collections::{BTreeMap, BTreeSet};
    if !styles.iter().any(|style| {
        style.parameter.is_none() && style.properties.iter().any(|(key, _)| key == "translate")
    }) {
        return Ok(());
    }
    let mut summaries: BTreeMap<String, TranslateSummary> = BTreeMap::new();
    let mut defined: BTreeSet<String> = BTreeSet::new();
    let mut custom_defs: Vec<(String, String)> = Vec::new();
    for def in collect_custom_properties(styles, tokens) {
        defined.insert(def.name.clone());
        match def.source {
            CustomPropertySource::Parameter { unit } => {
                let entry = summaries.entry(def.name).or_default();
                *entry = entry.join(TranslateSummary::single(false, unit == "%"));
            }
            CustomPropertySource::TokenLight
            | CustomPropertySource::TokenDark
            | CustomPropertySource::StyleRule
            | CustomPropertySource::ScopedStyleRule => {
                custom_defs.push((def.name, def.value));
            }
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (name, value) in &custom_defs {
            let summary = translate_value_summary(value, Some((&summaries, &defined)))?;
            let entry = summaries.entry(name.clone()).or_default();
            let next = entry.join(summary);
            if next != *entry {
                *entry = next;
                changed = true;
            }
        }
    }
    for style in styles {
        if style.parameter.is_some() {
            continue;
        }
        for (i, (key, value)) in style.properties.iter().enumerate() {
            if key != "translate" {
                continue;
            }
            let span = style.property_spans.get(i).copied().unwrap_or(style.span);
            let summary = translate_value_summary(value, Some((&summaries, &defined)))?;
            if summary.param_pct & TRANSLATE_PCT_2_PLUS != 0 {
                return Err(Diagnostic::new(
                    "STYLE_PARAMETER",
                    "percentage style parameter cannot reach translate z component",
                    0,
                    0,
                )
                .at_span(span));
            }
            if summary.rejects_static() {
                return Err(error("unsupported CSS value for translate").at_span(span));
            }
        }
    }
    Ok(())
}
pub fn parse(source: &str, line: usize, column: usize) -> Result<Vec<Style>, Diagnostic> {
    parse_at(source, line, column, 0)
}
pub(crate) fn parse_at(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<Style>, Diagnostic> {
    syntax::parse(source, line, column, offset)
}

pub fn validate(styles: &[Style]) -> Result<(), Diagnostic> {
    validate_with_tokens(styles, &[])
}

pub fn validate_with_tokens(
    styles: &[Style],
    tokens: &[crate::ast::TokenBlock],
) -> Result<(), Diagnostic> {
    use std::collections::{BTreeMap, BTreeSet};
    type Definition = (usize, Vec<String>, crate::ast::Span);
    let mut definitions: BTreeMap<String, Vec<Definition>> = BTreeMap::new();
    let mut declarations = Vec::new();
    for block in tokens {
        for tok in block.light.iter().chain(block.dark.iter()) {
            let mut refs = Vec::new();
            syntax::value(&tok.value, 0, &mut refs).map_err(|e| e.at_span(tok.span))?;
            let decl = (tok.value.len(), refs, tok.span);
            definitions
                .entry(tok.name.clone())
                .or_default()
                .push(decl.clone());
            declarations.push(decl);
            if declarations.len() > crate::limits::css_declarations() {
                return Err(error("too many CSS declarations").at_span(tok.span));
            }
        }
    }
    let mut animation_definitions = BTreeMap::new();
    let animations = styles
        .iter()
        .filter_map(|s| s.keyframes.as_deref())
        .collect();
    if styles.len() > crate::limits::css_rules() {
        return Err(error("too many CSS rules"));
    }
    for style in styles {
        if let Some(name) = &style.keyframes
            && (!animations::name(name)
                || animation_definitions
                    .insert(name, style.span)
                    .is_some_and(|old| old != style.span))
        {
            return Err(error(
                "keyframes require a unique author animation name across modules and style blocks",
            )
            .at_span(style.span));
        }
        if let Some(parameter) = &style.parameter {
            if !style.media.is_empty()
                || !style.container.is_empty()
                || style.keyframes.is_some()
                || style.scope.is_some()
            {
                return Err(Diagnostic::new(
                    "STYLE_PARAMETER",
                    "@parameter declarations must be top-level global declarations and cannot appear inside @media, @container, @keyframes, or scoped blocks",
                    0,
                    0,
                )
                .at_span(style.selector_span));
            }
            definitions
                .entry(parameter.name.clone())
                .or_default()
                .push((32, vec![], style.span));
            continue;
        }
        if style.keyframes.is_some() {
            animations::step(&style.selector).map_err(|e| e.at_span(style.selector_span))?;
        } else if !matches!(
            style.scope,
            Some(crate::ast::StyleScope::Containment { .. })
        ) {
            validate_selector(&style.selector).map_err(|e| e.at_span(style.selector_span))?;
        }
        animations::validate_rule(style, &animations)?;
        if style
            .properties
            .iter()
            .any(|(key, _)| key == "touch-action")
        {
            let facts = selectors::parse(&style.selector)?;
            if facts.state_matching || facts.pointer_state {
                return Err(Diagnostic::new("UIX_STYLE_STATE",
                    "touch-action rules require selectors independent of browser state; use an author class binding",
                    0, 0).at_span(style.selector_span));
            }
        }
        if style.media.len() + style.container.len() > crate::limits::css_media_depth() {
            return Err(error("media/container nesting limit").at_span(style.span));
        }
        for (i, condition) in style.media.iter().enumerate() {
            syntax::media(condition)
                .map_err(|e| e.at_span(style.media_spans.get(i).copied().unwrap_or(style.span)))?;
        }
        for (i, condition) in style.container.iter().enumerate() {
            syntax::container(condition).map_err(|e| {
                e.at_span(style.container_spans.get(i).copied().unwrap_or(style.span))
            })?;
        }
        for (i, (key, value)) in style.properties.iter().enumerate() {
            let span = style.property_spans.get(i).copied().unwrap_or(style.span);
            property(key, value).map_err(|e| e.at_span(span))?;
            let mut refs = Vec::new();
            if key != "content" {
                syntax::value(value, 0, &mut refs).map_err(|e| e.at_span(span))?;
            }
            let declaration = (value.len(), refs, span);
            if key.starts_with("--") {
                definitions
                    .entry(key.clone())
                    .or_default()
                    .push(declaration.clone());
            }
            declarations.push(declaration);
            if declarations.len() > crate::limits::css_declarations() {
                return Err(error("too many CSS declarations").at_span(span));
            }
        }
        // Native transition-property defaults to `all`. Every rule capable of
        // activating/delaying transitions must co-select a closed property list,
        // so differing selectors/media cannot leave that unsafe default active.
        if !style
            .properties
            .iter()
            .any(|(key, _)| matches!(key.as_str(), "transition" | "transition-property"))
            && let Some((index, _)) = style.properties.iter().enumerate().find(|(_, (key, _))| {
                matches!(key.as_str(), "transition-duration" | "transition-delay")
            })
        {
            return Err(Diagnostic::new("STYLE_TRANSITION_PROPERTY", "transition-duration and transition-delay require transition-property or transition in the same rule; native default all is not admitted", 0, 0)
                .at_span(style.property_spans.get(index).copied().unwrap_or(style.span)));
        }
    }
    for (_, refs, span) in &declarations {
        if refs.iter().any(|name| !definitions.contains_key(name)) {
            return Err(error("CSS variable has no declaration").at_span(*span));
        }
    }
    fn visit(
        name: &str,
        defs: &BTreeMap<String, Vec<Definition>>,
        active: &mut BTreeSet<String>,
        memo: &mut BTreeMap<String, (usize, usize)>,
    ) -> Result<(usize, usize), Diagnostic> {
        if let Some(result) = memo.get(name) {
            return Ok(*result);
        }
        if active.len() >= crate::limits::css_variable_depth() || !active.insert(name.into()) {
            return Err(error("cyclic or too-deep CSS variables"));
        }
        let Some(entries) = defs.get(name) else {
            return Err(error("CSS variable has no declaration"));
        };
        let mut result = (0, 1);
        for (size, refs, span) in entries {
            let mut cost = *size;
            let mut depth = 1;
            for next in refs {
                let (child, levels) =
                    visit(next, defs, active, memo).map_err(|e| e.with_fallback_span(*span))?;
                cost = cost.saturating_add(child);
                depth = depth.max(levels + 1);
            }
            if cost > crate::limits::css_variable_expansion()
                || depth > crate::limits::css_variable_depth()
            {
                return Err(error("CSS variable expansion limit").at_span(*span));
            }
            result.0 = result.0.max(cost);
            result.1 = result.1.max(depth);
        }
        active.remove(name);
        memo.insert(name.into(), result);
        Ok(result)
    }
    let mut memo = BTreeMap::new();
    for name in definitions.keys() {
        visit(name, &definitions, &mut BTreeSet::new(), &mut memo)?;
    }
    for (size, refs, span) in declarations {
        let cost = refs
            .iter()
            .fold(size, |n, name| n.saturating_add(memo[name].0));
        if cost > crate::limits::css_variable_expansion() {
            return Err(error("CSS variable expansion limit").at_span(span));
        }
    }
    validate_translate(styles, tokens)?;
    Ok(())
}
pub fn identifier(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn validate_selector(selector: &str) -> Result<(), Diagnostic> {
    selectors::parse(selector).map(|_| ())
}

fn number(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        && value
            .parse::<f64>()
            .is_ok_and(|n| n.is_finite() && (0.0..=crate::limits::css_number() as f64).contains(&n))
}
fn length(value: &str, fraction: bool) -> bool {
    if value == "0" {
        return true;
    }
    [
        "px", "rem", "em", "%", "vw", "vh", "dvw", "dvh", "svw", "svh", "lvw", "lvh", "ch", "pt",
        "pc", "in", "cm", "mm", "q", "fr",
    ]
    .iter()
    .any(|unit| (*unit != "fr" || fraction) && value.strip_suffix(unit).is_some_and(number))
}
fn signed_length(value: &str) -> bool {
    length(value.strip_prefix('-').unwrap_or(value), false)
}

fn dimension(value: &str) -> bool {
    if length(value, false) {
        return true;
    }
    for function in ["min", "max", "clamp"] {
        if let Some(args) = value
            .strip_prefix(&format!("{function}("))
            .and_then(|s| s.strip_suffix(')'))
        {
            let Ok(parts) = syntax::split(args, ',') else {
                return false;
            };
            return (if function == "clamp" {
                parts.len() == 3
            } else {
                !parts.is_empty()
            }) && parts.iter().all(|s| dimension(s.trim()) || length_sum(s));
        }
    }
    if let Some(args) = value
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return length_sum(args);
    }
    false
}
fn length_sum(value: &str) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    !parts.is_empty()
        && parts.len() % 2 == 1
        && parts.iter().enumerate().all(|(i, part)| {
            if i % 2 == 0 {
                signed_length(part)
            } else {
                matches!(*part, "+" | "-")
            }
        })
}
fn lengths(value: &str, max: usize, auto: bool) -> bool {
    let parts: Vec<_> = value.split_whitespace().collect();
    !parts.is_empty()
        && parts.len() <= max
        && parts
            .iter()
            .all(|s| length(s, false) || (auto && *s == "auto"))
}
fn color(value: &str) -> bool {
    if let Some(arguments) = value
        .strip_prefix("color-mix(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return colors::mix(arguments);
    }
    for function in ["rgb", "rgba", "hsl", "hsla"] {
        if let Some(args) = value
            .strip_prefix(&format!("{function}("))
            .and_then(|s| s.strip_suffix(')'))
        {
            let comma = args.contains(',');
            let parts: Vec<_> = if comma {
                if args.contains('/') {
                    return false;
                }
                args.split(',').map(str::trim).collect()
            } else {
                let groups: Vec<_> = args.split('/').collect();
                if groups.len() > 2 {
                    return false;
                }
                let mut parts: Vec<_> = groups[0].split_whitespace().collect();
                if parts.len() != 3 {
                    return false;
                }
                if groups.len() == 2 {
                    parts.push(groups[1].trim());
                }
                parts
            };
            if comma
                && function.starts_with("rgb")
                && parts
                    .iter()
                    .take(3)
                    .any(|p| p.ends_with('%') != parts[0].ends_with('%'))
            {
                return false;
            }
            return (3..=4).contains(&parts.len())
                && parts.iter().enumerate().all(|(i, s)| {
                    let percent = s.ends_with('%');
                    if function.starts_with("hsl")
                        && i < 3
                        && ((i == 0 && percent) || (i > 0 && !percent))
                    {
                        return false;
                    }
                    let token = if function.starts_with("hsl") && i == 0 {
                        s.trim_end_matches("deg")
                    } else {
                        s.trim_end_matches('%')
                    };
                    token.parse::<f64>().is_ok_and(|n| {
                        n.is_finite()
                            && n >= 0.0
                            && n <= if percent {
                                100.0
                            } else if i == 3 {
                                1.0
                            } else if function.starts_with("hsl") {
                                if i == 0 { 360.0 } else { 0.0 }
                            } else {
                                255.0
                            }
                    })
                });
        }
    }
    [
        "transparent",
        "currentColor",
        "black",
        "white",
        "red",
        "green",
        "blue",
        "gray",
    ]
    .contains(&value)
        || value.strip_prefix('#').is_some_and(|s| {
            matches!(s.len(), 3 | 4 | 6 | 8) && s.bytes().all(|c| c.is_ascii_hexdigit())
        })
}
fn visual_functions(value: &str, filter: bool) -> bool {
    if value == "none" {
        return true;
    }
    let Ok(parts) = syntax::split(value, ' ') else {
        return false;
    };
    parts.into_iter().filter(|p| !p.is_empty()).all(|part| {
        let Some((name, args)) = part.split_once('(') else {
            return false;
        };
        let Some(args) = args.strip_suffix(')') else {
            return false;
        };
        if filter {
            return matches!(name, "brightness" | "contrast" | "saturate") && number(args);
        }
        match name {
            "rotate" => args.strip_suffix("deg").is_some_and(|s| {
                s.parse::<f64>()
                    .is_ok_and(|n| n.is_finite() && n.abs() <= crate::limits::css_angle() as f64)
            }),
            "scaleX" | "scaleY" => graphics::scale(args),
            "translateX" | "translateY" => signed_length(args),
            "translate" | "scale" => {
                let parts: Vec<_> = args.split(',').map(str::trim).collect();
                (1..=2).contains(&parts.len())
                    && parts.iter().all(|p| {
                        if name == "scale" {
                            number(p)
                        } else {
                            signed_length(p)
                        }
                    })
            }
            _ => false,
        }
    })
}
fn shadows(value: &str) -> bool {
    if value == "none" {
        return true;
    }
    let Ok(parts) = syntax::split(value, ',') else {
        return false;
    };
    parts.len() <= crate::limits::css_shadows()
        && parts.iter().all(|part| {
            let Ok(tokens) = syntax::split(part.trim(), ' ') else {
                return false;
            };
            let mut lengths = 0;
            let mut colors = 0;
            let mut inset = 0;
            for token in tokens.into_iter().filter(|t| !t.is_empty()) {
                if token == "inset" {
                    inset += 1;
                } else if signed_length(token) {
                    lengths += 1;
                    if lengths == 3 && token.starts_with('-') {
                        return false;
                    }
                } else if color(token) {
                    colors += 1;
                } else {
                    return false;
                }
            }
            (2..=4).contains(&lengths) && colors <= 1 && inset <= 1
        })
}

struct Tracks<'a> {
    rest: &'a str,
    automatic: usize,
}
impl Tracks<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }
    fn eat(&mut self, c: char) -> bool {
        self.space();
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn word(&mut self) -> String {
        self.space();
        let end = self
            .rest
            .find(|c: char| c.is_whitespace() || "(),".contains(c))
            .unwrap_or(self.rest.len());
        let word = self.rest[..end].to_owned();
        self.rest = &self.rest[end..];
        word
    }
    fn math(&mut self, name: &str) -> bool {
        if !self.eat('(') {
            return false;
        }
        let Ok(Some(end)) = syntax::until(self.rest, ')') else {
            return false;
        };
        let value = format!("{name}({})", &self.rest[..end]);
        self.rest = &self.rest[end + 1..];
        dimension(&value)
    }
    fn breadth_word(&mut self, word: &str, flex: bool, intrinsic: bool) -> Option<bool> {
        if length(word, false) {
            Some(true)
        } else if matches!(word, "min" | "max" | "clamp" | "calc") {
            self.math(word).then_some(true)
        } else if intrinsic && matches!(word, "auto" | "min-content" | "max-content")
            || flex && length(word, true)
        {
            Some(false)
        } else {
            None
        }
    }
    fn breadth(&mut self, flex: bool) -> Option<bool> {
        let word = self.word();
        self.breadth_word(&word, flex, true)
    }
    fn track(&mut self, depth: usize, repeat: bool) -> Option<bool> {
        if depth > crate::limits::css_grid_depth() {
            return None;
        }
        let word = self.word();
        match word.as_str() {
            "minmax" => {
                if !self.eat('(') {
                    return None;
                }
                let min = self.breadth(false)?;
                if !self.eat(',') {
                    return None;
                }
                let max = self.breadth(true)?;
                if !self.eat(')') {
                    return None;
                }
                Some(min || max)
            }
            "fit-content" => {
                if !self.eat('(') {
                    return None;
                }
                let word = self.word();
                self.breadth_word(&word, false, false)?;
                self.eat(')').then_some(false)
            }
            "repeat" if repeat => {
                if !self.eat('(') {
                    return None;
                }
                let count = self.word();
                let auto = matches!(count.as_str(), "auto-fit" | "auto-fill");
                if !auto
                    && !count.parse::<u16>().is_ok_and(|n| {
                        (1..=crate::limits::css_grid_repeat()).contains(&(n as usize))
                    })
                {
                    return None;
                }
                if auto {
                    self.automatic += 1;
                    if self.automatic > 1 {
                        return None;
                    }
                }
                if !self.eat(',') {
                    return None;
                }
                let mut fixed = self.track(depth + 1, false)?;
                while !self.eat(')') {
                    fixed &= self.track(depth + 1, false)?;
                }
                if auto && !fixed { None } else { Some(fixed) }
            }
            _ => self.breadth_word(&word, true, true),
        }
    }
}
pub fn property(key: &str, value: &str) -> Result<String, Diagnostic> {
    if value.len() > crate::limits::css_value_bytes() {
        return Err(error("CSS value too long"));
    }
    if key == "content" {
        if !animations::literal_content(value) {
            return Err(error("content requires one string literal"));
        }
        return Ok(format!("{key}:{value}"));
    }
    let has_var = syntax::value(value, 0, &mut Vec::new())?;
    if let Some(valid) = animations::property(key, value) {
        return if valid {
            Ok(format!("{key}:{value}"))
        } else {
            Err(error("animation requires a closed literal value"))
        };
    }
    if key.strip_prefix("--").is_some_and(identifier) {
        return Ok(format!("{key}:{value}"));
    }
    // The old variable fallback must not bypass the new single-image grammar.
    // Pure variable backgrounds keep their established computed-value behavior.
    if key == "background" && graphics::contains_gradient(value) && !graphics::image(value) {
        return Err(error(
            "background gradients require one complete literal image; put variable images in a custom property",
        ));
    }
    // New property grammars are closed, including through var()/CSS-wide resets.
    // Existing properties keep their established variable and reset behavior.
    if let Some(valid) = graphics::property(key, value) {
        return if valid {
            Ok(format!("{key}:{value}"))
        } else {
            Err(error(&format!("unsupported CSS value for {key}")))
        };
    }
    let valid = if let Some(valid) =
        presentation::property(key, value).or_else(|| layout::property(key, value))
    {
        if presentation::literal_bounded(key) && !valid {
            return Err(error(&format!("{key} requires its bounded value grammar")));
        }
        valid
    } else {
        match key {
            "border" | "border-bottom" | "border-top" | "border-left" | "border-right" => {
                let parts: Vec<_> = syntax::split(value, ' ')?
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect();
                value == "none"
                    || value == "0"
                    || (parts.len() == 3
                        && length(parts[0], false)
                        && ["solid", "dashed", "dotted"].contains(&parts[1])
                        && color(parts[2]))
            }
            "border-collapse" => ["collapse", "separate"].contains(&value),
            "letter-spacing" => value == "normal" || signed_length(value),
            "cursor" => [
                "default",
                "pointer",
                "text",
                "grab",
                "grabbing",
                "not-allowed",
                "move",
            ]
            .contains(&value),
            "opacity" => value.parse::<f64>().is_ok_and(|n| (0.0..=1.0).contains(&n)),
            "color"
            | "background"
            | "background-color"
            | "border-color"
            | "border-bottom-color"
            | "accent-color" => {
                color(value) || key == "background" && (value == "none" || graphics::image(value))
            }
            "padding" | "border-radius" | "border-width" => lengths(value, 4, false),
            "margin" => layout::signed_spacing(value, 4),
            "gap" => lengths(value, 2, false),
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" | "row-gap"
            | "column-gap" => lengths(value, 1, false),
            "font-size" => dimension(value),
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                value == "auto" || signed_length(value)
            }
            "width" | "height" | "min-width" | "min-height" => value == "auto" || dimension(value),
            "max-width" | "max-height" => value == "none" || dimension(value),
            "position" => ["static", "relative", "absolute", "fixed", "sticky"].contains(&value),
            "top" | "right" | "bottom" | "left" => {
                value == "auto" || signed_length(value) || dimension(value)
            }
            "inset" => {
                value.split_whitespace().count() <= 4
                    && value
                        .split_whitespace()
                        .all(|s| s == "auto" || signed_length(s))
            }
            "z-index" => value == "auto" || value.parse::<i16>().is_ok(),
            "box-shadow" => shadows(value),
            "transform" => visual_functions(value, false),
            "translate" => {
                if has_var {
                    let summary = translate_value_summary(value, None)?;
                    if summary.rejects_static() {
                        return Err(error("unsupported CSS value for translate"));
                    }
                    true
                } else {
                    value == "none" || {
                        let parts = syntax::words(value)?;
                        match parts.as_slice() {
                            [x] => signed_length(x),
                            [x, y] => signed_length(x) && signed_length(y),
                            [x, y, z] => {
                                signed_length(x)
                                    && signed_length(y)
                                    && !z.ends_with('%')
                                    && signed_length(z)
                            }
                            _ => false,
                        }
                    }
                }
            }
            "filter" => visual_functions(value, true),
            "box-sizing" => ["border-box", "content-box"].contains(&value),
            "color-scheme" => ["light", "dark", "light dark", "normal"].contains(&value),
            "resize" => ["none", "both", "horizontal", "vertical"].contains(&value),
            "user-select" => ["none", "auto", "text", "all"].contains(&value),
            "text-overflow" => ["ellipsis", "clip"].contains(&value),
            "text-transform" => ["none", "uppercase", "lowercase", "capitalize"].contains(&value),
            "text-decoration" => ["none", "underline", "line-through", "overline"].contains(&value),
            "border-spacing" => lengths(value, 2, false),
            "outline" => value == "none" || property("border", value).is_ok(),
            "outline-offset" => signed_length(value),
            "flex" => {
                ["none", "auto", "initial"].contains(&value) || number(value) || {
                    let parts: Vec<_> = value.split_whitespace().collect();
                    parts.len() == 3
                        && number(parts[0])
                        && number(parts[1])
                        && (length(parts[2], false) || parts[2] == "auto")
                }
            }
            "display" => layout::display(value),
            "border-style" => ["solid", "dashed", "dotted", "none"].contains(&value),
            "font-weight" => {
                ["normal", "bold", "400", "500", "600", "700", "800", "900"].contains(&value)
            }
            "font" => typography::font(value),
            "font-family" => typography::families(value),
            "line-height" => number(value) || lengths(value, 1, false) || value == "normal",
            "place-items" => {
                let parts: Vec<_> = value.split_whitespace().collect();
                !parts.is_empty()
                    && parts.len() <= 2
                    && parts
                        .iter()
                        .all(|p| ["start", "end", "center", "stretch", "baseline"].contains(p))
            }
            "align-items" | "align-self" | "justify-items" | "justify-self" => [
                "start",
                "end",
                "center",
                "stretch",
                "baseline",
                "auto",
                "flex-start",
                "flex-end",
            ]
            .contains(&value),
            "justify-content" | "align-content" => [
                "start",
                "end",
                "center",
                "stretch",
                "space-between",
                "space-around",
                "space-evenly",
                "flex-start",
                "flex-end",
            ]
            .contains(&value),
            "flex-direction" => ["row", "column", "row-reverse", "column-reverse"].contains(&value),
            "flex-wrap" => ["wrap", "nowrap", "wrap-reverse"].contains(&value),
            "flex-grow" | "flex-shrink" => number(value),
            "flex-basis" => value == "auto" || length(value, false),
            "text-align" => ["start", "end", "left", "right", "center"].contains(&value),
            "overflow" | "overflow-x" | "overflow-y" => {
                ["auto", "hidden", "scroll", "visible", "clip"].contains(&value)
            }
            "white-space" => ["normal", "pre", "pre-wrap", "nowrap", "pre-line"].contains(&value),
            "grid-template-columns"
            | "grid-template-rows"
            | "grid-auto-columns"
            | "grid-auto-rows" => {
                let mut tracks = Tracks {
                    rest: value,
                    automatic: 0,
                };
                let repeat = key.starts_with("grid-template");
                let mut valid = true;
                let mut fixed = true;
                while !tracks.rest.trim().is_empty() {
                    match tracks.track(0, repeat) {
                        Some(f) => fixed &= f,
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                (valid && (tracks.automatic == 0 || fixed)) || (repeat && value == "none")
            }
            "grid-column" | "grid-row" => {
                value.split('/').count() <= 2
                    && value.split('/').all(|v| {
                        let v = v.trim();
                        v == "auto"
                            || v == "-1"
                            || v.strip_prefix("span ")
                                .unwrap_or(v)
                                .parse::<u16>()
                                .is_ok_and(|n| {
                                    (1..=crate::limits::css_grid_repeat()).contains(&(n as usize))
                                })
                    })
            }
            _ => return Err(error(&format!("unsupported CSS property {key}"))),
        }
    };
    if !valid && !has_var && !["inherit", "initial", "unset", "revert"].contains(&value) {
        return Err(error(&format!("unsupported CSS value for {key}")));
    }
    Ok(format!("{key}:{value}"))
}

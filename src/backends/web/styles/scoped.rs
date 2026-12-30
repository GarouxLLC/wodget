//! Compile-time scoped CSS (`scoped style { ... }`) and per-actor visual
//! containment (`isolated_style`).
//!
//! Deterministic SHA-256 scope tokens (`data-w-s="s<10-hex>"`) are stamped onto
//! component/actor elements before IR lowering so SSR HTML, WASM VDOM, and
//! Classic Web emit identical attributes with zero runtime JS cost, zero FOUC,
//! and zero hydration mismatch.

use crate::{
    Diagnostic,
    ast::{Attribute, LayoutNode, Node, Program, Style, StyleScope},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use super::syntax;

/// Computes the deterministic compile-time `data-w-s` scope token for a
/// component or actor (`s` + 10 lowercase hex chars from SHA-256).
pub fn scope_token(kind: &str, name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"wodget-scope-v1:");
    hasher.update(kind.as_bytes());
    hasher.update(b":");
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut token = String::with_capacity(11);
    token.push('s');
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &byte in &digest[..5] {
        token.push(HEX[(byte >> 4) as usize] as char);
        token.push(HEX[(byte & 0x0F) as usize] as char);
    }
    debug_assert!(wodget_dom_vocab::is_safe_scope_token_value(&token));
    token
}

/// Stamps `data-w-s="<token>"` onto every HTML/SVG element directly owned by
/// the template (`Node::Element` with lowercase tag, skipping `<slot>` and
/// child `<Component>` instantiations). Recurses through `If`, `Each`,
/// `Outlet`, and nested HTML/SVG elements.
pub(crate) fn stamp_nodes(nodes: &mut [Node], token: &str) {
    for node in nodes {
        match node {
            Node::Element {
                span,
                tag,
                attributes,
                children,
                ..
            } => {
                let is_component = tag.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                if tag == "slot" {
                    // `<slot>` itself is replaced during expansion, but its fallback
                    // descendants belong to the defining component's scope.
                    stamp_nodes(children, token);
                } else if !is_component {
                    let already_stamped = attributes
                        .iter()
                        .any(|a| matches!(a, Attribute::Static { name, .. } if name == "data-w-s"));
                    if !already_stamped {
                        attributes.push(Attribute::Static {
                            span: *span,
                            name: "data-w-s".into(),
                            value: token.into(),
                        });
                    }
                    stamp_nodes(children, token);
                } else {
                    // Caller-supplied `<fill>` / default slot children inside a
                    // component invocation belong to the caller's scope!
                    stamp_slot_fills(children, token);
                }
            }
            Node::If { yes, no, .. } => {
                stamp_nodes(yes, token);
                stamp_nodes(no, token);
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => {
                stamp_nodes(children, token);
            }
            Node::Text { .. } => {}
        }
    }
}

fn stamp_slot_fills(children: &mut [Node], token: &str) {
    for child in children {
        match child {
            Node::Element { tag, children, .. } if tag == "fill" => {
                stamp_nodes(children, token);
            }
            other => {
                stamp_nodes(std::slice::from_mut(other), token);
            }
        }
    }
}

fn reject_author_scope_attr_in_layout(nodes: &[LayoutNode]) -> Result<(), Diagnostic> {
    for node in nodes {
        if let LayoutNode::Element {
            attributes,
            children,
            span,
            ..
        } = node
        {
            for (name, _) in attributes {
                if name.eq_ignore_ascii_case("data-w-s") {
                    return Err(Diagnostic::new(
                        "STYLE_SCOPE_RESERVED_ATTR",
                        "attribute `data-w-s` is reserved for compiler-generated scoped styles and cannot be authored directly",
                        0,
                        0,
                    )
                    .at_span(*span));
                }
            }
            reject_author_scope_attr_in_layout(children)?;
        }
    }
    Ok(())
}

fn reject_author_scope_attr_in_nodes(nodes: &[Node]) -> Result<(), Diagnostic> {
    for node in nodes {
        match node {
            Node::Element {
                attributes,
                children,
                ..
            } => {
                for attr in attributes {
                    match attr {
                        Attribute::Static { name, span, .. }
                        | Attribute::Dynamic { name, span, .. }
                            if name.eq_ignore_ascii_case("data-w-s") =>
                        {
                            return Err(Diagnostic::new(
                                "STYLE_SCOPE_RESERVED_ATTR",
                                "attribute `data-w-s` is reserved for compiler-generated scoped styles and cannot be authored directly",
                                0,
                                0,
                            )
                            .at_span(*span));
                        }
                        _ => {}
                    }
                }
                reject_author_scope_attr_in_nodes(children)?;
            }
            Node::If { yes, no, .. } => {
                reject_author_scope_attr_in_nodes(yes)?;
                reject_author_scope_attr_in_nodes(no)?;
            }
            Node::Each { children, .. } | Node::Outlet { children, .. } => {
                reject_author_scope_attr_in_nodes(children)?;
            }
            Node::Text { .. } => {}
        }
    }
    Ok(())
}

fn compound_is_global_document_selector(compound: &str) -> bool {
    let lower = compound.trim().to_ascii_lowercase();
    if lower == ":root"
        || lower.starts_with(":root.")
        || lower.starts_with(":root#")
        || lower.starts_with(":root[")
        || lower.starts_with(":root:")
    {
        return true;
    }
    let tag_end = lower.find(['.', '#', '[', ':']).unwrap_or(lower.len());
    matches!(&lower[..tag_end], "html" | "body")
}

fn reject_global_document_selectors(
    selector: &str,
    span: crate::ast::Span,
) -> Result<(), Diagnostic> {
    let groups = syntax::split(selector, ',').unwrap_or_else(|_| vec![selector]);
    for group in groups {
        let bytes = group.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            while i < bytes.len()
                && (bytes[i].is_ascii_whitespace() || matches!(bytes[i], b'>' | b'+' | b'~'))
            {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let comp_start = i;
            let mut depth_paren = 0usize;
            let mut depth_bracket = 0usize;
            let mut quote: Option<u8> = None;
            while i < bytes.len() {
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
            let compound = &group[comp_start..i];
            if compound_is_global_document_selector(compound) {
                return Err(Diagnostic::new(
                    "SCOPED_STYLE_GLOBAL_SELECTOR",
                    format!(
                        "global document selector `{compound}` is forbidden inside scoped or actor-isolated styles; declare theme tokens in `tokens {{ ... }}` or root `style {{ ... }}`"
                    ),
                    0,
                    0,
                )
                .at_span(span));
            }
        }
    }
    Ok(())
}

/// Lowers `component.styles` (`scoped style`), `actor.styles` (`scoped style`
/// and `isolated_style` actor styles), and stamps `data-w-s` onto owned AST
/// elements before component expansion and IR lowering.
pub(crate) fn lower_program(program: &mut Program) -> Result<(), Diagnostic> {
    // Reject any author-written `data-w-s` attribute (static or dynamic,
    // case-insensitive) before compiler scope stamping so no component or actor
    // can spoof another component/actor's scope token.
    reject_author_scope_attr_in_layout(&program.layout_nodes)?;
    for component in &program.components {
        reject_author_scope_attr_in_nodes(&component.view)?;
    }
    for actor in &program.actors {
        reject_author_scope_attr_in_nodes(&actor.view)?;
        for surface in &actor.surfaces {
            reject_author_scope_attr_in_nodes(&surface.view)?;
        }
    }

    let mut actor_lowered_styles = Vec::new();
    let mut component_lowered_styles = Vec::new();

    for component in &mut program.components {
        if component.styles.is_empty() {
            continue;
        }
        for rule in &component.styles {
            if rule.parameter.is_some() {
                return Err(Diagnostic::new(
                    "SCOPED_STYLE_GLOBAL_SELECTOR",
                    "`@parameter` declarations emit global `:root` properties and are forbidden inside scoped styles",
                    0,
                    0,
                )
                .at_span(rule.span));
            }
            if rule.keyframes.is_none() {
                reject_global_document_selectors(&rule.selector, rule.selector_span)?;
            }
        }
        let token = scope_token("component", &component.name);
        stamp_nodes(&mut component.view, &token);
        let mut scoped_rules = std::mem::take(&mut component.styles);
        apply_keyframe_scope(&mut scoped_rules, &token);
        for rule in &mut scoped_rules {
            rule.scope = Some(StyleScope::Token(token.clone()));
        }
        component_lowered_styles.extend(scoped_rules);
    }

    for actor in &mut program.actors {
        let has_styles = !actor.styles.is_empty();
        if !has_styles && !actor.isolated_style {
            continue;
        }
        for rule in &actor.styles {
            if rule.parameter.is_some() {
                return Err(Diagnostic::new(
                    "SCOPED_STYLE_GLOBAL_SELECTOR",
                    "`@parameter` declarations emit global `:root` properties and are forbidden inside actor styles",
                    0,
                    0,
                )
                .at_span(rule.span));
            }
            if rule.keyframes.is_none() {
                reject_global_document_selectors(&rule.selector, rule.selector_span)?;
            }
        }
        let actor_token = scope_token("actor", &actor.name);
        // Non-isolated actor `style { ... }` rules are scoped to `StyleScope::Token(actor_token)`,
        // and explicit `scoped style { ... }` rules in isolated actors also require `actor_token`.
        let needs_actor_token = (!actor.isolated_style && has_styles)
            || actor.styles.iter().any(|s| s.scope_token_requested);
        if needs_actor_token {
            stamp_nodes(&mut actor.view, &actor_token);
            for surface in &mut actor.surfaces {
                stamp_nodes(&mut surface.view, &actor_token);
            }
        }

        let slots: Vec<String> = actor.surfaces.iter().map(|s| s.slot.clone()).collect();
        let compartment = if slots.is_empty() {
            Some(actor.name.clone())
        } else {
            None
        };

        if actor.isolated_style {
            // Containment rule emitted on the actor's slot(s) or compartment root.
            let contain_selector = if !slots.is_empty() {
                slots
                    .iter()
                    .map(|slot| format!("[data-wodget-slot=\"{slot}\"]"))
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                format!("[data-compartment=\"{}\"]", actor.name)
            };
            actor_lowered_styles.push(Style {
                span: actor.span,
                selector_span: actor.span,
                property_spans: vec![actor.span],
                media_spans: vec![],
                media: vec![],
                container_spans: vec![],
                container: vec![],
                keyframes: None,
                parameter: None,
                scope: Some(StyleScope::Containment {
                    slots: slots.clone(),
                    compartment: compartment.clone(),
                }),
                scope_token_requested: false,
                selector: contain_selector,
                properties: vec![("contain".into(), "layout style paint".into())],
            });
        }

        if has_styles {
            let mut actor_rules = std::mem::take(&mut actor.styles);
            apply_keyframe_scope(&mut actor_rules, &actor_token);
            for rule in &mut actor_rules {
                rule.scope = Some(if actor.isolated_style {
                    StyleScope::ActorIsolated {
                        slots: slots.clone(),
                        compartment: compartment.clone(),
                        token: rule.scope_token_requested.then(|| actor_token.clone()),
                    }
                } else {
                    StyleScope::Token(actor_token.clone())
                });
            }
            actor_lowered_styles.extend(actor_rules);
        }
    }

    // Cascade order: global styles -> actor containment/slot styles -> component scoped styles.
    // This ensures an enclosing actor's unscoped `isolated_style` slot rule does not clobber
    // an embedded child component's equal-specificity `scoped style` rule.
    program.styles.extend(actor_lowered_styles);
    program.styles.extend(component_lowered_styles);
    Ok(())
}

/// Renames `@keyframes` declared inside a scoped/isolated style block and
/// updates matching `animation` / `animation-name` declarations within that
/// same block so identically named keyframes in distinct components/actors
/// never collide.
fn apply_keyframe_scope(rules: &mut [Style], token: &str) {
    let mut local_kfs = BTreeSet::new();
    for rule in rules.iter_mut() {
        if let Some(name) = &mut rule.keyframes {
            local_kfs.insert(name.clone());
            *name = format!("{token}-{name}");
        }
    }
    if local_kfs.is_empty() {
        return;
    }
    for rule in rules.iter_mut() {
        if rule.keyframes.is_some() {
            continue;
        }
        for (key, value) in &mut rule.properties {
            if key == "animation-name" && local_kfs.contains(value.as_str()) {
                *value = format!("{token}-{value}");
            } else if key == "animation" {
                let mut parts: Vec<String> = value.split_whitespace().map(str::to_owned).collect();
                if let Some(first) = parts.first_mut()
                    && local_kfs.contains(first.as_str())
                {
                    *first = format!("{token}-{first}");
                    *value = parts.join(" ");
                }
            }
        }
    }
}

/// Rewrites a validated CSS selector according to its [`StyleScope`].
/// Preserves selector lists, combinators (` `, `>`, `+`, `~`), pseudo-classes,
/// pseudo-elements (`::before`, `::after`, `::backdrop`, `::selection`),
/// `:not(...)`, and `:nth-child(...)`.
pub fn rewrite_selector(selector: &str, scope: Option<&StyleScope>) -> String {
    let Some(scope) = scope else {
        return selector.to_owned();
    };
    match scope {
        StyleScope::Containment { .. } => selector.to_owned(),
        StyleScope::Token(token) => rewrite_with_attr(selector, &format!("[data-w-s=\"{token}\"]")),
        StyleScope::ActorIsolated {
            slots,
            compartment,
            token,
        } => {
            let base = match token {
                Some(tok) => rewrite_with_attr(selector, &format!("[data-w-s=\"{tok}\"]")),
                None => selector.to_owned(),
            };
            let prefixes: Vec<String> = if !slots.is_empty() {
                slots
                    .iter()
                    .map(|slot| format!("[data-wodget-slot=\"{slot}\"]"))
                    .collect()
            } else if let Some(comp) = compartment {
                vec![format!("[data-compartment=\"{comp}\"]")]
            } else {
                return base;
            };
            let groups = syntax::split(&base, ',').unwrap_or_else(|_| vec![base.as_str()]);
            let mut out = Vec::new();
            for prefix in &prefixes {
                for group in &groups {
                    let g = group.trim();
                    if !g.is_empty() {
                        out.push(format!("{prefix} {g}"));
                    }
                }
            }
            out.join(", ")
        }
    }
}

/// Appends `attr_selector` (e.g. `[data-w-s="s1234567890"]`) to every compound
/// selector in a comma-separated CSS selector list, inserting it immediately
/// before any pseudo-class/pseudo-element (`:` or `::`) on each compound.
pub(crate) fn rewrite_with_attr(selector: &str, attr_selector: &str) -> String {
    let groups = syntax::split(selector, ',').unwrap_or_else(|_| vec![selector]);
    let mut rewritten_groups = Vec::with_capacity(groups.len());
    for group in groups {
        let trimmed = group.trim();
        if trimmed.is_empty() {
            continue;
        }
        rewritten_groups.push(rewrite_complex_selector(trimmed, attr_selector));
    }
    rewritten_groups.join(", ")
}

fn rewrite_complex_selector(selector: &str, attr_selector: &str) -> String {
    let mut out = String::with_capacity(selector.len() + attr_selector.len() * 2);
    let bytes = selector.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // Skip whitespace
        let ws_start = i;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        // Combinator (`>`, `+`, `~`)
        if matches!(bytes[i], b'>' | b'+' | b'~') {
            let comb = bytes[i] as char;
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if !out.is_empty() {
                out.push(' ');
                out.push(comb);
                out.push(' ');
            }
            continue;
        }
        if ws_start < i && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        // Scan one compound selector (respecting balanced `[...]` and `(...)`).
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
        let compound = &selector[comp_start..i];
        out.push_str(&rewrite_compound(compound, attr_selector));
    }

    out
}

fn rewrite_compound(compound: &str, attr_selector: &str) -> String {
    // Find first top-level `:` (outside `[...]`) so pseudo-classes and
    // pseudo-elements remain AFTER `[data-w-s="..."]`.
    let bytes = compound.as_bytes();
    let mut bracket_depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut colon_pos = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            continue;
        }
        match b {
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b':' if bracket_depth == 0 => {
                colon_pos = Some(idx);
                break;
            }
            _ => {}
        }
    }
    match colon_pos {
        Some(pos) => format!("{}{}{}", &compound[..pos], attr_selector, &compound[pos..]),
        None => format!("{compound}{attr_selector}"),
    }
}

/// Returns whether a layout slot name or selector targets an overlay/dialog
/// slot (used by `--strict-css` for `position: fixed` and `z-index`).
pub(crate) fn is_overlay_slot_name(slot: &str) -> bool {
    let lower = slot.to_ascii_lowercase();
    lower.contains("overlay")
        || lower.contains("dialog")
        || lower.contains("modal")
        || lower.contains("drawer")
        || lower.contains("popover")
        || lower.contains("toast")
        || lower.contains("banner")
}

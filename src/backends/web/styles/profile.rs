//! UIX availability and host-structure checks; no stylesheet rewriting.
use crate::{Diagnostic, ast::Program};

pub(crate) fn validate(program: &Program) -> Result<(), Diagnostic> {
    super::super::admission::styles_shared(program)?;
    dependencies(program).map(|_| ())
}

pub(crate) fn dependencies(
    program: &Program,
) -> Result<crate::analysis::StyleDependencies, Diagnostic> {
    let mut result = crate::analysis::StyleDependencies::default();
    for style in &program.styles {
        if style.keyframes.is_some()
            || style.parameter.is_some()
            || matches!(
                style.scope,
                Some(crate::ast::StyleScope::Containment { .. })
            )
        {
            continue;
        }
        let is_scoped = style.scope.is_some();
        let facts = super::selectors::parse_uix(&style.selector, &program.layout)
            .map_err(|e| e.at_span(style.selector_span))?;
        if facts.host_selector && !is_scoped {
            return Err(Diagnostic::new("UIX_STYLE_HOST_SELECTOR", "selector names or qualifies host structure; put an author class on the actor's own root instead", 0,0).at_span(style.selector_span));
        }
        if is_scoped {
            // Even in scoped styles, reject explicit targeting of host/root structure.
            let lower = style.selector.to_ascii_lowercase();
            if lower.contains("lab-")
                || lower.contains("#app")
                || lower.contains("#flow-inspector")
                || lower.contains("data-wodget")
                || lower.contains("data-actor-root")
                || lower.contains("data-compartment")
            {
                return Err(Diagnostic::new(
                    "UIX_STYLE_HOST_SELECTOR",
                    "scoped selector cannot target host or reserved framework attributes",
                    0,
                    0,
                )
                .at_span(style.selector_span));
            }
        }
        if !is_scoped && super::animations::new_rule(style) {
            for selector in super::syntax::split(&style.selector, ',')? {
                let facts = super::selectors::parse_uix(selector, &program.layout)?;
                if facts.page_rule
                    || !facts
                        .attributes
                        .iter()
                        .any(|a| a == "class" || a == "id" || a == "data-selected")
                {
                    return Err(Diagnostic::new("UIX_STYLE_HOST_SELECTOR", "animations and pseudo-elements require an author class, id, or selected-state anchor in every selector", 0, 0).at_span(style.selector_span));
                }
            }
        }
        let mut availability = false;
        for (index, (property, value)) in style.properties.iter().enumerate() {
            if !["display", "visibility", "pointer-events", "touch-action"]
                .contains(&property.as_str())
            {
                continue;
            }
            availability = true;
            let literal = match property.as_str() {
                "display" => super::layout::display(value),
                "visibility" => ["visible", "hidden", "collapse"].contains(&value.as_str()),
                "touch-action" => ["auto", "manipulation"].contains(&value.as_str()),
                _ => ["auto", "none"].contains(&value.as_str()),
            };
            if !literal {
                return Err(Diagnostic::new("UIX_STYLE_AVAILABILITY", "availability properties require literal keywords; var() and inherited/reset values are not admitted in web-uix-1", 0,0).at_span(style.property_spans.get(index).copied().unwrap_or(style.span)));
            }
        }
        if availability && facts.state_matching {
            return Err(Diagnostic::new("UIX_STYLE_STATE", "state-matching pseudo-classes cannot select availability rules; use an explicit author class binding", 0,0).at_span(style.selector_span));
        }
        // The reserved layout class also remains legal on author content. Unlike
        // :root/body/html/*, it therefore retains class-binding dependencies.
        if availability && (!facts.page_rule || facts.attributes.contains("class")) {
            result.attributes.extend(facts.attributes);
            result.sibling_membership |= facts.sibling;
        }
    }
    Ok(result)
}

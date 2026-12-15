//! Closed numeric style parameters. No author CSS text enters the runtime.
use crate::{
    Diagnostic,
    ast::{Program, StyleParameter},
};
use std::collections::{BTreeMap, BTreeSet};

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("STYLE_PARAMETER", message, 0, 0)
}

pub(crate) fn declaration(
    name: &str,
    properties: &[(String, String)],
) -> Result<StyleParameter, Diagnostic> {
    if !name
        .strip_prefix("--")
        .is_some_and(super::styles::identifier)
        || name.starts_with("--lab-")
        || name.starts_with("--ifc-")
        || name.len() > crate::limits::css_parameter_name()
        || name.len() < 3
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(error("expected an author custom-property name"));
    }
    let fields: BTreeMap<_, _> = properties
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if fields.len() != properties.len()
        || fields.len() != 4
        || !["unit", "min", "max", "initial-value"]
            .iter()
            .all(|k| fields.contains_key(k))
    {
        return Err(error(
            "style parameter requires unit, min, max and initial-value exactly once",
        ));
    }
    let unit = fields["unit"];
    if !["px", "%", "rem", "fr"].contains(&unit) {
        return Err(error("style parameter unit must be px, %, rem or fr"));
    }
    let number = |field| -> Result<f64, Diagnostic> {
        let raw = fields[field];
        if raw.len() > crate::limits::css_parameter_token()
            || !raw
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b'.'))
        {
            return Err(error(
                "style parameter bounds must be finite decimal literals",
            ));
        }
        raw.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| error("style parameter bounds must be finite decimal literals"))
    };
    let (min, max, initial) = (number("min")?, number("max")?, number("initial-value")?);
    let limit = crate::limits::css_parameter_max() as f64;
    let lower_bound = if unit == "fr" { 0.0 } else { -limit };
    if min < lower_bound || min > initial || initial > max || max > limit {
        return Err(error(if unit == "fr" {
            "fr style parameter requires 0 <= min <= initial-value <= max <= 1000000"
        } else {
            "style parameter requires -1000000 <= min <= initial-value <= max <= 1000000"
        }));
    }
    Ok(StyleParameter {
        name: name.into(),
        unit: unit.into(),
        min,
        max,
        initial,
    })
}

pub(crate) fn parameters(program: &Program) -> impl Iterator<Item = &StyleParameter> {
    program.styles.iter().filter_map(|s| s.parameter.as_ref())
}

pub(crate) fn validate(program: &Program) -> Result<(), Diagnostic> {
    let mut declared = BTreeMap::new();
    for style in &program.styles {
        if let Some(p) = &style.parameter {
            if !program.native_profile {
                return Err(error("typed style parameters require web-uix-1").at_span(style.span));
            }
            if !style.media.is_empty() || style.keyframes.is_some() {
                return Err(
                    error("style parameters must be declared at the top level").at_span(style.span)
                );
            }
            if declared.insert(p.name.as_str(), p).is_some() {
                return Err(error("duplicate style parameter").at_span(style.span));
            }
        }
    }
    if declared.is_empty() {
        return Ok(());
    }
    // Follow ordinary static aliases before checking the terminal CSS property.
    let references = super::styles::variable_references;
    // Grid fractions (1), unsigned lengths (2), signed lengths (4), percentage
    // units (8), and multi-token percentage positions (16, 32) have distinct
    // terminal-property policies. Propagating six monotone bits bounds updates.
    const FR: u8 = 1;
    const UNSIGNED: u8 = 2;
    const SIGNED: u8 = 4;
    const PERCENT: u8 = 8;
    const MULTI_PERCENT_2: u8 = 16;
    const MULTI_PERCENT_3: u8 = 32;
    let mut aliases: BTreeMap<String, u8> = declared
        .iter()
        .map(|(k, p)| {
            let mut bits = if p.unit == "fr" {
                FR
            } else if p.min < 0.0 {
                SIGNED
            } else {
                UNSIGNED
            };
            if p.unit == "%" {
                bits |= PERCENT;
            }
            (k.to_string(), bits)
        })
        .collect();
    let mut dependents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut custom_defs: Vec<(String, String)> = Vec::new();
    for style in &program.styles {
        if style.parameter.is_some() {
            continue;
        }
        for (name, value) in &style.properties {
            if !name.starts_with("--") {
                continue;
            }
            if declared.contains_key(name.as_str()) {
                return Err(error(
                    "a typed style parameter cannot have additional CSS definitions",
                )
                .at_span(style.span));
            }
            custom_defs.push((name.clone(), value.clone()));
            for referenced in references(value)? {
                dependents
                    .entry(referenced)
                    .or_default()
                    .insert(name.clone());
            }
        }
    }
    let propagate = |aliases: &mut BTreeMap<String, u8>,
                     dependents: &BTreeMap<String, BTreeSet<String>>| {
        let mut pending: std::collections::VecDeque<_> = aliases.keys().cloned().collect();
        let mut queued: BTreeSet<_> = aliases.keys().cloned().collect();
        while let Some(name) = pending.pop_front() {
            queued.remove(&name);
            let inherited = aliases[&name];
            for dependent in dependents.get(&name).into_iter().flatten() {
                let entry = aliases.entry(dependent.clone()).or_default();
                let old = *entry;
                *entry |= inherited;
                if old != *entry && queued.insert(dependent.clone()) {
                    pending.push_back(dependent.clone());
                }
            }
        }
    };
    propagate(&mut aliases, &dependents);
    // Mark multi-token custom properties that place a percentage parameter (or
    // percentage literal) at the 2nd or 3rd token position so they cannot land
    // in the Z component of `translate`.
    let mut changed = true;
    while changed {
        changed = false;
        for (name, value) in &custom_defs {
            let words = super::styles::value_words(value)?;
            if words.len() < 2 {
                continue;
            }
            let mut extra = 0u8;
            for (idx, word) in words.iter().enumerate() {
                let word_bits = references(word)?
                    .iter()
                    .filter_map(|r| aliases.get(r))
                    .fold(0u8, |bits, category| bits | category);
                let has_pct = word.ends_with('%') || (word_bits & PERCENT != 0);
                if idx >= 1 && has_pct {
                    extra |= MULTI_PERCENT_2;
                }
                if idx >= 2 && has_pct {
                    extra |= MULTI_PERCENT_3;
                }
                if idx >= 1 && (word_bits & MULTI_PERCENT_2 != 0) {
                    extra |= MULTI_PERCENT_3;
                }
            }
            if extra != 0 {
                let entry = aliases.entry(name.clone()).or_default();
                let old = *entry;
                *entry |= extra;
                if old != *entry {
                    changed = true;
                }
            }
        }
        if changed {
            propagate(&mut aliases, &dependents);
        }
    }
    for style in &program.styles {
        if style.parameter.is_some() {
            continue;
        }
        for (name, value) in &style.properties {
            if name.starts_with("--") || name == "content" {
                continue;
            }
            let uses = references(value)?
                .iter()
                .filter_map(|r| aliases.get(r))
                .fold(0, |bits, category| bits | category);
            let is_offset = matches!(
                name.as_str(),
                "top"
                    | "right"
                    | "bottom"
                    | "left"
                    | "inset"
                    | "inset-inline"
                    | "inset-block"
                    | "inset-inline-start"
                    | "inset-inline-end"
                    | "inset-block-start"
                    | "inset-block-end"
                    | "margin"
                    | "margin-top"
                    | "margin-right"
                    | "margin-bottom"
                    | "margin-left"
                    | "margin-inline"
                    | "margin-block"
                    | "margin-inline-start"
                    | "margin-inline-end"
                    | "margin-block-start"
                    | "margin-block-end"
                    | "translate"
            );
            let is_dimension = matches!(
                name.as_str(),
                "width"
                    | "height"
                    | "min-width"
                    | "max-width"
                    | "min-height"
                    | "max-height"
                    | "flex-basis"
                    | "gap"
                    | "row-gap"
                    | "column-gap"
                    | "padding"
                    | "padding-left"
                    | "padding-right"
                    | "padding-top"
                    | "padding-bottom"
                    | "grid-template-columns"
                    | "grid-template-rows"
                    | "grid-auto-columns"
                    | "grid-auto-rows"
            );
            for category in [FR, UNSIGNED, SIGNED]
                .into_iter()
                .filter(|category| uses & category != 0)
            {
                let allowed = match category {
                    FR => matches!(
                        name.as_str(),
                        "grid-template-columns"
                            | "grid-template-rows"
                            | "grid-auto-columns"
                            | "grid-auto-rows"
                    ),
                    UNSIGNED => is_offset || is_dimension,
                    SIGNED => is_offset,
                    _ => false,
                };
                if !allowed || style.keyframes.is_some() {
                    return Err(error(format!("typed style parameter cannot reach {name}"))
                        .at_span(style.span));
                }
            }
            if name == "translate" && uses != 0 {
                let words = super::styles::value_words(value)?;
                let word_bits = |word: &str| -> Result<u8, Diagnostic> {
                    Ok(references(word)?
                        .iter()
                        .filter_map(|r| aliases.get(r))
                        .fold(0u8, |bits, category| bits | category))
                };
                let z_percent = match words.as_slice() {
                    [x] => word_bits(x)? & MULTI_PERCENT_3 != 0,
                    [x, y] => {
                        (word_bits(x)? & MULTI_PERCENT_3 != 0)
                            || (word_bits(y)? & (MULTI_PERCENT_2 | MULTI_PERCENT_3) != 0)
                    }
                    [x, y, z] => {
                        (word_bits(x)? & MULTI_PERCENT_3 != 0)
                            || (word_bits(y)? & (MULTI_PERCENT_2 | MULTI_PERCENT_3) != 0)
                            || z.ends_with('%')
                            || (word_bits(z)? & (PERCENT | MULTI_PERCENT_2 | MULTI_PERCENT_3) != 0)
                    }
                    _ => true,
                };
                if z_percent {
                    return Err(error(
                        "percentage style parameter cannot reach translate z component",
                    )
                    .at_span(style.span));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn check_binding(program: &Program, name: &str) -> Result<(), Diagnostic> {
    let name = name
        .strip_prefix("style:")
        .ok_or_else(|| error("invalid style binding"))?;
    if !program.native_profile || !parameters(program).any(|p| p.name == name) {
        return Err(error(
            "style binding requires a declared numeric parameter in web-uix-1",
        ));
    }
    Ok(())
}

/// Feature-only hooks: callers leave the original runtime bytes untouched when absent.
pub(crate) fn runtime(program: &Program, source: &str) -> String {
    if parameters(program).next().is_none() {
        return source.into();
    }
    let specs: BTreeMap<_, _> = parameters(program)
        .map(|p| (p.name.as_str(), serde_json::json!([p.min, p.max, p.unit])))
        .collect();
    let header = format!(
        "const typedStyleParameters={};\nfunction typedStyleValue(name,value){{const p=typedStyleParameters[name.slice(6)],n=Number(value);if(!p||typeof value!=='number'||!Number.isFinite(n)||n<p[0]||n>p[1])fail('VALUE_REJECTED');return String(n)+p[2];}}\n",
        serde_json::to_string(&specs).expect("style parameters")
    );
    let mut result = source.to_owned();
    for (old, new) in [
        ("function nativeAttribute(el,name,value){",
         format!("{header}function nativeAttribute(el,name,value){{if(name.startsWith('style:')){{el.style.setProperty(name.slice(6),typedStyleValue(name,value));return true;}}")),
        ("const attrs={...n.attrs};for(const [name,slot]of Object.entries(n.dynamic))attrs[name]=v[slot];",
         "const attrs={...n.attrs};for(const [name,slot]of Object.entries(n.dynamic)){if(name.startsWith('style:'))typedStyleValue(name,v[slot]);attrs[name]=v[slot];}".into()),
    ] {
        assert_eq!(result.matches(old).count(), 1, "typed style runtime hook changed: {old}");
        result = result.replacen(old, &new, 1);
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_hooks_fail_closed_on_missing_or_duplicate_anchors() {
        let program=crate::parser::parse(r#"app "Hooks"{layout workspace;style{@parameter --width{unit:px;min:0;max:100;initial-value:20;}}actor main{view{<p>Test</p>}}}"#).unwrap();
        for source in [
            "",
            "function nativeAttribute(el,name,value){ function nativeAttribute(el,name,value){",
            "function nativeAttribute(el,name,value){",
        ] {
            assert!(std::panic::catch_unwind(|| super::runtime(&program, source)).is_err());
        }
    }
}

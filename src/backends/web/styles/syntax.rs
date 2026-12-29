//! Balanced CSS blocks, strings and comments; no IO or browser-dependent parsing.
use super::{error, identifier, length, property, validate_selector};
use crate::{Diagnostic, ast::Style};

pub(super) fn until(s: &str, delimiter: char) -> Result<Option<usize>, Diagnostic> {
    let mut stack = Vec::new();
    let mut quote = None;
    for (i, c) in s.char_indices() {
        if c == '\\' {
            return Err(error("CSS escapes are unsupported"));
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            continue;
        }
        if c == delimiter && stack.is_empty() {
            return Ok(Some(i));
        }
        match c {
            '(' | '[' | '{' => {
                stack.push(c);
                if stack.len() > crate::limits::css_delimiter_depth() {
                    return Err(error("CSS nesting limit"));
                }
            }
            ')' | ']' | '}' => {
                let expected = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop() != Some(expected) {
                    return Err(error("unbalanced CSS block"));
                }
            }
            _ => (),
        }
    }
    if quote.is_some() || !stack.is_empty() {
        return Err(error("unterminated CSS value"));
    }
    Ok(None)
}

pub(super) fn split(s: &str, delimiter: char) -> Result<Vec<&str>, Diagnostic> {
    let mut rest = s;
    let mut parts = Vec::new();
    while let Some(i) = until(rest, delimiter)? {
        parts.push(&rest[..i]);
        rest = &rest[i + delimiter.len_utf8()..];
    }
    parts.push(rest);
    Ok(parts)
}

/// Split CSS whitespace outside balanced functions and quoted strings.
pub(super) fn words(source: &str) -> Result<Vec<&str>, Diagnostic> {
    let mut parts = vec![source];
    for delimiter in [' ', '\t', '\r', '\n', '\u{000c}'] {
        let mut next = vec![];
        for part in parts {
            next.extend(split(part, delimiter)?);
        }
        parts = next;
    }
    parts.retain(|part| !part.is_empty());
    Ok(parts)
}

pub(super) fn media(condition: &str) -> Result<(), Diagnostic> {
    if condition.len() > crate::limits::css_media_bytes() {
        return Err(error("media condition too long"));
    }
    let condition = if let Some(condition) = condition.strip_prefix("only ") {
        if !["print", "screen"].contains(&condition)
            && !condition.starts_with("print and ")
            && !condition.starts_with("screen and ")
        {
            return Err(error("only requires an admitted media type"));
        }
        condition
    } else {
        condition
    };
    if ["print", "screen"].contains(&condition) {
        return Ok(());
    }
    let condition = condition
        .strip_prefix("print and ")
        .or_else(|| condition.strip_prefix("screen and "))
        .unwrap_or(condition);
    for part in condition.split(" and ") {
        let Some(inner) = part
            .trim()
            .strip_prefix('(')
            .and_then(|p| p.strip_suffix(')'))
        else {
            return Err(error("expected media feature"));
        };
        let Some((name, value)) = inner.split_once(':') else {
            return Err(error("expected media feature value"));
        };
        let value = value.trim();
        let valid = match name.trim() {
            "min-width" | "max-width" | "min-height" | "max-height" => {
                length(value, false) && !value.ends_with('%')
            }
            "prefers-color-scheme" => ["light", "dark"].contains(&value),
            "prefers-reduced-motion" => ["reduce", "no-preference"].contains(&value),
            "orientation" => ["portrait", "landscape"].contains(&value),
            "hover" => ["hover", "none"].contains(&value),
            _ => false,
        };
        if !valid {
            return Err(error("unsupported media feature"));
        }
    }
    Ok(())
}

pub(super) fn container(condition: &str) -> Result<(), Diagnostic> {
    if condition.len() > crate::limits::css_media_bytes() {
        return Err(error("container condition too long"));
    }
    let trimmed = condition.trim();
    if trimmed.is_empty() {
        return Err(error("expected container query condition"));
    }
    // Optional leading container name identifier before `(`
    let rest = if let Some(paren) = trimmed.find('(') {
        let prefix = trimmed[..paren].trim();
        if !prefix.is_empty() && !identifier(prefix) {
            return Err(error("invalid container query name"));
        }
        &trimmed[paren..]
    } else {
        return Err(error("expected container query feature in parentheses"));
    };
    for raw_part in rest.split(" and ") {
        let part = raw_part
            .trim()
            .strip_prefix("not ")
            .unwrap_or(raw_part.trim())
            .trim();
        let Some(inner) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else {
            return Err(error("expected container query feature"));
        };
        let inner = inner.trim();
        let valid = if let Some((name, value)) = inner.split_once(':') {
            let value = value.trim();
            matches!(
                name.trim(),
                "min-width"
                    | "max-width"
                    | "min-height"
                    | "max-height"
                    | "min-inline-size"
                    | "max-inline-size"
                    | "min-block-size"
                    | "max-block-size"
                    | "width"
                    | "height"
                    | "inline-size"
                    | "block-size"
            ) && length(value, false)
                && !value.ends_with('%')
        } else {
            // Range syntax: e.g. `inline-size >= 320px`, `width < 600px`
            let mut matched = false;
            for op in [">=", "<=", ">", "<", "="] {
                if let Some((lhs, rhs)) = inner.split_once(op) {
                    let (lhs, rhs) = (lhs.trim(), rhs.trim());
                    if matches!(lhs, "width" | "height" | "inline-size" | "block-size")
                        && length(rhs, false)
                        && !rhs.ends_with('%')
                    {
                        matched = true;
                        break;
                    }
                }
            }
            matched
        };
        if !valid {
            return Err(error("unsupported container query feature"));
        }
    }
    Ok(())
}

/// Comment replacement preserves every byte offset, including non-ASCII comments
/// and CRLF. Spans are always computed against the original source snapshot.
fn comments(source: &str) -> Result<String, Diagnostic> {
    let mut out = source.as_bytes().to_vec();
    let mut at = 0;
    let mut quote = None;
    while at < source.len() {
        let c = source[at..].chars().next().unwrap();
        if c == '\\' {
            return Err(error("CSS escapes are unsupported").at_span(local_span(
                source,
                at,
                at + 1,
            )));
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if source[at..].starts_with("/*") {
            let end = source[at + 2..]
                .find("*/")
                .map(|n| at + 2 + n + 2)
                .ok_or_else(|| {
                    error("unterminated CSS comment").at_span(local_span(source, at, source.len()))
                })?;
            for byte in &mut out[at..end] {
                if !matches!(*byte, b'\r' | b'\n') {
                    *byte = b' ';
                }
            }
            at = end;
            continue;
        }
        at += c.len_utf8();
    }
    if quote.is_some() {
        return Err(error("unterminated CSS string").at_span(local_span(source, 0, source.len())));
    }
    Ok(String::from_utf8(out).expect("comment replacement preserves UTF-8"))
}

fn local_span(source: &str, start: usize, end: usize) -> crate::ast::Span {
    // Used only on early lexical errors; successful parsing uses the indexed snapshot.
    let prefix = &source[..start];
    let line = prefix.bytes().filter(|c| *c == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap().chars().count() + 1;
    crate::ast::Span::parsed(line, column, start, end)
}

struct Locations<'a> {
    clean: &'a str,
    original: crate::language::source::SourceFile,
}
impl Locations<'_> {
    fn span(&self, slice: &str) -> crate::ast::Span {
        let start = slice.as_ptr() as usize - self.clean.as_ptr() as usize;
        let (line, column) = self
            .original
            .position(start)
            .expect("CSS slice starts at a scalar boundary");
        crate::ast::Span::parsed(line, column, start, start + slice.len())
    }
}

#[allow(clippy::too_many_arguments)]
fn rules(
    mut rest: &str,
    conditions: &[(String, crate::ast::Span)],
    containers: &[(String, crate::ast::Span)],
    result: &mut Vec<Style>,
    declarations: &mut usize,
    locations: &Locations<'_>,
    keyframes: Option<&str>,
    animations: &mut std::collections::BTreeSet<String>,
) -> Result<(), Diagnostic> {
    if conditions.len() + containers.len() > crate::limits::css_media_alternatives() {
        return Err(error("media/container nesting limit").at_span(locations.span(rest)));
    }
    while !rest.trim().is_empty() {
        rest = rest.trim();
        let rule = rest;
        let start = until(rest, '{')
            .map_err(|e| e.at_span(locations.span(rest)))?
            .ok_or_else(|| error("expected CSS rule block").at_span(locations.span(rest)))?;
        let header = rest[..start].trim();
        let header_span = locations.span(header);
        let tail = &rest[start + 1..];
        let end = until(tail, '}')
            .map_err(|e| e.at_span(header_span))?
            .ok_or_else(|| error("unterminated CSS rule").at_span(header_span))?;
        let body = &tail[..end];
        rest = &tail[end + 1..];
        let rule_span = locations.span(&rule[..start + 1 + end + 1]);
        if keyframes.is_none()
            && let Some(name) = header
                .strip_prefix("@keyframes")
                .filter(|tail| tail.starts_with(char::is_whitespace))
                .map(str::trim)
        {
            if !super::animations::name(name) || !animations.insert(name.into()) {
                return Err(
                    error("keyframes require a unique author animation name").at_span(header_span)
                );
            }
            if body.trim().is_empty() {
                return Err(error("keyframes require at least one step").at_span(header_span));
            }
            let first = result.len();
            rules(
                body,
                conditions,
                containers,
                result,
                declarations,
                locations,
                Some(name),
                animations,
            )?;
            // Retain block identity when several style blocks or modules are
            // composed. Equal names from distinct blocks never merge silently.
            for step in &mut result[first..] {
                step.span = rule_span;
            }
            continue;
        }
        if keyframes.is_none()
            && let Some(condition) = header.strip_prefix("@media").map(str::trim_start)
        {
            media(condition).map_err(|e| e.at_span(header_span))?;
            let mut nested = conditions.to_vec();
            nested.push((condition.into(), header_span));
            rules(
                body,
                &nested,
                containers,
                result,
                declarations,
                locations,
                None,
                animations,
            )?;
            continue;
        }
        if keyframes.is_none()
            && let Some(condition) = header.strip_prefix("@container").map(str::trim_start)
        {
            container(condition).map_err(|e| e.at_span(header_span))?;
            let mut nested = containers.to_vec();
            nested.push((condition.into(), header_span));
            rules(
                body,
                conditions,
                &nested,
                result,
                declarations,
                locations,
                None,
                animations,
            )?;
            continue;
        }
        let parameter = keyframes
            .is_none()
            .then(|| header.strip_prefix("@parameter ").map(str::trim))
            .flatten();
        if keyframes.is_some() {
            super::animations::step(header).map_err(|e| e.at_span(header_span))?;
        } else if parameter.is_none() {
            validate_selector(header).map_err(|e| e.at_span(header_span))?;
        }
        let mut properties = Vec::new();
        let mut property_spans = Vec::new();
        for declaration in split(body, ';').map_err(|e| e.at_span(rule_span))? {
            let declaration = declaration.trim();
            if declaration.is_empty() {
                continue;
            }
            let span = locations.span(declaration);
            let i = until(declaration, ':')
                .map_err(|e| e.at_span(span))?
                .ok_or_else(|| error("expected property: value").at_span(span))?;
            let (key, value) = (declaration[..i].trim(), declaration[i + 1..].trim());
            if parameter.is_none() {
                property(key, value).map_err(|e| e.at_span(span))?;
            }
            properties.push((key.into(), value.into()));
            property_spans.push(span);
            *declarations += 1;
            if *declarations > crate::limits::css_declarations() {
                return Err(error("too many CSS declarations").at_span(span));
            }
        }
        result.push(Style {
            span: rule_span,
            selector_span: header_span,
            property_spans,
            media_spans: conditions.iter().map(|(_, span)| *span).collect(),
            media: conditions
                .iter()
                .map(|(condition, _)| condition.clone())
                .collect(),
            container_spans: containers.iter().map(|(_, span)| *span).collect(),
            container: containers
                .iter()
                .map(|(condition, _)| condition.clone())
                .collect(),
            selector: header.into(),
            keyframes: keyframes.map(str::to_owned),
            parameter: parameter
                .map(|name| super::super::typed_styles::declaration(name, &properties))
                .transpose()
                .map_err(|e| e.at_span(header_span))?,
            scope: None,
            scope_token_requested: false,
            properties,
        });
        if result.len() > crate::limits::css_rules() {
            return Err(error("too many CSS rules").at_span(rule_span));
        }
    }
    Ok(())
}

pub(super) fn parse(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<Style>, Diagnostic> {
    fn relocate(span: &mut crate::ast::Span, line: usize, column: usize, offset: usize) {
        if span.line == 1 {
            span.column += column - 1;
        }
        span.line += line - 1;
        if let Some(range) = &mut span.range {
            range.start += offset;
            range.end += offset;
        }
    }
    let parsed = (|| {
        if source.len() > crate::limits::css_source_bytes() {
            return Err(error("CSS source too long").at_span(local_span(source, 0, source.len())));
        }
        let clean = comments(source)?;
        let locations = Locations {
            clean: &clean,
            original: crate::language::source::SourceFile::new("input.ifc".into(), source),
        };
        let mut result = Vec::new();
        rules(
            &clean,
            &[],
            &[],
            &mut result,
            &mut 0,
            &locations,
            None,
            &mut std::collections::BTreeSet::new(),
        )?;
        Ok(result)
    })();
    match parsed {
        Ok(mut result) => {
            for style in &mut result {
                relocate(&mut style.span, line, column, offset);
                relocate(&mut style.selector_span, line, column, offset);
                for span in style
                    .property_spans
                    .iter_mut()
                    .chain(&mut style.media_spans)
                    .chain(&mut style.container_spans)
                {
                    relocate(span, line, column, offset);
                }
            }
            Ok(result)
        }
        Err(mut error) => {
            if error.line == 1 {
                error.column += column - 1;
            }
            error.line += line - 1;
            if let Some(range) = &mut error.range {
                range.start += offset;
                range.end += offset;
            }
            Err(error)
        }
    }
}
/// Checks lexical value safety separately from property-specific grammar.
/// Function names are closed; custom properties cannot conceal a URL function.
pub(super) fn value(
    source: &str,
    depth: usize,
    references: &mut Vec<String>,
) -> Result<bool, Diagnostic> {
    if depth > crate::limits::css_delimiter_depth()
        || source.len() > crate::limits::css_value_bytes()
        || source.trim().is_empty()
    {
        return Err(error("CSS value limit"));
    }
    let mut rest = source;
    let mut has_var = false;
    while !rest.is_empty() {
        let c = rest.chars().next().unwrap();
        if let Some(tail) = rest.strip_prefix('(') {
            let end = until(tail, ')')?.ok_or_else(|| error("unterminated CSS group"))?;
            has_var |= value(&tail[..end], depth + 1, references)?;
            rest = &tail[end + 1..];
            continue;
        }
        if c == '\'' || c == '"' {
            let tail = &rest[1..];
            let end = tail
                .find(c)
                .ok_or_else(|| error("unterminated CSS string"))?;
            if !tail[..end]
                .chars()
                .all(|c| c.is_alphanumeric() || " .-_".contains(c))
            {
                return Err(error("unsupported CSS string"));
            }
            rest = &tail[end + 1..];
            continue;
        }
        if c.is_ascii_alphabetic() || c == '-' || c == '_' {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .unwrap_or(rest.len());
            let name = &rest[..end];
            rest = &rest[end..];
            if let Some(tail) = rest.strip_prefix('(') {
                if ![
                    "var",
                    "min",
                    "max",
                    "clamp",
                    "calc",
                    "minmax",
                    "repeat",
                    "fit-content",
                    "rgb",
                    "rgba",
                    "hsl",
                    "hsla",
                    "color-mix",
                    "translateX",
                    "translateY",
                    "translate",
                    "rotate",
                    "scale",
                    "scaleX",
                    "scaleY",
                    "linear-gradient",
                    "radial-gradient",
                    "brightness",
                    "saturate",
                    "contrast",
                    "cubic-bezier",
                    "steps",
                ]
                .contains(&name)
                {
                    return Err(error("unsupported CSS function"));
                }
                let end = until(tail, ')')?.ok_or_else(|| error("unterminated CSS function"))?;
                let arguments = &tail[..end];
                if name == "var" {
                    let parts = split(arguments, ',')?;
                    let variable = parts[0].trim();
                    if !variable.strip_prefix("--").is_some_and(identifier) {
                        return Err(error("invalid CSS variable"));
                    }
                    references.push(variable.into());
                    has_var = true;
                }
                if name == "repeat" {
                    let parts = split(arguments, ',')?;
                    if parts.len() != 2
                        || !(matches!(parts[0].trim(), "auto-fit" | "auto-fill")
                            || parts[0]
                                .trim()
                                .parse::<usize>()
                                .is_ok_and(|n| (1..=crate::limits::css_grid_repeat()).contains(&n)))
                    {
                        return Err(error("invalid CSS repetition"));
                    }
                }
                has_var |= value(arguments, depth + 1, references)?;
                if name == "color-mix" && !super::colors::mix(arguments) {
                    return Err(error(
                        "color-mix requires in srgb and two colors with optional literal percentages",
                    ));
                }
                if name == "linear-gradient" && !super::graphics::gradient(arguments) {
                    return Err(error(
                        "linear-gradient requires an optional direction and 2..64 literal color stops",
                    ));
                }
                if name == "radial-gradient" && !super::graphics::radial_gradient(arguments) {
                    return Err(error(
                        "radial-gradient requires an optional shape/origin and 2..64 literal color stops",
                    ));
                }
                if ["scaleX", "scaleY"].contains(&name) && !super::graphics::scale(arguments) {
                    return Err(error(
                        "axis scaling requires one finite number between -10000 and 10000",
                    ));
                }
                rest = &tail[end + 1..];
            }
            continue;
        }
        if !(c.is_ascii_digit() || c.is_ascii_whitespace() || "#.,%+*/".contains(c)) {
            return Err(error("unsupported CSS value token"));
        }
        rest = &rest[c.len_utf8()..];
    }
    Ok(has_var)
}

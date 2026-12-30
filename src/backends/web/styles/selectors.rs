//! Bounded selector syntax and facts shared by profile admission and flow checks.
use super::{error, identifier, syntax};
use crate::Diagnostic;
use std::collections::BTreeSet;

fn reserved_name(attribute: &str, value: &str) -> bool {
    value.starts_with("lab-") || attribute == "id" && ["app", "flow-inspector"].contains(&value)
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct Facts {
    pub attributes: BTreeSet<String>,
    pub state_matching: bool,
    #[serde(skip)]
    pub pointer_state: bool,
    pub host_selector: bool,
    pub page_rule: bool,
    pub sibling: bool,
}
impl Facts {
    fn merge(&mut self, other: Self) {
        self.attributes.extend(other.attributes);
        self.state_matching |= other.state_matching;
        self.pointer_state |= other.pointer_state;
        self.host_selector |= other.host_selector;
        self.sibling |= other.sibling;
    }
}

pub(crate) fn parse(selector: &str) -> Result<Facts, Diagnostic> {
    parse_with_layout(selector, None)
}

pub(crate) fn parse_uix(selector: &str, layout: &str) -> Result<Facts, Diagnostic> {
    parse_with_layout(selector, Some(layout))
}

fn parse_with_layout(selector: &str, layout: Option<&str>) -> Result<Facts, Diagnostic> {
    if selector.len() > crate::limits::css_selector_bytes() {
        return Err(error("selector too long"));
    }
    let groups = syntax::split(selector, ',')?;
    let mut result = Facts {
        page_rule: true,
        ..Facts::default()
    };
    for group in groups {
        let mut rest = group.trim();
        let mut count = 0;
        let mut page = false;
        let mut anchored = false;
        if rest.is_empty() {
            return Err(error("empty selector"));
        }
        while !rest.is_empty() {
            let (used, mut facts, simple, backdrop, author, qualified) =
                compound(rest, false, layout)?;
            if used == 0 {
                return Err(error("expected selector compound"));
            }
            count += 1;
            page = simple;
            let tail = &rest[used..];
            rest = tail.trim_start();
            if layout.is_some() {
                anchored |= author;
                // A positive author anchor confines all subsequent descendant,
                // child and sibling traversal to its actor. Negation is never
                // an anchor. Static page compounds may only precede descendants.
                if !anchored {
                    let descendant = !rest.is_empty()
                        && !rest.starts_with(['>', '+', '~'])
                        && rest.len() != tail.len();
                    facts.host_selector |= if rest.is_empty() {
                        qualified && !simple
                    } else {
                        !(simple && descendant)
                    };
                }
            }
            result.merge(facts);
            if rest.is_empty() {
                break;
            }
            if backdrop {
                return Err(error("pseudo-element must end its selector"));
            }
            if rest.starts_with(['>', '+', '~']) {
                result.sibling |= rest.starts_with(['+', '~']);
                rest = rest[1..].trim_start();
                if rest.is_empty() {
                    return Err(error("incomplete selector combinator"));
                }
            } else if rest.len() == tail.len() {
                return Err(error("unsupported selector token"));
            }
            if count >= crate::limits::css_selector_compounds() {
                return Err(error("selector compound limit"));
            }
        }
        result.page_rule &= count == 1 && page;
    }
    Ok(result)
}

fn word(value: &str) -> (&str, &str) {
    let end = value
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .unwrap_or(value.len());
    (&value[..end], &value[end..])
}
fn compound(
    source: &str,
    inner: bool,
    layout: Option<&str>,
) -> Result<(usize, Facts, bool, bool, bool, bool), Diagnostic> {
    let mut rest = source;
    let mut facts = Facts::default();
    let mut count = 0;
    let (mut universal, mut root, mut backdrop) = (false, false, false);
    let (mut author, mut qualified, mut layout_name, mut layout_exact) =
        (false, false, false, false);
    if rest.starts_with('*') {
        universal = true;
        count += 1;
        rest = &rest[1..];
    } else if rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        let (tag, tail) = word(rest);
        rest = tail;
        count += 1;
        root = ["html", "body"].contains(&tag.to_ascii_lowercase().as_str());
    }
    while let Some(marker) = rest.chars().next() {
        if backdrop {
            break;
        }
        match marker {
            '.' | '#' => {
                let (name, tail) = word(&rest[1..]);
                if !identifier(name) {
                    return Err(error("invalid class or id selector"));
                }
                rest = tail;
                count += 1;
                qualified = true;
                let is_layout = marker == '.' && layout == Some(name);
                layout_name |= is_layout;
                layout_exact |= is_layout;
                author |= !inner
                    && !is_layout
                    && !reserved_name(if marker == '#' { "id" } else { "class" }, name);
                facts
                    .attributes
                    .insert(if marker == '.' { "class" } else { "id" }.into());
                facts.host_selector |=
                    reserved_name(if marker == '#' { "id" } else { "class" }, name);
            }
            '[' => {
                let end = syntax::until(&rest[1..], ']')?
                    .ok_or_else(|| error("unterminated attribute selector"))?
                    + 1;
                let attribute = rest[1..end].trim();
                rest = &rest[end + 1..];
                count += 1;
                qualified = true;
                let (name, value) = attribute
                    .split_once('=')
                    .map_or((attribute, None), |(name, value)| {
                        (name.trim(), Some(value.trim()))
                    });
                if !identifier(name) {
                    return Err(error("invalid attribute selector name"));
                }
                let name = name.to_ascii_lowercase();
                if ![
                    "class", "id", "role", "type", "name", "open", "popover", "hidden", "inert",
                    "disabled", "checked", "readonly", "required", "multiple",
                ]
                .contains(&name.as_str())
                    && !name.starts_with("aria-")
                    && !name.starts_with("data-")
                {
                    return Err(error("unsupported attribute selector"));
                }
                if let Some(value) = value {
                    let raw = if value.starts_with(['\'', '"']) {
                        if value.len() < 2 || !value.ends_with(value.chars().next().unwrap()) {
                            return Err(error("invalid attribute selector value"));
                        }
                        &value[1..value.len() - 1]
                    } else {
                        value
                    };
                    if raw.is_empty()
                        || !raw
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || " -_".contains(c))
                        || !value.starts_with(['\'', '"']) && raw.contains(' ')
                    {
                        return Err(error("unsupported attribute selector value"));
                    }
                    if name == "popover"
                        && !matches!(
                            raw.to_ascii_lowercase().as_str(),
                            "auto" | "manual" | "hint"
                        )
                    {
                        return Err(error(
                            "unsupported popover attribute value; expected auto, manual, or hint",
                        ));
                    }
                    facts.host_selector |= match name.as_str() {
                        "id" => reserved_name("id", raw),
                        "class" => raw
                            .split_whitespace()
                            .any(|token| reserved_name("class", token)),
                        _ => false,
                    };
                    let is_layout = name == "class"
                        && layout.is_some_and(|layout| {
                            raw.split_whitespace().any(|token| token == layout)
                        });
                    layout_name |= is_layout;
                    layout_exact |= name == "class" && layout == Some(raw);
                    author |= !inner
                        && !is_layout
                        && ["class", "id"].contains(&name.as_str())
                        && !facts.host_selector;
                }
                author |= !inner && matches!(name.as_str(), "data-selected" | "popover");
                facts.host_selector |= name.starts_with("data-") && name != "data-selected";
                facts.attributes.insert(name);
            }
            ':' => {
                qualified = true;
                if rest.starts_with("::") {
                    if inner {
                        return Err(error("unsupported pseudo-element"));
                    }
                    rest = rest
                        .strip_prefix("::backdrop")
                        .or_else(|| rest.strip_prefix("::picker(select)"))
                        .or_else(|| rest.strip_prefix("::selection"))
                        .or_else(|| rest.strip_prefix("::before"))
                        .or_else(|| rest.strip_prefix("::after"))
                        .ok_or_else(|| error("unsupported pseudo-element"))?;
                    count += 1;
                    backdrop = true;
                    continue;
                }
                let (pseudo, tail) = word(&rest[1..]);
                rest = tail;
                count += 1;
                match pseudo {
                    "not" if !inner => {
                        let tail = rest
                            .strip_prefix('(')
                            .ok_or_else(|| error("not requires one simple selector"))?;
                        let end = syntax::until(tail, ')')?
                            .ok_or_else(|| error("unterminated not selector"))?;
                        let argument = tail[..end].trim();
                        let (used, nested, _, _, _, _) = compound(argument, true, layout)?;
                        if used != argument.len() {
                            return Err(error("not accepts one simple selector"));
                        }
                        facts.merge(nested);
                        rest = &tail[end + 1..];
                    }
                    "nth-child" => {
                        let tail = rest
                            .strip_prefix('(')
                            .ok_or_else(|| error("nth-child requires an+b"))?;
                        let end = syntax::until(tail, ')')?
                            .ok_or_else(|| error("unterminated nth-child"))?;
                        if !nth(&tail[..end]) {
                            return Err(error("invalid or unbounded nth-child"));
                        }
                        facts.state_matching = true;
                        rest = &tail[end + 1..];
                    }
                    "root" => root = true,
                    "hover" | "focus" | "focus-visible" | "focus-within" | "active" => {
                        facts.pointer_state = true
                    }
                    "checked" | "disabled" | "empty" | "first-child" | "last-child"
                    | "only-child" | "first-of-type" | "last-of-type" | "placeholder-shown"
                    | "required" | "invalid" | "read-only" | "open" => facts.state_matching = true,
                    _ => return Err(error("unsupported pseudo-class")),
                }
            }
            _ => break,
        }
        if count > crate::limits::css_selector_terms() {
            return Err(error("simple selector limit"));
        }
    }
    if count == 0 || inner && count != 1 {
        return Err(error("expected one simple selector"));
    }
    let bare_root =
        root && (count == 1 || universal && count == 2) || layout_exact && count == 1 && !inner;
    facts.host_selector |= root && (!bare_root || inner);
    facts.host_selector |= layout_name && !bare_root;
    Ok((
        source.len() - rest.len(),
        facts,
        bare_root || universal && count == 1,
        backdrop,
        author,
        qualified,
    ))
}

fn nth(value: &str) -> bool {
    let value = value.trim();
    if ["odd", "even"].contains(&value) {
        return true;
    }
    fn integer(value: &str) -> bool {
        let raw = value.strip_prefix(['+', '-']).unwrap_or(value);
        !raw.is_empty()
            && raw.bytes().all(|b| b.is_ascii_digit())
            && value.parse::<i32>().is_ok_and(|v| {
                (-(crate::limits::css_nth_coefficient() as i64)
                    ..=crate::limits::css_nth_coefficient() as i64)
                    .contains(&(v as i64))
            })
    }
    let Some((a, b)) = value.split_once('n') else {
        return integer(value);
    };
    if !["", "+", "-"].contains(&a) && !integer(a) {
        return false;
    }
    let b = b.trim();
    if b.is_empty() {
        return true;
    }
    let Some(sign) = b.chars().next().filter(|s| ['+', '-'].contains(s)) else {
        return false;
    };
    let number = b[1..].trim_start();
    number.bytes().all(|b| b.is_ascii_digit()) && integer(&format!("{sign}{number}"))
}

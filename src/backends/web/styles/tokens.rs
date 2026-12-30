//! Typed design tokens (`tokens { ... }`) with static color parsing and
//! exact WCAG 2.1/2.2 relative luminance and contrast ratio calculation.

use crate::{
    Diagnostic,
    ast::{DesignToken, RgbColor, Span, TokenBlock},
};
use std::collections::{BTreeMap, BTreeSet};

use super::{error, identifier, syntax};

/// Statically parses a concrete opaque CSS color (`#rgb`, `#rrggbb`, `#rgba`
/// with `a=f`, `#rrggbbaa` with `aa=ff`, `rgb(r, g, b)`, `rgb(r g b)`, or
/// opaque `rgba(...)`, plus standard CSS named black/white/red/green/blue/gray)
/// into an [`RgbColor`].
pub fn parse_static_color(raw: &str) -> Option<RgbColor> {
    let s = raw.trim();
    match s.to_ascii_lowercase().as_str() {
        "black" => return Some(RgbColor { r: 0, g: 0, b: 0 }),
        "white" => {
            return Some(RgbColor {
                r: 255,
                g: 255,
                b: 255,
            });
        }
        "red" => return Some(RgbColor { r: 255, g: 0, b: 0 }),
        "green" => return Some(RgbColor { r: 0, g: 128, b: 0 }),
        "blue" => return Some(RgbColor { r: 0, g: 0, b: 255 }),
        "gray" | "grey" => {
            return Some(RgbColor {
                r: 128,
                g: 128,
                b: 128,
            });
        }
        _ => {}
    }
    if let Some(hex) = s.strip_prefix('#') {
        let bytes = hex.as_bytes();
        if !bytes.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let hex_digit = |b: u8| -> u8 {
            match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => 10 + (b - b'a'),
                b'A'..=b'F' => 10 + (b - b'A'),
                _ => 0,
            }
        };
        return match bytes.len() {
            3 => Some(RgbColor {
                r: hex_digit(bytes[0]) * 17,
                g: hex_digit(bytes[1]) * 17,
                b: hex_digit(bytes[2]) * 17,
            }),
            4 => {
                // Only opaque colors can have deterministic contrast without compositing.
                if hex_digit(bytes[3]) != 15 {
                    return None;
                }
                Some(RgbColor {
                    r: hex_digit(bytes[0]) * 17,
                    g: hex_digit(bytes[1]) * 17,
                    b: hex_digit(bytes[2]) * 17,
                })
            }
            6 => Some(RgbColor {
                r: (hex_digit(bytes[0]) << 4) | hex_digit(bytes[1]),
                g: (hex_digit(bytes[2]) << 4) | hex_digit(bytes[3]),
                b: (hex_digit(bytes[4]) << 4) | hex_digit(bytes[5]),
            }),
            8 => {
                let alpha = (hex_digit(bytes[6]) << 4) | hex_digit(bytes[7]);
                if alpha != 255 {
                    return None;
                }
                Some(RgbColor {
                    r: (hex_digit(bytes[0]) << 4) | hex_digit(bytes[1]),
                    g: (hex_digit(bytes[2]) << 4) | hex_digit(bytes[3]),
                    b: (hex_digit(bytes[4]) << 4) | hex_digit(bytes[5]),
                })
            }
            _ => None,
        };
    }
    let lower = s.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))?;
    let parts: Vec<&str> = if inner.contains(',') {
        if inner.contains('/') {
            return None;
        }
        inner.split(',').map(str::trim).collect()
    } else {
        let mut slash = inner.split('/');
        let rgb_part = slash.next()?.trim();
        let alpha_part = slash.next().map(str::trim);
        if slash.next().is_some() {
            return None;
        }
        let mut v: Vec<&str> = rgb_part.split_whitespace().collect();
        if v.len() != 3 {
            return None;
        }
        if let Some(a) = alpha_part {
            v.push(a);
        }
        v
    };
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    if parts.len() == 4 {
        let alpha_raw = parts[3];
        let alpha = if let Some(pct) = alpha_raw.strip_suffix('%') {
            pct.parse::<f64>().ok()? / 100.0
        } else {
            alpha_raw.parse::<f64>().ok()?
        };
        if !alpha.is_finite() || (alpha - 1.0).abs() > 1e-6 {
            return None;
        }
    }
    let parse_channel = |part: &str| -> Option<u8> {
        if let Some(pct) = part.strip_suffix('%') {
            let v = pct.parse::<f64>().ok()?;
            if !v.is_finite() || !(0.0..=100.0).contains(&v) {
                return None;
            }
            Some(((v * 2.55).round()).clamp(0.0, 255.0) as u8)
        } else {
            let v = part.parse::<f64>().ok()?;
            if !v.is_finite() || !(0.0..=255.0).contains(&v) {
                return None;
            }
            Some(v.round().clamp(0.0, 255.0) as u8)
        }
    };
    Some(RgbColor {
        r: parse_channel(parts[0])?,
        g: parse_channel(parts[1])?,
        b: parse_channel(parts[2])?,
    })
}

/// Exact WCAG 2.1 / 2.2 sRGB channel linearization.
fn srgb_to_linear(channel: u8) -> f64 {
    let s = f64::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Exact WCAG 2.1 / 2.2 relative luminance in `[0.0, 1.0]`.
pub fn relative_luminance(color: RgbColor) -> f64 {
    0.2126 * srgb_to_linear(color.r)
        + 0.7152 * srgb_to_linear(color.g)
        + 0.0722 * srgb_to_linear(color.b)
}

/// Exact WCAG 2.1 / 2.2 contrast ratio in `[1.0, 21.0]`.
pub fn contrast_ratio(a: RgbColor, b: RgbColor) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Formats an [`RgbColor`] as lowercase `#rrggbb`.
pub fn format_hex(color: RgbColor) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

/// Parses a `tokens { ... }` block body supporting flat `--name: value;`
/// declarations (default/light scheme) and explicit `light { ... }` /
/// `dark { ... }` nested blocks.
pub(crate) fn parse_at(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
    block_span: Span,
) -> Result<TokenBlock, Diagnostic> {
    fn relocate(span: &mut Span, line: usize, column: usize, offset: usize) {
        if span.line == 1 {
            span.column += column - 1;
        }
        span.line += line - 1;
        if let Some(range) = &mut span.range {
            range.start += offset;
            range.end += offset;
        }
    }

    if source.len() > crate::limits::css_source_bytes() {
        return Err(error("tokens block too long").at_span(block_span));
    }
    let clean = strip_comments(source).map_err(|mut e| {
        if e.line == 1 {
            e.column += column - 1;
        }
        e.line += line - 1;
        if let Some(range) = &mut e.range {
            range.start += offset;
            range.end += offset;
        }
        e
    })?;
    let snapshot = crate::language::source::SourceFile::new("input.ifc".into(), source);
    let span_of = |slice: &str| -> Span {
        let start = slice.as_ptr() as usize - clean.as_ptr() as usize;
        let (ln, col) = snapshot
            .position(start)
            .expect("token slice starts at scalar boundary");
        let mut s = Span::parsed(ln, col, start, start + slice.len());
        relocate(&mut s, line, column, offset);
        s
    };

    let mut block = TokenBlock {
        span: block_span,
        light: Vec::new(),
        dark: Vec::new(),
    };

    let mut rest = clean.as_str();
    while !rest.trim().is_empty() {
        rest = rest.trim_start();
        if let Some(after_kw) = rest
            .strip_prefix("light")
            .filter(|tail| tail.trim_start().starts_with('{'))
        {
            let tail = after_kw.trim_start();
            let inner = &tail[1..];
            let end = syntax::until(inner, '}')
                .map_err(|e| e.at_span(span_of(rest)))?
                .ok_or_else(|| error("unterminated light token block").at_span(span_of(rest)))?;
            parse_decls(&inner[..end], &span_of, &mut block.light)?;
            rest = &inner[end + 1..];
            continue;
        }
        if let Some(after_kw) = rest
            .strip_prefix("dark")
            .filter(|tail| tail.trim_start().starts_with('{'))
        {
            let tail = after_kw.trim_start();
            let inner = &tail[1..];
            let end = syntax::until(inner, '}')
                .map_err(|e| e.at_span(span_of(rest)))?
                .ok_or_else(|| error("unterminated dark token block").at_span(span_of(rest)))?;
            parse_decls(&inner[..end], &span_of, &mut block.dark)?;
            rest = &inner[end + 1..];
            continue;
        }
        // Flat `--name: value;` declaration goes into `light` (root defaults).
        let semi = syntax::until(rest, ';')
            .map_err(|e| e.at_span(span_of(rest)))?
            .unwrap_or(rest.len());
        let decl = rest[..semi].trim();
        if !decl.is_empty() {
            block.light.push(parse_one_decl(decl, &span_of)?);
        }
        rest = if semi < rest.len() {
            &rest[semi + 1..]
        } else {
            ""
        };
    }

    if block.light.len() + block.dark.len() > crate::limits::css_declarations() {
        return Err(error("too many design token declarations").at_span(block_span));
    }
    Ok(block)
}

fn parse_decls(
    body: &str,
    span_of: &dyn Fn(&str) -> Span,
    out: &mut Vec<DesignToken>,
) -> Result<(), Diagnostic> {
    for raw in syntax::split(body, ';')? {
        let decl = raw.trim();
        if decl.is_empty() {
            continue;
        }
        out.push(parse_one_decl(decl, span_of)?);
    }
    Ok(())
}

fn parse_one_decl(decl: &str, span_of: &dyn Fn(&str) -> Span) -> Result<DesignToken, Diagnostic> {
    let span = span_of(decl);
    let colon = syntax::until(decl, ':')
        .map_err(|e| e.at_span(span))?
        .ok_or_else(|| error("design token requires `--name: value;`").at_span(span))?;
    let name = decl[..colon].trim();
    let value = decl[colon + 1..].trim();
    if !name.strip_prefix("--").is_some_and(identifier) {
        return Err(
            error("design token name must be a valid CSS custom property (`--name`)").at_span(span),
        );
    }
    if value.is_empty() {
        return Err(error("design token value cannot be empty").at_span(span));
    }
    let mut refs = Vec::new();
    syntax::value(value, 0, &mut refs).map_err(|e| e.at_span(span))?;
    let color = parse_static_color(value);
    Ok(DesignToken {
        span,
        name: name.to_owned(),
        value: value.to_owned(),
        color,
    })
}

fn strip_comments(source: &str) -> Result<String, Diagnostic> {
    let mut out = source.as_bytes().to_vec();
    let mut at = 0;
    let mut quote = None;
    while at < source.len() {
        let c = source[at..].chars().next().unwrap();
        if c == '\\' {
            return Err(error("CSS escapes are unsupported"));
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
                .ok_or_else(|| error("unterminated CSS comment"))?;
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
        return Err(error("unterminated CSS string"));
    }
    Ok(String::from_utf8(out).expect("comment replacement preserves UTF-8"))
}

/// Builds effective `(light_colors, dark_colors)` maps across all `tokens { ... }`
/// blocks with per-theme transitive `var(--alias[, fallback])` resolution.
///
/// `dark` starts from the raw `light` declarations and overlays `dark`
/// declarations in cascade order before resolving each theme independently:
/// - If `dark` overrides a base token (e.g. `--base: #111`), any alias
///   `--bg: var(--base)` inherited from `light` resolves to `#111` in `dark`.
/// - If `dark` overrides a token to a non-color or unresolved expression,
///   the inherited `light` color is NOT retained in `dark_colors`, while the
///   token remains present in `dark_raw` so WCAG contrast analysis records it
///   as unresolved rather than falsely passing.
pub(crate) struct ResolvedTokenThemes {
    pub light_colors: BTreeMap<String, RgbColor>,
    pub dark_colors: BTreeMap<String, RgbColor>,
    pub light_raw: BTreeMap<String, String>,
    pub dark_raw: BTreeMap<String, String>,
    pub has_dark: bool,
    pub light_spans: BTreeMap<String, Span>,
    pub dark_spans: BTreeMap<String, Span>,
}

/// Transitively resolves a CSS color value or `var(--name[, fallback])` against
/// a single theme's effective raw token map.
pub(crate) fn resolve_color_in_raw_theme(
    raw: &str,
    raw_map: &BTreeMap<String, String>,
    depth: usize,
    active: &mut BTreeSet<String>,
) -> Option<RgbColor> {
    if depth > crate::limits::css_variable_depth() {
        return None;
    }
    let trimmed = raw.trim();
    if let Some(c) = parse_static_color(trimmed) {
        return Some(c);
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("var(") {
        return None;
    }
    let after_open = trimmed.get(4..)?;
    let close_pos = syntax::until(after_open, ')').ok()??;
    if close_pos + 1 != after_open.len() {
        return None;
    }
    let inner = &after_open[..close_pos];
    let (var_name_raw, fallback_raw) = match syntax::until(inner, ',').ok()? {
        Some(pos) => (&inner[..pos], Some(inner[pos + 1..].trim())),
        None => (inner, None),
    };
    let var_name = var_name_raw.trim();
    if !var_name.starts_with("--") || var_name.len() <= 2 || !active.insert(var_name.to_owned()) {
        return None;
    }
    let resolved = if let Some(target_raw) = raw_map.get(var_name) {
        // When `var_name` is defined in this theme, CSS substitutes its value
        // rather than taking the fallback (even if that value is not a static color).
        resolve_color_in_raw_theme(target_raw, raw_map, depth + 1, active)
    } else if let Some(fb) = fallback_raw {
        resolve_color_in_raw_theme(fb, raw_map, depth + 1, active)
    } else {
        None
    };
    active.remove(var_name);
    resolved
}

fn resolve_theme_map(raw_map: &BTreeMap<String, String>) -> BTreeMap<String, RgbColor> {
    let mut colors = BTreeMap::new();
    let mut active = BTreeSet::new();
    for (name, raw_val) in raw_map {
        active.clear();
        active.insert(name.clone());
        if let Some(color) = resolve_color_in_raw_theme(raw_val, raw_map, 0, &mut active) {
            colors.insert(name.clone(), color);
        }
    }
    colors
}

pub(crate) fn resolve_themes(blocks: &[TokenBlock]) -> ResolvedTokenThemes {
    let mut light_raw = BTreeMap::new();
    let mut light_spans = BTreeMap::new();
    let mut dark_raw_overrides = BTreeMap::new();
    let mut dark_spans = BTreeMap::new();
    let mut has_dark = false;

    for block in blocks {
        for token in &block.light {
            light_spans.insert(token.name.clone(), token.span);
            light_raw.insert(token.name.clone(), token.value.clone());
        }
        for token in &block.dark {
            has_dark = true;
            dark_spans.insert(token.name.clone(), token.span);
            dark_raw_overrides.insert(token.name.clone(), token.value.clone());
        }
    }

    let light_colors = resolve_theme_map(&light_raw);
    let mut dark_raw = light_raw.clone();
    dark_raw.extend(dark_raw_overrides);
    let dark_colors = if has_dark {
        resolve_theme_map(&dark_raw)
    } else {
        light_colors.clone()
    };

    ResolvedTokenThemes {
        light_colors,
        dark_colors,
        light_raw,
        dark_raw,
        has_dark,
        light_spans,
        dark_spans,
    }
}

/// Emits `:root{...}` and `@media (prefers-color-scheme: dark){:root{...}}`
/// CSS custom properties for all declared `tokens { ... }` blocks.
pub(crate) fn emit_css(blocks: &[TokenBlock], out: &mut String) {
    let mut light = Vec::new();
    let mut dark = Vec::new();
    for block in blocks {
        light.extend(block.light.iter());
        dark.extend(block.dark.iter());
    }
    if !light.is_empty() {
        out.push_str(":root{");
        for token in &light {
            out.push_str(&token.name);
            out.push(':');
            out.push_str(&token.value);
            out.push(';');
        }
        out.push_str("}\n");
    }
    if !dark.is_empty() {
        out.push_str("@media (prefers-color-scheme: dark){:root{");
        for token in &dark {
            out.push_str(&token.name);
            out.push(':');
            out.push_str(&token.value);
            out.push(';');
        }
        out.push_str("}}\n");
    }
}

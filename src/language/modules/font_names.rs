//! Resolve module font symbols inside family lists and custom property values.
//! Preserve other tokens, whitespace and var() names exactly.
use super::{Bindings, Kind};

pub(super) fn shorthand(value: &str, env: &Bindings) -> Result<String, crate::Diagnostic> {
    if ["inherit", "initial", "unset", "revert"].contains(&value) {
        return Ok(value.into());
    }
    if let Some(family) = crate::web::styles::font_shorthand_family(value) {
        let prefix = &value[..value.len() - family.len()];
        return Ok(format!("{prefix}{}", rewrite(family, env)));
    }
    // A variable can expand to multiple header tokens, so its substitution can
    // move the family boundary. Keep native values intact; if a lexical alias
    // needs resolution, require an unambiguous family declaration instead.
    if rewrite(value, env) != value {
        return Err(crate::Diagnostic::new(
            "ASSET_FONT_SHORTHAND",
            "font alias in an ambiguous shorthand; use a literal size/line-height prefix, font-family, or a family custom property",
            0,
            0,
        ));
    }
    Ok(value.into())
}

pub(super) fn rewrite(value: &str, env: &Bindings) -> String {
    let mut output = String::with_capacity(value.len());
    let mut cursor = 0;
    while cursor < value.len() {
        let start = cursor;
        let byte = value.as_bytes()[cursor];
        let quoted = byte == b'\'' || byte == b'"';
        let name = if quoted {
            cursor += 1;
            while cursor < value.len() && value.as_bytes()[cursor] != byte {
                // CSS escapes are rejected by style admission. Keep them intact
                // here so renaming cannot accidentally admit one.
                if value.as_bytes()[cursor] == b'\\' && cursor + 1 < value.len() {
                    cursor += 1;
                }
                cursor += 1;
            }
            if cursor == value.len() {
                output.push_str(&value[start..]);
                break;
            }
            cursor += 1;
            &value[start + 1..cursor - 1]
        } else if byte.is_ascii_alphabetic() || b"_-".contains(&byte) {
            cursor += 1;
            while cursor < value.len()
                && (value.as_bytes()[cursor].is_ascii_alphanumeric()
                    || b"_-".contains(&value.as_bytes()[cursor]))
            {
                cursor += 1;
            }
            &value[start..cursor]
        } else {
            let ch = value[cursor..].chars().next().unwrap();
            output.push(ch);
            cursor += ch.len_utf8();
            continue;
        };
        let function = !quoted && value[cursor..].trim_start().starts_with('(');
        // A unit or hash body is not a family identifier. In particular a font
        // named `px` must not rewrite `12px`, nor `face` rewrite `#face`.
        let boundary = quoted || start == 0 || {
            let previous = value.as_bytes()[start - 1];
            previous.is_ascii() && !previous.is_ascii_alphanumeric() && !b"#_-".contains(&previous)
        };
        if let Some(symbol) = env
            .get(name)
            .filter(|symbol| symbol.kind == Kind::Font && !function && boundary)
        {
            output.push_str(&crate::assets::source::font_family(&symbol.identity));
        } else {
            output.push_str(&value[start..cursor]);
        }
    }
    output
}

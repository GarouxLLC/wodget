use super::Writer;

/// Only format rule/declaration boundaries. Selector and value interiors retain
/// their exact spelling, including significant whitespace, strings and comments.
pub(super) fn format(source: &str, out: &mut Writer) {
    let mut start = 0;
    let mut quote = None;
    let mut comment = false;
    let mut parens = 0usize;
    let mut colon = None;
    let bytes = source.as_bytes();
    for (i, c) in source.char_indices() {
        if comment {
            if c == '/' && i > 0 && bytes[i - 1] == b'*' {
                comment = false;
            }
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        if c == '/' && bytes.get(i + 1) == Some(&b'*') {
            comment = true;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            continue;
        }
        match c {
            '(' | '[' => parens += 1,
            ')' | ']' => parens = parens.saturating_sub(1),
            ':' if parens == 0 && colon.is_none() => colon = Some(i),
            '{' if parens == 0 => {
                out.write(source[start..i].trim());
                out.space();
                out.write("{");
                out.newline();
                out.depth += 1;
                start = i + 1;
                colon = None;
            }
            ';' | '}' if parens == 0 => {
                let text = &source[start..i];
                if let Some(colon) = colon {
                    out.write(source[start..colon].trim());
                    out.write(": ");
                    out.write(source[colon + 1..i].trim());
                } else {
                    out.write(text.trim());
                }
                if c == ';' {
                    out.write(";");
                }
                out.newline();
                if c == '}' {
                    out.depth -= 1;
                    out.write("}");
                    out.newline();
                }
                start = i + 1;
                colon = None;
            }
            _ => (),
        }
    }
    out.write(source[start..].trim());
}

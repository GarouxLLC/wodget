use crate::Diagnostic;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Ident(String),
    String(String),
    Number(f64),
    Symbol(char),
    Operator(String),
    Block(String),
    End,
}
#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Kind,
    pub line: usize,
    pub column: usize,
    /// Byte range in the original UTF-8 source, excluding surrounding trivia.
    pub start: usize,
    pub end: usize,
}

pub fn lex(input: &str) -> Result<Vec<Token>, Diagnostic> {
    if input.len() > crate::limits::source_file_bytes() {
        return Err(Diagnostic::new(
            "LEX_SIZE",
            "prototype source exceeds 512 KiB",
            1,
            1,
        ));
    }
    let mut iter = input.char_indices().peekable();
    let (mut line, mut column) = (1, 1);
    let mut out: Vec<Token> = Vec::new();
    while let Some((start, c)) = iter.next() {
        let (ln, col) = (line, column);
        column += 1;
        if c == '\n' {
            line += 1;
            column = 1;
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        if c == '/' && iter.peek().is_some_and(|(_, n)| *n == '/') {
            for (_, n) in iter.by_ref() {
                if n == '\n' {
                    line += 1;
                    column = 1;
                    break;
                }
                column += 1;
            }
            continue;
        }
        let is_boundary = |idx: usize| {
            matches!(
                out[idx].kind,
                Kind::Symbol('{' | '}' | ';') | Kind::Block(_)
            )
        };
        let raw_view_or_style = out.len() >= 2
            && is_boundary(out.len() - 2)
            && matches!(&out[out.len() - 1].kind, Kind::Ident(s) if s == "view" || s == "style" || s == "tokens");
        let raw_scoped_style = out.len() >= 3
            && is_boundary(out.len() - 3)
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "scoped")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(s) if s == "style");
        let raw_layout = out.len() >= 3
            && is_boundary(out.len() - 3)
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "layout")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(_));
        let raw_surface_view = out.len() >= 4
            && is_boundary(out.len() - 4)
            && matches!(&out[out.len() - 3].kind, Kind::Ident(s) if s == "view")
            && matches!(&out[out.len() - 2].kind, Kind::Ident(s) if s == "in")
            && matches!(&out[out.len() - 1].kind, Kind::Ident(_));
        let raw = raw_view_or_style || raw_scoped_style || raw_layout || raw_surface_view;
        let kind = if c == '{' && raw {
            let css = raw_scoped_style
                || (raw_view_or_style
                    && matches!(&out.last().unwrap().kind, Kind::Ident(s) if s == "style" || s == "tokens"));
            let mut depth = 1;
            let mut quoted = false;
            let mut quote_char = '"';
            let mut escaped = false;
            let mut quote_escapes = false;
            let mut tag = false;
            let mut end = None;
            let mut comment = false;
            let mut previous = '\0';
            for (index, n) in iter.by_ref() {
                if n == '\n' {
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
                if comment {
                    if previous == '*' && n == '/' {
                        comment = false;
                    }
                    previous = n;
                    continue;
                }
                if quoted {
                    if n == quote_char && !escaped {
                        quoted = false;
                    }
                    escaped = quote_escapes && n == '\\' && !escaped;
                    continue;
                }
                if css && previous == '/' && n == '*' {
                    comment = true;
                    previous = n;
                    continue;
                }
                if (n == '"' || css && n == '\'') && (css || tag || depth > 1) {
                    quoted = true;
                    quote_char = n;
                    escaped = false;
                    quote_escapes = css || depth > 1;
                } else if n == '<' && !css && depth == 1 {
                    tag = true;
                } else if n == '>' && !css && depth == 1 {
                    tag = false;
                } else if n == '{' {
                    depth += 1;
                    if depth > crate::limits::lexer_block_depth() {
                        return Err(Diagnostic::new(
                            "PARSE",
                            "block nesting exceeds prototype limit",
                            ln,
                            col,
                        ));
                    }
                } else if n == '}' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(index);
                        break;
                    }
                }
                previous = n;
            }
            let end = end.ok_or_else(|| {
                Diagnostic::new("PARSE", "unterminated view/style block", ln, col)
            })?;
            Kind::Block(input[start + 1..end].to_owned())
        } else if c == '"' {
            let mut escaped = false;
            let mut end = None;
            for (index, n) in iter.by_ref() {
                column += 1;
                if n == '\n' || n == '\r' {
                    return Err(Diagnostic::new(
                        "LEX_STRING",
                        "use escaped newlines in strings",
                        ln,
                        col,
                    ));
                }
                if n == '"' && !escaped {
                    end = Some(index + 1);
                    break;
                }
                escaped = n == '\\' && !escaped;
            }
            let end =
                end.ok_or_else(|| Diagnostic::new("LEX_STRING", "unterminated string", ln, col))?;
            let value = serde_json::from_str::<String>(&input[start..end]).map_err(|_| {
                Diagnostic::new("LEX_STRING", "invalid JSON string escape", ln, col)
            })?;
            Kind::String(value)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut name = String::from(c);
            while let Some((_, n)) = iter.peek() {
                if !n.is_ascii_alphanumeric() && *n != '_' && *n != '-' {
                    break;
                }
                name.push(*n);
                iter.next();
                column += 1;
            }
            Kind::Ident(name)
        } else if c.is_ascii_digit() {
            let mut text = String::from(c);
            while let Some((_, n)) = iter.peek() {
                if !n.is_ascii_digit() && *n != '.' {
                    break;
                }
                text.push(*n);
                iter.next();
                column += 1;
            }
            let n = text
                .parse::<f64>()
                .map_err(|_| Diagnostic::new("LEX_NUMBER", "invalid number", ln, col))?;
            if !n.is_finite() {
                return Err(Diagnostic::new(
                    "LEX_NUMBER",
                    "number must be finite",
                    ln,
                    col,
                ));
            }
            Kind::Number(n)
        } else if "=!<>&|".contains(c)
            && iter.peek().is_some_and(|(_, n)| {
                (*n == '=' && "=!<>".contains(c)) || (*n == c && "&|".contains(c))
            })
        {
            let (_, next) = iter.next().unwrap();
            column += 1;
            Kind::Operator(format!("{c}{next}"))
        } else if "{}[]():;,.=+-*/!<>?".contains(c) {
            Kind::Symbol(c)
        } else {
            return Err(Diagnostic::new(
                "LEX_CHARACTER",
                format!("unexpected character {c:?}"),
                ln,
                col,
            ));
        };
        out.push(Token {
            kind,
            line: ln,
            column: col,
            start,
            end: iter.peek().map_or(input.len(), |(i, _)| *i),
        });
        if out.len() > crate::limits::lexer_tokens() {
            return Err(Diagnostic::new("LEX_SIZE", "too many tokens", ln, col));
        }
    }
    out.push(Token {
        kind: Kind::End,
        line,
        column,
        start: input.len(),
        end: input.len(),
    });
    Ok(out)
}

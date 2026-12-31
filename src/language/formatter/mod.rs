//! Deterministic, syntax-only formatting. File acquisition/writes live in the CLI.
mod style;
mod template;

use super::{lexer, modules::Unit, parser};
use crate::Diagnostic;
use lexer::Kind;

/// Format one app or library without resolving imports or requiring a policy.
/// Reparse and compare syntax (excluding source locations) before returning it.
pub fn format(source: &str) -> Result<String, Diagnostic> {
    let result = format_unit(source);
    if matches!(&result, Err(e) if e.code == "STD_MANIFEST") {
        let mut lowered = source.to_owned();
        if let Some((end, libs)) = super::stdlib::lower_entry(&mut lowered)? {
            // Preserve prelude comments verbatim. Restore only qualified tokens,
            // never matching string literals, comments or raw view text.
            let mut body = format_unit(&lowered[end..])?;
            for token in lexer::lex(&body)? {
                if let Kind::Ident(s) = &token.kind {
                    for lib in &libs {
                        let ns = lib.namespace();
                        if s.strip_prefix(ns).is_some_and(|rest| rest.starts_with('_')) {
                            let at = token.start + ns.len();
                            body.replace_range(at..at + 1, ".");
                        }
                    }
                }
            }
            return Ok(format!("{}\n{body}", &source[..end]));
        }
    }
    result
}

fn format_unit(source: &str) -> Result<String, Diagnostic> {
    let (before, angles) = parser::parse_unit_with_angles(source)?;
    let mut out = Writer::default();
    tokens(source, &mut out, false, &angles.into_iter().collect())?;
    out.newline();
    let after = parser::parse_unit(&out.text)?;
    if signature(before) != signature(after) {
        return Err(Diagnostic::new(
            "FORMAT_SEMANTICS",
            "formatting would change parsed syntax; source was not changed",
            1,
            1,
        ));
    }
    Ok(out.text)
}

fn signature(mut unit: Unit) -> serde_json::Value {
    unit.program.sources.clear();
    super::source_visit::program(&mut unit.program, &mut |span: &mut crate::ast::Span| {
        *span = Default::default()
    });
    for import in &mut unit.imports {
        for (_, _, span) in &mut import.names {
            *span = Default::default();
        }
    }
    for (_, _, span) in &mut unit.exports {
        *span = Default::default();
    }
    let imports: Vec<_> = unit
        .imports
        .into_iter()
        .map(|i| (i.path, i.names, i.reexport))
        .collect();
    let program = serde_json::to_value(unit.program).expect("serializable source AST");
    serde_json::json!([unit.library, imports, unit.exports, program])
}

#[derive(Default)]
struct Writer {
    text: String,
    depth: usize,
}
impl Writer {
    fn write(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.text.is_empty() || self.text.ends_with('\n') {
            self.text.push_str(&"  ".repeat(self.depth));
        }
        self.text.push_str(text);
    }
    fn space(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with([' ', '\n']) {
            self.text.push(' ');
        }
    }
    fn newline(&mut self) {
        while self.text.ends_with(' ') {
            self.text.pop();
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }
}

fn tokens(
    source: &str,
    out: &mut Writer,
    inline: bool,
    angles: &std::collections::BTreeSet<usize>,
) -> Result<(), Diagnostic> {
    let tokens = lexer::lex(source)?;
    let mut end = 0;
    let mut previous = "";
    let mut tight_after = false;
    let mut generics = 0usize;
    let mut braces = Vec::new();
    let mut delimiters = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let gap = &source[end..token.start];
        for line in gap
            .lines()
            .filter(|line| line.trim_start().starts_with("//"))
        {
            out.newline();
            out.write(line.trim());
            out.newline();
        }
        end = token.end;
        let text = &source[token.start..token.end];
        let unary = text == "!"
            || (text == "-"
                && matches!(
                    previous,
                    "" | "="
                        | "("
                        | "["
                        | ","
                        | ":"
                        | "return"
                        | "then"
                        | "else"
                        | "+"
                        | "-"
                        | "*"
                        | "/"
                        | "=="
                        | "!="
                        | "<"
                        | ">"
                        | "<="
                        | ">="
                        | "&&"
                        | "||"
                ));
        let next = tokens.get(i + 1).map(|t| &t.kind);
        if matches!(token.kind, Kind::End) {
            break;
        }
        if let Kind::Block(body) = &token.kind {
            out.space();
            out.write("{");
            out.depth += 1;
            let is_boundary = |idx: usize| {
                matches!(
                    tokens[idx].kind,
                    Kind::Symbol('{' | '}' | ';') | Kind::Block(_)
                )
            };
            let is_style_or_tokens = (i >= 2
                && is_boundary(i - 2)
                && matches!(&tokens[i - 1].kind, Kind::Ident(s) if s == "style" || s == "tokens"))
                || (i >= 3
                    && is_boundary(i - 3)
                    && matches!(&tokens[i - 2].kind, Kind::Ident(s) if s == "scoped")
                    && matches!(&tokens[i - 1].kind, Kind::Ident(s) if s == "style"));
            let indent_close = if is_style_or_tokens {
                out.newline();
                style::format(body, out);
                out.newline();
                true
            } else {
                template::format(body, out)?
            };
            out.depth -= 1;
            if indent_close {
                out.write("}");
            } else {
                out.text.push('}');
            }
            out.newline();
        } else {
            match text {
                "{" => {
                    delimiters.push('{');
                    out.space();
                    out.write("{");
                    braces.push(true);
                    let empty = matches!(next, Some(Kind::Symbol('}')))
                        && source[token.end..tokens[i + 1].start].trim().is_empty();
                    if !empty {
                        out.depth += 1;
                        if inline {
                            out.space();
                        } else {
                            out.newline();
                        }
                    } else {
                        *braces.last_mut().unwrap() = false;
                    }
                }
                "}" => {
                    delimiters.pop();
                    if braces.pop().unwrap_or(false) {
                        out.depth -= 1;
                        if inline {
                            out.space();
                        } else {
                            out.newline();
                        }
                    }
                    out.write("}");
                    if !inline
                        && !matches!(next, Some(Kind::Symbol(';' | ',' | ')' | ']' | '}')))
                        && !matches!(next, Some(Kind::Ident(s)) if s == "else" || s == "from" || s == "as")
                    {
                        out.newline();
                    }
                }
                ";" => {
                    out.write(";");
                    if inline {
                        out.space();
                    } else {
                        out.newline();
                    }
                }
                "," => {
                    out.write(",");
                    if !inline && delimiters.last() == Some(&'{') {
                        out.newline();
                    } else {
                        out.space();
                    }
                }
                ":" if previous == ":" || matches!(next, Some(Kind::Symbol(':'))) => out.write(":"),
                ":" => {
                    out.write(":");
                    out.space();
                }
                "." => out.write(text),
                ")" | "]" => {
                    delimiters.pop();
                    out.write(text);
                }
                "(" => {
                    delimiters.push('(');
                    if matches!(previous, "if" | "match") {
                        out.space();
                    }
                    out.write(text);
                }
                "[" => {
                    delimiters.push('[');
                    if matches!(previous, "=" | "return" | "licenses") {
                        out.space();
                    }
                    out.write(text);
                }
                // Explicit call applications also identify type delimiters in
                // template fragments, whose offsets are local to the fragment.
                "<" if angles.contains(&token.start)
                    || generics > 0
                    || (previous == ":" && tight_after) =>
                {
                    generics += 1;
                    out.write(text);
                }
                ">" if angles.contains(&token.start) || generics > 0 => {
                    generics -= 1;
                    out.write(text);
                }
                ">=" if angles.contains(&token.start) => {
                    generics -= 1;
                    out.write(">");
                    out.space();
                    out.write("=");
                    out.space();
                }
                "!" => {
                    out.space();
                    out.write(text);
                }
                "-" | "=" if matches!(next, Some(Kind::Symbol('>'))) => {
                    out.space();
                    out.write(text);
                }
                ">" if matches!(previous, "-" | "=") => {
                    out.write(text);
                    out.space();
                }
                "-" if unary => {
                    out.space();
                    out.write(text);
                }
                "=" | "+" | "-" | "*" | "/" | "<" | ">" | "?" | "==" | "!=" | "<=" | ">="
                | "&&" | "||" => {
                    out.space();
                    out.write(text);
                    out.space();
                }
                _ => {
                    if !tight_after
                        && !matches!(previous, "" | "(" | "[" | "." | "!")
                        && !(previous == "<" && generics > 0)
                    {
                        out.space();
                    }
                    out.write(text);
                }
            }
        }
        tight_after = unary || (text == ":" && previous == ":");
        previous = text;
    }
    Ok(())
}

fn expression(source: &str) -> Result<String, Diagnostic> {
    let mut out = Writer::default();
    tokens(source, &mut out, true, &Default::default())?;
    // Retain a final newline when a line comment precedes the closing brace.
    Ok(out.text.trim_matches(' ').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_comparison_preserves_user_fields_named_like_source_metadata() {
        let source = "app \"x\" {layout workspace; actor main {state data:Holder={span:{line:1,column:2},sources:3};view {<p>x</p>}}}";
        let original = signature(parser::parse_unit(source).unwrap());
        for changed in [
            source.replace("line:1", "line:4"),
            source.replace("sources:3", "sources:4"),
        ] {
            assert_ne!(original, signature(parser::parse_unit(&changed).unwrap()));
        }
        assert_eq!(
            original,
            signature(parser::parse_unit(&format(source).unwrap()).unwrap())
        );
    }

    #[test]
    fn formats_associated_calls_and_decode_json_type_arguments() {
        let source = r#"app "Conv" { layout workspace; type Money = decimal { precision: 10; scale: 2; }; type Payload = json; record Item { n: number; } actor main { state x: number = 1.25; state raw: Payload = "{}"; derive m: option<Money> = Money::from_number(x, Rounding::literal("half_even")); derive d: option<Item> = decode_json::<Item>(raw); view { <p>ok</p> } } }"#;
        let formatted = format(source).unwrap();
        assert!(formatted.contains("Money::from_number(x, Rounding::literal(\"half_even\"))"));
        assert!(formatted.contains("decode_json::<Item>(raw)"));
        assert_eq!(formatted, format(&formatted).unwrap());
    }
}

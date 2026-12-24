//! Presentation-only syntax highlighting.
//!
//! These scanners colour tokens; they do not parse or validate programs and
//! are not a second Wodget front end. Every byte of input is escaped, and
//! no emitted `<span>` crosses a line break, so callers may split the output
//! into numbered lines.

use crate::markdown::escape_text;

/// The `class` of a `<code>` element for a fence or file language.
pub fn class_for(language: &str) -> String {
    format!("language-{}", canonical(language))
}

fn canonical(language: &str) -> &str {
    match language {
        "ifc" | "wodget" => "wodget",
        "rs" => "rust",
        "javascript" | "mjs" => "js",
        "" => "text",
        other => other,
    }
}

pub fn highlight(language: &str, code: &str) -> String {
    match canonical(language) {
        "wodget" => Wodget::new(code).run(),
        "json" => json(code),
        "rust" => clike(code, RUST_KEYWORDS, true),
        "js" => clike(code, JS_KEYWORDS, false),
        _ => escape_text(code),
    }
}

const DECLARATIONS: &[&str] = &[
    "action",
    "actor",
    "app",
    "behavior",
    "capability",
    "component",
    "data",
    "derive",
    "event",
    "fn",
    "headless",
    "prop",
    "querydef",
    "record",
    "resource",
    "slot",
    "state",
    "type",
    "union",
];

const STATEMENTS: &[&str] = &[
    "as",
    "await",
    "else",
    "emit",
    "export",
    "from",
    "if",
    "import",
    "in",
    "invalidate",
    "invoke",
    "key",
    "layout",
    "match",
    "module",
    "reads",
    "refresh",
    "requires",
    "returns",
    "set",
    "settled",
    "style",
    "then",
    "uses",
    "view",
    "where",
    "writes",
];

/// Effect kinds, keywords only in their `kind(...)` position.
const EFFECT_KINDS: &[&str] = &["mutation", "query", "stream"];

const LITERALS: &[&str] = &["true", "false", "null"];

const BUILTIN_TYPES: &[&str] = &[
    "bool", "decimal", "integer", "list", "number", "option", "outcome", "patch", "snapshot",
    "text",
];

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "type", "unsafe", "use", "where",
    "while",
];

const JS_KEYWORDS: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "of",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "yield",
];

/// Accumulates escaped output, splitting classed tokens at line breaks.
#[derive(Default)]
struct Out(String);

impl Out {
    fn plain(&mut self, text: &str) {
        self.0.push_str(&escape_text(text));
    }

    fn token(&mut self, class: &str, text: &str) {
        for (index, piece) in text.split('\n').enumerate() {
            if index > 0 {
                self.0.push('\n');
            }
            if !piece.is_empty() {
                self.0.push_str(&format!(
                    "<span class=\"tok-{class}\">{}</span>",
                    escape_text(piece)
                ));
            }
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn next_char(src: &str, at: usize) -> Option<char> {
    src.get(at..).and_then(|rest| rest.chars().next())
}

/// Length of a `"`-delimited string with backslash escapes, starting at `at`.
fn quoted(src: &str, at: usize, quote: char) -> usize {
    let mut chars = src[at..].char_indices().skip(1);
    while let Some((offset, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return offset + c.len_utf8();
        }
    }
    src.len() - at
}

/// Length of a comment starting at `at`, or 0.
fn comment(src: &str, at: usize) -> usize {
    let rest = &src[at..];
    if rest.starts_with("//") {
        rest.find('\n').unwrap_or(rest.len())
    } else if let Some(body) = rest.strip_prefix("/*") {
        body.find("*/").map_or(rest.len(), |end| end + 4)
    } else {
        0
    }
}

/// Length of a number (with an optional unit suffix such as `px`), or 0.
fn number(src: &str, at: usize) -> usize {
    let rest = &src[at..];
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return 0;
    }
    let mut len = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(rest.len());
    len += rest[len..]
        .find(|c: char| !(c.is_ascii_alphabetic() || c == '%'))
        .unwrap_or(rest.len() - len);
    len
}

/// Identifier length. Wodget identifiers may contain inner hyphens.
fn ident(src: &str, at: usize, hyphens: bool) -> usize {
    let mut len = 0;
    let rest = &src[at..];
    let mut chars = rest.char_indices().peekable();
    while let Some((offset, c)) = chars.next() {
        let inner_hyphen = hyphens
            && c == '-'
            && offset > 0
            && chars.peek().is_some_and(|(_, n)| is_ident_char(*n));
        if (offset == 0 && is_ident_start(c)) || (offset > 0 && is_ident_char(c)) || inner_hyphen {
            len = offset + c.len_utf8();
        } else {
            break;
        }
    }
    len
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Code,
    /// Inside `view { ... }`: element content.
    Markup,
    /// Inside `{ ... }` within markup; counts nested braces.
    Expr(usize),
    /// Inside an element start or end tag.
    Tag,
    /// Inside `style { ... }`; counts nested braces.
    Style(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    None,
    View,
    Style,
}

struct Wodget<'a> {
    src: &'a str,
    at: usize,
    out: Out,
    modes: Vec<Mode>,
    pending: Pending,
}

impl<'a> Wodget<'a> {
    fn new(src: &'a str) -> Self {
        // A snippet that starts with an element is a view fragment.
        let modes = if src.trim_start().starts_with('<') {
            vec![Mode::Code, Mode::Markup]
        } else {
            vec![Mode::Code]
        };
        Self {
            src,
            at: 0,
            out: Out::default(),
            modes,
            pending: Pending::None,
        }
    }

    fn mode(&self) -> Mode {
        *self.modes.last().unwrap_or(&Mode::Code)
    }

    fn set_mode(&mut self, mode: Mode) {
        if let Some(last) = self.modes.last_mut() {
            *last = mode;
        }
    }

    fn pop(&mut self) {
        if self.modes.len() > 1 {
            self.modes.pop();
        }
    }

    fn emit(&mut self, class: Option<&str>, len: usize) {
        let text = &self.src[self.at..self.at + len];
        match class {
            Some(class) => self.out.token(class, text),
            None => self.out.plain(text),
        }
        self.at += len;
    }

    fn run(mut self) -> String {
        while let Some(c) = next_char(self.src, self.at) {
            match self.mode() {
                Mode::Markup => self.markup(c),
                Mode::Tag => self.tag(c),
                Mode::Style(depth) => self.style(c, depth),
                Mode::Code | Mode::Expr(_) => self.code(c),
            }
        }
        self.out.0
    }

    fn markup(&mut self, c: char) {
        let next = next_char(self.src, self.at + 1);
        match c {
            '<' if next.is_some_and(|n| n.is_alphabetic() || n == '/') => {
                let open = if next == Some('/') { 2 } else { 1 };
                self.emit(None, open);
                let name = ident(self.src, self.at, true);
                self.emit(Some("tag"), name);
                self.modes.push(Mode::Tag);
            }
            '{' => {
                self.emit(None, 1);
                self.modes.push(Mode::Expr(0));
                // Template directives: `{#if`, `{:else}`, `{/each}`.
                if let Some('#' | ':' | '/') = next_char(self.src, self.at) {
                    let word = ident(self.src, self.at + 1, false);
                    if word > 0 {
                        self.emit(Some("kw"), 1 + word);
                    }
                }
            }
            '}' => {
                self.emit(None, 1);
                self.pop();
            }
            _ => {
                let rest = &self.src[self.at..];
                let len = rest
                    .find(['<', '{', '}'])
                    .unwrap_or(rest.len())
                    .max(c.len_utf8());
                self.emit(None, len);
            }
        }
    }

    fn tag(&mut self, c: char) {
        match c {
            '>' => {
                self.emit(None, 1);
                self.pop();
            }
            '/' if next_char(self.src, self.at + 1) == Some('>') => {
                self.emit(None, 2);
                self.pop();
            }
            '"' | '\'' => {
                let len = quoted(self.src, self.at, c);
                self.emit(Some("str"), len);
            }
            '{' => {
                self.emit(None, 1);
                self.modes.push(Mode::Expr(0));
            }
            c if is_ident_start(c) => {
                let mut len = ident(self.src, self.at, true);
                // Directive attributes such as `bind:value` and `on:click`.
                while next_char(self.src, self.at + len) == Some(':') {
                    let more = ident(self.src, self.at + len + 1, true);
                    if more == 0 {
                        break;
                    }
                    len += 1 + more;
                }
                self.emit(Some("attr"), len);
            }
            _ => self.emit(None, c.len_utf8()),
        }
    }

    fn style(&mut self, c: char, depth: usize) {
        let comment = comment(self.src, self.at);
        if comment > 0 {
            return self.emit(Some("comment"), comment);
        }
        match c {
            '{' => {
                self.set_mode(Mode::Style(depth + 1));
                self.emit(None, 1);
            }
            '}' if depth == 0 => {
                self.emit(None, 1);
                self.pop();
            }
            '}' => {
                self.set_mode(Mode::Style(depth - 1));
                self.emit(None, 1);
            }
            '"' | '\'' => {
                let len = quoted(self.src, self.at, c);
                self.emit(Some("str"), len);
            }
            '#' => {
                let rest = &self.src[self.at + 1..];
                let hex = rest
                    .find(|c: char| !c.is_ascii_hexdigit())
                    .unwrap_or(rest.len());
                if (3..=8).contains(&hex) && !rest[hex..].starts_with(is_ident_char) {
                    self.emit(Some("num"), 1 + hex);
                } else {
                    self.emit(None, 1);
                }
            }
            '.' if next_char(self.src, self.at + 1).is_some_and(is_ident_start) => {
                let len = 1 + ident(self.src, self.at + 1, true);
                self.emit(Some("selector"), len);
            }
            '@' => {
                let len = 1 + ident(self.src, self.at + 1, true);
                self.emit(Some("kw"), len);
            }
            c if c.is_ascii_digit() => {
                let len = number(self.src, self.at);
                self.emit(Some("num"), len);
            }
            c if is_ident_start(c) => {
                let len = ident(self.src, self.at, true);
                let after = &self.src[self.at + len..];
                let property = after.starts_with(": ") || after.starts_with(":\n");
                self.emit(property.then_some("prop"), len);
            }
            _ => self.emit(None, c.len_utf8()),
        }
    }

    fn code(&mut self, c: char) {
        let comment = comment(self.src, self.at);
        if comment > 0 {
            return self.emit(Some("comment"), comment);
        }
        if c.is_whitespace() {
            let rest = &self.src[self.at..];
            let len = rest
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(rest.len());
            return self.emit(None, len);
        }
        let pending = std::mem::replace(&mut self.pending, Pending::None);
        match c {
            '{' => {
                match (pending, self.mode()) {
                    (Pending::View, _) => self.modes.push(Mode::Markup),
                    (Pending::Style, _) => self.modes.push(Mode::Style(0)),
                    (Pending::None, Mode::Expr(depth)) => self.set_mode(Mode::Expr(depth + 1)),
                    (Pending::None, _) => {}
                }
                self.emit(None, 1);
            }
            '}' => {
                if let Mode::Expr(depth) = self.mode() {
                    if depth == 0 {
                        self.pop();
                    } else {
                        self.set_mode(Mode::Expr(depth - 1));
                    }
                }
                self.emit(None, 1);
            }
            '"' => {
                let len = quoted(self.src, self.at, '"');
                self.emit(Some("str"), len);
            }
            c if c.is_ascii_digit() => {
                let len = number(self.src, self.at);
                self.emit(Some("num"), len);
            }
            c if is_ident_start(c) => {
                let len = ident(self.src, self.at, true);
                let word = &self.src[self.at..self.at + len];
                let after = &self.src[self.at + len..];
                let declares = after
                    .trim_start_matches([' ', '\t'])
                    .starts_with(|c: char| is_ident_start(c) || c == '"')
                    && after.starts_with([' ', '\t']);
                let class = if DECLARATIONS.contains(&word) && declares
                    || STATEMENTS.contains(&word)
                    || EFFECT_KINDS.contains(&word) && after.starts_with('(')
                {
                    Some("kw")
                } else if LITERALS.contains(&word) {
                    Some("lit")
                } else if BUILTIN_TYPES.contains(&word) || word.starts_with(char::is_uppercase) {
                    Some("type")
                } else if after.starts_with('(') || after.starts_with("::<") {
                    Some("fn")
                } else {
                    None
                };
                if self.mode() == Mode::Code {
                    self.pending = match word {
                        "view" => Pending::View,
                        "style" => Pending::Style,
                        _ => Pending::None,
                    };
                }
                self.emit(class, len);
            }
            _ => self.emit(None, c.len_utf8()),
        }
    }
}

fn json(src: &str) -> String {
    let mut out = Out::default();
    let mut at = 0;
    while let Some(c) = next_char(src, at) {
        let len = match c {
            '"' => {
                let len = quoted(src, at, '"');
                let key = src[at + len..].trim_start().starts_with(':');
                out.token(if key { "attr" } else { "str" }, &src[at..at + len]);
                len
            }
            '-' | '0'..='9' => {
                let rest = &src[at..];
                let len = rest
                    .find(|c: char| !(c.is_ascii_digit() || "-+.eE".contains(c)))
                    .unwrap_or(rest.len())
                    .max(1);
                out.token("num", &rest[..len]);
                len
            }
            c if c.is_ascii_alphabetic() => {
                let len = ident(src, at, false);
                let word = &src[at..at + len];
                if LITERALS.contains(&word) {
                    out.token("lit", word);
                } else {
                    out.plain(word);
                }
                len
            }
            _ => {
                out.plain(&src[at..at + c.len_utf8()]);
                c.len_utf8()
            }
        };
        at += len;
    }
    out.0
}

/// Rust and JavaScript: comments, strings, numbers, keywords, types, calls.
fn clike(src: &str, keywords: &[&str], rust: bool) -> String {
    let mut out = Out::default();
    let mut at = 0;
    while let Some(c) = next_char(src, at) {
        let comment = comment(src, at);
        if comment > 0 {
            out.token("comment", &src[at..at + comment]);
            at += comment;
            continue;
        }
        let rest = &src[at..];
        let len = match c {
            '"' => {
                let len = quoted(src, at, '"');
                out.token("str", &rest[..len]);
                len
            }
            '\'' | '`' if !rust => {
                let len = quoted(src, at, c);
                out.token("str", &rest[..len]);
                len
            }
            '\'' => {
                // A char literal; otherwise a lifetime or label.
                let literal = rest
                    .char_indices()
                    .skip(1)
                    .take(4)
                    .find(|(offset, ch)| *ch == '\'' && *offset > 1)
                    .map(|(offset, _)| offset + 1)
                    .filter(|len| {
                        let inner = &rest[1..len - 1];
                        inner.chars().count() == 1 || inner.starts_with('\\')
                    });
                match literal {
                    Some(len) => {
                        out.token("str", &rest[..len]);
                        len
                    }
                    None => {
                        out.plain("'");
                        1
                    }
                }
            }
            'r' if rust && (rest.starts_with("r\"") || rest.starts_with("r#")) => {
                let hashes = rest[1..].chars().take_while(|c| *c == '#').count();
                if rest[1 + hashes..].starts_with('"') {
                    let close = format!("\"{}", "#".repeat(hashes));
                    let body = 2 + hashes;
                    let len = rest[body..]
                        .find(&close)
                        .map_or(rest.len(), |end| body + end + close.len());
                    out.token("str", &rest[..len]);
                    len
                } else {
                    let len = ident(src, at, false);
                    out.plain(&rest[..len]);
                    len
                }
            }
            c if c.is_ascii_digit() => {
                let len = number(src, at);
                out.token("num", &rest[..len]);
                len
            }
            c if is_ident_start(c) || c == '$' => {
                let len = ident(src, at, false).max(c.len_utf8());
                let word = &rest[..len];
                let after = &rest[len..];
                if keywords.contains(&word) {
                    out.token("kw", word);
                } else if LITERALS.contains(&word) || matches!(word, "undefined" | "Self") {
                    out.token("lit", word);
                } else if word.starts_with(char::is_uppercase) {
                    out.token("type", word);
                } else if after.starts_with('(') || (rust && after.starts_with('!')) {
                    out.token("fn", word);
                } else {
                    out.plain(word);
                }
                len
            }
            _ => {
                out.plain(&rest[..c.len_utf8()]);
                c.len_utf8()
            }
        };
        at += len;
    }
    out.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wodget_classes_code_markup_and_style() {
        let html = highlight(
            "ifc",
            "app \"Hi\" {\n  style {\n    .hello { color: #173048; margin: 48px auto; }\n  }\n  actor greeter {\n    state count: number = 0;\n    view {\n      <button class=\"b\" on:click={add(1)}>Add one</button>\n      {#if count == 0}<p>None</p>{/if}\n    }\n  }\n}",
        );
        for expected in [
            "<span class=\"tok-kw\">app</span>",
            "<span class=\"tok-str\">\"Hi\"</span>",
            "<span class=\"tok-selector\">.hello</span>",
            "<span class=\"tok-prop\">color</span>",
            "<span class=\"tok-num\">#173048</span>",
            "<span class=\"tok-num\">48px</span>",
            "<span class=\"tok-kw\">state</span>",
            "<span class=\"tok-type\">number</span>",
            "<span class=\"tok-tag\">button</span>",
            "<span class=\"tok-attr\">on:click</span>",
            "<span class=\"tok-fn\">add</span>",
            "<span class=\"tok-kw\">#if</span>",
            "<span class=\"tok-kw\">/if</span>",
            "&gt;Add one&lt;",
        ] {
            assert!(html.contains(expected), "missing {expected} in {html}");
        }
        // Element text is not coloured as code.
        assert!(!html.contains("tok-type\">Add"));
    }

    #[test]
    fn wodget_contextual_keywords() {
        let html = highlight(
            "wodget",
            "capability list query(text) -> list<Note>;\nderive n: number = length(query);\naction a() { increase(event); }",
        );
        assert!(html.contains("<span class=\"tok-kw\">query</span>("));
        assert!(html.contains("<span class=\"tok-fn\">length</span>(query)"));
        assert!(html.contains("<span class=\"tok-fn\">increase</span>(event)"));
        assert!(html.contains("<span class=\"tok-type\">Note</span>"));
    }

    #[test]
    fn spans_never_cross_lines_and_input_is_escaped() {
        let html = highlight("rust", "/* a\nb */ let s = \"<x>\";");
        assert!(html.starts_with(
            "<span class=\"tok-comment\">/* a</span>\n<span class=\"tok-comment\">b */</span>"
        ));
        assert!(html.contains("&lt;x&gt;"));
        for line in html.split('\n') {
            assert_eq!(
                line.matches("<span").count(),
                line.matches("</span>").count()
            );
        }
    }

    #[test]
    fn json_keys_values_and_literals() {
        let html = highlight("json", "{\"a\": [1, true, \"b\"]}");
        assert!(html.contains("<span class=\"tok-attr\">\"a\"</span>"));
        assert!(html.contains("<span class=\"tok-num\">1</span>"));
        assert!(html.contains("<span class=\"tok-lit\">true</span>"));
        assert!(html.contains("<span class=\"tok-str\">\"b\"</span>"));
    }

    #[test]
    fn unknown_languages_are_only_escaped() {
        assert_eq!(highlight("text", "a <b> & c"), "a &lt;b&gt; &amp; c");
        assert_eq!(class_for("ifc"), "language-wodget");
    }
}

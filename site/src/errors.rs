//! The diagnostic-code reference, listed from the compiler's own source.
//!
//! The compiler raises diagnostics through many local helpers, so there is no
//! single table of codes. [`scan`] reads `src/` and records a code wherever
//! one is written at a recognizable call site:
//!
//! - a code literal followed by a message literal, as in
//!   `error("CAP_DENIED", "unknown operation", span)` or
//!   `Diagnostic::new("STYLE", format!("... {name}"), 0, 0)`;
//! - `Diagnostic::new("CODE", ...)` with any message;
//! - the flow-contract vocabulary's `=> "FLOW_CONTRACT_..."` table.
//!
//! Test modules are skipped. The listed messages are the texts written beside
//! the code; a running compiler fills in the `{...}` holes. A code built at
//! run time from other text is not listed. The reference says so.

use std::collections::{BTreeMap, BTreeSet};

/// One diagnostic code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub code: String,
    /// Message texts written beside the code, with `{...}` holes shown as `…`.
    pub messages: BTreeSet<String>,
    /// Repository paths of the source files that report it.
    pub files: BTreeSet<String>,
}

impl Code {
    /// What part of the compiler reports the code, from where it is written.
    pub fn area(&self) -> &'static str {
        let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        for file in &self.files {
            *counts.entry(area_of(file)).or_default() += 1;
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
            .map_or("Other checks", |(area, _)| area)
    }
}

/// Areas in the order the reference lists them.
pub const AREAS: [&str; 9] = [
    "Language and types",
    "Modules and imports",
    "Policy and authority",
    "Views and browser services",
    "Styles",
    "Flow contracts",
    "Providers",
    "Assets, values and documents",
    "Other checks",
];

fn area_of(file: &str) -> &'static str {
    let rest = file.strip_prefix("src/").unwrap_or(file);
    if rest.starts_with("flow_contract/") {
        "Flow contracts"
    } else if rest.starts_with("backends/web/styles") || rest.starts_with("style") {
        "Styles"
    } else if rest.starts_with("language/modules") || rest.starts_with("modules") {
        "Modules and imports"
    } else if rest.starts_with("boundary/")
        || rest.starts_with("language/policy")
        || rest.starts_with("language/schema")
    {
        "Policy and authority"
    } else if rest.starts_with("language/") {
        "Language and types"
    } else if rest.starts_with("backends/") || rest.starts_with("interaction/") {
        "Views and browser services"
    } else if rest.starts_with("providers/") {
        "Providers"
    } else if rest.starts_with("assets/")
        || rest.starts_with("values/")
        || rest.starts_with("forms/")
        || rest.starts_with("resources/")
    {
        "Assets, values and documents"
    } else {
        "Other checks"
    }
}

/// Every code in `sources`, which maps repository paths of Rust files below
/// `src/` to their text. Sorted by code.
pub fn scan<'a>(sources: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Code> {
    let mut codes: BTreeMap<String, Code> = BTreeMap::new();
    for (path, text) in sources {
        let tokens = tokens(without_tests(text));
        let mut record = |code: &str, message: Option<&str>| {
            let entry = codes.entry(code.to_owned()).or_insert_with(|| Code {
                code: code.to_owned(),
                messages: BTreeSet::new(),
                files: BTreeSet::new(),
            });
            entry.files.insert(path.to_owned());
            if let Some(message) = message.map(readable).filter(|m| !m.trim().is_empty()) {
                entry.messages.insert(message);
            }
        };
        for (i, token) in tokens.iter().enumerate() {
            let at = |offset: usize| tokens.get(i + offset);
            match token {
                // `( "CODE" , [&] [format ! (] "message"`
                Token::Punct('(') => {
                    let Some(Token::Str(code)) = at(1) else {
                        continue;
                    };
                    if !is_code(code) || at(2) != Some(&Token::Punct(',')) {
                        continue;
                    }
                    let mut next = 3;
                    if at(next) == Some(&Token::Punct('&')) {
                        next += 1;
                    }
                    if at(next) == Some(&Token::Ident("format".into()))
                        && at(next + 1) == Some(&Token::Punct('!'))
                        && at(next + 2) == Some(&Token::Punct('('))
                    {
                        next += 3;
                    }
                    if let Some(Token::Str(message)) = at(next) {
                        record(code, Some(message));
                    } else if i >= 4 && is_diagnostic_new(&tokens[i - 4..i]) {
                        record(code, None);
                    }
                }
                // `=> "FLOW_CONTRACT_..."` in the vocabulary table.
                Token::Punct('>')
                    if i > 0
                        && tokens[i - 1] == Token::Punct('=')
                        && path.ends_with("vocabulary.rs") =>
                {
                    if let Some(Token::Str(code)) = at(1)
                        && code.starts_with("FLOW_CONTRACT_")
                        && is_code(code)
                    {
                        record(code, None);
                    }
                }
                _ => {}
            }
        }
    }
    codes.into_values().collect()
}

fn is_diagnostic_new(tokens: &[Token]) -> bool {
    matches!(tokens, [Token::Ident(a), Token::Punct(':'), Token::Punct(':'), Token::Ident(b)] if a == "Diagnostic" && b == "new")
}

/// A diagnostic code: capitals, digits and single underscores, at least three
/// characters, starting with a letter.
pub fn is_code(text: &str) -> bool {
    text.len() >= 3
        && text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_uppercase())
        && !text.ends_with('_')
        && !text.contains("__")
        && text
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(
            text,
            "CARGO_MANIFEST_DIR" | "GET" | "POST" | "PUT" | "DELETE" | "PATCH"
        )
}

/// The text before the file's first top-level `#[cfg(test)]`.
fn without_tests(text: &str) -> &str {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("#[cfg(test)]") {
            return &text[..offset];
        }
        offset += line.len();
    }
    text
}

/// A message as a reader sees it: escapes resolved and format holes shown as
/// an ellipsis.
fn readable(message: &str) -> String {
    let mut out = String::new();
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                for inner in chars.by_ref() {
                    if inner == '}' {
                        break;
                    }
                }
                out.push('…');
            }
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// A string literal's value, escapes resolved. Raw strings are skipped:
    /// the compiler keeps emitted JavaScript in them.
    Str(String),
    Ident(String),
    Punct(char),
}

/// Just enough of Rust's lexical grammar to find literals and the tokens
/// around them: comments, raw strings, char literals and lifetimes are
/// skipped.
fn tokens(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if (c == 'r' || (c == 'b' && next == Some('r')))
            && raw_start(&chars, if c == 'b' { i + 1 } else { i }).is_some()
        {
            let start = if c == 'b' { i + 1 } else { i };
            let hashes = raw_start(&chars, start).unwrap_or(0);
            i = start + 2 + hashes;
            while i < chars.len() {
                if chars[i] == '"' && (0..hashes).all(|k| chars.get(i + 1 + k) == Some(&'#')) {
                    i += 1 + hashes;
                    break;
                }
                i += 1;
            }
        } else if c == '"' || (c == 'b' && next == Some('"')) {
            i += if c == 'b' { 2 } else { 1 };
            let mut value = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                    match chars.get(i) {
                        Some('n') => value.push('\n'),
                        Some('t') => value.push('\t'),
                        Some('\n') => {
                            // A line continuation skips the following indentation.
                            while chars.get(i + 1).is_some_and(|c| c.is_whitespace()) {
                                i += 1;
                            }
                        }
                        Some(other) => value.push(*other),
                        None => {}
                    }
                } else {
                    value.push(chars[i]);
                }
                i += 1;
            }
            i += 1;
            out.push(Token::Str(value));
        } else if c == '\'' {
            // A char literal is `'x'` or an escape; anything else is a
            // lifetime or label, whose quote is skipped.
            if next == Some('\\') {
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if chars.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Token::Ident(chars[start..i].iter().collect()));
        } else {
            if !c.is_whitespace() {
                out.push(Token::Punct(c));
            }
            i += 1;
        }
    }
    out
}

/// At `r` starting a raw string (`r"`, `r#"`, ...): the number of `#`s.
fn raw_start(chars: &[char], at: usize) -> Option<usize> {
    if chars.get(at) != Some(&'r') {
        return None;
    }
    let mut hashes = 0;
    while chars.get(at + 1 + hashes) == Some(&'#') {
        hashes += 1;
    }
    (chars.get(at + 1 + hashes) == Some(&'"')).then_some(hashes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(text: &str) -> Vec<Code> {
        scan([("src/language/check.rs", text)])
    }

    #[test]
    fn codes_are_found_at_call_sites_with_their_messages() {
        let found = codes(
            r##"
fn a() { return Err(error("CAP_DENIED", "unknown operation", span)); }
fn b() { Diagnostic::new(
    "STYLE_VALUE",
    format!("unsupported {} for {name}", value),
    0, 0) }
fn c() { Diagnostic::new("MODULE_IO", message, 1, 1) }
fn d() { let js = r#"fail('NOT_A_CODE', "x")"#; let s = ("lowercase", "x"); }
// error("COMMENTED", "x")
fn e<'a>(x: &'a str) -> char { let _ = ("NO_MESSAGE", value); 'x' }
#[cfg(test)]
mod tests { fn t() { error("TEST_ONLY", "x"); } }
"##,
        );
        let names: Vec<&str> = found.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(names, ["CAP_DENIED", "MODULE_IO", "STYLE_VALUE"]);
        assert!(found[0].messages.contains("unknown operation"));
        assert!(found[2].messages.contains("unsupported … for …"));
        assert!(found[1].messages.is_empty());
        assert_eq!(found[0].area(), "Language and types");
    }

    #[test]
    fn the_flow_contract_table_is_read() {
        let found = scan([(
            "src/flow_contract/vocabulary.rs",
            "match code { Invalid => \"FLOW_CONTRACT_INVALID\", Other => \"NOT_FLOW\" }",
        )]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, "FLOW_CONTRACT_INVALID");
        assert_eq!(found[0].area(), "Flow contracts");
    }

    #[test]
    fn the_compiler_source_lists_the_codes_the_guide_names() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../");
        let repo = crate::repo::Repo::new(std::path::Path::new(root));
        let files: Vec<(String, String)> = repo
            .files_below("src")
            .into_iter()
            .filter(|path| path.ends_with(".rs"))
            .map(|path| {
                let text = repo.read_text(&path).unwrap();
                (path, text)
            })
            .collect();
        let found = scan(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
        let names: BTreeSet<&str> = found.iter().map(|c| c.code.as_str()).collect();
        for code in [
            "CAP_DENIED",
            "TYPE",
            "STYLE_VALUE",
            "UIX_STYLE_HOST_SELECTOR",
            "FLOW_CONTRACT_VIOLATION",
            "FLOW_CONTRACT_INVALID",
            "POLICY_VERSION",
        ] {
            assert!(names.contains(code), "{code} is not listed");
        }
        assert!(found.len() > 100, "only {} codes", found.len());
    }
}

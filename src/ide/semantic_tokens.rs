//! Deterministic semantic token classification and LSP delta encoding (spec Section 3.1).

use crate::{
    ide::{
        cache::AnalysisCache,
        snapshot::WorkspaceSnapshot,
        symbols::{WorkspaceIndex, build_workspace_index},
        types::{IdeSpan, is_keyword, normalize_workspace_path},
    },
    language::source::{ByteRange, SourceFile},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Semantic token legend indices (stable ordering for LSP `SemanticTokensLegend`).
pub const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "actor",
    "store",
    "capability",
    "layoutSlot",
    "component",
    "type",
    "action",
    "viewTag",
    "keyword",
    "property",
    "parameter",
    "string",
    "number",
    "comment",
    "variable",
    "function",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SemanticTokenType {
    Actor = 0,
    Store = 1,
    Capability = 2,
    LayoutSlot = 3,
    Component = 4,
    Type = 5,
    Action = 6,
    ViewTag = 7,
    Keyword = 8,
    Property = 9,
    Parameter = 10,
    String = 11,
    Number = 12,
    Comment = 13,
    Variable = 14,
    Function = 15,
}

impl SemanticTokenType {
    pub const fn legend_index(self) -> u32 {
        self as u32
    }
}

/// One deterministic semantic token span.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticToken {
    pub span: IdeSpan,
    pub token_type: SemanticTokenType,
    pub text: String,
}

/// Computes deterministic, non-overlapping, position-sorted semantic tokens for `file`.
pub fn semantic_tokens(
    snapshot: &WorkspaceSnapshot,
    cache: &mut AnalysisCache,
    file: &str,
) -> Vec<SemanticToken> {
    let Ok(norm_file) = normalize_workspace_path(file) else {
        return Vec::new();
    };
    let Some(text) = snapshot.effective_file(&norm_file) else {
        return Vec::new();
    };
    let sf = SourceFile::new(norm_file.clone(), text);
    let index = build_workspace_index(snapshot, cache);
    let kind_lookup = build_kind_lookup(&index);

    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comment `// ...`
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            push_token(&sf, start, i, SemanticTokenType::Comment, &mut tokens);
            continue;
        }
        // String literal `"..."`
        if b == b'"' {
            let start = i;
            i += 1;
            let mut escaped = false;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'"' && !escaped {
                    break;
                }
                escaped = c == b'\\' && !escaped;
            }
            push_token(&sf, start, i, SemanticTokenType::String, &mut tokens);
            continue;
        }
        // Opening or closing view tag `<tag` or `</tag`
        if b == b'<' {
            let mut j = i + 1;
            if j < bytes.len() && bytes[j] == b'/' {
                j += 1;
            }
            let tag_start = j;
            if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
                {
                    j += 1;
                }
                let tag_name = &text[tag_start..j];
                let ttype = if tag_name == "actor-slot" {
                    SemanticTokenType::LayoutSlot
                } else if tag_name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
                    || matches!(
                        kind_lookup.get(tag_name),
                        Some(SemanticTokenType::Component)
                    )
                {
                    SemanticTokenType::Component
                } else {
                    SemanticTokenType::ViewTag
                };
                push_token(&sf, tag_start, j, ttype, &mut tokens);
                i = j;
                continue;
            }
            i += 1;
            continue;
        }
        // Number literal
        if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            push_token(&sf, start, i, SemanticTokenType::Number, &mut tokens);
            continue;
        }
        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            let ttype = classify_identifier(word, text, start, &kind_lookup);
            if let Some(tt) = ttype {
                push_token(&sf, start, i, tt, &mut tokens);
            }
            continue;
        }
        i += 1;
    }

    tokens.sort_by_key(|t| (t.span.start_byte, t.span.end_byte));
    tokens
}

/// Encodes [`SemanticToken`]s into the standard LSP 5-integer relative delta array:
/// `[deltaLine, deltaStartChar, length, tokenType, tokenModifiersBitset, ...]`.
pub fn encode_lsp_delta(tokens: &[SemanticToken]) -> Vec<u32> {
    let mut data = Vec::with_capacity(tokens.len() * 5);
    let mut prev_line = 0usize;
    let mut prev_char = 0usize;
    for tok in tokens {
        // LSP semantic tokens must be single-line; skip multiline spans cleanly.
        if tok.span.utf16_start.line != tok.span.utf16_end.line {
            continue;
        }
        let line = tok.span.utf16_start.line;
        let ch = tok.span.utf16_start.character;
        let len = tok.span.utf16_end.character.saturating_sub(ch);
        if len == 0 {
            continue;
        }
        let delta_line = line.saturating_sub(prev_line);
        let delta_start = if delta_line == 0 {
            ch.saturating_sub(prev_char)
        } else {
            ch
        };
        data.push(delta_line as u32);
        data.push(delta_start as u32);
        data.push(len as u32);
        data.push(tok.token_type.legend_index());
        data.push(0);
        prev_line = line;
        prev_char = ch;
    }
    data
}

fn build_kind_lookup(index: &WorkspaceIndex) -> BTreeMap<String, SemanticTokenType> {
    let mut map = BTreeMap::new();
    for slot in &index.layout_slots {
        map.insert(slot.name.clone(), SemanticTokenType::LayoutSlot);
    }
    for sym in &index.symbols {
        let tt = match sym.kind.as_str() {
            "actor" => SemanticTokenType::Actor,
            "store" => SemanticTokenType::Store,
            "capability" | "operation" => SemanticTokenType::Capability,
            "component" => SemanticTokenType::Component,
            "record" | "union" | "variant" => SemanticTokenType::Type,
            "action" => SemanticTokenType::Action,
            "function" => SemanticTokenType::Function,
            "field" | "prop" => SemanticTokenType::Property,
            "state" | "derived" | "resource" => SemanticTokenType::Variable,
            _ => continue,
        };
        map.entry(sym.name.clone()).or_insert(tt);
    }
    map
}

fn classify_identifier(
    word: &str,
    full_text: &str,
    start: usize,
    lookup: &BTreeMap<String, SemanticTokenType>,
) -> Option<SemanticTokenType> {
    if is_keyword(word) {
        return Some(
            if matches!(
                word,
                "text" | "number" | "bool" | "list" | "option" | "patch" | "outcome" | "form"
            ) {
                SemanticTokenType::Type
            } else {
                SemanticTokenType::Keyword
            },
        );
    }
    if let Some(&tt) = lookup.get(word) {
        return Some(tt);
    }
    // Check if followed by `:` inside parameter list `(foo: text)`.
    let after = full_text[start + word.len()..].trim_start();
    if after.starts_with(':') {
        let before = &full_text[..start];
        if before
            .rfind('(')
            .is_some_and(|p| before[p..].find(')').is_none())
        {
            return Some(SemanticTokenType::Parameter);
        }
        return Some(SemanticTokenType::Property);
    }
    if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return Some(SemanticTokenType::Type);
    }
    None
}

fn push_token(
    sf: &SourceFile,
    start: usize,
    end: usize,
    token_type: SemanticTokenType,
    out: &mut Vec<SemanticToken>,
) {
    if start >= end || end > sf.text().len() {
        return;
    }
    let span = IdeSpan::from_byte_range(sf, ByteRange { start, end });
    out.push(SemanticToken {
        span,
        token_type,
        text: sf.text()[start..end].to_owned(),
    });
}

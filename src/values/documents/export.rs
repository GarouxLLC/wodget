//! Deterministic bounded export. Markdown is readable when its semantics survive
//! reimport. Documents outside the Markdown subset cannot enter the public type.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn export(
    document: &Document,
    format: Format,
    options: ParseOptions,
    policy: &impl LinkAdmission,
) -> Result<String, Error> {
    // Immutable private-constructor values already passed structural/subset
    // admission. Recheck destination links in render, without a Markdown reparse.
    render(&document.wire, format, options, policy)
}

pub(super) fn render(
    document: &WireDocument,
    format: Format,
    options: ParseOptions,
    policy: &impl LinkAdmission,
) -> Result<String, Error> {
    let wire = document.normalized();
    check_links(wire, policy)?;
    let nodes: BTreeMap<_, _> = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), &n["content"]))
        .collect();
    let root = wire["root"].as_str().unwrap();
    Writer {
        nodes: &nodes,
        format,
        options,
        policy,
        table: false,
    }
    .render(root)
}

fn check_links(wire: &Value, policy: &impl LinkAdmission) -> Result<(), Error> {
    for node in wire["nodes"].as_array().unwrap() {
        if node["content"]["tag"] != "text" {
            continue;
        }
        for mark in node["content"]["value"]["marks"].as_array().unwrap() {
            if mark["tag"] != "link" {
                continue;
            }
            let target = &mark["value"];
            let value = &target["value"];
            if target["tag"] == "External" {
                if !policy.allows_external(value["href"].as_str().unwrap()) {
                    return Err(Error::LinkRejected);
                }
            } else {
                let name = value["name"].as_str().unwrap();
                let parameters: BTreeMap<String, String> = value["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        (
                            p["name"].as_str().unwrap().into(),
                            p["value"].as_str().unwrap().into(),
                        )
                    })
                    .collect();
                if !policy.allows_route(name, &parameters) {
                    return Err(Error::LinkRejected);
                }
                let href = policy
                    .route_href(name, &parameters)
                    .ok_or(Error::InvalidInput)?;
                if href.is_empty()
                    || href.len() > crate::limits::document_link_bytes()
                    || policy.route_target(&href) != Some((name.into(), parameters))
                {
                    return Err(Error::InvalidInput);
                }
            }
        }
    }
    Ok(())
}

/// Structural equality for import/export tests; IDs are intentionally excluded
/// because Markdown round trips preserve semantics, not source node identity.
pub fn semantic(document: &Document) -> Result<Value, Error> {
    semantic_wire(&document.wire)
}

pub(super) fn semantic_wire(document: &WireDocument) -> Result<Value, Error> {
    let wire = document.normalized();
    let nodes: BTreeMap<_, _> = wire["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), &n["content"]))
        .collect();
    fn tree(id: &str, nodes: &BTreeMap<&str, &Value>) -> Value {
        let n = nodes[id];
        let mut p = n["value"].clone();
        if let Some(children) = p.get("children").and_then(Value::as_array) {
            let children: Vec<_> = children
                .iter()
                .map(|c| tree(c.as_str().unwrap(), nodes))
                .collect();
            p["children"] = json!(children);
        }
        json!({"tag":n["tag"],"value":p})
    }
    Ok(tree(wire["root"].as_str().unwrap(), &nodes))
}

#[derive(Clone, Copy)]
struct Writer<'a> {
    nodes: &'a BTreeMap<&'a str, &'a Value>,
    format: Format,
    options: ParseOptions,
    policy: &'a dyn LinkAdmission,
    table: bool,
}
fn bounded(value: String) -> Result<String, Error> {
    if value.len() > crate::limits::document_source_bytes() {
        Err(Error::LimitExceeded)
    } else {
        Ok(value)
    }
}
fn escaped(value: &str) -> String {
    let mut out = String::new();
    for (at, c) in value.char_indices() {
        if matches!(c, '\n' | '\r')
            || (c.is_whitespace() && (at == 0 || at + c.len_utf8() == value.len()))
        {
            out.push_str(&format!("&#{};", c as u32));
        } else if c.is_ascii_punctuation() {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

fn code_span(value: &str, table: bool) -> String {
    let escaped;
    let value = if table {
        escaped = value.replace('\\', "\\\\").replace('|', "\\|");
        &escaped
    } else {
        value
    };
    let sizes: std::collections::BTreeSet<_> = value.split(|c| c != '`').map(str::len).collect();
    let size = (1..).find(|n| !sizes.contains(n)).unwrap();
    let fence = "`".repeat(size);
    let pad = value.starts_with('`')
        || value.ends_with(['`', '\\'])
        || (value.starts_with(' ') && value.ends_with(' ') && value.chars().any(|c| c != ' '));
    if pad {
        format!("{fence} {value} {fence}")
    } else {
        format!("{fence}{value}{fence}")
    }
}
impl Writer<'_> {
    fn inline_text(&self, nodes: &[&Value], level: usize) -> Result<String, Error> {
        const ORDER: [&str; 5] = ["link", "strike", "strong", "emphasis", "code"];
        if level == ORDER.len() {
            return bounded(
                nodes
                    .iter()
                    .map(|n| escaped(n["text"].as_str().unwrap()))
                    .collect(),
            );
        }
        let tag = ORDER[level];
        let mark = |n: &Value| {
            n["marks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["tag"] == tag)
                .cloned()
        };
        let mut out = String::new();
        let mut at = 0;
        while at < nodes.len() {
            let current = mark(nodes[at]);
            let mut end = at + 1;
            while end < nodes.len() && mark(nodes[end]) == current {
                end += 1;
            }
            let body = if tag == "code" && current.is_some() {
                nodes[at..end]
                    .iter()
                    .map(|n| n["text"].as_str().unwrap())
                    .collect()
            } else {
                self.inline_text(&nodes[at..end], level + 1)?
            };
            let value = if let Some(mark) = current {
                match tag {
                    "link" => {
                        let target = &mark["value"];
                        let href = if target["tag"] == "External" {
                            target["value"]["href"].as_str().unwrap().to_owned()
                        } else {
                            let p = &target["value"];
                            let params = p["parameters"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|p| {
                                    (
                                        p["name"].as_str().unwrap().to_owned(),
                                        p["value"].as_str().unwrap().to_owned(),
                                    )
                                })
                                .collect();
                            self.policy
                                .route_href(p["name"].as_str().unwrap(), &params)
                                .ok_or(Error::InvalidInput)?
                        };
                        if href.is_empty() || href.len() > crate::limits::document_link_bytes() {
                            return Err(Error::InvalidInput);
                        }
                        format!("[{body}]({})", escaped(&href))
                    }
                    "code" => code_span(&body, self.table),
                    _ => {
                        let delimiter = match tag {
                            "strike" => "~~",
                            "strong" => "**",
                            _ => "_",
                        };
                        format!("{delimiter}{body}{delimiter}")
                    }
                }
            } else {
                body
            };
            out.push_str(&value);
            if out.len() > crate::limits::document_source_bytes() {
                return Err(Error::LimitExceeded);
            }
            at = end;
        }
        Ok(out)
    }
    fn joined(&self, p: &Value, separator: &str) -> Result<String, Error> {
        if separator.is_empty() && self.format == Format::Markdown {
            let mut out = String::new();
            let mut run = vec![];
            for id in p["children"].as_array().unwrap() {
                let id = id.as_str().unwrap();
                let n = self.nodes[id];
                if n["tag"] == "text" {
                    run.push(&n["value"]);
                } else {
                    out.push_str(&self.inline_text(&run, 0)?);
                    run.clear();
                    out.push_str(&self.render(id)?);
                }
                if out.len() > crate::limits::document_source_bytes() {
                    return Err(Error::LimitExceeded);
                }
            }
            out.push_str(&self.inline_text(&run, 0)?);
            return bounded(out);
        }
        let mut out = String::new();
        for (i, id) in p["children"].as_array().unwrap().iter().enumerate() {
            let next = self.render(id.as_str().unwrap())?;
            if out.len() + next.len() + if i > 0 { separator.len() } else { 0 }
                > crate::limits::document_source_bytes()
            {
                return Err(Error::LimitExceeded);
            }
            if i > 0 {
                out.push_str(separator);
            }
            out.push_str(&next);
        }
        Ok(out)
    }
    fn render(&self, id: &str) -> Result<String, Error> {
        let node = self.nodes[id];
        let p = &node["value"];
        let plain = self.format == Format::Plain;
        let text = |key| p[key].as_str().unwrap();
        let value = match node["tag"].as_str().unwrap() {
            "document" | "list_item" | "task_item" => self.joined(p, "\n\n")?,
            "paragraph" => self.joined(p, "")?,
            "heading" => {
                let body = self.joined(p, "")?;
                if plain {
                    body
                } else {
                    format!(
                        "{} {body}",
                        "#".repeat(p["level"].as_u64().unwrap() as usize)
                    )
                }
            }
            "blockquote" => {
                let body = self.joined(p, "\n\n")?;
                if plain {
                    body
                } else {
                    body.split('\n')
                        .map(|line| format!("> {line}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            "bullet_list" | "ordered_list" | "task_list" => {
                let mut out = String::new();
                for (i, c) in p["children"].as_array().unwrap().iter().enumerate() {
                    let id = c.as_str().unwrap();
                    let item = self.render(id)?;
                    let prefix = match node["tag"].as_str().unwrap() {
                        "ordered_list" => format!("{}. ", p["start"].as_u64().unwrap()),
                        "task_list" => format!(
                            "- [{}] ",
                            if self.nodes[id]["value"]["checked"] == true {
                                "x"
                            } else {
                                " "
                            }
                        ),
                        _ => "- ".into(),
                    };
                    for (line_index, line) in item.split('\n').enumerate() {
                        if i > 0 || line_index > 0 {
                            out.push('\n');
                        }
                        out.push_str(if line_index == 0 { &prefix } else { "  " });
                        out.push_str(line);
                        if out.len() > crate::limits::document_source_bytes() {
                            return Err(Error::LimitExceeded);
                        }
                    }
                }
                out
            }
            "code_block" => {
                if plain {
                    text("text").into()
                } else {
                    let (size, character) = ['`', '~']
                        .into_iter()
                        .map(|character| {
                            let size = text("text")
                                .split(|c| c != character)
                                .map(str::len)
                                .max()
                                .unwrap_or(0)
                                .saturating_add(1)
                                .max(3);
                            (size, character)
                        })
                        .min()
                        .unwrap();
                    let fence = character.to_string().repeat(size);
                    let lang = p["language"].as_str().unwrap_or("");
                    let separator = if lang.is_empty() { "" } else { " " };
                    format!("{fence}{separator}{lang}\n{}\n{fence}", text("text"))
                }
            }
            "horizontal_rule" => "---".into(),
            "hard_break" => {
                if plain {
                    "\n".into()
                } else {
                    "\\\n".into()
                }
            }
            "text" => {
                if plain {
                    text("text").into()
                } else {
                    let marks = p["marks"].as_array().unwrap();
                    let code = marks.iter().any(|m| m["tag"] == "code");
                    let mut value = if code {
                        code_span(text("text"), self.table)
                    } else {
                        escaped(text("text"))
                    };
                    for (tag, delimiter) in [("emphasis", "_"), ("strong", "**"), ("strike", "~~")]
                    {
                        if marks.iter().any(|m| m["tag"] == tag) {
                            value = format!("{delimiter}{value}{delimiter}");
                        }
                    }
                    if let Some(link) = marks.iter().find(|m| m["tag"] == "link") {
                        if link["value"]["tag"] != "External" {
                            return Err(Error::InvalidInput);
                        }
                        value = format!(
                            "[{value}]({})",
                            escaped(link["value"]["value"]["href"].as_str().unwrap())
                        );
                    }
                    value
                }
            }
            "image" => {
                if plain {
                    format!(
                        "{}{}",
                        text("alt"),
                        p["caption"]
                            .as_str()
                            .map(|s| format!(" ({s})"))
                            .unwrap_or_default()
                    )
                } else {
                    if !p["caption"].is_null() {
                        return Err(Error::InvalidInput);
                    }
                    format!(
                        "![{}]({})",
                        escaped(text("alt")),
                        escaped(text("resource_key"))
                    )
                }
            }
            "reference" => {
                if plain {
                    text("label").into()
                } else if self.options.references {
                    let escape = |s: &str| {
                        let value = escaped(s);
                        if self.table {
                            value.replace("\\|", "&#124;")
                        } else {
                            value
                        }
                    };
                    format!(
                        "[[ref:{}{}{}]]",
                        escape(text("reference_key")),
                        if self.table { "\\|" } else { "|" },
                        escape(text("label"))
                    )
                } else {
                    return Err(Error::InvalidInput);
                }
            }
            "table" => {
                if plain {
                    self.joined(p, "\n")?
                } else {
                    let rows = p["children"].as_array().unwrap();
                    let mut out = String::new();
                    for (i, r) in rows.iter().enumerate() {
                        let row = self.nodes[r.as_str().unwrap()];
                        let cells = row["value"]["children"].as_array().unwrap();
                        if cells.iter().any(|c| {
                            self.nodes[c.as_str().unwrap()]["value"]["header"] != json!(i == 0)
                        }) {
                            return Err(Error::InvalidInput);
                        }
                        if i > 0 {
                            out.push('\n');
                        }
                        out.push_str(&self.render(r.as_str().unwrap())?);
                        if i == 0 {
                            out.push_str("\n| ");
                            out.push_str(&vec!["---"; cells.len()].join(" | "));
                            out.push_str(" |");
                        }
                        if out.len() > crate::limits::document_source_bytes() {
                            return Err(Error::LimitExceeded);
                        }
                    }
                    out
                }
            }
            "table_row" => {
                if plain {
                    self.joined(p, "\t")?
                } else {
                    format!("| {} |", self.joined(p, " | ")?)
                }
            }
            "table_cell" => {
                if !plain && p["children"].as_array().unwrap().len() != 1 {
                    return Err(Error::InvalidInput);
                }
                Writer {
                    table: !plain,
                    ..*self
                }
                .joined(p, "\n\n")?
            }
            _ => return Err(Error::InvalidInput),
        };
        bounded(value)
    }
}

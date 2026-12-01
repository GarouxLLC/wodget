//! Synthetic local document responses for the UIX component showcase and tests.
use crate::values::documents::{self, Format, NoLinks, ParseOptions};
use serde_json::{Value, json};

pub(super) fn review_version(body: &[u8]) -> Result<Value, u16> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        version: u8,
    }
    let request: Request = serde_json::from_slice(body).map_err(|_| 400u16)?;
    let source = match request.version {
        1 => "# Release plan\n\nDefine the requirements.\n\n## Delivery\n\nRelease immediately.",
        2 => {
            "# Release plan\n\nDefine the requirements.\n\n## Delivery\n\nRun the validation checklist before release.\n\nKeep an audit record of the decision."
        }
        _ => return Err(404),
    };
    let document = documents::parse(source, Format::Markdown, ParseOptions::default(), &NoLinks)
        .map_err(|_| 500u16)?
        .document;
    let wire: Value = serde_json::from_str(document.canonical()).map_err(|_| 500u16)?;
    Ok(json!({"version":request.version,"document":wire}))
}

pub(super) fn call(body: &[u8]) -> Result<Value, u16> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        large: bool,
    }
    let request: Request = serde_json::from_slice(body).map_err(|_| 400u16)?;
    let source = if request.large {
        format!(
            "{}\n\n{}\n{}",
            "x".repeat(20_000),
            "- item\n".repeat(1500),
            "paragraph\n\n".repeat(248)
        )
    } else {
        "# Project notes\n\nA **formatted** synthetic document.\n\n- First item\n- Second item"
            .into()
    };
    let document = documents::parse(&source, Format::Markdown, ParseOptions::default(), &NoLinks)
        .map_err(|_| 500u16)?
        .document;
    let mut wire: Value = serde_json::from_str(document.canonical()).map_err(|_| 500u16)?;
    if request.large {
        let ids: std::collections::BTreeMap<_, _> = wire["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, n)| {
                (
                    n["id"].as_str().unwrap().to_owned(),
                    format!("{i:06}{}", "\0".repeat(45)),
                )
            })
            .collect();
        wire["root"] = json!(ids[wire["root"].as_str().unwrap()]);
        for node in wire["nodes"].as_array_mut().unwrap() {
            node["id"] = json!(ids[node["id"].as_str().unwrap()]);
            if let Some(children) = node["content"]["value"]
                .get_mut("children")
                .and_then(Value::as_array_mut)
            {
                for child in children {
                    *child = json!(ids[child.as_str().unwrap()]);
                }
            }
        }
    }
    Ok(json!({"document":wire,"source":if request.large {"a".repeat(900*1024)} else {source}}))
}

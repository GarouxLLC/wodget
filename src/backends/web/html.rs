//! HTML document envelope; actor templates are mounted by the browser runtime.
use super::Chrome;
use crate::check::Checked;

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Shared by the Web, WASM and SSR standalone envelopes.
pub fn document_attributes(document: Option<&crate::check::DocumentPolicy>) -> String {
    match document {
        Some(d) => format!(
            include_str!("document-attributes.html"),
            language = escape(d.language()),
            direction = d.direction.as_str()
        )
        .trim_end()
        .to_owned(),
        None => include_str!("default-document-attributes.html")
            .trim_end()
            .to_owned(),
    }
}

pub(super) fn emit_at(
    checked: &Checked<'_>,
    chrome: &Chrome,
    base: &super::ApplicationBase,
) -> String {
    let img_origins = super::host_adapters::tile_map_img_origins(checked);
    let img_src = if img_origins.is_empty() {
        "'self'".to_owned()
    } else {
        let mut s = String::from("'self'");
        for origin in &img_origins {
            s.push(' ');
            s.push_str(origin);
        }
        s
    };
    format!(
        r#"<!doctype html>
<html {document}><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'unsafe-eval'; style-src 'self'; connect-src {connect}; img-src {img_src}; font-src {font_policy}; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>{title}</title>{fonts}<link rel="stylesheet" href="{base}app.css"></head>
<body>{before}
<{root_tag} id="app" class="{layout}"></{root_tag}><p data-session-status hidden role="status"></p>{after}
<script src="{base}ses.js"></script><script src="{base}app.js"></script></body></html>"#,
        document = document_attributes(checked.program.document.as_ref()),
        root_tag = if checked.program.layout_nodes.is_empty() {
            "main"
        } else {
            "div"
        },
        base = base.as_str(),
        connect = if checked
            .deployment
            .operations
            .values()
            .all(|b| b.transport == crate::providers::Transport::Host)
        {
            "'none'"
        } else {
            "'self'"
        },
        img_src = img_src,
        title = escape(&checked.program.title),
        font_policy = if checked
            .assets
            .manifest
            .assets
            .iter()
            .any(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
        {
            "'self'"
        } else {
            "'none'"
        },
        fonts = checked
            .assets
            .manifest
            .assets
            .iter()
            .filter(|asset| asset.kind == crate::assets::bundle::AssetKind::Font)
            .map(|asset| (&asset.path, &asset.mime))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|(path, mime)| format!(
                "<link rel=\"preload\" as=\"font\" href=\"{}{}\" type=\"{}\" crossorigin>",
                base.as_str(),
                path,
                mime
            ))
            .collect::<String>(),
        layout = escape(&checked.program.layout),
        before = chrome.before_app,
        after = chrome.after_app,
    )
}

//! Serialize admitted styles. CSS syntax/value admission belongs to the checker.
use crate::check::Checked;

pub(super) fn emit(checked: &Checked<'_>, chrome_css: &str) -> String {
    emit_with_asset_prefix(checked, chrome_css, "")
}

pub(super) fn emit_with_asset_prefix(
    checked: &Checked<'_>,
    chrome_css: &str,
    prefix: &str,
) -> String {
    emit_with_asset_urls(checked, chrome_css, prefix, None)
}

pub(super) fn emit_inline_assets(
    checked: &Checked<'_>,
    urls: &std::collections::BTreeMap<String, String>,
) -> String {
    emit_with_asset_urls(checked, "", "", Some(urls))
}

fn emit_with_asset_urls(
    checked: &Checked<'_>,
    chrome_css: &str,
    prefix: &str,
    urls: Option<&std::collections::BTreeMap<String, String>>,
) -> String {
    let mut css = String::from(
        "*{box-sizing:border-box}body{margin:0}input,textarea,button{font:inherit}button:focus-visible,input:focus-visible,textarea:focus-visible{outline:3px solid #6d73ff;outline-offset:3px}[data-compartment]{min-width:0}\n",
    );
    css.push_str("[data-drag-source]{touch-action:none;user-select:none}[data-dragging=true]{opacity:.45}[data-drag-over=true]{outline:2px solid #1961ed;outline-offset:-2px}.lab-drag-overlay{position:fixed!important;z-index:2147483647!important;pointer-events:none!important;opacity:.9;box-shadow:0 8px 24px #0003}.lab-drag-layer{display:contents}.lab-drag-insertion{position:fixed;height:3px;background:#1961ed;z-index:2147483647;pointer-events:none}.lab-drag-fallback{background:#fff;color:#222;padding:8px;border:1px solid #888}.lab-drag-status{position:fixed;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}\n");
    for font in &checked.program.fonts {
        let declaration = checked
            .program
            .assets
            .iter()
            .find(|asset| asset.name == font.regular)
            .expect("checked font reference");
        let symbol = crate::assets::source::symbol(&checked.program, declaration);
        let asset = checked
            .assets
            .manifest
            .assets
            .iter()
            .find(|asset| asset.symbol == symbol)
            .expect("checked font payload");
        let url = match urls {
            Some(urls) => urls
                .get(&asset.path)
                .expect("checked font payload URL")
                .clone(),
            None => format!("{prefix}{}", asset.path),
        };
        css.push_str(&format!("@font-face{{font-family:{};src:url(\"{}\");font-weight:{};font-style:{};font-display:{};}}\n",crate::assets::source::font_family(&font.name),url,font.weight,font.style,font.display));
    }
    super::styles::tokens::emit_css(&checked.program.tokens, &mut css);
    emit_program_styles(checked, &mut css);
    css.push_str(chrome_css);
    css
}

/// Emits lowered global, scoped, `@container`, `@media`, `@keyframes`, and
/// `isolated_style` containment rules identically for Classic Web and WASM.
pub(crate) fn emit_program_styles(checked: &Checked<'_>, css: &mut String) {
    let mut styles = checked.program.styles.iter().peekable();
    while let Some(style) = styles.next() {
        if let Some(p) = &style.parameter {
            debug_assert!(
                style.media.is_empty()
                    && style.container.is_empty()
                    && style.keyframes.is_none()
                    && style.scope.is_none(),
                "@parameter must be top-level global before CSS emission"
            );
            css.push_str(&format!(":root{{{}:{}{};}}\n", p.name, p.initial, p.unit));
            continue;
        }
        for condition in &style.media {
            css.push_str("@media ");
            css.push_str(condition);
            css.push('{');
        }
        for condition in &style.container {
            css.push_str("@container ");
            css.push_str(condition);
            css.push('{');
        }
        if let Some(name) = &style.keyframes {
            css.push_str("@keyframes ");
            css.push_str(&super::styles::animations::emitted_name(name));
            css.push('{');
        }
        let selector = if style.keyframes.is_some() {
            style.selector.clone()
        } else {
            super::styles::scoped::rewrite_selector(&style.selector, style.scope.as_ref())
        };
        css.push_str(&selector);
        css.push('{');
        for (key, value) in &style.properties {
            css.push_str(key);
            css.push(':');
            css.push_str(&super::styles::animations::emitted_value(key, value));
            css.push(';');
        }
        css.push_str("}\n");
        if style.keyframes.is_some() {
            while styles.peek().is_some_and(|next| {
                next.keyframes == style.keyframes
                    && next.media == style.media
                    && next.container == style.container
                    && next.span == style.span
            }) {
                let next = styles.next().unwrap();
                css.push_str(&next.selector);
                css.push('{');
                for (key, value) in &next.properties {
                    css.push_str(key);
                    css.push(':');
                    css.push_str(value);
                    css.push(';');
                }
                css.push_str("}\n");
            }
            css.push('}');
        }
        for _ in &style.container {
            css.push('}');
        }
        for _ in &style.media {
            css.push('}');
        }
    }
}

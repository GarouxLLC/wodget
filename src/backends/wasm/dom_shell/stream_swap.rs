//! CSP-safe standalone streaming swapper (`stream-swap.mjs`) and shared
//! pre-hydration edit journal for Wodget HTML streaming.
//!
//! Zero inline scripts, zero `eval`/`Function`, zero `innerHTML`/`outerHTML`.
//! Watches the streaming HTML document for closing `<meta data-wodget-swap-end="<slot_id>">`
//! sentinels (emitted right after `</template>` for both legacy `a{idx}` and
//! named layout surface slots) so partial `<template>` nodes
//! split across TCP chunks are never swapped early, scopes swaps per
//! `data-wodget-prefix` / `data-wodget-dom-prefix` for multi-root isolation,
//! and preserves genuine user edits + focus strictly by Rust-emitted
//! `data-wodget-cid` control identity.

/// Single shared pre-hydration edit journal implementation used by both
/// `stream-swap.mjs` and `dom-shell.mjs` (when `has_hydration` is enabled).
pub(super) const SHARED_PREHYDRATE_JOURNAL_JS: &str = concat!(
    include_str!("assets/stream_swap/shared_prehydrate_journal_js.mjs"),
    include_str!("assets/stream_swap/capture_immediate.mjs"),
    include_str!("assets/stream_swap/apply.mjs"),
    include_str!("assets/stream_swap/supersede_immediate.mjs"),
    include_str!("assets/stream_swap/finish.mjs"),
    include_str!("assets/stream_swap/api.mjs"),
);
pub(super) const STAGED_JOURNAL: &str = concat!(
    include_str!("assets/stream_swap/shared_prehydrate_journal_js.mjs"),
    include_str!("assets/stream_swap/capture_staged.mjs"),
    include_str!("assets/stream_swap/apply.mjs"),
    include_str!("assets/stream_swap/supersede_staged.mjs"),
    include_str!("assets/stream_swap/finish.mjs"),
    include_str!("assets/stream_swap/bind_staged.mjs"),
    include_str!("assets/stream_swap/api.mjs"),
);

const STREAM_SWAP_MJS_BODY: &str = include_str!("assets/stream_swap/stream_swap_mjs_body.mjs");

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` (loaded
/// synchronously in `<head>` before `<body>` so pre-hydration edit capture is
/// guaranteed live before any control becomes interactive), minified by
/// default when the `minify-js` crate feature is active.
pub fn emit_stream_swap_mjs() -> String {
    emit_stream_swap_mjs_with_options(true)
}

/// Emits `stream-swap.mjs`, optionally minified.
pub fn emit_stream_swap_mjs_with_options(minify: bool) -> String {
    #[cfg(feature = "minify-js")]
    if minify {
        static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        return CACHE
            .get_or_init(|| super::minify_js(&emit_stream_swap_mjs_unminified(), false))
            .clone();
    }
    #[cfg(not(feature = "minify-js"))]
    let _ = minify;
    emit_stream_swap_mjs_unminified()
}

/// Emits the readable, unminified `stream-swap.mjs` classic script.
pub fn emit_stream_swap_mjs_unminified() -> String {
    with_journal(SHARED_PREHYDRATE_JOURNAL_JS)
}

pub(crate) fn staged_swap(minify: bool) -> String {
    let src = with_journal(STAGED_JOURNAL);
    #[cfg(feature = "minify-js")]
    if minify {
        return super::minify_js(&src, false);
    }
    let _ = minify;
    src
}

fn with_journal(journal: &str) -> String {
    let mut out =
        String::with_capacity(SHARED_PREHYDRATE_JOURNAL_JS.len() + STREAM_SWAP_MJS_BODY.len() + 36);
    out.push_str(include_str!("assets/stream_swap/open.mjs"));
    out.push_str(journal);
    out.push('\n');
    out.push_str(STREAM_SWAP_MJS_BODY);
    out.push_str(include_str!("assets/stream_swap/close.mjs"));
    out
}

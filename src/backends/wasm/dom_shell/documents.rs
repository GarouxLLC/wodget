//! Policy-bound Tier 2 `document_editor` standalone lazy ES module host `view`
//! adapter (`adapters/documents.mjs`, gated by `has_document_editor`).
//!
//! Operates strictly behind the opaque `OP_SYNC_HOST` container boundary over
//! ordinary typed `DocDocument` records with ZERO `actor_doc_call` or built-in
//! `doc_engine` VM hooks. The immediate adapter shares the web editor.
//! The staged adapter delegates document transitions and history to VIEW.

pub(super) const ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/documents_open.mjs"),
    crate::backends::web::document_editor::document_editor_core_js!(),
    include_str!("assets/adapters/documents_close.mjs")
);
pub(super) const STAGED_ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/documents_open.mjs"),
    include_str!("assets/adapters/document_editor_core.mjs"),
    include_str!("assets/adapters/editor/history_staged.mjs"),
    include_str!("assets/adapters/editor/model_before.mjs"),
    include_str!("assets/adapters/editor/model_staged.mjs"),
    include_str!("assets/adapters/editor/diff_before.mjs"),
    include_str!("assets/adapters/editor/diff_staged.mjs"),
    include_str!("assets/adapters/editor/selection_before.mjs"),
    include_str!("assets/adapters/editor/selection_staged.mjs"),
    include_str!("assets/adapters/editor/paste_before.mjs"),
    include_str!("assets/adapters/editor/paste_staged.mjs"),
    include_str!("assets/adapters/editor/rich_paste_before.mjs"),
    include_str!("assets/adapters/editor/rich_paste_staged.mjs"),
    include_str!("assets/adapters/editor/command_before.mjs"),
    include_str!("assets/adapters/editor/command_staged.mjs"),
    include_str!("assets/adapters/editor/init_before.mjs"),
    include_str!("assets/adapters/editor/init_staged.mjs"),
    include_str!("assets/adapters/editor/dispose_before.mjs"),
    include_str!("assets/adapters/editor/dispose_staged.mjs"),
    include_str!("assets/adapters/editor/tail.mjs"),
    include_str!("assets/adapters/documents_close.mjs"),
);

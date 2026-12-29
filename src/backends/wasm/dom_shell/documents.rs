//! Policy-bound Tier 2 `document_editor` standalone lazy ES module host `view`
//! adapter (`adapters/documents.mjs`, gated by `has_document_editor`).
//!
//! Operates strictly behind the opaque `OP_SYNC_HOST` container boundary over
//! ordinary typed `DocDocument` records with ZERO `actor_doc_call` or built-in
//! `doc_engine` VM hooks, sharing the canonical JavaScript editor core with
//! `src/backends/web/document_editor.rs`.

pub(super) const ADAPTER_MODULE_JS: &str = concat!(
    r#"// Wodget lazy host-view adapter: document_editor (OP_SYNC_HOST opaque container).
export function mountAdapter(el, ctx) {
  const { getLid, dispatchJsonEvent } = ctx;
"#,
    crate::backends::web::document_editor::document_editor_core_js!(),
    r#"
  return createDocumentEditorCore(el, (ev) => dispatchJsonEvent(getLid(), ev));
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('document_editor', { mountAdapter });
"#
);

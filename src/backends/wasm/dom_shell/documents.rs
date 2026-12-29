//! Policy-bound Tier 2 `document_editor` host `view` adapter chunk
//! (`has_document_editor`). Operates strictly behind the opaque `OP_SYNC_HOST`
//! container boundary over ordinary typed `DocDocument` records with ZERO
//! `actor_doc_call` or built-in `doc_engine` VM hooks, sharing the canonical
//! JavaScript editor core with `src/backends/web/document_editor.rs`.

pub(super) const HOST_VIEW_DOCUMENT_EDITOR: &str = concat!(
    r#"
    if (adapter === 'document_editor') {
"#,
    crate::backends::web::document_editor::document_editor_core_js!(),
    r#"
      return createDocumentEditorCore(el, (ev) => dispatchJsonEvent(getLid(), ev));
    }
"#
);

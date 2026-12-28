# Document Editor (`examples/document-editor`)

Standalone rich-text editor demonstrating the Tier 2 `document_editor` host view adapter operating strictly over ordinary typed `DocDocument` records (`blocks` + `outline`) behind the opaque `OP_SYNC_HOST` boundary.

On mount, the `main` actor loads the initial typed `DocDocument` record from `/api/document-editor/initial` and passes it into `<host capability="editor">`. Edits return typed `Changed` and `SelectionChanged` events with preserved inline marks and heading outline; **Export Markdown** serializes the current document directly in Wodget.

For full confined-WASM Markdown parsing, export, and command normalization via `platform.doc.markdown.v1` (`doc_markdown_v1.wasm`), see `examples/uix-document-editor.wodget` and `examples/uix-document-editor-policy.json`.

## Commands

```text
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/document-editor/app.wodget examples/document-editor/policy.json
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/document-editor/app.wodget examples/document-editor/policy.json target/document-editor
```

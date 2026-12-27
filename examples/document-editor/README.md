# Document Editor (`examples/document-editor`)

Standalone rich-text editor demonstrating the `document_editor`, `document_parse`, `document_export`, `editor_command`, and `editor_state` host adapters with no backend server required.

On mount, the `main` actor parses an initial Markdown document locally through `document_parse` and passes the resulting `document_value` into `<host capability="editor">`. Edits return typed `changed` and `selection` events; **Export Markdown** serializes the current revision via `document_export`, and **Reload exported Markdown** parses it back into the editor.

## Commands

```text
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/document-editor/app.wodget examples/document-editor/policy.json
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/document-editor/app.wodget examples/document-editor/policy.json target/document-editor
```

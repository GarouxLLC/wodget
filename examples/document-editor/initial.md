## Project Notebook

Edit this **structured** document directly with *inline* formatting. It is loaded from a synthetic JSON document fixture (`initial.json`) and edited through the `document_editor` host view adapter.

- [x] Actor owns the typed document value and revision counter
- [ ] Try bold, italic, headings, lists, tables, or undo/redo
- [ ] Click Export Markdown to inspect the serialized output

> All formatting commands and document updates cross typed boundaries without arbitrary HTML injection.

| Component | Role | Mode |
| --- | --- | --- |
| document_editor | Renders and edits structured blocks | Local host view |
| DocDocument | Ordinary typed blocks and outline record | Actor state |
| Markdown export | Serializes structured blocks and marks to Markdown | Pure Wodget fn |

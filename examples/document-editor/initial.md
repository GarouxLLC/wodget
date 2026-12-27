## Project Notebook

Edit this document directly. It is loaded from a static JSON document fixture (`initial-document.json`) and edited through the `document_editor` host view adapter.

- [x] Actor owns the typed document value and revision counter
- [ ] Try **bold**, *italic*, headings, lists, tables, or undo/redo
- [ ] Click **Export Markdown** to inspect the serialized output

> All formatting commands and document updates cross typed boundaries without arbitrary HTML injection.

| Component | Role | Mode |
| --- | --- | --- |
| document_editor | Renders and edits structured blocks | Local host view |
| document_parse | Parses Markdown into a typed document | Local host op |
| document_export | Serializes revisions back to Markdown | Local host op |

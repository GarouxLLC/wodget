# Wodget Editor & AI-Agent Integration (`wodget lsp` & `wodget mcp`)

Wodget ships both its Language Server (`wodget lsp`) and Model Context Protocol server (`wodget mcp`) directly inside the pure-Rust `wodget` binary—with zero Node, TypeScript, or Python runtime dependencies.

Both frontends share the same incremental analysis core (`wodget::ide`) backed by Wodget's own parser, type/authority checker, `wodget-dom-vocab` allowlist, canonical formatter, and flow-contract verifier.

## Accessibility review

LSP publishes the compiler's criteria and guidance in diagnostic messages
and in `data.wcag_sc` and `data.quick_fix`. Request
`wodget/accessibilityReport` with `{"strictCss":true,"requireWcagAa":true}`
for a one-shot workspace check including unsaved edits. The server advertises
`experimental.wodgetAccessibilityReport`. The response includes the same
source spans and ledger as MCP. Published LSP ranges use zero-based UTF-16.

For MCP, call `diagnose` with
`{"strict_css":true,"require_wcag_aa":true,"a11y_report":true}`. The flags
default to false. Both gates also work on `compile_summary`. The report
is returned in memory and omitted when unavailable. Check `checks_skipped`
before interpreting an absent report. A syntax error outside the entry's
dependency graph still appears in workspace diagnostics and leaves the
entry's ledger available. Strict CSS runs independently of type checking
when the layout and styles link successfully. `quick_fix` is advice. Only entries
in `quick_fixes` carry edits. See the [evidence ledger](accessibility-evidence.md).

## Prerequisites

For [standard packages](functional-package-decisions.md#p2-offline-standard-packages),
the shared editor engine provides syntax-only formatting, `markdown.` and `charts.` completion
and query hover with the required policy name. A workspace without compiler
manifest inputs reports `STD_MANIFEST` on the prelude. Editor and MCP hints
cannot admit packages. Use the embed compiler with the explicit manifest
for checked builds. The formatter and symbol index support
[local bindings and record copies](functional-language.md#local-expressions).
The shared call catalog describes the option, collection and pure scalar helpers.

Build or install the `wodget` binary so it is available on your `PATH`:

```sh
cargo install --path . --locked
```

Verify the installation:

```sh
wodget limits
```

---

## Language Server (`wodget lsp`)

Start the stdio LSP server directly:

```sh
wodget lsp [--workspace <dir>]
```

- When `--workspace <dir>` is supplied, file access is strictly confined to that directory.
- When omitted, the server derives the workspace root from LSP `initialize.rootUri` / `workspaceFolders` (falling back to the current working directory).
- All file URIs are validated against path traversal, out-of-workspace paths, and symlinks/reparse points.

### Supported LSP Capabilities

| Capability | Behavior |
|---|---|
| `textDocument/publishDiagnostics` | Multi-error live diagnostics (syntax, types, policy, `wodget-dom-vocab`, capabilities, flow contracts) with UTF-16 ranges |
| `textDocument/hover` | Resolved types, capability/operation I/O schemas, host-adapter boundaries, layout slot ownership, and active flow-contract rules |
| `textDocument/definition` | Cross-module jump to actors, components, records, unions, stores, actions, policy operations, and flow-contract node IDs |
| `textDocument/references` | Workspace-wide references (respecting `includeDeclaration`) |
| `textDocument/prepareRename` & `textDocument/rename` | Safe workspace-wide `WorkspaceEdit` rename across `.wodget` modules |
| `textDocument/completion` | Expressions, store/record fields, union variants, `uses` capabilities, `wodget-dom-vocab` HTML/SVG tags & attributes, CSS `--*` properties, and flow-contract endpoints |
| `textDocument/codeAction` | Compiler quick-fixes (insert missing `uses`, typo replacements, missing match arms, formatting) |
| `textDocument/documentSymbol` & `workspace/symbol` | Hierarchical outline and workspace symbol search |
| `textDocument/formatting` | Canonical `wodget fmt` formatting |
| `textDocument/semanticTokens/full` | Semantic highlighting for actors, stores, capabilities, layout slots, components, and view tags |

---

## VS Code

### 1. LSP Client Configuration

Associate `.wodget` files and point a generic stdio LSP client (or a lightweight local extension using `vscode-languageclient`) at `wodget lsp`:

`.vscode/settings.json`:

```json
{
  "files.associations": {
    "*.wodget": "wodget",
    "*.ifc": "wodget"
  },
  "wodget.server.command": "wodget",
  "wodget.server.args": ["lsp", "--workspace", "${workspaceFolder}"]
}
```

If you are wiring a custom VS Code client extension, configure the stdio server options as:

```json
{
  "command": "wodget",
  "args": ["lsp", "--workspace", "${workspaceFolder}"],
  "transport": "stdio"
}
```

### 2. VS Code MCP Configuration

Add Wodget's deterministic MCP server in `.vscode/mcp.json` for Copilot / MCP-enabled coding agents:

```json
{
  "servers": {
    "wodget": {
      "type": "stdio",
      "command": "wodget",
      "args": [
        "mcp",
        "--workspace",
        "${workspaceFolder}"
      ]
    }
  }
}
```

Add `"--readonly"` to `args` when you want strictly read-only/dry-run inspection without allowing quick-fix, format, or rename disk writes.

---

## Neovim

### Neovim 0.11+ (`vim.lsp.config`)

Add to your `init.lua`:

```lua
vim.filetype.add({
  extension = {
    wodget = "wodget",
    ifc = "wodget",
  },
})

vim.lsp.config("wodget", {
  cmd = { "wodget", "lsp" },
  filetypes = { "wodget" },
  root_markers = { "policy.json", "flow.contract.json", ".git" },
})

vim.lsp.enable("wodget")
```

### Neovim (`nvim-lspconfig`)

```lua
local lspconfig = require("lspconfig")
local configs = require("lspconfig.configs")

if not configs.wodget then
  configs.wodget = {
    default_config = {
      cmd = { "wodget", "lsp" },
      filetypes = { "wodget" },
      root_dir = lspconfig.util.root_pattern("policy.json", "flow.contract.json", ".git"),
      single_file_support = false,
    },
  }
end

lspconfig.wodget.setup({})
```

---

## Helix

Add to `~/.config/helix/languages.toml` (or `.helix/languages.toml` in your project):

```toml
[language-server.wodget-lsp]
command = "wodget"
args = ["lsp"]

[[language]]
name = "wodget"
scope = "source.wodget"
file-types = ["wodget", "ifc"]
comment-token = "//"
indent = { tab-width = 2, unit = "  " }
language-servers = ["wodget-lsp"]
auto-format = true
```

---

## AI-Agent MCP Clients (`wodget mcp`)

Any stdio MCP client (Claude Desktop, Cursor, Windsurf, Goose, Antigravity, custom agent harnesses) can connect to `wodget mcp`:

```json
{
  "mcpServers": {
    "wodget": {
      "command": "wodget",
      "args": [
        "mcp",
        "--workspace",
        "/path/to/your/wodget-project",
        "--readonly"
      ]
    }
  }
}
```

Common CLI flags for `wodget mcp`:

- `--workspace <dir>` — required workspace root (all reads/writes are confined inside this directory).
- `--policy <path>` — optional explicit policy JSON path (relative to workspace).
- `--flow-contract <path>` — optional explicit `schema_version: 2` flow-contract JSON path.
- `--readonly` — disables mutating tool modes (`apply_quick_fix`, `format_source(write: true)`, `rename_symbol` writes); read and `dry_run` tools remain available.
- `--enable-browser-preview` — opt-in flag exposing `verify_synthetic_preview` against local synthetic fixtures only (disabled by default to keep deterministic checks isolated from browser IO).

### Looking up language calls

Use LSP completion for builtin names in the active profile and hover over a
call to see its signature. For example, `map_indexed` binds an item and an
index. An imported alias with that spelling resolves to the imported symbol.
Use `map(xs, x => trim(x))` for inline callbacks. Spaces distinguish
subtraction in `n - 1` from reading a name such as `n-1`.

MCP clients can read `wodget://docs/builtins` through `resources/read`.
The JSON response has `schema_version: 1` and a `calls` array. Each entry
includes the signature, minimum and maximum argument counts, callback shape
(`ordinary`, `single`, `pair` or `fold`), available profiles and reservation
rules. A callback occupies one argument. The list describes free calls.
Constructors and associated methods depend on the declared type. Check the
whole program for overloads, required capabilities and host support.

### Client Behavior & Recovery Notes

- **Targeted quick fixes (`diagnostic_id`) & explicit entrypoints (`entry`):** `diagnose` returns a snapshot-bound `diagnostic_id` on every diagnostic alongside `semantic_checks_run` and `checks_skipped`. `apply_quick_fix` requires `fix_index` plus either a nonempty `diagnostic_id` (with optional corroborating `file`/`diagnostic_code`) or both nonempty `file` and `diagnostic_code`; incomplete or empty selectors fail with `INVALID_SELECTOR`, stale IDs fail with `STALE_DIAGNOSTIC`, and multi-match legacy pairs fail with `AMBIGUOUS_DIAGNOSTIC`. When diagnosing a non-default entrypoint with `diagnose({ entry })`, pass the same request-local `entry` to `apply_quick_fix({ entry, diagnostic_id, fix_index, dry_run })` so selector validation, preview, write, and post-write diagnostics match that entrypoint without changing the workspace default. Diagnostic IDs generated under transient overlays (`files_overlay`, `policy_overlay`, `contract_overlay`) are bound to those speculative overlays and are rejected against disk-backed `apply_quick_fix` rather than implicitly persisting speculative buffers.
- **Per-request refresh, strict JSON formatting, reloadable write limits & staged multi-file writes:** `wodget mcp` refreshes workspace files, policy, and flow contract from disk before each workspace-dependent request while reusing SHA-256 cached parses for unchanged files. `format_source` rejects duplicate JSON object keys at any nesting level (including escaped spellings and objects inside arrays) with `JSON_DUPLICATE_KEY` before staging or mutating any target in a batch. Mutating writes (`rename_symbol`, `format_source(write: true)`, `apply_quick_fix(dry_run: false)`) preflight path-specific UTF-8 size limits (`source_file_bytes()` for `.wodget`/`.ifc`, `4 MiB` for `.json`) before staging (`FILE_TOO_LARGE`), stage all changed files before replacing any target, check unchanged disk contents immediately before each rename, and perform safe reverse rollback without clobbering concurrent external edits. If a write commits on disk and the post-commit refresh fails, the server returns `POST_COMMIT_REFRESH_FAILED` with `committed: true` and `committed_paths` so callers know not to blindly retry. Because standard filesystems lack cross-file atomic transactions, any rollback conflict is reported explicitly in `unrecovered_paths` / `rollback_conflicts` and the session reconciles with disk on the next query.
- **LSP document synchronization, unavailable sources, discovery completeness & JSON limits:** Policy and flow-contract JSON files (including recognized alternate filenames such as `*-policy.json`, `*.policy.json`, and `*.contract.json`) consistently use the `4 MiB` JSON limit across startup discovery, save, and close (separate from the `512 KiB` source limit and the `4 MiB` aggregate active-overlay budget), and unsaved alternate config drafts retain their real document URIs across diagnostics and flow quick-fixes without clobbering persisted configs or being cleared when unrelated buffers close. Workspace discovery counts distinct eligible source and selected config files against the `1,024`-file cap and fails `initialize` visibly with `WORKSPACE_FILE_LIMIT` on genuine overflow (both CLI-pinned and client-selected roots) so partial workspace-wide renames cannot occur. Oversized active configuration and source files surface explicit `FILE_TOO_LARGE` diagnostics; closing an oversized source invalidates both the overlay and stale persisted copy and retains an unavailable-source state blocking direct edits and dependent cross-file renames until valid content is loaded while keeping unrelated synchronized files usable. If an editor sends an over-budget or out-of-range `didOpen`/`didChange`, `wodget lsp` emits `window/showMessage` + `window/logMessage`, keeps the prior consistent state, and blocks subsequent incremental ranged edits as well as stale edit requests (`formatting`, `prepareRename`, `rename`, `codeAction`, plus cross-file edits targeting a desynchronized file) with `DOCUMENT_DESYNCED` until a full-text `didChange`, `didSave`, or `didClose`/reopen restores synchronization. Closing an unsaved or externally deleted policy/contract file clears its discarded state immediately.

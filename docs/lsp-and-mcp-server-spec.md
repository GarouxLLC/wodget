# Wodget Language Server (`wodget lsp`) and Agent MCP Server (`wodget mcp`) Specification

**Status:** Implemented (C1 engineering tooling; open-source Wodget developer and AI-agent tooling).  
**Implementation language:** 100% Rust (zero Node, TypeScript, or Python build/test/runtime dependencies, consistent with `AGENTS.md`).  
**Verification scope:** C1 engineering specification. Deterministic compiler/analysis queries are strictly separated from optional browser/IO effects.

---

## 1. Motivation and Architecture

Wodget is designed so humans and AI agents can build confined, type-checked, flow-checked web applications without manually auditing every line of UI code. Today, however, both humans and coding agents interact with Wodget primarily through batch CLI runs (`wodget check`, `wodget compile-wasm`), which stop early on errors and expose no live semantic introspection.

Rather than bolting an MCP wrapper onto a line/column LSP protocol, Wodget exposes **one shared pure-Rust incremental analysis library (`crates/wodget-ide/`)** behind **two thin stdio frontends** shipped in the standard `wodget` binary:

```
                   ┌───────────────────────────────────────────┐
                   │        crates/wodget-ide (pure Rust)      │
                   │  • Error-recovering parse & type check    │
                   │  • Incremental VFS & multi-file overlays  │
                   │  • Symbol index, hover, def/refs, rename  │
                   │  • AST formatter & machine quick-fixes    │
                   │  • wodget-dom-vocab live introspection    │
                   │  • Flow-contract endpoint & witness query │
                   └──────────────┬──────────────┬─────────────┘
                                  │              │
                     ┌────────────▼───┐      ┌───▼────────────┐
                     │  wodget lsp    │      │  wodget mcp    │
                     │ (stdio JSON-   │      │ (stdio MCP     │
                     │  RPC for IDEs) │      │  for AI agents)│
                     └────────────────┘      └────────────────┘
```

### Design Principles

1. **Single source of truth:** Diagnostics, DOM vocabulary, policy schemas, adapter catalogs, and flow-contract verdicts come directly from Wodget's own compiler crates (`wodget`, `wodget-dom-vocab`) — never from hand-maintained parallel parsers or stale static docs.
2. **Error recovery over fail-fast:** One `diagnose` or `textDocument/didChange` pass collects *all* syntax, type, policy, DOM-admission, and flow-contract diagnostics across the workspace so humans and agents fix entire batches in one turn.
3. **Agent-native ergonomics over protocol boilerplate:** `wodget mcp` exposes flat, read-only-first semantic tools with compact default projections, targeted patch overlays (no resending whole multi-file apps to check a one-line edit), and actionable flow-violation witness explanations.
4. **Embeddable library boundary:** `crates/wodget-ide` is a standalone, IO-free Rust crate operating on an in-memory workspace snapshot (`WorkspaceSnapshot`), allowing local CLIs, editors, browser WASM playgrounds, or external host services to reuse identical analysis without duplicating logic.
5. **Deterministic core, opt-in IO:** All core `lsp` and `mcp` operations are strictly local, offline, and deterministic. Optional real-browser preview verification is isolated behind an explicit `--enable-browser-preview` flag.

---

## 2. Shared Analysis Core (`crates/wodget-ide/`)

### 2.1 Workspace Model and Incremental Overlays

- **Root discovery:** Locates project entrypoints, imported `.wodget` modules, policy JSON files, flow-contract JSON files, and `ConfinedWasm` manifests strictly within the configured workspace root (rejecting symlinks and path traversal escaping the root, consistent with Wodget's existing portable path rules).
- **In-memory overlays:** Supports unsaved editor buffers (LSP `didOpen`/`didChange`) and transient agent edits (`apply_overlay` / `patch_files`) without mutating disk until requested, enabling speculative `check_flow_contract` and `diagnose` calls.
- **Salsa-style / versioned query memoization:** Caches per-file parse trees, symbol tables, lowered flow graphs, and `OutwardSinkInventory` keyed by content SHA-256 so unchanged files and policies are not re-parsed on every keystroke or agent edit.

### 2.2 Multi-Error Recovery and Machine-Applicable Quick Fixes

Extend Wodget's lexer, parser, resolver, and checker (behind an error-collecting mode preserving exact batch CLI behavior):

- **Parser recovery:** Synchronize on statement/declaration/tag boundaries (`;`, `}`, `>`, `actor`, `component`, `action`, `view`, `record`, `union`) to emit multiple syntax diagnostics per file while building a partial AST for hover and completion.
- **Type & resolver recovery:** Use an `Error` sentinel type to suppress cascading noise after an unresolved identifier or mismatched field, while collecting all independent errors across actors, components, and modules.
- **Structured `Diagnostic` enrichment:** Every diagnostic carries:
  - `code` (stable compiler error code, e.g., `FLOW_CONTRACT_VIOLATED`, `DOM_TAG_DISALLOWED`, `POLICY_OP_UNKNOWN`),
  - `severity`, `file`, `span` (line/col + UTF-8/UTF-16 offsets),
  - `message` and `related` spans,
  - `expected` / `actual` structured type summary (when applicable),
  - `candidates` ("did you mean ..." ranked by edit distance over in-scope symbols, fields, tags, or capabilities),
  - `quick_fixes`: zero or more deterministic `WorkspaceEdit` patches (e.g., insert missing `match` arm, add missing `uses <cap>`, replace retired adapter, fix misspelled field/endpoint, insert `allow_only` endpoint).

### 2.3 Deterministic Formatter (`wodget fmt`)

- Canonical AST-preserving pretty-printer for `.wodget` files (and canonical pretty JSON for flow contracts and policies).
- Idempotent (`fmt(fmt(x)) == fmt(x)`), comment-preserving, and shared identically by `wodget fmt`, LSP `textDocument/formatting`, and MCP `format_source`.

---

## 3. Language Server (`wodget lsp`)

Invoked via `wodget lsp [--workspace <dir>]` over standard LSP JSON-RPC (`stdio`).

### 3.1 Supported LSP Capabilities

| LSP Capability | Wodget Behavior |
|---|---|
| `textDocument/publishDiagnostics` | Live multi-file syntax, type, policy, `wodget-dom-vocab` admission, actor capability, and flow-contract diagnostics (debounced, incremental). |
| `textDocument/hover` | Shows resolved type of expressions/state/stores/props, capability input/output schemas, host-adapter contracts, layout slot ownership, and whether a field participates in active flow-contract rules. |
| `textDocument/definition` | Navigates across `.wodget` modules, actors, components, records, union variants, store declarations, policy operations, and flow-contract node IDs. |
| `textDocument/references` | Finds all reads/writes/invocations of state fields, stores, actions, components, types, and capabilities across the workspace. |
| `textDocument/rename` | Safe workspace-wide rename updating `.wodget` modules (and optionally flagging matching policy/flow-contract JSON references). |
| `textDocument/completion` | Context-aware completions for expressions, record fields, union variants, `uses` capabilities, `wodget-dom-vocab` HTML/SVG tags and per-tag attributes, CSS custom properties, and flow-contract endpoint IDs. |
| `textDocument/codeAction` | Applies compiler-generated `quick_fixes` (add missing match arm, import symbol, add capability grant, scaffold action handler, format selection). |
| `textDocument/documentSymbol` & `workspace/symbol` | Lists actors, stores, components, records, unions, actions, resources, and layout slots. |
| `textDocument/formatting` | Runs the canonical `wodget fmt` formatter. |
| `textDocument/semanticTokens` | Accurate syntax/semantic highlighting for actors, stores, capabilities, layout slots, and view tags. |

---

## 4. Agent MCP Server (`wodget mcp`)

Invoked via:

```sh
wodget mcp --workspace <dir> [--policy <path>] [--flow-contract <path>] [--readonly] [--enable-browser-preview]
```

Communicates over standard MCP JSON-RPC (`stdio`). All tools use **flat, minimal JSON schemas** (no nested mutation envelopes or synthetic `request_id` boilerplate for read-only queries) and default to **compact summaries** so agents do not exhaust context windows.

### 4.1 Core Tool Surface (Deterministic, Offline, Zero Browser/Network IO)

#### A. Diagnostics and Incremental Checking
| Tool | Mode | Input | Output |
|---|---|---|---|
| `diagnose` | Read | `{ entry?, files_overlay?, policy_overlay?, contract_overlay?, include_warnings?: bool }` | `{ valid, error_count, warning_count, semantic_checks_run, checks_skipped[], diagnostics: [{ diagnostic_id, code, severity, file, span, message, expected?, actual?, candidates?, related[], quick_fixes[] }] }` |
| `apply_quick_fix` | Write *(disabled in `--readonly`)* | `{ fix_index, entry?, (diagnostic_id [, file?, diagnostic_code?]) \| (file, diagnostic_code), dry_run?: bool }` | Applies a specific compiler-generated fix requiring `fix_index` plus either nonempty `diagnostic_id` or both nonempty `file` and `diagnostic_code` (pass matching request-local `entry` when applying a `diagnostic_id` from a non-default entrypoint; rejects incomplete/empty selectors with `INVALID_SELECTOR`, stale/mismatched/transient-overlay IDs with `STALE_DIAGNOSTIC`, ambiguous legacy pairs with `AMBIGUOUS_DIAGNOSTIC`, and oversized outputs with `FILE_TOO_LARGE` before staging; distinguishes `POST_COMMIT_REFRESH_FAILED`), or returns unified diff when `dry_run: true`, and re-runs `diagnose`. |
| `format_source` | Read / Write | `{ files: string[], write?: bool }` | Returns formatted source or unified diff (rejects duplicate JSON object keys at any nesting level with `JSON_DUPLICATE_KEY` before staging/writing; never mutates disk unless `write: true` and not `--readonly`). |

#### B. Semantic Introspection and Safe Refactoring
| Tool | Mode | Input | Output |
|---|---|---|---|
| `workspace_summary` | Read | `{ entry? }` | Compact map of modules, actors, layout slots, stores, components, types, policy path, flow-contract path, and compiler version/profile (`web-uix-1`). |
| `inspect_symbol` | Read | `{ file, line, column }` or `{ symbol }` | Exact resolved type, declaration span, owning actor, capability/store signature, and referencing locations. |
| `find_references` | Read | `{ symbol }` or `{ file, line, column }` | All typed read/write/call sites across the workspace (distinguishing reads vs. writes vs. capability invocations). |
| `rename_symbol` | Write *(or `dry_run`)* | `{ symbol, new_name, dry_run?: bool }` | Safe workspace-wide rename with preview diff and post-rename diagnostic count. |

#### C. Policy, Capabilities, and Closed DOM Vocabulary
| Tool | Mode | Input | Output |
|---|---|---|---|
| `describe_policy` | Read | `{ policy?, operation?, adapter? }` | Admitted operations (`query`/`mutation`/`stream`/`view`), exact input/output record & union schemas, `ConfinedWasm` capabilities (with ABI & import status), and `OP_SYNC_HOST` view adapters. Defaults to compact names + signatures; expands full schemas on filter. |
| `query_dom_vocab` | Read | `{ tag?, attr?, context?: "template" \| "wfrm" \| "ssr_adopt" }` | Live answer directly from `crates/wodget-dom-vocab`: whether the tag/attribute is allowed, void status, per-tag attribute allowlist, URL scheme rules, reserved `data-wodget*` rules, and `--*`-only style rules. |

#### D. Flow-Contract Authoring and Witness Explanation
| Tool | Mode | Input | Output |
|---|---|---|---|
| `list_flow_endpoints` | Read | `{ entry?, policy?, kind?: "source" \| "sink" \| "all" }` | Enumerates every valid contract endpoint for the current program (`state`, `store_write`, `capability`, `capability_occurrence`, `host_effect`, `capability_result`) with exact canonical JSON snippets ready to paste into `schema_version: 2` contracts. |
| `check_flow_contract` | Read | `{ entry?, policy?, contract_overlay?, require_contract?: bool }` | Runs full flow-contract analysis (`forbid` and `allow_only`, including grouped `from` with per-source status) and returns rule verdicts + contract canonical SHA-256 identity. |
| `explain_flow_violation` | Read | `{ rule_id, from?, entry?, policy?, contract_overlay? }` | Returns the **exact dependency witness chain** from source seed to forbidden sink: ordered hops (file, line, expression/statement, actor/store relay transitions), `dependency: "value" \| "control"`, whether the violation is on payload vs. `capability_occurrence` vs. list cardinality (`RequestListStructure`), and concrete remediation options (code change vs. explicit narrow `allow_only` / `capability_occurrence` entry). |

#### E. Compilation and Confinement Preview (Deterministic)
| Tool | Mode | Input | Output |
|---|---|---|---|
| `compile_summary` | Read | `{ entry?, policy?, contract?, target?: "wasm" \| "web", per_actor_isolation?: bool }` | Deterministic in-memory compile check returning emitted actor list, layout slots, relay edge count, bundle byte breakdown, `WFRM`/DOM-vocab ABI versions, and compiler-derived `fetch_profile` confinement eligibility (`applicable_conditional` / `ineligible` / `incomplete` + exact reasons, including `provider_admission_unavailable` when independent provider admission evidence is absent on `web`). No disk writes, no network calls. |

### 4.2 Optional Browser Preview Tool (`--enable-browser-preview` only)

To keep deterministic compiler checks strictly separated from browser and IO effects (`AGENTS.md`), browser verification is **disabled by default** and exposed only when launched with `--enable-browser-preview` against local synthetic fixtures:

| Tool | Mode | Input | Output |
|---|---|---|---|
| `verify_synthetic_preview` | Effectful (local headless browser) | `{ entry, policy, fixture_responses?, viewport?: { width, height }, interactions?: [...] }` | Compiles the app in-memory, renders against **local synthetic fixture data only** (zero external network access, blocked by CSP/route interception), and returns a structured diagnostic report: mounted actors and layout slots, hydration/adoption status, broker rejections (`dom_broker` / `HydrationGate`), console errors, uncaught exceptions, basic layout/overflow warnings, and optional rendered DOM summary. |

### 4.3 Live Compiler-Generated MCP Resources and Prompts

All documentation resources are generated directly from the running `wodget` binary's metadata tables (zero stale hand-copied markdown drift):

- **Resources:**
  - `wodget://docs/overview` — Language overview, `web-uix-1` syntax, actors, stores, layout slots, and pure collection combinators.
  - `wodget://docs/flow-contracts` — `schema_version: 2` grammar (`forbid`, `allow_only`, `allow_lists`, `allow_ref`, grouped `from`, `capability_occurrence`).
  - `wodget://docs/dom-vocabulary` — Generated summary of `crates/wodget-dom-vocab` rules.
  - `wodget://docs/capabilities` — `ConfinedWasm` Tier 1 and `OP_SYNC_HOST` Tier 2 adapter contracts.
  - `wodget://errors/index` and `wodget://errors/{code}` — Stable compiler/broker error catalog with root causes and fixes.
  - `wodget://examples/{name}` — Runnable synthetic examples from `examples/` (`hello`, `crm`, `plan-review`, `document-editor`, `sankey`, layout slots).
- **Prompt (`wodget_build_app`):** Guides an agent through the tight Wodget authoring loop: inspect `workspace_summary` & `describe_policy` → author `.wodget` & policy → run `diagnose` + `check_flow_contract` → resolve any violations with `explain_flow_violation` → verify `compile_summary`.

---

## 5. Security, Determinism, and Resource Budgets

1. **Workspace confinement:** All file reads and writes are canonicalized and verified to stay inside `--workspace` (symlinks and `..` escapes fail closed).
2. **Read-only mode (`--readonly`):** Strictly disables `apply_quick_fix` (write mode), `format_source(write: true)`, and `rename_symbol` (write mode), exposing only read/dry-run inspection.
3. **Zero network / zero credential handling:** Core `wodget lsp` and `wodget mcp` open zero network sockets and never read environment credentials or remote URLs.
4. **Bounded work and memory:** All analysis, overlay storage, completion enumeration, and witness extraction run under explicit `CompilerLimits` (default per-request overlay cap `4 MiB`, max open workspace files `1,024`, deterministic flow-expansion budgets failing closed with `FLOW_CONTRACT_INCOMPLETE`).
5. **Process isolation:** `stdio` JSON-RPC framing validates message length caps before allocation (`<= 8 MiB` per RPC frame) and catches internal panics cleanly at the request boundary without corrupting session state.

---

## 6. Performance Targets

Measured on release builds with warm in-memory overlays (single local process, synthetic 1–64 actor workspaces):

| Operation | Small App (1–4 actors) | Large App (32–64 actors, 100+ endpoints) |
|---|---:|---:|
| Incremental `diagnose` (1-file edit) | `< 10 ms` p95 | `< 40 ms` p95 |
| `hover_type` / `inspect_symbol` / `definition` | `< 3 ms` p95 | `< 10 ms` p95 |
| `query_dom_vocab` / `describe_policy` | `< 1 ms` p95 | `< 2 ms` p95 |
| `explain_flow_violation` | `< 15 ms` p95 | `< 60 ms` p95 |
| Peak resident memory (warm workspace) | `< 40 MiB` | `< 150 MiB` |

---

## 7. Phased Implementation Plan and Acceptance Criteria

### Phase 1 — `crates/wodget-ide` Core + `wodget fmt` + Multi-Error Diagnostics
- Implement error-recovering parser/checker mode, `WorkspaceSnapshot` + overlays, symbol/type index, `wodget fmt`, and deterministic quick-fix engine.
- Acceptance: multi-error test corpus (5+ independent errors reported in one pass), formatter idempotency across every file in `examples/`, zero regressions on existing `cargo test --locked`.

### Phase 2 — `wodget mcp` (Core Deterministic Tools & Resources)
- Implement stdio MCP server (`wodget mcp`) exposing `diagnose`, `apply_quick_fix`, `format_source`, `workspace_summary`, `inspect_symbol`, `find_references`, `rename_symbol`, `describe_policy`, `query_dom_vocab`, `list_flow_endpoints`, `check_flow_contract`, `explain_flow_violation`, `compile_summary`, and compiler-generated resources.
- Acceptance: end-to-end Rust stdio JSON-RPC integration suite exercising every tool (positive + negative/path-traversal/budget/readonly cases), flow-violation witness accuracy tests (value, control, occurrence, list-structure, store-relay), and benchmark verification against Section 6 latency targets.

### Phase 3 — `wodget lsp` + Editor Integration
- Implement stdio LSP server (`wodget lsp`) over `crates/wodget-ide` (diagnostics, hover, definition, references, rename, completion, code actions, symbols, semantic tokens, formatting) plus a minimal VS Code / editor configuration snippet in `docs/`.
- Acceptance: Rust LSP protocol integration suite covering incremental edits, cross-module navigation, completions from `wodget-dom-vocab` and policy schemas, and safe rename.

### Phase 4 — Optional Synthetic Browser Preview (`--enable-browser-preview`)
- Wire `verify_synthetic_preview` reusing Wodget's existing headless Chromium test driver against synthetic local fixtures only, strictly disabled unless opted in.
- Acceptance: real-Chromium negative controls verifying zero external network calls, accurate capture of broker/hydration rejections and console errors, and clean teardown with zero retained browser processes.

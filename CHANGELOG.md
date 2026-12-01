# Changelog

## 0.1.0 (Unreleased)

Initial public open-source release of **Wodget** under Apache-2.0 (Garoux LLC).

### Language, Compiler, and Runtime
- Typed, capability-oriented UI language with canonical `.wodget` source
  extension (`.ifc` also supported for compatibility), Rust lexer/parser/checker,
  formatter (`fmt`), and standalone HTML/CSS/JS + pinned SES 2.3.0 emission.
- Centralized configurable compiler, language, document, rendering, and provider
  limits (`src/limits.rs`, `wodget limits`, repeatable `--limit=NAME=VALUE`).
- Explicit opt-in JSON flow contracts (`check --flow-contract=FILE`) with data-
  and control-dependency analysis.
- Experimental `web-uix-1` native UI profile: native controls, typed slots,
  generics, pure `fold`/`join` and collection operations, compact `_`/`_(x)`
  match defaults, rich document reader/editor, controlled text draft retention,
  actor-local anchored popovers, bounded motion animations, local CSS graphics,
  and deterministic formatting with a project-authored ISO 4217 minor-unit table
  and pinned IANA `tzdb 2026e`.
- Experimental provider-neutral `pn2` builds (`providers-compile --experimental`)
  supporting runtime injection and compile-time bundling with confined or
  trusted-host delivery.

### Website and Browser Compiler
- `crates/wodget-wasm`: unchanged compiler library compiled to `wasm32-wasip1`
  for browser playground execution.
- `site/`: Wodget documentation site and interactive playground built in Rust
  and compiled from Wodget source.

### Scoped Formal Verification and Release Tooling
- Verus-verified shared Rust graph certificate checker (`crates/flow-kernel-checked`,
  `FG-01..04`) called unconditionally by `check`, plus compiler evidence parity
  harness (`harnesses/flow-evidence`).
- Verus-verified closed effect-plan validator and actor-fetch reference model
  (`crates/fetch-boundary-checked`, `FM-01..03`), with conditional confined-JS
  runtime corollary (`FM-JS`) documented under explicit unproved premises
  `F-A1..F-A6`.
- GitHub Actions CI and source/native packaging rehearsal workflows for
  `windows-2022` and `ubuntu-24.04` with SHA-256 manifests, dependency license
  inventories, and GitHub Artifact Attestations.

### Versioning Note
Package/compiler version (`0.1.0`), source compatibility, checked IR schema
versions, flow-contract schema (`v1`), and provider ABI (`pn2`) are tracked
separately.

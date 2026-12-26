# Flow Lowering & End-to-End Composition Review Log (`FL-01..03`, `FS-01`)

This log records clean-context independent review rounds for Stage 5
(`crates/flow-lower-checked/`, `src/flow_contract/analysis.rs`,
`src/backends/wasm/{bundle,mod}.rs`, `src/main.rs`, `src/boundary/catalog.rs`,
`docs/coverage-ledger.json`, `crates/wodget-ssr/tests/flow_noninterference_fuzz.rs`,
and `verification/flow-lower/`).

## Round 1 (2026-12-25)

Two independent read-only reviewers audited `crates/flow-lower-checked/` +
`verification/flow-lower/gate.json` (`s5-rev1-formal`) and compiler integration,
provider-neutral `--flow-contract`, Layer 3 coverage ledger, Layer 4
noninterference fuzzer, and CI wiring (`s5-rev1-integration`). All findings were
remediated prior to Round 2:

1. **Formal-P0-1 (`actor.rs`)**: `lower_stmt`/`lower_seq`/`lower_for` specified
   only monotonic `ungranted_extends` without requiring every `!granted`
   capability to appear in `final(builder).ungranted@` (independently caught by
   the `actor-await-ungranted` Layer 2 mutation negative control).
   - *Remediation*: Added `ungranted_set`, `stmt_ungranted_caps`/`seq_ungranted_caps`,
     and `!final(builder).overflow ==> stmt_ungranted_caps(...).subset_of(ungranted_set(final(builder).ungranted@))`
     across `Await`, `InvokeStoreWrite`, `InvokeStoreUpdate`, and `Invalidate`.
2. **Formal-P0-2 (`verification/flow-lower/gate.json`)**: `actor-store-write-ungranted`
   needle matched twice (`InvokeStoreWrite` and `InvokeStoreUpdate`).
   - *Remediation*: Scoped needle uniquely to `InvokeStoreWrite` and added
     `actor-store-update-ungranted`, `actor-await-returns-true`, `expr-if-control`,
     and `expr-field-select` (16 unique mutations total).
3. **Formal-P1-1 (`compose.rs`)**: `end_to_end_flow_exclusion_sound` accepted
   `source_seeds_complete`/`sink_probes_complete` without using them in the
   conclusion.
   - *Remediation*: Strengthened `end_to_end_flow_exclusion_sound` to require
     exclusion across all `probes[pi]` and actively compose `FL-03` completeness
     over `PlaceTable`/`TypeTable` for every matching source/sink node.
4. **Formal-P1-3 (`actor.rs`)**: `lower_stmt` return `awaited: bool` was
   unspecified and `CoreStmt::For` with `awaiting: false` permitted skipping
   Pass 2 when `body` contained static awaits.
   - *Remediation*: Added `!final(builder).overflow && !stmt_static_awaits(...).is_empty() ==> awaited`
     and required Pass 2 whenever `awaiting || !stmt_static_awaits(arena, body).is_empty()`.
5. **Integration-P1-2 (`crates/wodget-ssr/tests/flow_noninterference_fuzz.rs`)**:
   `extract_slot_html` matched only initial `data-wodget-slot` and missed
   streamed `<template data-wodget-swap="...">` chunks.
   - *Remediation*: Added `extract_swap_chunks` covering both initial slots and
     streamed swaps plus explicit SSR (`PUB_SAFE_42`, `ssr_public_requests`,
     `ssr_public_replay_json`) and secret-actor divergence anti-vacuity checks.
6. **Integration-P1-3 & P2-6 (`docs/coverage-ledger.json`, `src/boundary/catalog.rs`, `tests/boundary_model.rs`)**:
   `F16` was marked `proved` in contradiction with `trusted-assumptions.json`,
   `c1_tested` allowed empty `::` suffixes, and `proved` IDs were not cross-checked
   against `verification/*/theorems.json`.
   - *Remediation*: Reclassified `F16` as `explicit_exclusion` (`W-A5, L-A3`),
     qualified `S16`/`K07`/`F08`/`F17` broker-boundary rationales, rejected
     malformed `::` suffixes, and cross-checked `proved` IDs against live
     `theorems.json` verification status.
7. **Integration-P2-4 & P2-5 (`src/flow_contract/analysis.rs`, `src/backends/wasm/{bundle,mod}.rs`)**:
   - *Remediation*: Constructed the full un-prefiltered `PlaceTable` in
     `Resolver::new` for `FL-03` multi-actor scanning and moved
     `verify_relay_ai06_coverage` into `emit_bundle_scoped` so all Option B WASM
     emit entrypoints enforce `AI-06` uniformly.

## Round 2 (2026-12-25)

Two fresh clean-context read-only reviewers (`s5-rev2-formal` and
`s5-rev2-integration`) audited the remediated crate, gate, bridge, neutral WASM
flow-contract integration, Layer 3 coverage ledger, Layer 4 noninterference
fuzzer, docs, and CI wiring.

- **Verdict**: Unanimous **APPROVE** (`0` P0, `0` P1).
- **Full formal gate** (`harnesses/release-hardening -- formal --target flow-lower`):
  `flow_lower_checked (flow-lower) verified: 240 obligations; negative controls; same-snapshot release compiler checks passed; remaining release gates are separate`
  (406 project functions + 149 imported functions exact inventory match; all 16
  executable mutations + false-postcondition + trust-escape + nested-cfg Cargo
  control rejected/verified; same-snapshot release compiler build passed).

## Round 3 (2026-12-25) — External Review Remediation

Following external review of Stage 5 formal claims and IR modeling fidelity,
the following remediations were applied to `crates/flow-lower-checked/`,
`verification/flow-lower/`, `verification/README.md`, and
`harnesses/release-hardening/src/ledger.rs`:

1. **Operator identity discriminators (`expr.rs`, `compose.rs`, `tests/lower_checked.rs`)**:
   - Previously `CoreExpr::Binary(usize, usize)`, `CoreExpr::Unary(usize)`, and
     `CoreExpr::Call(Vec<usize>)` omitted operator identity, preventing `VmOps`
     from distinguishing distinct operators (e.g., `a + b` vs `a - b`) on
     identical operands within a single execution.
   - *Remediation*: Added `op: usize` discriminators to
     `CoreExpr::Binary { op, left, right }`, `CoreExpr::Unary { op, operand }`,
     and `CoreExpr::Call { op, args }`; updated `VmOps` to
     `binop: spec_fn(usize, CoreVal, CoreVal) -> CoreVal`,
     `unop: spec_fn(usize, CoreVal) -> CoreVal`, and
     `call_op: spec_fn(usize, Seq<CoreVal>) -> CoreVal`; updated `eval_sem`,
     `sound_binary`, `sound_call`, `lower_expr`, `compose.rs`, and added a unit
     test distinguishing two different `op` IDs on identical `Binary` operands.
2. **Removed tautological sticky wrapper lemmas (`expr.rs`, `actor.rs`, `gate.json`)**:
   - Removed `lower_expr_overflow_sticky` (`expr.rs`) and
     `lower_stmt_overflow_and_ungranted_sticky` (`actor.rs`) along with their
     entries in `verification/flow-lower/gate.json` `required_functions`. The
     actual sticky overflow and monotonic ungranted preservation properties are
     proved directly in the `ensures` clauses of `lower_expr`, `lower_stmt`,
     `lower_seq`, and `lower_for`.
3. **Honest `verified_reference_model` vs `verified_shared_core` classification (`theorems.json`, `gate.json`, `verification/README.md`, `ledger.rs`)**:
   - Reclassified `FL-01`, `FL-02`, and `FS-01` from `verified_shared_core` to
     `verified_reference_model` (retaining `FL-03` as `verified_shared_core`
     since `src/flow_contract/analysis.rs` delegates to
     `flow_lower_checked::resolve` over the per-analysis immutable interned
     admitted schema graph and full `PlaceTable`; exact cache-miss, empty-path
     probe, and `L-A2` adapter boundaries were subsequently tightened in
     Round 5 / Finding 6 below).
   - Updated `theorems.json` top-level `status` to `verified_reference_model`,
     `gate.json` `report_status` to
     `verified_flow_lower_reference_model_with_shared_fl03`, and documented in
     both `limitations` arrays that `FL-01`, `FL-02`, and `FS-01` are verified
     on the self-contained reference model (`CoreExpr`/`CoreStmt`/`vm_core`) and
     have not yet replaced production `src/flow_contract/lower.rs` or unified
     their graph definitions with `crates/flow-kernel-checked/`.
4. **Re-verification & inventory update (`function-inventory.json`, `ledger.rs`)**:
   - Re-verified `crates/flow-lower-checked/src/lib.rs` with pinned Verus
     (`--no-cheating --output-json --trace --rlimit 10 --num-threads 1`):
     **238 verified obligations, 0 errors, 0 warnings** (`408` project + `149`
     imported functions in `function-inventory.json`; `831` total verified Verus
     obligations across all 4 families in `ledger.rs`).

## Round 4 (2026-12-26) — FL-03 Recursive Traversal, Allocation Remediation & Completeness Strengthening (C1, C2, C3)

Following review of `FL-03` (`resolve.rs` and `src/flow_contract/analysis.rs`),
three classes of findings were remediated:

1. **C2 — Finite traversal over recursive schemas (`resolve.rs`, `src/flow_contract/analysis.rs`)**:
   - Eliminated the `visited: Vec<bool>` whole-schema cycle guard (`make_false_vec`)
     and `WalkError::CycleDetected` from `walk_type_path`. Termination now relies
     solely on remaining path length (`path.len() - i`) under `path.len() <= types.max_depth`,
     allowing finite paths to traverse direct recursion, mutual recursion, nested
     `List`/`Option` cycles, and recursive `Union`s directly over the single shared
     immutable `TypeTable`.
   - Removed the synthetic unrolling helper (`unroll_cyclic_path`) and
     `PlaceTable` cloning fallbacks (`place_table_with_port_root`,
     `place_table_with_request_root`) completely from `src/flow_contract/analysis.rs`,
     and pinned `TypeTable::max_depth` directly to `crate::limits::flow_contract_path()`.
2. **C1 — Elimination of repeated whole-schema allocations (`resolve.rs`, `src/flow_contract/analysis.rs`)**:
   - Removing `visited: vec![false; types.types.len()]` makes `walk_type_path`
     O(1) space (zero heap allocations per walk, independent of `|TypeTable|`).
   - Added `last_valid_root` deduplication inside `resolve_source_endpoint` and
     `resolve_sink_endpoint` so multi-actor capabilities sharing a `root_ty` walk
     the schema path once across all matching actors.
   - Added bounded deterministic per-analysis maps (`validated_paths`,
     `resolved_{source,sink,site,effect}_nodes`, capped at
     `crate::limits::flow_contract_nodes()`) plus `List`/`Option` slot
     deduplication in `SchemaInterner` and single-lookup `DeclInfo` indexing in
     `Resolver`, with scaling tests and `ResolutionWork` counters covering schema
     size, endpoint count, repeated capabilities, and actor count.
3. **C3 — Strengthened completeness, actor bijection, justified rejection & 7 new mutation controls (`resolve.rs`, `gate.json`, `theorems.json`)**:
   - Replaced weak `WalkResult::Err(_) => true` and `SourceResolution::Rejected => true` /
     `SinkResolution::Rejected => true` postconditions with deterministic
     `walk_type_path_spec`, `type_table_well_formed`, `walk_type_path_complete`,
     `walk_type_path_err_justified`, `source_seeds_bijection`,
     `sink_probes_bijection`, `source_rejected_spec`, and `sink_rejected_spec`.
   - Preserved explicit distinctions between rejected (`Err(UnresolvedReason)`),
     unseen (`Ok` with empty seeds/probes), and unsupported (`Verdict::Unseen`)
     endpoints in `src/flow_contract/analysis.rs`.
   - Added all 7 executable mutation negative controls to `verification/flow-lower/gate.json`
     (`resolve-always-reject-valid-path`, `resolve-unseen-despite-matching-places`,
     `resolve-omit-matching-actor`, `resolve-wrong-root-type`,
     `resolve-alter-field-identity`, `resolve-accept-invalid-path`,
     `resolve-wrong-terminal-type`) — 23 executable mutations total.
   - Re-verified with pinned Verus (`--no-cheating --output-json --trace --rlimit 10 --num-threads 1`):
     **246 verified obligations, 0 errors, 0 warnings** (`431` project + `144`
     imported functions in `function-inventory.json`).

## Round 5 (2026-12-26) — Phase 4.5 Finding 6: FL-03 Evidence Precision & Cached-vs-Uncached Differential Harness

Following Phase 4.5 remediation review (Finding 6), FL-03 evidence claims and
adapter testing were tightened without weakening caching or modifying verified
Verus proofs:

1. **Removed "unconditional direct resolution" claims (`theorems.json`, `gate.json`, `trusted-assumptions.json`, `reviews.md`, `verification/README.md`, `src/flow_contract/analysis.rs`)**:
   - Replaced inaccurate unconditional-call phrasing with exact documentation of
     how `src/flow_contract/analysis.rs` invokes `flow_lower_checked::resolve`:
     - Direct `port_role` calls on every capability endpoint.
     - Direct `resolve_source_endpoint`, `resolve_sink_endpoint`, and
       `walk_type_path` calls on cache misses over the single per-analysis
       immutable interned `TypeTable` and full un-prefiltered `PlaceTable`.
     - Bounded per-analysis `BTreeMap` cache hits (`validated_paths` keyed by
       `(root_ty, encoded_path)`, `resolved_source_nodes`, `resolved_sink_nodes`,
       `resolved_site_nodes`, and `resolved_effect_nodes`, each capped at
       `crate::limits::flow_contract_nodes().max(1)` with cache-bypass fallback
       to direct calls once full).
     - Empty-path `PlaceTable` probes (`probe_path = Vec::new()`) when a
       non-empty path is already validated in `validated_paths`, unseen-endpoint
       and rejection-diagnostic `walk_type_path` checks, and Rust adapter
       reconstruction of `Seed { node, path }` and `(NodeId, Vec<Seg>)` via
       `decode_path`.
   - Kept `FL-03` (`verified_shared_core`) and `FL-01`, `FL-02`, `FS-01`
     (`verified_reference_model`) strictly distinct.
2. **Recorded explicit `L-A2` FL-03 adapter assumptions (`trusted-assumptions.json`)**:
   - Explicitly recorded cache-key correctness, per-analysis immutable
     `TypeTable`/`PlaceTable` lifetime, `encode_path`/`decode_path` bijective
     segment conversion and error classification, and cached/empty-path-probe
     reconstruction equivalence under `premises.L-A2`.
3. **Added `#[cfg(test)]` cached-vs-uncached differential harness (`src/flow_contract/analysis.rs`, `tests/flow_contract_analysis.rs`)**:
   - Added a test-only differential oracle (zero production overhead; never
     compiled into non-test builds) comparing cached production
     `Resolver::resolve` results against fresh uncached direct
     `resolve_source_endpoint`, `resolve_sink_endpoint`, and `walk_type_path`
     calls over the exact same admitted `TypeTable` and `PlaceTable`.
   - Covers source and sink `Resolved`/`Unseen`/`Rejected` outcomes, repeated
     and distinct paths, direct/mutual/`List`/`Option`/`Union` recursive
     schemas, multi-actor completeness and ordering, invalid paths
     (`UnknownField`, `UnknownVariant`, `NotAList`, `PathNotTraversable`,
     `DepthExceeded`), unseen valid/invalid endpoints, and cache-capacity
     boundaries (including bypass at `flow_contract_nodes()` cap).
   - These tests supply C1 test evidence only and do not formally prove adapter
     equivalence.
4. **Proof preservation**:
   - `crates/flow-lower-checked/` was not modified; all 246 verified Verus
     obligations, 431 project + 144 imported functions in
     `function-inventory.json`, and 23 unique executable mutation negative
     controls in `gate.json` remain unchanged and valid without introducing any
     proof assumptions, suppressions, or bypasses. The Verus gate was not rerun
     because the verified crate snapshot is unchanged; `ledger-check`,
     `cargo fmt --check`, strict `cargo clippy`, and focused `flow_contract`
     unit/integration suites were rerun and passed.

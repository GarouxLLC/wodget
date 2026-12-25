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
     since `src/flow_contract/analysis.rs` calls `flow_lower_checked::resolve`
     unconditionally over the interned admitted schema graph and full
     `PlaceTable`).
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

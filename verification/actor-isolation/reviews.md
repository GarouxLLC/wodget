# Actor Isolation & Unified Broker Review Log (`AI-02..06`, `FM-06..08`)

This log records clean-context independent review rounds for Stage 3
(`crates/actor-broker-checked/`, `crates/fetch-broker-wasm/`,
`src/backends/wasm/dom_shell/caps.rs`, `crates/wodget-ssr/`, and
`verification/actor-isolation/`).

## Round 1 (2026-12-25)

Two independent read-only reviewers audited `AI-02..06` (`s3-rev1-ai`) and
`FM-06..08` + production wiring (`s3-rev1-fm`). Both confirmed zero trust
escapes (`assume`/`admit`/`external_body`/`#[cfg]`/`unsafe`/`axiom`) and
byte-exact JS/Rust neutral-response wire parity, and reported the following
findings (all remediated prior to Round 2):

1. **AI-P1-1 (`lifecycle.rs`)**: `actor_state_unchanged` and `retire_actor`
   `ensures` did not rule out reassigning a retired actor's scopes/invocations
   to another actor `b != a`.
   - *Remediation*: Added reverse-direction quantifiers to
     `actor_state_unchanged` and exact per-slot `old(self)` postconditions to
     `retire_actor`.
2. **AI-P1-2 (`surfaces.rs`, `fetch-broker-wasm/src/unified.rs`)**:
   `admit_dom_op` did not check `NodeOwnership.node_id == target_node_id` or
   `actor_live: bool`.
   - *Remediation*: Added `actor_live: bool` and `target_node_id: usize` to
     `dom_op_admitted`, `admit_dom_op`, `AdmitDomOpInput`, wire codecs, and
     tests.
3. **AI-P1-3 / FM-P2-5 (`verification/actor-isolation/gate.json`)**:
   `required_functions` omitted `LifecycleMachine` exec transitions and 3
   `FM-08` proof lemmas.
   - *Remediation*: Added all 7 `LifecycleMachine` exec methods and all 3
     `FM-08` proof lemmas to `required_functions`.
4. **AI-P1-4 (Ledgers & harness)**: `theorems.json`, `README.md`, and
   `harnesses/release-hardening` unit tests still reflected Stage 0 `pending`
   state.
   - *Remediation*: Reconciled `theorems.json`, `verification/README.md`,
     `docs/contracts.md`, `docs/systems.json`, `.github/` CI coverage, and
     harness tests.
5. **AI-P2-5 / AI-P2-6 / AI-P2-7 (`lifecycle.rs`, `relay.rs`, `gate.json`)**:
   Strengthened `None` branches with exact negated admission preconditions,
   proved writer-visible `seq_num` independence in
   `store_write_zero_reverse_channel`, and expanded `gate.json` from 16 to 22
   Verus-verified negative mutations (all 22 passed the full
   `release-hardening formal --target actor-isolation` gate).
6. **FM-P1-1 (`dom_shell/caps.rs`)**: Direct-broker dispatched mutations
   matching a codeless `not_applied` rule on HTTP 500/502/503 settled to
   `'unavailable'` instead of `'unknown_completion'` and discarded
   `evalRes.settledOutcome`.
   - *Remediation*: Enforced `unknown_completion` whenever
     `isMutation && (evalRes.settledOutcome === 2 || !refusalCode)` across
     direct-broker and capability paths and aligned `hasFailureCode` with
     `rule.completion.code`.
7. **FM-P1-2 & FM-P2-6 (`dom_shell/caps.rs`)**: Malformed rule metadata or
   unknown `completionKind` silently bypassed the verified WASM broker into a
   weaker JS fallback, and `Boolean(r.body_sha256)` treated `""` as absent.
   - *Remediation*: Failed closed inside `evaluateNeutralResponseViaBroker`,
     hardened the legacy JS fallback to validate `verdict`/`completion.tag` and
     reject `applied + failed`, and switched `body_sha256` checks to
     `typeof r.body_sha256 === 'string'`.
8. **FM-P2-3 & FM-P2-4 (`fetch-broker-wasm/src/{broker,unified}.rs`)**:
   Zeroized `self.input[..len]` after `dispatch_validate_credentials` and
   validated output enum tags in `decode_neutral_response_output`.

## Round 2 (2026-12-25)

Two independent clean-context reviewers audited `AI-02..06`, ledgers, CI, and
gate compliance (`s3-rev2-ai`) and `FM-06..08` + production wiring
(`s3-rev2-fm`). Both confirmed all Round 1 Verus proof, spec, negative-mutation,
wire-parity, DOM shell, and `wodget-ssr` findings were closed with zero new
code/proof defects, and reported two documentation/pinning items:

1. **P1-1 (`harnesses/release-hardening/src/inventory.rs`)**:
   `crates/actor-broker-checked/{Cargo.toml,Cargo.lock,src}` was not yet listed
   in `SCOPED_SOURCE_DIRS` / `SCOPED_EXPLICIT_FILES`.
   - *Remediation*: Added `crates/actor-broker-checked/{Cargo.toml,Cargo.lock,src}`
     to `inventory.rs` and its unit test, and regenerated
     `src/providers/neutral/fetch_profile/sources.rs` and
     `verification/actor-fetch/runtime-sources.json` via `fetch-inventory`.
2. **P2-1 (Stale `pending` prose)**: Updated remaining pre-Stage-3 `pending`
   text in `verification/README.md`, `verification/actor-fetch/theorems.json`,
   `verification/production-applicability.md`, and `docs/contracts.md`, and
   added an explicit `validate_credentials_from_input` linear-memory
   zeroization regression test in `crates/fetch-broker-wasm/tests/broker.rs`.

## Round 3 Sign-Off Confirmation (2026-12-25)

Clean-context reviewer `s3-rev3-signoff` independently audited commit `0173110`
(scoped confinement inventory + tamper tests, all 156 pins including all 10
files of `crates/actor-broker-checked/`, reconciled ledgers/contracts/docs,
conditional claim hygiene under `F-A1..F-A6` / `W-A1..W-A5`, and the
`validate_credentials_from_input` linear-memory zeroization test) and reported
**VERDICT: PASS** (`0 P0`, `0 P1`, `0 P2`), re-verifying `cargo fmt --check`,
`registry-check` (52 C1 obligations), `ledger-check` (563 verified Verus
obligations across 3 active gates, 9 crates covered in CI), `release-hardening`
(17/17), `fetch_profile` (3/3), `fetch-broker-wasm` (31/31), and
`actor-broker-checked` (14/14).

## Round 4 External Stage 3 Review Remediation (2026-12-25)

An external review of `feat/stage3-unified-broker` (`3b3a966`) reported two P1
findings and one P2 finding, all remediated and re-verified under the full
`actor-isolation` Verus gate (`215` verified obligations, `25` negative
mutations):

1. **P1 — Admitted plans could exceed the 1 MiB broker ABI budget
   (`dom_shell/caps.rs`, `fetch-broker-wasm/src/unified.rs`,
   `actor-broker-checked/src/neutral_response.rs`)**:
   - *Remediation*: Added Verus-verified batched neutral-response accumulator
     (`EvalBatchAcc`, `empty_eval_batch_acc`, `combine_eval_batch`,
     `finalize_eval_batches`, and exact split-equivalence theorem
     `evaluate_batch_split_equiv`) in `actor-broker-checked`, bounded batching
     (`MAX_NEUTRAL_BATCH_BYTES = 512 KiB`, `MAX_NEUTRAL_BATCH_RULES = 4096`) in
     `dom_shell/caps.rs` and `unified::evaluate_neutral_response_batched`, plus
     a dedicated 20 MiB `broker_neutral_input_ptr` neutral-response ceiling
     (keeping legacy `broker_input_ptr` capped at 1 MiB) plus per-batch
     filtering of guaranteed-unmatchable oversized observed headers/tags and
     exact multi-batch match counting so any compiler-admitted 8 MiB provider
     plan (multi-rule or single-rule) evaluates identically to
     `evaluate_response`.
2. **P1 — `AI-06` did not connect `RelayRouter`'s grant tables to the checked
   flow-graph edges (`actor-broker-checked/src/relay.rs`,
   `fetch-broker-wasm/src/unified.rs`, `verification/actor-isolation/theorems.json`)**:
   - *Remediation*: Added `check_store_grants_covered`,
     `check_invalidation_grants_covered`, `check_app_pref_grants_covered`,
     standalone theorems `routed_store_write_covered_by_flow_graph` and
     `routed_invalidation_covered_by_flow_graph`, and `CheckedRelayRouter`
     owning its checked grant tables privately so every emitted store-write
     recipient and invalidation target is proved to belong to
     `flow_graph_relays`. Added C-ABI export
     `broker_check_routing_tables_covered` over the actual grant tables and
     updated `theorems.json` and `gate.json` (3 new Verus-verified negative
     mutations).
3. **P2 — Malformed verdicts (e.g. `["indeterminate"]`) coerced via
   `hasOwnProperty.call` (`dom_shell/caps.rs`)**:
   - *Remediation*: Enforced strict primitive `typeof ... === 'string'`
     validation on `completionKind`, `r.verdict`, `r.completion.{tag,variant,code}`,
     `r.body_sha256`, and `r.headers` values across broker and fallback paths,
     skipping unmatchable malformed headers and returning canonical broker-derived
     `verdict`/`evalTag`/`settledOutcome` consumed consistently by all callers.

## Round 5 Atomic B06 Store-Write Transaction Admission (2026-12-26)

Added Verus-verified atomic B06 store-write batch admission (`A1 & A4 Broker Plane`)
to `crates/actor-broker-checked/src/relay.rs` and wired the versioned WASM C-ABI
export `broker_route_store_write_batch` plus shared Rust wire/in-process helpers in
`crates/fetch-broker-wasm/`:

- **`RelayRouter::route_store_write_batch` (`AI-05`)**: Enforces full zero-mutation
  preflight (non-empty batch, checked `writes.len() <= max_relay_passes - relay_passes`,
  checked `writes.len() <= usize::MAX - relay_seq`, `live_actors.len() == actor_count`,
  live uniform `writer_actor` across all entries, and per-entry dual-grant match)
  before atomically advancing `relay_seq` and `relay_passes` by `writes.len()` and
  routing every write to sorted live approved recipients. Proves zero broker state
  consumption on `None` and zero reverse-channel dependence via
  `store_write_batch_zero_reverse_channel`.
- **`CheckedRelayRouter::route_store_write_batch` (`AI-06`)**: Proves
  `flow_graph_relays` coverage for every `(write, recipient)` edge across the entire
  admitted batch while preserving existing `route_store_write` and
  `reset_drain_passes` untouched.
- **Negative controls & gate**: Added 4 executable negative-control mutations in
  `verification/actor-isolation/gate.json` (`relay-batch-mutate-before-preflight`,
  `relay-batch-budget-check`, `relay-batch-seq-overflow`,
  `relay-batch-mixed-writer`) and verified the full `--target actor-isolation` gate
  (224 verified Verus obligations, 30 negative mutations).

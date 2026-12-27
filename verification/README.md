# Limited formal subprojects

Owner authorized implementation on 2026-11-17 and extended the scoped Stage 0
authorization on 2026-12-23. The governing requirements are section 4 of
`docs/experimental-alpha-release-spec.md`, RH-04, RH-05, and RH-05F of its
implementation plan, and the Stage 0 prospective obligation ledger below.
**FG-01..07 are verified in the shared graph core**, with two independent
reviews. RH-05 production compiler evidence is complete locally on both
supported targets. **FM-01..05 are verified in the executable fetch reference
model** (`crates/fetch-boundary-checked/`), and **FM-06..08 and AI-02..06 are
verified in the unified actor-broker reference model**
(`crates/actor-broker-checked/`), with independent clean-context reviews and
production integration into `fetch-broker-wasm`, `dom_shell/caps.rs`, and
`wodget-ssr`; `FM-JS` remains conditional on `F-A1..F-A6`. **FL-03 is verified in the shared endpoint-resolution core**
(`crates/flow-lower-checked/src/resolve.rs`, called by
`src/flow_contract/analysis.rs` directly for `port_role` and on cache misses
for `resolve_source_endpoint`, `resolve_sink_endpoint`, and `walk_type_path`
over the per-analysis immutable interned `TypeTable` and full un-prefiltered
`PlaceTable`, with bounded per-analysis `BTreeMap` caches capped at
`flow_contract_nodes()`, empty-path `PlaceTable` probes on already-validated
paths, unseen-endpoint `walk_type_path` validation, and Rust adapter
seed/probe reconstruction tracked under `L-A2`), and **FL-01, FL-02, and FS-01
are verified in the flow-lowering reference model**
(`crates/flow-lower-checked/`), with independent reviews and
`harnesses/release-hardening -- formal --target flow-lower` verification
(246 verified Verus obligations, 23 mutation negative controls, and
same-snapshot release compiler checks). WASM/isolation/flow guarantees remain
conditional on **`L-A1..L-A3`** and **`W-A1..W-A5`** (compiler frontend/bridge,
browser, WASM engine, thin app shell, host/CSP/server authorization, and
unmodeled browser side channels). The scoped exception is in root `AGENTS.md`;
other repository contracts remain C1.

The graph checker establishes `FG-01..04` on arbitrary admitted graphs and
certificates and is the implementation called by the normal compiler. The fetch
model establishes `FM-01..03`; `FM-JS` stays conditional on `F-A1..F-A6`.
Neither result proves lowering completeness, JavaScript refinement,
noninterference, or production security.

Downloaded verifier/source distributions are local-only under `.tools/`; raw
verification outputs are under `.evidence/`. Tool identities and reproducible
commands belong in tracked manifests. No test or empty verifier run establishes
a theorem. Do not change a `pending` status until the complete executable
contract and corresponding theorem verify with the audited toolchain and source
identity.

## Registered family summary

| Family | Crate | Verified Verus obligations | Gate config | Assumptions |
| --- | --- | --- | --- | --- |
| `flow-kernel` | `crates/flow-kernel-checked` | 106 | `verification/flow-kernel/gate.json` | `G-A1..G-A3`, `W-A1..W-A5` |
| `actor-fetch` | `crates/fetch-boundary-checked`, `crates/actor-broker-checked` | 270 | `verification/actor-fetch/gate.json` | `F-A1..F-A6`, `W-A1..W-A5` |
| `actor-isolation` | `crates/actor-broker-checked` | 224 | `verification/actor-isolation/gate.json` | `W-A1..W-A5` |
| `flow-lower` | `crates/flow-lower-checked` | 246 | `verification/flow-lower/gate.json` | `L-A1..L-A3`, `W-A1..W-A5`, `F-A1..F-A6` |

## Registered obligation ledger

| ID | Family | Crate | Status | Scope / target |
| --- | --- | --- | --- | --- |
| `FG-01` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Slice backward closure and path preservation |
| `FG-02` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Certificate closure and reachability coverage |
| `FG-03` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Exhaustive negative-probe graph exclusion |
| `FG-04` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Checked witness finite derivation replay |
| `FG-05` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Composed `decide()`/`decide_rules()` over real sink roots, FG-03 probe exclusion, compatible witness check, and `Lost`/`Unknown`/`Unseen` gating |
| `FG-06` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Transfer algebraic laws (`Control` stickiness, step composition, verified `push_step`/`compact`, 12-segment `Wrap` widening subsumption) |
| `FG-07` | `flow-kernel` | `crates/flow-kernel-checked` | `verified_shared_core` | Certifying byte-table interning injectivity (`check_byte_table_injective`) and per-invocation ghost `work_spent <= limit` bound |
| `FM-01` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | Authority preservation across aliases, closures, handles, and data-only returns |
| `FM-02` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | Reference-machine dispatch grant, identity, lifetime, and request policy |
| `FM-03` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | Finite-trace mediation and transfer across all admitted traces |
| `FM-04` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | Hardened dispatch (`channel <= 2`, `?`/`#`/space path rejection, `check_credential_non_override`), `StreamState` budgets + `browser_eof`, `query_only` SSR mode, and WASM `trust` admission |
| `FM-05` | `actor-fetch` | `crates/fetch-boundary-checked` | `verified_reference_model` | Verified bounded binary wire codec (`wire_core`/`wire_frame` round-trip & trailing-bytes), optional query `'-'`/`'='` injectivity, `unissuable_local_plan()` unsatisfiability, and `step_wire` trace preservation |
| `FM-06` | `actor-fetch` | `crates/actor-broker-checked` | `verified_reference_model` | Unified neutral response evaluator (`evaluate_response`), exact batched split equivalence (`evaluate_batch_split_equiv`), `Applied` != `Failed`, dispatched mutation `Unknown` settlement, and overflow-safe header budget deduction |
| `FM-07` | `actor-fetch` | `crates/actor-broker-checked` | `verified_reference_model` | Host credential header policy pre-validation, post-Issue exact set/ASCII/budget enforcement, and value-oblivious non-leakage (`credential_injection_value_oblivious`) |
| `FM-08` | `actor-fetch` | `crates/actor-broker-checked` | `verified_reference_model` | SSR query-only mediation, strictly monotonic acyclic `EffectDisposition`, non-deferrable security replay errors, approved-read `B06` replay gating, capability pin check, and same-origin `forward_headers` |
| `FM-JS` | `actor-fetch` | `crates/fetch-boundary-checked` | `conditional_unproved` | Conditional SES embed runtime corollary under explicit unproved premises `F-A1..F-A6` |
| `AI-02` | `actor-isolation` | `crates/actor-broker-checked` | `verified_reference_model` | Dual-approved per-actor host-op and application-preference mediation plus injective 8-byte LE preference key encoding (`B08`) |
| `AI-03` | `actor-isolation` | `crates/actor-broker-checked` | `verified_reference_model` | Static slot ownership table uniqueness/non-nesting, live-actor `target_node_id` DOM op admission, and injective `scope_local_id` encoding |
| `AI-04` | `actor-isolation` | `crates/actor-broker-checked` | `verified_reference_model` | Generational lifetime & monotonic revocation (`Ghost<Seq<LifecycleEvent>>` non-resurrection, bidirectional cross-actor frame preservation, non-wrapping counters, 1:1 cancel accounting) |
| `AI-05` | `actor-isolation` | `crates/actor-broker-checked` | `verified_reference_model` | Inter-actor relay router (`B06` atomic batch & single sorted live approved-reader store writes with zero-mutation preflight, monotonic `relay_seq`, per-drain pass reset & zero reverse-channel; `B07` dual-approved late-gated invalidations) |
| `AI-06` | `actor-isolation` | `crates/actor-broker-checked` | `verified_reference_model` | End-to-end broker-to-flow-graph relay soundness bridge (`CheckedRelayRouter` & grant-table coverage over actual `B06`/`B07`/`B08` tables proving every emitted single and batch relay belongs to `FlowGraphRelays`) |
| `FL-01` | `flow-lower` | `crates/flow-lower-checked` | `verified_reference_model` | Typed-IR expression and control-flow lowering soundness (`expr.rs`) |
| `FL-02` | `flow-lower` | `crates/flow-lower-checked` | `verified_reference_model` | Actor state, derived value, action statement, ungranted capture, two-pass awaiting `For`, and shared-store lowering soundness (`actor.rs`) |
| `FL-03` | `flow-lower` | `crates/flow-lower-checked` | `verified_shared_core` | Source and sink endpoint lowering completeness, `port_role` partitioning, finite bounded recursive type-path traversal, exact actor bijection, and justified rejection (`resolve.rs`; direct `port_role` + cache-miss calls over immutable per-analysis tables, with bounded memoization, empty-path probes, and adapter reconstruction under `L-A2`) |
| `FS-01` | `flow-lower` | `crates/flow-lower-checked` | `verified_reference_model` | End-to-end flow-exclusion composition combining `FL-01..03`, certificate exclusion, and abstract `vm_core` stepping (`compose.rs`) |

## Completion ledger

| Requirement | Status |
| --- | --- |
| Scoped repository authorization and prospective obligations | Recorded (2026-11-17; Stage 0 extension 2026-12-23) |
| Pinned Verus/Rust/vstd/SMT identity gates on Windows and Linux | Passed locally on both supported targets |
| Graph declarative semantics and transfer/probe executable correspondence | Verified and independently reviewed |
| Checked public graph boundary, slice/solution/witness contracts, FG-01..04 | Verified and independently reviewed; 55 obligations on Windows/Linux |
| Actual compiler integration; no unverified success path | Wired into normal kernel; RH-05 supported-target gates and reviews complete |
| Independent oracle and core mutation/negative controls | Passed on Windows and Linux |
| Complete compiler evidence export and application corpus | Complete locally on Windows/Linux; 16 paired cases, representative CRM measurement and two review/fix rounds |
| Fetch policy, authority/lifecycle machine, FM-01..03 | Verified and independently reviewed; 56 obligations on Windows/Linux |
| Production effect-plan validation and profile eligibility | Unconditional shared checker call; same-snapshot ordinary compiler builds and closed applicability report |
| F-A1..F-A6 and W-A1..W-A5 assumption ledgers and observed Chromium correspondence | Documented unproved premises (`actor-fetch/trusted-assumptions.json`, `actor-isolation/trusted-assumptions.json`); 40 fetch and 8 graph Chromium runs passed locally |
| Declarative per-family `gate.json` harness, sharded CI formal matrix, and fast `ledger-check` | Implemented in `harnesses/release-hardening` and `.github/workflows/ci.yml` |
| Trust/selection/build-identity audit and negative controls | Passed locally; remote CI matrix jobs defined |
| Two consecutive clean-context review/fix rounds per implementation stage | Complete for graph core, RH-05 and RH-05F |

Publication, licensing choices and release tags are not authorized by the request
to implement the models. Their separate release-plan gates remain separate.

## Commands

Run the fast, non-Verus verification ledger and CI coverage check locally or in CI:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
```

Run a declarative per-family Verus gate (each with a fresh output directory):

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-kernel . VERUS NEW_OUTPUT
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-fetch . VERUS NEW_OUTPUT
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-isolation . VERUS NEW_OUTPUT
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-lower . VERUS NEW_OUTPUT
```

Legacy aliases `formal . VERUS NEW_OUTPUT` (`flow-kernel`) and
`fetch-formal . VERUS NEW_OUTPUT` (`actor-fetch`) remain supported.

## Current evidence, not release acceptance

The graph core has passed 55 verifier obligations on Windows and Linux with
Verus `0.2026.11.02.8bf68ee`, Rust `1.99.1`, and Z3 `4.16.0`. Its same-source
Cargo tests include all 512 directed graphs
on three nodes under identity/control edge modes, malformed certificates,
exhaustion, conservative extra facts, forged witnesses and field/widening cases.
The exhaustive small-graph oracle is limited to two source IDs, empty field paths
and a control bit. A separate independent oracle now covers 34,476 ordered
transfer cases, 2,601 compatibility pairs, 11/12/13/32-segment inputs and thirteen
128-node graphs. All nine core tests pass on Windows and Linux.

The default compiler depends on this crate and the kernel delegates transfer,
probe compatibility, slice checking, solution checking and final witness replay
through `src/flow_contract/verified_bridge.rs`. No proof-tool process is launched
by ordinary compiler builds or checks. This adapter is unproved; RH-05 supplies
the required integration evidence and negative controls. Mere linking would not
establish that obligation.

`harnesses/release-hardening` implements declarative whole-crate verification
driven by per-family `verification/<family>/gate.json` manifests with pinned tool
file identities, a parsed-source audit, project/imported function inventories,
source snapshots and mandatory negative controls (false postcondition,
project assumption, mutations of actual checked executable code, and a nested
configuration that verifies differently from ordinary Cargo). Both platforms
have built optimized production compiler binaries from the verified snapshot;
reports record resolved Cargo targets/features and hashes of the binary and
checked libraries. The gate rejects alternate manifests, build scripts, Cargo
configuration and dependency overrides. First-round findings in macro traversal
and Cargo target identity were fixed before the clean second review.
See `flow-kernel/README.md` for the exact trusted base and
unproved production bridges. Its report explicitly does not claim release
acceptance. GitHub Actions CI defines sharded per-target formal matrix jobs; a
remote CI run is not claimed. The actor-fetch model has its separate evidence below.

RH-05 now has an opt-in recorder at the actual analysis boundary, strict data-only
replay through the shared checker, sixteen synthetic capability cases, output
parity checks, and two Chromium correspondence tests (eight runs). See
[compiler evidence](flow-kernel/compiler-evidence.md) and its portable validation
record. Matching supported-target gates and two clean-context review/fix rounds
close RH-05. The formal driver builds instrumented/uninstrumented compiler runners
from its immutable snapshot and compares dependency selections. No lowering or
JavaScript proof follows from their sixteen successful application cases.

RH-05F now includes the ordinary-compiler effect-plan call, a closed runtime
applicability report, an exact verifier function inventory and thirteen negative
controls. Both final supported-target gates passed 56 obligations (including
`O(1)` incremental `Machine::new/step/reset` and `machine_trace_mediation`/
`transfer` lemmas over `Ghost<Seq<Observation>>`), ordinary compiler builds and
sixteen paired graph cases. The graph regression gates passed 55 obligations and
their four controls on both targets.

The final Chromium gates passed forty fetch runs and eight graph runs, each bound
to source identities and the observed browser identity. Earlier startup,
navigation and teardown failures were not counted as passes; the final complete
rerun passed. Fresh per-run validation reports are generated by
`harnesses/release-hardening` in hosted CI; see the
[coverage map](actor-fetch/coverage.md) and [two review rounds](actor-fetch/reviews.md).
The first review led to stronger historical lifecycle and data-only transfer
contracts; the second found no substantive issues.

See [production applicability](production-applicability.md) for the
exact distinction between a production-used checker and executable reference
semantics, [SES runtime premises](actor-fetch/trusted-assumptions.json) for
`F-A1..F-A6`, and [WASM confinement premises](actor-isolation/trusted-assumptions.json)
for `W-A1..W-A5`.

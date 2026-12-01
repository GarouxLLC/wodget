# Production compiler correspondence (RH-05)

RH-05 is complete locally on Windows/Linux, including both independent review/fix
rounds. FG-01..04 remain the verified shared graph-core theorems. This document
does not extend their scope to lowering or to the browser. Fresh per-run validation
reports are produced by `harnesses/release-hardening formal` in hosted CI; no
release acceptance or actor-fetch theorem is claimed.

## What connects the proof to compilation

The ordinary compiler has an unconditional dependency on `flow-kernel-checked`.
`kernel.rs` delegates transfer, path compatibility, slice checks, solution checks
and witness replay through `verified_bridge.rs`. The analysis retains the exact
numeric graph, symbol table, seeds, slice and certificate that passed the checker;
negative queries and positive witnesses use that retained object. Rejected or
exhausted checks cannot yield a rule result. No-contract compilation does not
perform flow-contract analysis.

`release-evidence` enables observation only. The public development entry point
`check_profile_with_evidence` calls the same private compiler function as
`check_profile_with_contract`. A caller-owned `Capture` observes that invocation;
it does not rerun lowering, substitute another solver or project out intermediate
nodes. Capture failure invalidates the evidence artifact without changing compiler
admission. No public command, emitted application format, provider-neutral
acceptance rule or runtime labeling mechanism changes.

`harnesses/flow-evidence` links the production compiler. It is separate from the
Verus/audit driver so audit-parser feature unification cannot change the compiler's
dependency graph. The formal driver snapshots its sources and the synthetic corpus
along with the complete production source. After universal verification and the
ordinary release build, it builds this runner twice, with and without recording,
in fresh release target directories. Cargo metadata must select the same compiler
packages, targets, dependencies and features, except the root export feature.
The checker itself has no selectable features. Both runners execute all sixteen
required cases; the driver compares rule/diagnostic/work outcomes and emitted
bundle hashes, then binds evidence to the observed executable and verified source
snapshot. Changed inputs, stale build artifacts, incomplete cases and mismatched
identities fail the gate.

These hashes provide reproducibility and mismatch detection. They are not
authentication, independent proof terms or evidence that a compiler lowering
translation is correct.

## Evidence format v1

`flow-kernel-evidence-v1` is an internal data-only format with model identifier
`flow-kernel-model-v1`. It records:

- Build ID, source/module hashes, source-AST/policy/contract hashes, profile and
  asset-delivery choice, asset snapshot hashes, compiler/checker source hashes,
  and admitted IR/AST/policy/binding/schema fingerprints.
- The actual complete string-valued graph, numeric checker graph, stable typed
  node-to-place correspondence, lowering overflow/ungranted/instantiation state,
  and all endpoint resolutions, including unused and unresolved endpoints.
- Each actual propagation's seeds, roots, full slice, ordered solver facts and
  causes, numeric certificate facts and lookup hints, queried probes and replayed
  witnesses. Aggregated capability selectors retain every actor occurrence.
- Compiler analysis status, diagnostic code and work counts. Unsupported,
  unresolved, incomplete and not-requested cases are distinct from exclusions.

JSON uses compact UTF-8, recursively sorted object keys, existing vector order,
and serde_json string escaping. Decoding first enforces byte, value-count and
depth limits, then closed fields/tags, then equality with canonical re-encoding.
Duplicate/unknown members, unknown versions, alternate numeric spellings, malformed
indices and lossy decoding are rejected. Names are data; no proof/source program
is generated from them.

Limits are 512 MiB serialized bytes and 32 million JSON values. Capture reserves
space before retaining producer graph/fact/query copies and checks the final
artifact size. Replay has an aggregate 50-billion-unit work allowance in addition
to the shared checker's one-billion-unit per-certificate allowance. These are
generous maintainer-artifact limits, not language limits or wall-clock/memory
guarantees. The external driver also bounds each corpus process to five minutes.
Exhaustion never produces application certification. A representative legacy CRM
relation (`list_companies` delivery to `update_company` argument) produced 1,890
nodes, 50,941 edges, 15,068 facts, 564,829 applications and 14,805,216 serialized
bytes (2.76% of the byte limit), with the expected violation and replayed witness.
After the round-one accounting fix, a debug run took about 10.9 seconds for checking
and capture and 12.3 seconds for encoding/replay. This is one relation, not worst-case
headroom for every CRM contract or a runtime performance guarantee. The explicit
`evidence::measure_crm_evidence_headroom` test reproduces it. Timing depends on
concurrent build load; the earlier run took about 19 seconds in each phase.

## What replay establishes and what it trusts

Replay verifies exact structural agreement between the exported string graph and
numeric graph, symbol identity and segment kinds, seeds, candidate facts and
slice. It executes the same verified certificate checker. Negative queries must
lie inside its accepted slice and exclude every selected source; positive queries
must have a seed-derived witness reaching a compatible requested probe. Rule
results must agree with recorded queries, including relevant lost/unknown checks.
Capability resolution is checked against the complete recorded place map. Only
complete capability-to-capability rules are listed as application graph results.

The source snapshot, export hook, decoding, endpoint resolution, place map and
string/numeric bridge remain reviewed/tested C1 code. A coherent graph that omits
a real browser dependency can pass every graph check. The existing core mutation
test deliberately demonstrates a disconnected graph with a valid exclusion.
Universal graph verification cannot detect a missing lowering edge; the required
compiler/browser correspondence cases are separate test evidence for that gap.

## Reproduction and current tests

Run from the repository root, using a new output directory each time:

```text
cargo test --locked --features release-evidence --test flow_contract_analysis evidence::
cargo run --locked --manifest-path harnesses/flow-evidence/Cargo.toml --features evidence -- fixtures/verification/flow-kernel/corpus.json target/flow-evidence-on
cargo run --locked --manifest-path harnesses/flow-evidence/Cargo.toml -- fixtures/verification/flow-kernel/corpus.json target/flow-evidence-off
cargo test --locked --test browser flow_evidence_browser:: -- --ignored --test-threads=1
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal . PATH_TO_PINNED_VERUS NEW_OUTPUT
```

The focused suite adds malformed metadata, symbol, capture-bound and reentrancy
regressions alongside the fixture cases. Fixture regeneration and CRM measurement
are explicit ignored utilities; the required fixture equality test is not ignored.
The corpus includes direct and transitive deliveries, occurrence control, shared
state, sibling field separation, shared capabilities, streams, focus-directed
activation and reference eligibility, each with flow/separation variants. Two
Chromium tests passed eight concrete runs with capability-seeded delivery. They
compile negative examples without their forbid contract to observe the concrete
effect; ordinary compilation without a contract remains the established API.
The test host replaces only synthetic provider delivery and OS clipboard effects;
native keyboard dispatch, focus and reference behavior remain browser operations.

The application runner alone reports `application_evidence_only`. Formal
acceptance additionally requires the matching universal verification/build gate,
both supported targets, and two consecutive independent review/fix rounds.

The final Windows and Linux gates each verified 55 obligations, rejected four
negative controls, built the ordinary release compiler and both isolated runners,
and passed all sixteen paired corpus cases. All 317 recorded source identities
match between targets and the working tree. Reports include the actual compiler,
checker and runner artifact hashes and each captured graph artifact's identity.
The portable validation record retains these identities without local Cargo paths.
The 21 kernel/capture/replay tests passed on both targets; the focused integration
suites recorded 150 passing cases per target. Windows Chromium supplied the two
browser cases/eight runs; these are correspondence tests, not proofs. Scoped
Clippy, formatting and the 41-entry C1 registry check passed. CI requires provisioned
Chromium as well as the pinned verifier. Historical RH-04 tool-selection and
validation records are preserved; this document and the ledger give current status.

## Review round one

A clean-context reviewer found three P2 issues: retained certificate lookup tables
were not reserved by capture; replay accepted contradictory diagnostic/work/budget
metadata; and CI omitted the feature-enabled adversarial tests and browser cases.
Fixes reserve every retained run collection and the numeric graph before copying,
validate completed diagnostic/work counts and per-run solver budget from the
actual retained data, and wire both feature-enabled tests and an explicit Rust
Chromium discovery/execution gate into supported-target jobs. Small-limit capture
tests and contradictory-metadata mutations cover the findings. The fixes passed
20 kernel/capture tests, 150 analysis/coverage/schema cases and the explicit
Chromium gate before round two began. No checker bypass was identified by that review.

## Review round two

A second clean-context reviewer found that positive-query accounting omitted the
whole-graph and seed scans performed on every public witness-check call. Repeated
short witnesses over a large mostly irrelevant graph could exceed the aggregate
work allowance. The fix charges those scans and seed/final path lengths before
each call, and uses the seed path's width when accounting for transfer work.
A small-budget regression covers repeated one-edge witnesses over 2,047 irrelevant
self-loop edges, plus zero-edge replay. The reviewer confirmed the counterexample
is closed by inspection. Twenty-one kernel/capture/replay tests and 150 focused
integration cases passed after this fix. No other actionable finding was reported.
The two reviews examined code; their conclusions do not replace universal
verification or the final same-snapshot builds.

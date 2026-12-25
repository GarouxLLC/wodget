# Applying formal results to the production compiler

This is the applicability contract for the scoped formal work, not a whole-compiler
correctness claim. A proof about a separately maintained algorithm is insufficient.
The proved executable must be the implementation selected and called by ordinary
compilation, and the claim must retain every unproved boundary around that call.

| Result | Ordinary production execution | Remaining boundary |
| --- | --- | --- |
| FG-01..07 graph results | `src/flow_contract/kernel.rs`, `verified_bridge.rs`, and `evidence/replay.rs` call `flow-kernel-checked`; accepted slices, certificates, composed `decide()`/`decide_rules()`, transfer compaction, interning injectivity, and witnesses are retained and used for actual contract decisions. | Source-to-graph lowering and endpoint selection remain C1 (`FL-01..03`, `FS-01` pending). A sound checker cannot find a dependency omitted from its input graph. |
| Checked fetch effect-plan admission | `src/providers/neutral/admission.rs::approve` unconditionally calls `fetch_effects::check`, which calls `fetch-boundary-checked::effect_plan::check_plan` before constructing `Approved`. | Requirements collection, independent policy conversion and effect classification are C1. The checker proves the supplied effects are allowed; it does not discover omitted effects. |
| FM-01..05 authority, dispatch, streaming, and wire codec | The ordinary Rust build compiles executable reference semantics (`fetch_broker_wasm.wasm` and `wodget-ssr` compile `Machine::step`, `wire_core`/`wire_frame`, and `query_only` unmodified). | Actual browser/SSR execution is related by the unproved `F-A1..F-A6` (SES) or `W-A1..W-A5` (WASM) premises. Linking this crate does not prove the emitted JavaScript/WASM shell refines these semantics. |
| FM-06..08 & AI-02..06 unified actor broker | `crates/actor-broker-checked/` (215 Verus obligations, 25 negative mutations) compiles unmodified into `crates/fetch-broker-wasm/` (9 additive C-ABI exports including `broker_neutral_input_ptr` and `broker_check_routing_tables_covered` + `dom_shell/caps.rs` batched delegation) and `crates/wodget-ssr/` (`evaluate_neutral_response`, credential header validation, monotonic `EffectDisposition`, query-only classification, replay error classification, same-origin `forward_headers`, and capability pin checks). | WASM actor isolation, broker mediation, and SSR guarantees remain conditional on explicit unproved premises `W-A1..W-A5` (WASM engine, unproved single-actor VM, thin app shell, host/CSP/server authz, and unmodeled browser side channels). |
| FM-JS | Conditional corollary for eligible provider-neutral SES embed executions with exclusively confined adapters, injected or bundled. | SES, lowering, runtime refinement, host behavior, platform correctness and attribution premises (`F-A1..F-A6`) remain explicit. Static, trusted-host and mixed execution are excluded. Not an all-network theorem. |
| Stage 5 prospective family (`FL-01..03`, `FS-01`) | Registered prospectively with status `pending`; no Verus proof or checked crate is claimed verified yet. | Remain C1 test evidence only until `crates/flow-lower-checked/` verifies; future lowering/flow guarantees remain conditional on `L-A1..L-A3`, `W-A1..W-A5`, and `F-A1..F-A6`. |

## Build identity gate

The Rust release-hardening driver snapshots the complete production source,
compile-time assets, checked crates, lockfiles and evidence runner. It verifies the
checked source in that snapshot and builds the ordinary release compiler from the
same snapshot. Both checked crates must be unconditional local dependencies with
the exact reviewed `src/lib.rs` targets, no selectable features, no replacement
dependencies, no build scripts and no unreviewed Cargo configuration.

The gate checks tool identities, parsed source trust rules, the complete verifier
function inventory and whole-crate results. It rejects project assumptions and
executable/proof configuration divergence. Negative controls must also show that
false postconditions and relevant executable mutations fail. For fetch, the
mutations remove actor identity, independent approval, invocation retirement and
ambient-authority rejection separately. Additional mutations remove the actual
cancellation, completion, disposal, generation and one-shot state updates, and
the return/delivery data-only check. Historical lifecycle predicates and successful
transfer contracts must reject these defects; checking a dispatch's self-reported
live flags alone is insufficient.

Cargo metadata and emitted artifact records bind the compiler executable and both
checked libraries to that snapshot. Recording-enabled and ordinary compiler runners
must have matching dependencies and outcomes for the required graph corpus. Any
source change during the gate fails it. A successful run applies to those recorded
inputs, not automatically to a later commit, compiler binary or browser bundle.
Hashes detect mismatch; they do not authenticate a hostile compiler or prove a
translation correct.

Commands, each with a fresh output directory (declarative per-family `verification/<family>/gate.json` configs drive verification, negative mutations, and optional correspondence suites; CI runs them in a sharded per-target matrix):

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
cargo run --locked --offline --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-kernel . VERUS OUTPUT
cargo run --locked --offline --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-fetch . VERUS OUTPUT
cargo run --locked --offline --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-isolation . VERUS OUTPUT
```

Legacy aliases `formal . VERUS OUTPUT` and `fetch-formal . VERUS OUTPUT` remain supported.

The fetch gate also runs graph corpus parity, which is useful build evidence but
does not substitute for fetch-specific browser correspondence or reviews.

## Application and runtime identity

Provider-neutral emitted bundles include `fetch-mediation.profile.json`. The
closed report records the execution/profile, approval digest, selected provider
identities and trust/delivery modes, compiled source fingerprints, bundle entry
fingerprints and `F-A1..F-A6` (SES) or `W-A1..W-A5` (WASM). The surrounding bundle manifest hashes this report too.
`applicable_conditional` means the selected shape is a candidate for the conditional
claim; it does **not** mean all formal gates, reviews or host obligations have passed.
Unknown source inventory yields `incomplete`; excluded execution modes yield
`ineligible`. Compiling or running excluded modes remains possible without this claim.

The runtime inventory is compiled into the emitter and compared to reviewed source
pins over the scoped fetch, WASM, SSR, and admission confinement surface (root
manifests/toolchain, pinned SES runtime and license, the seven checked/WASM/SSR
confinement crates including `crates/actor-broker-checked/` and `crates/wodget-ssr/`, `src/runtime/**`,
`src/providers/{mod,host,wire}.rs`, `src/providers/neutral/**`, `src/boundary/**`,
`src/backends/wasm/**`, core `src/backends/web/{mod,embed,javascript,bootstrap,dom,patch,host,host_adapters,services,html,navigation,navigation_runtime,static_execution}.rs`,
`src/limits.rs`, `src/language/{check,authority}.rs`, `src/server.rs`, `src/main.rs`,
and `src/flow_contract/{verified_bridge.rs,kernel.rs}`). A newly added Rust source in
any of these security-critical directories must also appear in the inventory; the
fail-closed completeness test checks this while avoiding churn from unrelated
compiler passes (parser, lexer, formatter, value formatting, CSS/styles, site). Regenerating pins creates candidate metadata,
not review approval. The strict report reader validates structure and consistency,
not authenticity or JavaScript refinement. Consumers must join the report's
identities to a successful gate and to the actual bundle/provider/host they run.

Browser correspondence instruments specified boundary observation sites, preserving
the original and instrumented module hashes. Tests compare native fetch calls,
Chromium network observations and a synthetic loopback server against the reference
machine, using the application's emitted requirements and independently supplied
operator policy. Concrete URL, method, credential mode, headers and body must be
checked rather than replacing observations with compliant model inputs. This is
test evidence for the mapping; it is not an unmodified-binary execution claim or a
proof of all JavaScript traces.

## Current acceptance

RH-04/RH-05 have historical completed graph-core and compiler-evidence records.
RH-05F's scoped implementation and local evidence are complete: supported-target
formal/build/parity gates, the adversarial Chromium corpus and two consecutive
independent review/fix rounds passed. Hosted CI runs of
`harnesses/release-hardening` emit per-run validation reports binding the exact
sources and artifacts. This does not discharge F-A1..F-A6 or grant
release/production acceptance. The authority for status is
[`README.md`](README.md), not the presence of this document or a generated report.

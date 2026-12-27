# Formal models and proof progress

[Guide index](README.md) · [Authority and information flow](security.md) · [SSR and AOT compilation](ssr-and-aot.md)

Wodget combines deterministic Rust compiler checks with **scoped, machine-checked
Verus proofs** over the security-critical kernels that enforce information-flow
contracts, network mediation, and per-actor isolation.

This page explains what Wodget aims to prove, which formal models are verified today,
which premises remain explicitly unproved, and what is planned next.

---

## What we aim to prove (and our trust boundary)

Wodget's verification goal is to establish strong, machine-checked guarantees for
**information flow** and **actor isolation** for untrusted `.wodget` application code
against a trusted operator policy and flow contract, **conditional on the explicit
premise that the browser, its WebAssembly engine, the thin DOM app shell, and server-side
authorization operate as specified**.

We explicitly do **not** attempt to verify the browser, JavaScript engine, WebAssembly
JIT, Rust-to-WASM compiler, or side-channel absence. Instead, we shrink the unverified
trusted computing base (TCB) by:

1. Compiling the **exact same executable Rust source** checked by Verus into the
   production compiler and `fetch_broker_wasm.wasm` (no separate paper specification
   drifting from code).
2. Isolating untrusted actor execution in per-actor WebAssembly linear memories with
   zero ambient imports.
3. Gating every formal family in CI with pinned Verus/Z3 digests, executable mutation
   negative controls (confirming injected bugs actually fail verification), and source-pin
   inventories checked by `ledger-check`.

---

## Current proof progress (854 verified Verus obligations)

Four Verus verification families are active in CI today, covering **25 registered
obligations** (24 verified, 1 conditional unproved corollary `FM-JS`) totaling **854
verified Verus obligations**:

| Family | Crate | Verified Verus obligations | Status | What is proved |
| --- | --- | ---: | --- | --- |
| **`flow-kernel`** (`FG-01..07`) | [`crates/flow-kernel-checked`](../../crates/flow-kernel-checked/Cargo.toml) | **106** | `verified_shared_core` | Backward slice closure, certificate reachability coverage, exhaustive negative-probe exclusion, witness replay, composed `decide()`/`decide_rules()` with `Lost`/`Unknown`/`Unseen` gating, transfer algebra (`Control` stickiness, `Wrap` widening), byte-table interning injectivity, and per-invocation work bounds. Called unconditionally by the production compiler. |
| **`actor-fetch`** (`FM-01..08`) | [`crates/fetch-boundary-checked`](../../crates/fetch-boundary-checked/Cargo.toml), [`crates/actor-broker-checked`](../../crates/actor-broker-checked/Cargo.toml) | **270** | `verified_reference_model` | Authority preservation & data-only returns (`FM-01`), per-actor dispatch grants/identity/lifetimes (`FM-02`), finite-trace mediation (`FM-03`), hardened URL/path/stream/trust admission (`FM-04`), bounded binary wire codec round-trip (`FM-05`), unified neutral response evaluation & batched split equivalence (`FM-06`), value-oblivious credential header policy (`FM-07`), and SSR query-only mediation & `B06` replay gating (`FM-08`). Compiled directly into `fetch_broker_wasm.wasm` and used in `wodget-ssr`. |
| **`actor-isolation`** (`AI-02..06`) | [`crates/actor-broker-checked`](../../crates/actor-broker-checked/Cargo.toml) | **232** | `verified_reference_model` | Dual-approved per-actor host-op and preference mediation (`AI-02`), static slot ownership uniqueness/non-nesting & live-actor DOM target admission (`AI-03`), generational lifetime & non-resurrection with 1:1 cancel accounting (`AI-04`), atomic batched & single `B06`/`B07` inter-actor relay routing with sorted approved-reader lookup and zero-mutation preflight (`AI-05`), and broker-to-flow-graph relay coverage proving every emitted relay belongs to `FlowGraphRelays` (`AI-06`). |
| **`flow-lower`** (`FL-01..03`, `FS-01`) | [`crates/flow-lower-checked`](../../crates/flow-lower-checked/Cargo.toml) | **246** | `FL-03`: `verified_shared_core`; `FL-01`, `FL-02`, `FS-01`: `verified_reference_model` | Shared endpoint resolution (`FL-03`: `port_role` partitioning, bounded recursive type-path traversal, exact actor bijection, called by `src/flow_contract/analysis.rs`); typed-IR expression & control-flow lowering soundness (`FL-01`), actor/derived/action/store lowering soundness (`FL-02`), and end-to-end flow-exclusion composition over abstract `vm_core` stepping (`FS-01`). |

### Distinction between `verified_shared_core` and `verified_reference_model`

- **`verified_shared_core` (`FG-01..07`, `FL-03`):** The verified Rust crate is called
  directly by the production compiler's flow-contract checker on every checked run,
  including `schema_version: 2` `allow_only` restrictions (which lower against the
  closed outward-sink universe into complement forbidden-sink probes verified by
  `FG-01..07` and recorded for independent `FG-05` evidence replay; the complement
  expander itself remains unproved C1 adapter logic alongside lowering under `L-A2`
  and `G-A1..G-A3`).
- **`verified_reference_model` (`FM-01..08`, `AI-02..06`, `FL-01..02`, `FS-01`):**
  The executable Rust model is verified in Verus and compiled directly into
  `fetch_broker_wasm.wasm` / `wodget-ssr` (for `FM`/`AI`) or verified against an
  abstract typed-IR semantics (for `FL-01..02`/`FS-01`), while the correspondence to
  the surrounding host shell, production lowering pass, or actor VM remains covered by
  explicit assumption ledgers and differential tests rather than an end-to-end proof.
- **`conditional_unproved` (`FM-JS`):** The legacy SES embed runtime corollary remains
  conditional on `F-A1..F-A6`.

---

## Explicit unproved premises

No whole-browser, whole-compiler, JavaScript-refinement, or production-security claim
follows from the scoped proofs above. Guarantees remain conditional on tracked
assumption ledgers under [`verification/`](../../verification/README.md):

| Assumption set | Scope | Unproved premises |
| --- | --- | --- |
| **`W-A1..W-A5`** | WebAssembly & actor isolation | Browser & WebAssembly linear-memory isolation; trusted Rust-to-WASM compilation; thin DOM app shell (`dom-shell.mjs`) transport/DOM fidelity; intact bundle, CSP, host delivery, and server-side authorization; unmodeled browser side channels (timing, layout, memory exhaustion). |
| **`F-A1..F-A6`** | Fetch & legacy SES embed | SES compartment confinement, frozen intrinsics, host broker/fetch adapter fidelity, intact artifacts, server authorization, and unmodeled side channels. |
| **`L-A1..L-A3`** | Flow-lowering correspondence | Compiler frontend/AST-to-IR fidelity, per-analysis `FL-03` memoization/adapter bridge (`L-A2`), and correspondence between `flow-lower-checked` abstract lowering and the production lowering pass. |
| **`G-A1..G-A3`** | Flow-kernel integration | Compiler graph construction inputs, contract parsing, and Rust/toolchain execution. |

---

## What is planned next (Stages 6–7)

| Milestone | Planned verification work |
| --- | --- |
| **Stage 6** | Close the production correspondence gap for `FL-01`, `FL-02`, and `FS-01` (either executing verified lowering directly in production or checking explicit graph correspondence), verify transactional actor-VM state/relay semantics across action/await boundaries, and discharge prospective `allow_only` formal obligations (monotonicity `A ⊆ B => Forbidden(B) ⊆ Forbidden(A)`, closed outward-sink complement soundness including `DirectEffect` and `RequestOccurrence`/`RequestPayload`/`RequestListStructure` separation, and canonical selection equivalence). |
| **Stage 7** | Extend flow and isolation assurance to full AOT-compiled per-actor WebAssembly modules and end-to-end SSR/hydration boundary correspondence (still keeping browser, WASM engine, Rust-to-WASM compiler, and thin host shell as explicit premises `W-A1..W-A5`). |

---

## Reproducing verification checks locally

Ordinary builds and usage never require Verus or Z3. Maintainers can run the fast
non-Verus ledger and CI coverage check:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
```

To execute any per-family Verus gate (proof verification + mutation negative controls +
same-snapshot compiler parity) with the pinned Verus toolchain:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-kernel . PATH_TO_VERUS target/formal-flow-kernel
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-fetch . PATH_TO_VERUS target/formal-actor-fetch
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-isolation . PATH_TO_VERUS target/formal-actor-isolation
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-lower . PATH_TO_VERUS target/formal-flow-lower
```

See [`verification/README.md`](../../verification/README.md) for the authoritative
obligation ledger, gate manifests, and assumption JSON files.

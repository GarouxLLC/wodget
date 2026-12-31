# SSR, per-actor isolation, and AOT compilation

[Guide index](README.md) · [Build and integration](building.md) · [Formal models and proofs](formal-verification.md)

Wodget's primary compilation target (`compile-wasm` / `compile-wasm-embed`) compiles
actors to deterministic `WIR1` binary IR executed inside zero-dependency WebAssembly
instances, mediated by the Verus-verified WebAssembly broker (`fetch_broker_wasm.wasm`)
and mounted by a thin, tree-shaken DOM shell (`dom-shell.mjs`).

This chapter covers four related capabilities:

1. **Per-actor WebAssembly isolation** (on by default).
2. **Static layout skeletons, named surfaces, and headless actors**.
3. **HTML streaming SSR, build-time prerendering, and strict hydration receipts**.
4. **The roadmap toward full ahead-of-time (AOT) compilation**.

---

## Per-actor WebAssembly isolation (default)

By default, multi-actor `compile-wasm` and `compile-wasm-embed` builds isolate each
actor in its own WebAssembly linear memory:

- **Per-actor WIR slices (`actor-0.wir` .. `actor-<n-1>.wir`):** Each actor receives
  only its own compiled IR slice, pinned by SHA-256 digest and byte length in
  `manifest.json`. No aggregate `app.wir` is emitted in isolated mode.
- **Dedicated linear memory per actor:** Each actor instantiates `actor_wasm_runtime_core.wasm`
  (or `actor_wasm_runtime.wasm` when that actor uses the document engine) with its own
  linear memory and `0` ambient imports.
- **Broker-mediated cross-actor relays:** Shared-store writes (`B06`) and query
  invalidations (`B07`) never bypass the broker. Actors emit explicit transaction
  batches (`tx_id`), which `fetch_broker_wasm.wasm` validates atomically against the
  compiled grant tables (`AI-05` / `AI-06`) before delivering batched updates to live
  approved readers.
- **Deterministic lifecycle teardown:** Disposing a mounted handle (`handle.unmount()`)
  deterministically retires actors and broker state, clears strong references to WASM
  instances and linear memories (even if callers retain the disposed handle for
  `getStats()`), clears `globalThis.__WODGET_WASM__` on identity match, and reports
  browser WASM memory allocation failures with a stable `WASM_MEMORY_ALLOCATION_FAILED`
  diagnostic.
- **Explicit shared opt-out:** Pass `--no-per-actor-isolation` (with a build warning) to
  emit the legacy single-VM `app.wir` bundle when targeting environments with tighter
  per-tab WebAssembly memory reservation budgets.

---

## Static layout skeletons, named surfaces, and headless actors

Actors define **security and memory boundaries**, while visual regions can be composed
independently through static layout skeletons:

- **Static layout skeleton (`layout { ... }`):** Declares fixed, non-nested host slots
  at compile time so multiple visual regions from one actor (or distinct actors) mount
  into predictable DOM attachment points without granting cross-actor DOM access.
- **Named actor surfaces (`view name { ... }`):** Allows a single actor to render into
  multiple named slots inside one linear-memory boundary instead of splitting into extra
  actors purely for layout placement.
- **Headless actors (`headless actor Name { ... }`):** Runs background state, shared-store
  coordination, or mediated capability effects with zero DOM surface.
- **Runnable example:** See [`examples/layout-slots/app.wodget`](../../examples/layout-slots/app.wodget)
  and [`examples/layout-slots/policy.json`](../../examples/layout-slots/policy.json)
  for a complete multi-surface and headless-actor application.

---

## HTML streaming SSR and build-time prerendering

Pass `--enable-ssr` to `compile-wasm` or `compile-wasm-embed` to emit an SSR-capable
bundle with `stream-swap.mjs` and hydration support in `dom-shell.mjs`:

```text
cargo run --locked -- --runtime-dir=dist-runtime --enable-ssr compile-wasm app.wodget policy.json dist-ssr
```

Server-side rendering is driven in Rust by [`crates/wodget-ssr`](../../crates/wodget-ssr/Cargo.toml):

- **Out-of-order streaming HTML (`stream_page` / `stream_page_async`):** Immediately
  flushes the static shell and ready actor slots, then streams `<template data-wodget-swap=...>`
  chunks and escaped replay envelopes as mediated server queries resolve (query-only
  mediation enforced by `FM-08`; mutations are never executed during SSR).
- **Zero-double-fetch hydration:** On the client, `dom-shell.mjs` binds the streamed DOM,
  replays recorded responses and atomic store batches (`PerActorReplayEnvelope` in
  per-actor mode) into each actor VM without re-issuing the SSR queries, and preserves
  pre-hydration user edits and focus.
- **Strict hydration confirmation receipts (`confirmReplay`):** Hosts that require
  explicit attestation before activating a hydrated mount can pass
  `mount(rootEl, { confirmReplay(receipt) { ... } })`. In strict mode:
  - Missing SSR markup, non-SSR bundles, stale context, or malformed/incomplete replay
    envelopes fail closed before CSR fallback or provider activation.
  - All application event ingress, timers, relays, and outward dispatches are held until
    every required actor binds and `confirmReplay` synchronously returns literal `true`.
  - Returning anything else (or throwing) tears down the mount cleanly with zero
    outbound actor dispatches.
- **Build-time prerendering:** Static sites (including `wodget.dev` itself) can prerender
  routes at build time with `wodget-ssr` and hydrate directly from static hosting with
  immutable generation snapshots and bounded navigation leases.

---

## Roadmap toward full AOT compilation

Today's default execution model combines **ahead-of-time static compilation** (parsing,
linking, type/capability checking, flow-contract analysis, layout-slot binding, per-actor
`WIR1` binary slicing, CSS compilation, and tree-shaken `dom-shell.mjs` emission) with
an **in-WASM actor bytecode VM** (`actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm`)
that executes the checked `WIR1` slices inside isolated per-actor linear memories.

Static layout skeletons, per-actor WIR slicing, explicit transaction boundaries (`tx_id`),
and boundary-level SSR replay envelopes were designed specifically so future AOT backends
can replace the per-actor WIR interpreter without changing source semantics, broker
mediation, or hydration wire formats:

| Stage | Status | Architecture & compilation focus |
| --- | --- | --- |
| **Stages 0–4.5** | Implemented | Hardened actor isolation, static layout skeletons & named/headless surfaces, verified unified broker (`FM-01..08`, `AI-02..06`), Option B per-actor isolated WASM execution on by default, streaming SSR + strict hydration receipts, and deterministic WASM lifecycle teardown. |
| **Stage 5** | Implemented | Verus flow-lowering model (`FL-01..03`, `FS-01`), shared verified endpoint resolution (`FL-03`), coverage ledger, and paired-execution differential fuzzer. |
| **Stage 6 (Planned)** | Planned | Executable transactional actor-VM semantics and production lowering correspondence (closing the gap between the verified `flow-lower-checked` reference model and the production compiler/VM without changing `.wodget` language syntax). |
| **Stage 7 (Planned)** | Planned | Full ahead-of-time compilation of actors directly to native per-actor WebAssembly modules (eliminating the WIR bytecode interpreter from the actor TCB) and end-to-end AOT SSR/hydration parity. |

See [Formal models and proofs](formal-verification.md) for the exact status of every
registered verification obligation and the unproved runtime/host premises that remain
outside formal scope.

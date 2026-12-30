# Wodget

Wodget lets your agents build user interfaces with verifiable security
properties. Wodget uses a capability-based programming design:
security-sensitive effects like API connections and loading third-party assets
are separated from presentation and display logic, so your agent can develop
the visual aspects of the design freely while you focus your review on the
capability code.

You can control the flow of information through the application with a
contract, checked by the Wodget compiler (`check --flow-contract=FILE`). For
example, you can ensure that sensitive user data like PII or PHI is allowed to
be loaded and presented on the screen, but not sent to an external API
integration that is not meant for personal information. If your agent writes
code that violates the contract and sends data to an unapproved endpoint, the
code fails to compile.

By isolating the security-sensitive parts of frontend development, developers
can focus their review on the code that really counts while benefiting from the
speed of agentic coding for display, animation, and presentation logic.

---

## Quick start

Requires **Rust 1.99.1** (pinned in [`rust-toolchain.toml`](rust-toolchain.toml))
and a Chromium-based browser for running compiled apps or browser tests.
Tested targets are **Windows x86-64** and **Linux x86-64**; macOS and
non-Chromium browsers remain untested.

```text
git clone https://github.com/GarouxLLC/wodget.git
cd wodget
cargo build --locked
cargo run --locked -- check examples/hello-world/app.wodget examples/hello-world/policy.json
cargo run --locked -- compile-web examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello
cargo run --locked -- serve dist-hello 4000
```

Open `http://127.0.0.1:4000/` (loopback only; press `Ctrl+C` to stop).

### Follow the developer guide in order

1. [Why Wodget](docs/developers/why.md) — how capability boundaries and flow contracts bound agent-authored UI changes.
2. [Setup](docs/developers/setup.md) — toolchain installation, locked builds, and troubleshooting.
3. [Hello World](docs/developers/hello-world.md) — your first `.wodget` app, policy, and flow contract.
4. [Language tour](docs/developers/language-tour.md) — types, state, views, modules, components, resources, and providers.
5. [Shared data and capabilities](docs/developers/tutorial.md) — two-actor notebook/noticeboard tutorial.
6. [Language and UI model](docs/developers/language.md) — complete syntax, values, and lifecycle semantics.
7. [Authority and information flow](docs/developers/security.md) — compiler checks, flow contracts, per-actor WASM boundaries, and host/server duties.
8. [SSR, per-actor isolation, and AOT](docs/developers/ssr-and-aot.md) — per-actor WASM linear-memory isolation, static layout slots, streaming HTML SSR, strict hydration receipts, and the AOT roadmap.
9. [Formal models and proof progress](docs/developers/formal-verification.md) — what we aim to prove, the four Verus formal models, verified obligation counts, and unproved premises.
10. [Build, test, and integrate](docs/developers/building.md) — CLI reference, configurable limits, and provider integration.

---

## Website and browser playground

The [Wodget website](site/README.md) (`wodget.dev`) is itself a Wodget
application. Its interactive playground compiles `.wodget` programs in the
browser using [`crates/wodget-wasm`](crates/wodget-wasm/README.md) built for
`wasm32-wasip1`:

```text
rustup target add wasm32-wasip1
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/wodget-wasm/Cargo.toml
cargo build --locked
cargo run --locked --manifest-path site/Cargo.toml -- build . target/site --compiler=target/debug/wodget --wasm=crates/wodget-wasm/target/wasm32-wasip1/release/wodget-wasm.wasm
cargo run --locked --manifest-path site/Cargo.toml -- serve target/site 4000
```

On Windows, pass `--compiler=target/debug/wodget.exe`.

---

## Key workflows

### Formatting and checking

```text
cargo run --locked -- fmt --check examples/hello-world/app.wodget
cargo run --locked -- check examples/hello-world/app.wodget examples/hello-world/policy.json
cargo run --locked -- limits
```

### Explicit flow contracts

Flow rules are checked **only** when you pass an explicit contract:

```text
cargo run --locked -- --flow-contract=examples/hello-world/flow.contract.json check examples/hello-world/app.wodget examples/hello-world/policy.json
cargo run --locked -- --flow-contract=examples/invalid-private-flow.contract.json check examples/invalid-private-flow.wodget examples/policy.json
cargo run --locked -- --flow-contract=examples/invalid-control-flow.contract.json check examples/invalid-control-flow.wodget examples/policy.json
```

`check`, `compile`, `compile-web`, `compile-wasm`, `compile-wasm-embed`, and
`--target=wasm providers-compile` enforce `--flow-contract=FILE` when provided
(supporting `schema_version: 1` `forbid` edges and `schema_version: 2` positive
`allow_only` confinement rules over all outward sinks); add
`--require-flow-contract` to fail closed (`FLOW_CONTRACT_REQUIRED`) whenever no
non-empty contract is supplied. Without `--flow-contract`, **no flow rule is
checked**.

### WebAssembly per-actor isolation and streaming SSR

`compile-wasm` is the primary compilation target. Multi-actor apps default to
**per-actor WebAssembly linear-memory isolation** (`actor-0.wir`..`actor-N.wir`),
mediated by the Verus-verified `fetch_broker_wasm.wasm` broker with `0 B app.js`,
`0 B ses.js`, and optional streaming HTML SSR (`--enable-ssr` + `crates/wodget-ssr`
with strict `confirmReplay` hydration receipts). Pass `--no-per-actor-isolation` to
opt out to the legacy shared-VM bundle. See
[SSR, per-actor isolation, and AOT](docs/developers/ssr-and-aot.md).

### Custom local provider (provider-neutral `pn2`)

Build and run an independently supplied local provider (both runtime-injected
and compile-time-bundled modes, with confined or trusted-host delivery):

- Walkthrough: [`examples/provider-neutral/README.md`](examples/provider-neutral/README.md)
- Build contract: [`docs/provider-neutral-building.md`](docs/provider-neutral-building.md)

### Local synthetic CRM showcase

```text
cargo run --locked -- compile-web examples/crm/app.wodget examples/crm/policy.json dist-crm
cargo run --locked -- serve-crm dist-crm 4401
```

All records are synthetic and held in memory in the local loopback server.

---

## Formal verification: goals and current status

**What we aim to prove:** Machine-checked guarantees for **information-flow exclusion**
and **per-actor capability/memory isolation** for untrusted `.wodget` application code
against a trusted policy and flow contract, explicitly conditional on the unproved
premises that the browser, its WebAssembly engine, Rust-to-WASM compilation, the thin
DOM app shell, and server-side authorization behave as specified (`W-A1..W-A5`,
`F-A1..F-A6`, `L-A1..L-A3`). We do not verify the browser itself or claim whole-compiler
or production-security proofs.

**What is verified now (854 Verus obligations across 4 active CI gates):**

| Family | Obligations | Status | Summary |
| --- | --- | --- | --- |
| `flow-kernel` | `FG-01..07` (106) | Verified shared core | Flow-contract graph slicing, certificate coverage, probe exclusion, witness replay, composed rule decisions, transfer algebra, and work/interning bounds (called unconditionally by the compiler). |
| `actor-fetch` | `FM-01..08` (270) | Verified reference model | Per-actor fetch/stream authority, bounded binary wire codec, neutral response evaluation, value-oblivious credential policy, and SSR query-only mediation (compiled unmodified into `fetch_broker_wasm.wasm` and `wodget-ssr`). |
| `actor-isolation` | `AI-02..06` (232) | Verified reference model | Per-actor host-op/preference mediation, static slot ownership, generational revocation, atomic batched `B06`/`B07` relays, and broker-to-flow-graph relay soundness. |
| `flow-lower` | `FL-01..03`, `FS-01` (246) | `FL-03` shared core; `FL-01..02`, `FS-01` reference model | Shared endpoint resolution (`FL-03`) plus verified abstract typed-IR expression/actor lowering and end-to-end flow-exclusion composition (`FL-01..02`, `FS-01`). |

**Planned next (Stages 6–7):** Closing the correspondence between `flow-lower-checked`
and the production compiler/VM (`FL-01..02`, `FS-01`), transactional actor-VM
verification, and extending assurance to full AOT-compiled per-actor WebAssembly
modules. See [Formal models and proof progress](docs/developers/formal-verification.md)
and [`verification/README.md`](verification/README.md) for the full ledger.

---

## Supported features and assurance matrix

See the [language release and security workstreams](docs/language-stability-plan.md)
for the proposed feature freeze, 6C browser matrix and backend retention decisions.

| Area | Status | Notes |
| --- | --- | --- |
| WebAssembly per-actor target (`compile-wasm` / `compile-wasm-embed`) | `0.1.0` (primary) | Default per-actor WASM linear-memory isolation (`actor-0.wir`..`actor-N.wir`), `0 B app.js`, `0 B ses.js`, [scoped broker reference-model proofs](verification/README.md), deterministic lifecycle teardown and explicit `--no-per-actor-isolation` opt-out |
| Streaming HTML SSR & hydration (`--enable-ssr`, `crates/wodget-ssr`) | `0.1.0` | Out-of-order streaming HTML, build-time prerendering, zero-double-fetch replay, strict `confirmReplay` receipts, immutable generation snapshots & leases |
| Static layout slots & headless actors | `0.1.0` | Static `layout { ... }` skeletons, multi-surface named actor views, and `headless actor` support (`examples/layout-slots`) |
| Native UI (`web-uix-1`, default) & legacy compatibility (`web-legacy`) | `0.1.0` | Typed values, actors, shared stores, modules, components, resources, actions, actor/component-scoped CSS, native controls, document reader/editor, formatter, configurable `--limit=...`; `--target-profile=web-legacy` opt-out |
| Provider-neutral builds (`pn2` / `pn3`) | `0.1.0` | `providers-compile` (WASM and legacy JS); supports confined WASM and trusted-host JS capabilities |
| Verus formal gates (`FG-01..07`, `FM-01..08`, `AI-02..06`, `FL-01..03`, `FS-01`) | 854 verified obligations (4 CI gates) | Scoped proofs conditional on explicit unproved premises `W-A1..W-A5`, `F-A1..F-A6`, `L-A1..L-A3`; `FM-JS` remains conditional; see [`verification/README.md`](verification/README.md) |
| [LSP and MCP](docs/editor-integration.md) | Available | Include editor diagnostics and tooling in language feature acceptance. |
| 6C coverage on Safari, Firefox and Opera | Pending | Track actual browsers in the [browser evidence tracker](docs/language-stability-plan.md#browser-evidence-tracker). Keep web and shared VM supported. |
| Full AOT actor compilation (no WIR VM), package registry, macOS support | Planned / deferred | See the [WIR and WASM roadmap](docs/wir-wasm-verification-plan.md) and [release documentation](docs/releases/README.md). |

See [`verification/README.md`](verification/README.md),
[`verification/production-applicability.md`](verification/production-applicability.md),
and [`docs/flow-path-inventory.md`](docs/flow-path-inventory.md) for exact
verified function inventories, unproved premises, and known flow analysis exclusions.

---

## Maintainer validation and reproducing formal gates

Ordinary installation and usage never require Verus or Z3. Maintainers can run:

```text
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- registry-check
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- ledger-check
cargo test --locked --manifest-path site/Cargo.toml
cargo test --locked --manifest-path crates/wodget-wasm/Cargo.toml
```

Browser correspondence and per-family Verus gates are driven by
`harnesses/release-hardening`:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- release-browser . target/release-browser
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-kernel . PATH_TO_VERUS target/formal-flow-kernel
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-fetch . PATH_TO_VERUS target/formal-actor-fetch
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target actor-isolation . PATH_TO_VERUS target/formal-actor-isolation
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal --target flow-lower . PATH_TO_VERUS target/formal-flow-lower
```

See [`docs/releases/README.md`](docs/releases/README.md) and
[`verification/flow-kernel/README.md`](verification/flow-kernel/README.md) for
pinned Verus/Z3 tool identities and packaging commands.

---

## Versioning, security, and licensing

- **Versions:** Package/compiler release version (`0.1.0`), `.wodget`/`.ifc`
  source compatibility, checked IR schema versions, flow-contract schema (`v1`/`v2`),
  and provider ABI (`pn2`) are tracked separately.
- **Security:** See [`SECURITY.md`](SECURITY.md) for private vulnerability
  reporting (`wodget-security@garoux.com` or GitHub Private Vulnerability Reporting).
- **License:** Project-owned code is Copyright 2026 Garoux LLC and licensed
  under the [Apache License, Version 2.0](LICENSE) (see also [NOTICE](NOTICE)).
  Separately licensed third-party material—including vendored SES 2.3.0, font
  fixtures, and Cargo dependencies—retains its original notices in
  [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

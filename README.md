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
7. [Authority and information flow](docs/developers/security.md) — compiler checks, flow contracts, and host/server duties.
8. [Build, test, and integrate](docs/developers/building.md) — CLI reference, configurable limits, and provider integration.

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

Flow rules are checked **only** when you pass an explicit contract to `check`:

```text
cargo run --locked -- --flow-contract=examples/hello-world/flow.contract.json check examples/hello-world/app.wodget examples/hello-world/policy.json
cargo run --locked -- --flow-contract=examples/invalid-private-flow.contract.json check examples/invalid-private-flow.wodget examples/policy.json
cargo run --locked -- --flow-contract=examples/invalid-control-flow.contract.json check examples/invalid-control-flow.wodget examples/policy.json
```

Compile commands (`compile`, `compile-web`, `compile-web-static`,
`providers-compile`) do not read a flow contract; without `--flow-contract`,
**no flow rule is checked**.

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

## Supported features and assurance matrix

| Area | Status | Notes |
| --- | --- | --- |
| Core language (`web-legacy` default) | `0.1.0` | Typed values, actors, shared stores, modules, components, resources, actions, formatter, configurable `--limit=...` |
| Native UI profile (`--target-profile=web-uix-1`) | `0.1.0` | Native controls, slots, generics, document reader/editor, anchored popovers, motion, local CSS graphics, formatting |
| Provider-neutral builds (`pn2`) | `0.1.0` | `providers-compile --experimental`; runtime injection and bundling; flow contracts are not accepted by `providers-compile` |
| Static execution (`compile-web-static`) | `0.1.0` | Trusts compiler/generated code and admitted adapter bytes; not an arbitrary-JS sandbox |
| Capability-flow graph checker (`FG-01..04`) | Scoped Verus proof | Verified shared Rust checker in [`crates/flow-kernel-checked`](crates/flow-kernel-checked/) called unconditionally by `check`; graph lowering and JS remain unproved |
| Actor fetch mediation (`FM-01..03`, `FM-JS`) | Scoped Verus proof + conditional runtime corollary | Verified model in [`crates/fetch-boundary-checked`](crates/fetch-boundary-checked/); `FM-JS` applies only to confined `embed` SES profiles under unproved premises `F-A1..F-A6` |
| Strict AM/CB profile, LSP, package registry, Firefox/WebKit, macOS | Not supported / deferred | See [`docs/actor-capability-boundary-spec.md`](docs/actor-capability-boundary-spec.md) and [`docs/releases/README.md`](docs/releases/README.md) |

See [`verification/README.md`](verification/README.md),
[`verification/production-applicability.md`](verification/production-applicability.md),
and [`docs/flow-path-inventory.md`](docs/flow-path-inventory.md) for exact
verified function inventories, unproved `F-A1..F-A6` premises, and known flow
analysis exclusions.

---

## Maintainer validation and reproducing formal gates

Ordinary installation and usage never require Verus or Z3. Maintainers can run:

```text
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo run --locked -- registry-check
cargo test --locked --manifest-path site/Cargo.toml
cargo test --locked --manifest-path crates/wodget-wasm/Cargo.toml
```

Browser correspondence and Verus verification are driven by
`harnesses/release-hardening`:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- release-browser . target/release-browser
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal . PATH_TO_VERUS target/formal-graph
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- fetch-formal . PATH_TO_VERUS target/formal-fetch
```

See [`docs/releases/README.md`](docs/releases/README.md) and
[`verification/flow-kernel/README.md`](verification/flow-kernel/README.md) for
pinned Verus/Z3 tool identities and packaging commands.

---

## Versioning, security, and licensing

- **Versions:** Package/compiler release version (`0.1.0`), `.wodget`/`.ifc`
  source compatibility, checked IR schema versions, flow-contract schema (`v1`),
  and provider ABI (`pn2`) are tracked separately.
- **Security:** See [`SECURITY.md`](SECURITY.md) for private vulnerability
  reporting (`wodget-security@garoux.com` or GitHub Private Vulnerability Reporting).
- **License:** Project-owned code is Copyright 2026 Garoux LLC and licensed
  under the [Apache License, Version 2.0](LICENSE) (see also [NOTICE](NOTICE)).
  Separately licensed third-party material—including vendored SES 2.3.0, font
  fixtures, and Cargo dependencies—retains its original notices in
  [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

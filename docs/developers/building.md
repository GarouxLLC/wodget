# Build, test and integrate

[Guide index](README.md) · [Tutorial](tutorial.md) · [Security model](security.md)

For first-time installation and a runnable starting point, follow [setup](setup.md)
and [Hello World](hello-world.md). This chapter is the command and integration reference.

## Repository and tools

The compiler, CLI, local server, WebAssembly runtimes (`crates/actor-wasm-runtime`,
`crates/fetch-broker-wasm`, `crates/gateway-capability-wasm`), developer tools
and browser test driver are Rust. WebAssembly (`app.wir` + `.wasm` runtimes),
HTML, CSS and the thin ES module DOM shell (`dom-shell.mjs`) are the primary
output targets. Classic JavaScript + SES is retained as a legacy compatibility
target (`vendor/ses-2.3.0.umd.min.js`); retain its exact version, digest and
upstream licenses in `vendor/`. You do not need Node, npm, TypeScript, Python
or Docker to build and run the compiler and local tutorials.

Run from the repository root:

```powershell
cargo build --locked
cargo run --locked -- registry-check
```

Use the pinned Rust `1.99.1` toolchain (declared in `rust-toolchain.toml` and `rust-version`).
Add the `wasm32-wasip1` target (`rustup target add wasm32-wasip1`) when building
the local WebAssembly runtime modules from `crates/actor-wasm-runtime/`,
`crates/fetch-broker-wasm/`, and `crates/gateway-capability-wasm/`.
`--offline` is useful after dependencies are cached; it cannot download a missing
dependency. The executable is `target/debug/wodget` (with `.exe` on
Windows).

Use `--target-dir target/my-build` before Cargo's `--` when you need an isolated
build directory, especially if a Windows preview process has locked an existing
executable. Source paths remain relative to the command's working directory.

## Configuring limits

Compiler-work, language and emitted-runtime defaults are centralized in
`src/limits.rs`. List names, meanings and valid ranges with
`cargo run --locked -- limits`. Pass repeatable `--limit=NAME=VALUE` arguments
to compilation commands, for example `--limit=text_bytes=8192 --limit=fold_steps=200000`.
Overrides are independent builder settings; source programs cannot change them.
By default, the compiler puts no separate cap on derived field counts,
derived chains or IR metadata volume. Combined evaluation depth still applies.
Nondefault runtime settings select IR 52/53. See [compiler limits](../compiler-limits.md)
for API scopes, compatibility, retained settings and the complete registry.

## CLI reference

Each command below follows `cargo run --locked --` or the built executable:

| Command | Purpose |
| --- | --- |
| `fmt FILE` | Print one formatted source file; no file write. |
| `fmt --check FILE...` | Formatting lint; exit nonzero on differences, invalid syntax or IO error. |
| `fmt --write FILE...` | Format explicitly named files in place after validating the batch. |
| `ast SOURCE` | Load/link modules and print the source AST; this is not policy admission. |
| `schema-policy SOURCE` | Inspect source nominal schema names, exact record/union/scalar shapes and specialization counters; generates no authority grants. |
| `check SOURCE POLICY` | Type and authority admission with the selected policy; no assets are written. With `--flow-contract=FILE` it also checks each `forbid` and `allow_only` rule of that flow contract. Add `--require-flow-contract` to fail closed (`FLOW_CONTRACT_REQUIRED`) if no non-empty contract is supplied. |
| `ir SOURCE POLICY` | Print admitted typed IR for inspection. |
| `compile-wasm SOURCE POLICY OUT` | **Primary standalone target.** Write a standalone WebAssembly bundle (`index.html`, `app.css`, `app.wir`, `dom-shell.mjs`, `manifest.json`, `flow-contract.evidence.json`, `modules.json`, plus runtime `.wasm` modules when `--runtime-dir` is given; `0 B app.js`, `0 B ses.js`). Equivalent to `--target=wasm compile` / `--target=wasm compile-web`. Accepts `--flow-contract=FILE` and `--require-flow-contract`. |
| `compile-wasm-embed SOURCE POLICY OUT` | **Primary embed target.** Write an embeddable WebAssembly module bundle (omits `index.html`) ready for host `mount(rootEl, hostEnv)`. Equivalent to `--target=wasm --embed compile`. Accepts `--flow-contract=FILE` and `--require-flow-contract`. |
| `--target=wasm providers-compile SOURCE POLICY PACKAGE APPROVAL OUT` | **Primary provider-neutral target.** Compile an independently approved provider-neutral WebAssembly bundle (`Transport::Neutral`, `ConfinedWasm` / `TrustedHost` approval, verified `--provider-plan=FILE` `CheckedPlan` inputs). Also available via `--target=wasm --provider-package=FILE --provider-approval=FILE compile`. Accepts `--flow-contract=FILE` and `--require-flow-contract`. |
| `providers-check SOURCE POLICY PACKAGE APPROVAL OUT` | Check neutral inputs and write inspection artifacts; does not emit an executable app. |
| `providers-report REQUIREMENTS APPROVAL` | Check compatibility with separate operator approval; the report does not approve itself. |
| `serve OUT PORT` | Run the loopback development host over emitted assets. Automatically detects standalone WebAssembly bundles, serving strictly allowlisted artifacts and `.wasm` runtimes (`application/wasm`) with `'wasm-unsafe-eval'` HTTP CSP parity; also serves legacy JS + SES bundles. |
| `serve-crm OUT PORT` | Run the local host with synthetic CRM fixtures. `serve-fixtures` is an alias. |
| `registry-check` | Validate C1 obligation IDs and registered source paths. It does not execute proofs. |
| `compile-web SOURCE POLICY OUT` | *Legacy JavaScript + SES target.* Write bare JS + SES web application assets (`app.js`, `ses.js`) and inspection artifacts. |
| `compile SOURCE POLICY OUT` | *Legacy JavaScript + SES target.* Write the checked JS + SES app with demo presentation/inspection chrome. |
| `compile-web-static SOURCE POLICY ADAPTER_OR_DASH OUT` | *Legacy static JavaScript target.* Write static checked JS execution assets; `-` means no adapter bytes supplied. |
| `providers-compile --experimental SOURCE POLICY PACKAGE APPROVAL BUILD MATERIAL_ROOT OUT` | *Legacy JavaScript + SES `pn2` target.* Compile an independently approved `pn2` JS module for runtime injection or bundling. See the [exact build contract](../provider-neutral-building.md). |

For generic capability schemas, inspect `schema-policy SOURCE` and explicitly
review the reported schema fragment before supplying it as operator policy.
Source spellings such as `Packet<number>` resolve to the existing nominal internal
identity.

Global and WebAssembly options (place before the command for clarity):

- `--target=wasm|web` selects the WebAssembly target (`wasm`) or legacy
  JavaScript target (`web`) on `compile`, `compile-web`, `compile-wasm`,
  `compile-wasm-embed`, and `providers-compile`.
- `--embed` omits `index.html` on WASM compilation (same as
  `compile-wasm-embed`).
- `--runtime-dir=DIR` copies prebuilt `.wasm` runtimes into the WASM output
  directory and records their SHA-256 digests in `manifest.json`. For apps that
  do not use the document engine (`needs_doc_engine: false`), it selects
  `actor_wasm_runtime_core.wasm` when present in `DIR` (falling back to
  `actor_wasm_runtime.wasm`), alongside `fetch_broker_wasm.wasm`.
- `--value-profile=bounded|complete` (WASM compile commands only; default
  `bounded`). `bounded` emits `WIR1` v5 with default value bounds. `complete`
  emits `WIR1` v6 and removes generic JSON byte, node, record-width and
  list-length limits for application values while keeping typed schemas, exact
  scalar validation, duplicate-key rejection, the 64-level JSON nesting cap,
  authored collection limits, VM execution budgets, and broker transport limits.
  `dom-shell.mjs` checks that `manifest.json` and `app.wir` agree on the profile
  before mounting.
- `--provider-plan=FILE` (repeatable on `--target=wasm providers-compile` or
  `--target=wasm --provider-package=... --provider-approval=... compile`)
  supplies verified `CheckedPlan` files matched by `plan_digest` against each
  transport port.
- `--application-base=/apps/name/` sets the application base URL path for
  standalone and WASM embed bundles (default `/`).
- `--target-profile=web-uix-1` is the default (enabling actor/component-scoped
  CSS, typed ARIA/attributes, native controls, generics, prop defaults, and
  scoped slots); `--target-profile=web-legacy` remains available as an explicit
  backwards-compatibility opt-out.
- `--flow-contract=FILE` names a `schema_version: 1` (`forbid`) or
  `schema_version: 2` (`forbid` + `allow_only` restrictions, optional named
  `allow_lists` / `allow_ref`, grouped `from` source lists, and
  `capability_occurrence` sink endpoints) flow contract for `check`,
  `compile`, `compile-web`, `compile-wasm`, `compile-wasm-embed`, and
  `--target=wasm providers-compile`. Both web and WebAssembly targets check the
  program once and propagate the exact checked contract identity and status into
  emitted `flow-contract.evidence.json` (and `manifest.json` on WASM targets).
  Any other command (such as `ir`, `providers-check`, `compile-web-static`, or
  legacy `providers-compile --experimental`) rejects the option.
- `--require-flow-contract` (for the same commands as `--flow-contract`) fails
  closed with `FLOW_CONTRACT_REQUIRED` if `--flow-contract=FILE` is omitted or
  declares neither prohibition edges nor effective restrictions.
- `--root DIRECTORY` must appear before the command. For compilation/linking it
  selects import containment and canonical module paths; it does not relocate the
  source/policy CLI arguments. For `fmt`, it is the base for relative filenames.

Common WebAssembly build invocations:

```powershell
# Standalone WebAssembly bundle (per-actor isolation by default) with local runtimes and flow contract
cargo run --locked -- --runtime-dir=dist-runtime --flow-contract=examples/hello-world/flow.contract.json compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello

# Streaming HTML SSR-enabled WebAssembly bundle (emits stream-swap.mjs and hydration support)
cargo run --locked -- --runtime-dir=dist-runtime --enable-ssr compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-ssr

# Explicit legacy shared-VM opt-out (single app.wir instead of per-actor slices)
cargo run --locked -- --runtime-dir=dist-immediate --no-per-actor-isolation compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-shared

# Embeddable WebAssembly module bundle (omits index.html)
cargo run --locked -- --runtime-dir=dist-runtime compile-wasm-embed examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-embed

# Complete value profile (WIR1) for large application values
cargo run --locked -- --runtime-dir=dist-runtime --value-profile=complete compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-complete

# Provider-neutral WebAssembly bundle with verified CheckedPlan inputs
cargo run --locked -- --target=wasm --runtime-dir=dist-runtime --provider-plan=path/to/plan.json providers-compile app.wodget policy.json package.json approval.json dist-pn-wasm

# Serve a standalone WebAssembly bundle locally
cargo run --locked -- serve dist-hello 4000
```

For example, explicitly select the module example's project root:

```powershell
cargo run --locked -- --root examples/modules check examples/modules/app.wodget examples/modules/policy.json
```

Changing the root changes project-relative module identities. If imported types
appear in policy, use the root under which that policy was authored or deliberately
update its canonical names. A wider root can allow imports from sibling directories,
but those imports and any resulting policy changes still need review.

The formatter neither loads dependencies nor expands globs. Give it each intended
source file. It preserves literals/comments/meaningful template whitespace and
checks the reparsed result against the original syntax.

## Profiles, versions and supported features

`web-uix-1` is the default compiler profile. It enforces actor/component-scoped
CSS and typed ARIA attributes, and enables native controls, synchronous event
policies, prop defaults, scoped slots, explicit generics, and formatting.
`web-legacy` remains available via `--target-profile=web-legacy` for older
programs that rely on legacy unscoped selectors or string-typed ARIA attributes.

```powershell
cargo run --locked -- --runtime-dir=dist-runtime compile-wasm examples/uix-slots.wodget examples/uix-native-policy.json dist-slots

# Explicit backwards-compatibility opt-out for legacy sources
cargo run --locked -- --target-profile=web-legacy --runtime-dir=dist-runtime compile-wasm legacy-app.wodget policy.json dist-legacy
```

The features a program uses select its checked IR version: 22 for a baseline
program, a later number up to 34 for opt-in features, 38 for a program with an
editor view or a host element reference, and 39 for one whose provider bindings
neutral admission resolved. Current builds omit the `label` member from every
version; `features.json` is schema 1.
Treat the compiler's emitted metadata as authoritative. Profile admission,
checked-IR versions, policy schema versions, package versions and Git tags are
different versioning concerns. Do not edit metadata to make an older host accept
an unsupported bundle.

See [the release ledger](../releases/README.md) for supported profiles and
deferred features. The reviewed composition subprofiles do not
include generic specialization. Existing browser services
do not mean every proposed browser service is implemented.

## Generated artifacts

Primary WebAssembly compilation (`compile-wasm` / `compile-wasm-embed`) emits:

| File | Standalone (`compile-wasm`) | Embed (`compile-wasm-embed`) | Meaning |
| --- | --- | --- | --- |
| `actor-<idx>.wir` (default) / `app.wir` (`--no-per-actor-isolation`) | Yes | Yes | Deterministic `WIR1` binary IR per isolated actor (default) or aggregate shared bundle (`--no-per-actor-isolation`) with deduplicated `StringTable`, layout-slot bindings, and checked output/stream-item `TypeSpec` schemas. See [SSR, per-actor isolation, and AOT](ssr-and-aot.md). |
| `stream-swap.mjs` | Optional (`--enable-ssr`) | Optional (`--enable-ssr`) | CSP-safe streaming HTML swap and pre-hydration input journal helper emitted when `--enable-ssr` is enabled. |
| `app.css` | Yes | Yes | Checked styles in cascade order plus backend defaults (including drag/focus rules and `@font-face`). |
| `dom-shell.mjs` | Yes | Yes | Modular, tree-shaken ES module DOM shell exporting `mount(rootEl, hostEnv)` and `verifyWasmCapability(spec)` with only the host adapters the program uses. |
| `manifest.json` | Yes | Yes | Schema v1 manifest: SHA-256 digests, `value_profile`, `wir_version`, `runtime_profile` (`"core"` or `"full"`), `needs_doc_engine`, `dom_shell_features`, `ses_required: false`, `fetch_profile` (`pn3.embed.wasm.confined.v1`), approved origins, per-actor broker grants/routes, authoritative capability pins (`trust`, `source_digest`, `allowed_imports`), and flow-contract metadata. |
| `flow-contract.evidence.json` | Yes | Yes | Canonical flow-contract identity and status (`checked` when `--flow-contract` was supplied, otherwise `not_requested`). |
| `modules.json` | Yes | Yes | Linked source paths, lexical bindings, exports and line ranges (emitted by linked compilation). |
| `assets/*` | Optional | Optional | Bundled binary image and font assets, hashed in `manifest.json`, when declared by the program. |
| `index.html` | Yes | No | Minimal standalone host page with strict `'wasm-unsafe-eval'` CSP and zero inline scripts. |
| `actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm` | Optional (`--runtime-dir`) | Optional (`--runtime-dir`) | Prebuilt WASM runtime binaries copied into the bundle and hashed in `manifest.json`. |
| `app.js`, `ses.js` | **Never (0 B)** | **Never (0 B)** | Completely eliminated on the WebAssembly target. |

Standalone `index.html` ships a strict Content Security Policy with zero inline
scripts and zero JavaScript `'unsafe-eval'`:

```http
default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' [<approved-origins>...]; img-src 'self'; font-src 'none'|'self'; base-uri 'none'; form-action 'none'; object-src 'none'
```

`wodget serve` automatically detects standalone WebAssembly bundles, serves
strictly allowlisted bundle files and root `.wasm` modules with
`application/wasm`, validates `manifest.origins` before startup, and emits the
matching HTTP `Content-Security-Policy` header with byte-for-byte parity with
`index.html`. See [the WebAssembly target reference](../wasm-target.md) for the
full manifest schema, `pn3.embed.wasm.confined.v1` classification table, and
measured runtime footprints.

Use `wodget ast SOURCE` and `wodget ir SOURCE POLICY` when you want to inspect
the source AST or resolved typed IR. Those outputs are useful for debugging and
review, not an authorization protocol for untrusted replacement code. The
`Checked` wrapper is issued by the checker; JSON AST/IR files cannot simply be
deserialized and treated as admitted programs.

At runtime, an event's typed arguments reach an actor action inside the
WebAssembly actor VM; network capability calls pass through
`fetch_broker_wasm.wasm`; view evaluation produces binary VDOM patch frames for
`dom-shell.mjs`, which applies them and commits host effects at lifecycle
boundaries. Components specialize into the owning actor and retain instance
state/lifetimes. There is no per-value runtime taint wrapper.

Generated bundle files (`app.wir`, `dom-shell.mjs`, `manifest.json`) are
implementation artifacts, not an extension API. Make source changes and
recompile; hand-editing emitted files escapes the source-level checking
contract. Do not distribute inspection artifacts containing actual secrets or
sensitive seed literals.

## Use the compiler from Rust

For file-backed applications targeting WebAssembly:

```rust
use wodget::{
    check::Policy,
    source_files,
    wasm::{WasmEmitOptions, compile_wasm_linked},
    web::profile::Profile,
};
use std::{fs, path::Path};

fn build() -> Result<(), Box<dyn std::error::Error>> {
    let policy: Policy = serde_json::from_str(&fs::read_to_string(
        "examples/developer-guide/policy.json",
    )?)?;
    let linked = source_files::load(
        Path::new("examples/developer-guide/app.wodget"), None,
    )?;
    let options = WasmEmitOptions {
        runtime_dir: Some(Path::new("dist-runtime").to_path_buf()),
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm_linked(&linked, &policy, Profile::Legacy, None, &options)
        .map_err(|failure| failure.diagnostic)?;
    bundle.write_to(Path::new("dist-first-app"))?;
    Ok(())
}
```

`source_files` owns bounded filesystem acquisition. `modules::link` instead takes
an explicit in-memory source map and is deterministic. `linked.check(&policy)`
returns `Checked`; `wodget::wasm::emit(&checked)` and
`wodget::wasm::emit_embed(&checked)` emit in-memory WebAssembly bundles directly
from `Checked` (and `wodget::wasm::compile_wasm_neutral_linked` handles
provider-neutral WebAssembly admission). For the legacy JavaScript + SES target,
`linked.compile(&policy, false)` and `wodget::web::emit(&checked)` remain
available. Neither backend reads source files or admits unchecked source.
`parser::parse`/`compile` single-string APIs reject unresolved imports; use the
module API for libraries.

See [compiler service limits](../compile-service-limits.md) before exposing
compilation to untrusted requests. Source/schema/expression budgets are not a
replacement for wall-clock, memory and process isolation. The CLI's explicit
worker stack avoids a known Windows debug main-stack limitation; it is not a
hosted-service resource security boundary.

## Connect approved provider operations

For independently supplied services, the primary WebAssembly provider-neutral
path (`--target=wasm providers-compile` with repeatable `--provider-plan=FILE`)
verifies every transport port against its approved `CheckedPlan` digest and
supports two injected capability kinds without loading SES (`ses.js`):

- **Confined WebAssembly capabilities (`Trust::ConfinedWasm`, `kind: "wasm"`)**:
  Declared with a mandatory 64-hex `source_digest` and optional
  `allowed_imports` allowlist, preloaded and authenticated during `mount()`
  before actor startup, and instantiated in a fresh WASM linear-memory instance
  per call (see `crates/gateway-capability-wasm/` for the reference declarative
  REST/JSON gateway).
- **Trusted-host JavaScript capabilities (`Trust::TrustedHost`, `kind: "js"`)**:
  Injected by the host with frozen data arguments, one-shot brokered
  `ctx.transport.fetch`, and `broker_check_data` return checks; classified as
  host-trusted JavaScript (`ineligible` with `trusted_provider` under
  `pn3.embed.wasm.confined.v1`).

`Trust::ConfinedAdapter` (legacy SES JS adapters) is rejected at compile time
(`WASM_UNSUPPORTED_TRUST`) and fails closed at runtime on the WebAssembly
target. The compiler also retains its closed JSON/NDJSON/Wire transports,
built-in host adapters, and the legacy `pn2` JavaScript + SES provider-neutral
path ([build contract](../provider-neutral-building.md), runnable
[independent notes host](../../examples/provider-neutral/README.md), requiring
`"custody": "browser"`). Policies must declare `schema_version` 3. Arbitrary
provider DOM renderers and the strict actor/capability boundary profile remain
unsupported.

Start with a source capability's effect kind and exact input/output types. Policy
then approves the operation, its binding and actor grants. Record/union/scalar schemas crossing that boundary need independent
policy definitions. The source cannot choose credentials or rewrite the binding.

A real integration should define:

1. The semantic operation and closed request/result values.
2. The server's authorization and transaction/precondition guarantees.
3. The admitted wire mapping: method, route, fields, body and result/status cases.
4. Dispatch, cancellation, unknown-result, retry and reconciliation behavior.
5. Which actors may invoke it, and which flow-contract rules should name its
   argument or its result.

Use typed domain results for refusal/conflict/validation; distinguish them from
transport failures. A client-side form rule does not establish a server invariant.
Independent query pages do not establish a transactional snapshot. Optimistic UI
does not establish ordering/version guarantees absent from the provider contract.

Server authorization always stays in your backend service; approved local-host
shared writes are a different effect kind. Never copy server credentials into
actor state.

## Choose an execution/deployment boundary

- **`compile-wasm` (recommended standalone)**: Emits a self-contained
  WebAssembly application with `index.html`, strict `'wasm-unsafe-eval'` CSP
  (no JavaScript `'unsafe-eval'`), `0 B app.js`, and `0 B ses.js`. Deploy the
  output directory (including the runtime `.wasm` binaries from `--runtime-dir`)
  behind an HTTPS static host enforcing the matching `Content-Security-Policy`
  header.
- **`compile-wasm-embed` (recommended embedded host)**: Emits the same
  WebAssembly bundle without `index.html`, exposing `mount(rootEl, hostEnv)` in
  `dom-shell.mjs` so an application host can mount the bundle, inject
  `confined_wasm` and/or `trusted_host` capabilities, and control navigation or
  lifecycle signals. Shared-document admission rejects `print_page`.

The plain loopback `serve` commands are developer hosts and do not provide
TLS, authentication or production hosting hardening. There is no supported
`compile-web-workers` CLI command today.

## Legacy JavaScript + SES target

Classic JavaScript + SES compilation remains available for existing hosts and
compatibility workflows:

```powershell
# Bare JS + SES application (emits app.js + pinned ses.js)
cargo run --locked -- compile-web examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-js

# JS + SES application with demo inspection chrome
cargo run --locked -- compile examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello-demo

# Static checked JS without Compartment.evaluate (- means no adapter bytes)
cargo run --locked -- compile-web-static examples/hello-world/app.wodget examples/hello-world/policy.json - dist-hello-static

# Legacy provider-neutral (pn2) JS + SES module
cargo run --locked -- providers-compile --experimental SOURCE POLICY PACKAGE APPROVAL BUILD MATERIAL_ROOT OUT
```

Legacy `compile-web` emits `index.html`, `app.css`, `app.js`, `ses.js` (the
unchanged pinned SES runtime from `vendor/`), `features.json`, `ast.json`,
`ir.json`, `bundle.json`, `flow-contract.evidence.json` (always
`not_requested`, because legacy compile commands accept no `--flow-contract`),
`modules.json`, and `routes.json` (when navigation plans exist).

Key differences from the primary WebAssembly target:

- `compile-web` and `compile` execute actors inside SES compartments (`ses.js`),
  requiring `'unsafe-eval'` in `script-src` and remaining conditional on
  `F-A1..F-A6`.
- `compile-web-static` omits `Compartment.evaluate`, requiring admitted adapter
  bytes when policy bindings need them, but runs all actors in one JS realm
  rather than separate SES compartments or WASM linear memory.
- Generated JavaScript is still an implementation detail, not an extension API;
  adding hand-written `fetch` or DOM mutation escapes the source-level checking
  contract.

## Validation loop

For application changes, run formatting, admission under the intended policy,
flow contract and profile, then browser scenarios. For language/compiler work,
also run the relevant Rust tests and repository checks:

```powershell
cargo fmt --check
cargo test --locked --test wasm_target --test wasm_serve --test wasm_parity --test developer_guide
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked -- registry-check
cargo test --locked --test browser developer_guide_ -- --ignored --test-threads=1
```

The ignored browser tests (`tests/browser.rs`, plus the ignored Chromium CDP
tests in `tests/wasm_target.rs` and `tests/wasm_parity.rs`) require real
Chromium and loopback IO. Set `BROWSER_BIN` to a Chromium executable if automatic
discovery does not find one. Missing browser execution is not a passing browser
test. Firefox/WebKit testing is currently deferred; do not claim cross-browser
acceptance from Chromium results.

Test direct effects and control effects. Include disallowed reads/calls,
conditions on a contract source around a forbidden sink, malformed provider
values, reordered keys, scope removal, stale results, pending edits and unknown
mutations as relevant. Run `check` (or `compile-wasm`) with the application's
flow contract when data/effect wiring changes. Treat budgets as explicit
behavior: tests should check rejection before unintended partial effects.

## Host contract declaration

An entry source may declare `browser host contract trusted_document_observers;`.

What the declaration states: the program requires a host that declares itself
the trusted-document host of that name. The emitted program records the profile
`trusted-document-v1` and requires the feature `UIX-02.trusted-document-host`,
and the runtime refuses to start when the host's profile and the program's do
not agree.

What it does not state: it says nothing about what the document displays, does
not authenticate the host, and does not establish that the screen is physically
isolated. The host remains a trusted boundary.

Only neutral admission under the default `web-uix-1` profile (`providers-check`,
`--target=wasm providers-compile`, or legacy `providers-compile --experimental`)
admits a source that carries the declaration. `check`, `compile-wasm`, and
legacy `compile` reject it under every target profile, at the line and column of
the declaration:

```text
UIX_PROFILE at LINE:COLUMN: browser host contract trusted_document_observers requires neutral mounted web-uix-1 admission
```

Because `--flow-contract` is rejected on provider-neutral compilation, no
command currently checks a flow contract on a provider-neutral build or on a
program carrying this declaration.

## Find the right implementation layer

| Path | Responsibility |
| --- | --- |
| `src/language/` | Source AST, lexer/parser, linking, lexical resolution, typing and composition. |
| `src/analysis/` | Reactive execution dependencies and the endpoint inventory used by provider admission. |
| `src/flow_contract/` | Flow-contract parsing, endpoint resolution, the dependency analysis and evidence. |
| `crates/flow-kernel-checked/` | Verus-verified flow-contract graph checker (`FG-01..04`) executed by the compiler. |
| `crates/fetch-boundary-checked/` | Verus-verified fetch boundary reference machine (`FM-01..03`) and `effect_plan::check_plan`. |
| `src/backends/wasm/` | Primary WebAssembly target: `WIR1` binary IR encoder (`ir_encode.rs`), manifest/broker derivation (`manifest.rs`), bundle emitter (`bundle.rs`), and modular tree-shaken `dom-shell.mjs` emitter (`dom_shell/`). |
| `crates/actor-wasm-runtime/` | Zero-dependency WebAssembly actor VM (`actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm`), including optional in-WASM `doc_engine`. |
| `crates/fetch-broker-wasm/` | Zero-dependency WebAssembly C-ABI fetch broker compiling unmodified `fetch-boundary-checked::Machine::step`. |
| `crates/gateway-capability-wasm/` | Reference zero-dependency WebAssembly declarative REST/JSON capability runtime (`Trust::ConfinedWasm`). |
| `src/values/`, `src/forms/`, `src/resources/`, `src/execution/` | Bounded value domains and deterministic coordination semantics, with owned runtime contracts. |
| `src/render/` | Abstract render plan and identity boundary. |
| `src/backends/web/` | Legacy HTML/CSS/JavaScript + SES emission, template lowering, DOM patching and browser effects. |
| `src/runtime/` | Legacy emitted JS runtime and effect/resource orchestration. |
| `src/providers/` | Closed provider bindings, wire plans, `pn2`/`pn3` neutral admission and synthetic fixture implementations. |
| `src/source_files.rs`, `src/artifacts.rs`, `src/server.rs` | Source IO, artifact writes and local serving (standalone WASM and legacy JS + SES). |
| `src/demo.rs` | Optional legacy demo chrome separate from the bare backends. |

When adding a language feature, define its type rules, its authority behavior,
the dependencies a flow-contract check must follow through it,
lifecycle, invalid-input semantics and budgets before emission. Follow it through
the checked AST/IR, every relevant traversal, lowering and runtime validation.
Adding parser syntax alone is not feature completion. Keep deterministic logic
separate from IO/browser effects, and update `docs/contracts.md` and
`docs/systems.json` when a boundary changes. Outside the scoped Verus
verification crates documented in `AGENTS.md`, repository contracts remain C1
tests and design statements; do not add proofs or claim verified noninterference.

## Troubleshooting

| Symptom | First investigation |
| --- | --- |
| `FLOW_CONTRACT_VIOLATION` | Read the reported flow steps. Trace argument and control dependencies, including conditions, disabled state and resource inputs. Do not drop the contract rule to silence it. |
| `FLOW_CONTRACT_REQUIRED` | `--require-flow-contract` was passed without a non-empty `--flow-contract=FILE`. Supply a contract declaring at least one `forbid` edge or `allow_only` restriction. |
| `UIX_PROFILE` naming `browser host contract` | The source carries the host contract declaration, which only neutral admission under `web-uix-1` admits. See [Host contract declaration](#host-contract-declaration). |
| `POLICY_VERSION` | The policy must declare `schema_version` 3. |
| `WASM_UNSUPPORTED_TRUST` | A provider-neutral WASM build received a legacy `confined_adapter` (SES JS) binding; switch to `confined_wasm` or `trusted_host`, or use the legacy JS + SES target. |
| `CAP_DIGEST_MISMATCH`, `CAP_FORBIDDEN_IMPORT`, or `CAP_NOT_PRELOADED` | Check that the injected WASM capability bytes match the manifest's pinned `source_digest`, declare only allowed imports, and are passed in `hostEnv.capabilities` during `mount()`. |
| Browser cannot fetch `actor_wasm_runtime*.wasm` or `fetch_broker_wasm.wasm` | Build the `wasm32-wasip1` runtime crates (see [Setup](setup.md)) and pass `--runtime-dir=...` to `compile-wasm` / `compile-wasm-embed`. |
| `--value-profile=complete` mount error | Rebuild `crates/actor-wasm-runtime/` so the bundled runtime `.wasm` supports `WIR1` v6 and matches `manifest.json`. |
| Read/capability denial | Compare the source actor's declarations with independent policy grants. |
| Imported type mismatch | Check the defining file, alias/re-export identity, selected root and canonical policy schema name. |
| Format check fails | Use `fmt FILE` to preview, then `fmt --write` for intended files; it is independent of semantic admission. |
| A resource waits indefinitely | Inspect upstream `.data` readiness, gates and initialization dependencies. A fallback expression does not remove the dependency. |
| Async result does not update UI | Check owner disposal, action/resource generations, captured versions and pending mutation status. |
| Unknown mutation outcome | Reconcile under the operation contract; do not treat cancellation or missing receipt as rollback. |
| UIX syntax rejected | Confirm `--target-profile=web-legacy` is not forcing legacy mode and that the exact `web-uix-1` subprofile is implemented. |
| Browser startup rejects assets | Check emitted profile/features and adapter release pins; rebuild as one coherent bundle. |
| Windows cannot replace executable | Stop your own preview or use another target directory; do not terminate unrelated running installations. |

The [tutorial tests](../../tests/developer_guide.rs) check Hello World's published
files, composed language-tour fragments, the tutorial's flow contract and the
edits that violate it. The
explicit browser group exercises Hello World and the notebook/noticeboard app.
They are a small starting point for
application-specific tests, not a substitute for testing your own workflows.

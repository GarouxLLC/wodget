# Build, test and integrate

[Guide index](README.md) · [Tutorial](tutorial.md) · [Security model](security.md)

For first-time installation and a runnable starting point, follow [setup](setup.md)
and [Hello World](hello-world.md). This chapter is the command and integration reference.

## Repository and tools

The compiler, CLI, local server, developer tools and browser test driver are Rust.
HTML/CSS/JavaScript are output targets. SES is a pinned third-party runtime in
`vendor/`; retain its version, digest and licenses. You do not need Node, npm,
TypeScript, Python or Docker to build and run the compiler and local tutorials.

Run from the repository root:

```powershell
cargo build --locked
cargo run --locked -- registry-check
```

Use the pinned Rust `1.99.1` toolchain (declared in `rust-toolchain.toml` and `rust-version`).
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
| `check SOURCE POLICY` | Type and authority admission with the selected policy; no assets are written. With `--flow-contract=FILE` it also checks each rule of that flow contract. Without one no flow rule is checked. |
| `ir SOURCE POLICY` | Print admitted typed IR for inspection. |
| `compile-web SOURCE POLICY OUT` | Write bare web application assets and inspection artifacts. |
| `compile SOURCE POLICY OUT` | Write the checked app with demo presentation/inspection chrome. |
| `compile-web-static SOURCE POLICY ADAPTER_OR_DASH OUT` | Write static checked execution assets; `-` means no adapter bytes supplied. |
| `providers-compile --experimental SOURCE POLICY PACKAGE APPROVAL BUILD MATERIAL_ROOT OUT` | Compile an independently approved provider-neutral (`pn2`) module for runtime injection or bundling; a host installs the module. See the [exact build contract](../provider-neutral-building.md). |
| `providers-check SOURCE POLICY PACKAGE APPROVAL OUT` | Check neutral inputs and write inspection artifacts; does not emit an executable app. |
| `providers-report REQUIREMENTS APPROVAL` | Check compatibility with separate operator approval; the report does not approve itself. |
| `serve OUT PORT` | Run the loopback development host over emitted assets. |
| `serve-crm OUT PORT` | Run the local host with synthetic CRM fixtures. `serve-fixtures` is an alias. |
| `registry-check` | Validate C1 obligation IDs and registered source paths. It does not execute proofs. |

For generic capability schemas, inspect `schema-policy SOURCE` and explicitly
review the reported schema fragment before supplying it as operator policy.
Source spellings such as `Packet<number>` resolve to the existing nominal internal
identity.

Global options:

- `--target-profile=web-legacy` is the default; `web-uix-1` opts into the current
  experimental UIX subset. Place the option before the command for clarity.
- `--flow-contract=FILE` names a flow contract for `check`. Any other command
  rejects the option: no other command reads a flow contract.
- `--root DIRECTORY` must appear before the command. For compilation/linking it
  selects import containment and canonical module paths; it does not relocate the
  source/policy CLI arguments. For `fmt`, it is the base for relative filenames.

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

`web-legacy` is a profile name, not a statement that only the original tiny
prototype syntax is supported. It includes later core types, modules, owned forms,
query resources and other admitted features. `web-uix-1` adds reviewed experimental
native controls, synchronous event policies, prop defaults and scoped slots.

```powershell
cargo run --locked -- --target-profile=web-uix-1 compile-web examples/uix-slots.wodget examples/uix-native-policy.json dist-slots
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

Normal `compile-web` emits:

| File | Meaning |
| --- | --- |
| `index.html` | Host entry document. |
| `app.css` | Checked styles in cascade order plus backend defaults. |
| `app.js` | Generated actor programs and trusted host/runtime implementation. |
| `ses.js` | Unchanged pinned SES runtime. |
| `features.json` | Required profile/features for runtime negotiation. |
| `ast.json` | Admitted source structure, including literal values. |
| `ir.json` | Resolved typed program and lowering metadata. |
| `bundle.json` | Manifest written with the output directory, listing its files. |
| `flow-contract.evidence.json` | The flow contract's identity and status. `compile-web` reads no contract, so the status is `not_requested`. |
| `modules.json` | Linked source paths, lexical bindings, exports and line ranges. |
| `routes.json` | Emitted when the program has admitted navigation plans. |

These files are useful for debugging and review, not an authorization protocol for
untrusted replacement code. The `Checked` wrapper is issued by the checker; JSON
AST/IR files cannot simply be deserialized and treated as admitted programs.

In the normal output, an event's typed arguments reach an actor action through
the host; capability calls go through the broker; view evaluation produces checked
values for an owned render plan. The backend mounts/patches that plan and commits
host effects at lifecycle boundaries. Components specialize into the owning actor
and retain instance state/lifetimes. There is no per-value runtime taint wrapper.

Generated JavaScript is an implementation detail, not an extension API. Make
source changes and recompile; adding a hand-written `fetch` or DOM mutation to
generated output escapes the source-level checking contract. Do not distribute
inspection artifacts containing actual secrets or sensitive seed literals.

## Use the compiler from Rust

For file-backed applications:

```rust
use wodget::{check::Policy, source_files};
use std::{fs, path::Path};

fn build() -> Result<(), Box<dyn std::error::Error>> {
    let policy: Policy = serde_json::from_str(&fs::read_to_string(
        "examples/developer-guide/policy.json",
    )?)?;
    let linked = source_files::load(
        Path::new("examples/developer-guide/app.wodget"), None,
    )?;
    let artifacts = linked.compile(&policy, false)?;
    artifacts.write_to(Path::new("dist-first-app"))?;
    Ok(())
}
```

`source_files` owns bounded filesystem acquisition. `modules::link` instead takes
an explicit in-memory source map and is deterministic. `linked.check(&policy)`
returns `Checked`; `web::emit(&checked)` returns in-memory assets. The web backend
does not read files or admit unchecked source. `linked.compile` also includes the
module manifest. `parser::parse`/`compile` single-string APIs reject unresolved
imports; use the module API for libraries.

See [compiler service limits](../compile-service-limits.md) before exposing
compilation to untrusted requests. Source/schema/expression budgets are not a
replacement for wall-clock, memory and process isolation. The CLI's explicit
worker stack avoids a known Windows debug main-stack limitation; it is not a
hosted-service resource security boundary.

## Connect approved provider operations

The compiler retains its closed JSON/NDJSON/Wire transports and built-in
host adapters. The separate provider-neutral ABI (`pn2`)
implements injection, bundling, typed transport and
retirement, with an explicitly experimental
[build command](../provider-neutral-building.md) and a runnable
[independent notes host](../../examples/provider-neutral/README.md).
Each `pn2` provider configuration requires `"custody": "browser"`
([build contract](../provider-neutral-building.md)).
Policies must declare `schema_version` 3. Arbitrary provider DOM
renderers and the strict actor/capability boundary profile remain unsupported.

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

`compile-web` emits the normal SES-compartment path. `compile-web-static` emits
static checked actors, requiring admitted adapter bytes when the policy's provider
bindings require them. It does not make arbitrary author JavaScript safe and does
not by itself install HTTP security headers or authentication. The plain loopback
`serve` commands are developer hosts.

There is no supported `compile-web-workers` CLI command today.

## Validation loop

For application changes, run formatting, admission under the intended policy and
profile, then browser scenarios. For language/compiler work, also run the relevant
Rust tests and repository checks:

```powershell
cargo fmt --check
cargo test --locked --test developer_guide
cargo clippy --locked --lib --bins --test developer_guide -- -D warnings
cargo run --locked -- registry-check
cargo test --locked --test browser developer_guide_ -- --ignored --test-threads=1
```

The browser tests are ignored by the default suite because they require real
Chromium and loopback IO. Set `BROWSER_BIN` to a Chromium executable if automatic
discovery does not find one. Missing browser execution is not a passing browser
test. Firefox/WebKit testing is currently deferred; do not claim cross-browser
acceptance from Chromium results.

Test direct effects and control effects. Include disallowed reads/calls,
conditions on a contract source around a forbidden sink, malformed provider
values, reordered keys, scope removal, stale results, pending edits and unknown
mutations as relevant. Run `check` with the application's flow contract when
data/effect wiring changes. Treat budgets as explicit behavior: tests should
check rejection before unintended partial effects.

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

Only neutral admission under `--target-profile=web-uix-1` (`providers-check`,
`providers-compile --experimental`) admits a source that carries the
declaration. `check` and `compile` reject it under every target profile, at the
line and column of the declaration:

```text
UIX_PROFILE at LINE:COLUMN: browser host contract trusted_document_observers requires neutral mounted web-uix-1 admission
```

Because `--flow-contract` is read only by `check`, no command currently checks
a flow contract on a provider-neutral build or on a program carrying this
declaration.

## Find the right implementation layer

| Path | Responsibility |
| --- | --- |
| `src/language/` | Source AST, lexer/parser, linking, lexical resolution, typing and composition. |
| `src/analysis/` | Reactive execution dependencies and the endpoint inventory used by provider admission. |
| `src/flow_contract/` | Flow-contract parsing, endpoint resolution, the dependency analysis and evidence. |
| `src/values/`, `src/forms/`, `src/resources/`, `src/execution/` | Bounded value domains and deterministic coordination semantics, with owned runtime contracts. |
| `src/render/` | Abstract render plan and identity boundary. |
| `src/backends/web/` | HTML/CSS/JavaScript emission, template lowering, DOM patching and browser effects. |
| `src/runtime/` | Emitted runtime and effect/resource orchestration. |
| `src/providers/` | Closed provider bindings, wire plans and synthetic fixture implementations. |
| `src/source_files.rs`, `src/artifacts.rs`, `src/server.rs` | Source IO, artifact writes and local serving. |
| `src/demo.rs` | Optional demo chrome separate from the bare web backend. |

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
| `UIX_PROFILE` naming `browser host contract` | The source carries the host contract declaration, which only neutral admission under `web-uix-1` admits. See [Host contract declaration](#host-contract-declaration). |
| `POLICY_VERSION` | The policy must declare `schema_version` 3. |
| Read/capability denial | Compare the source actor's declarations with independent policy grants. |
| Imported type mismatch | Check the defining file, alias/re-export identity, selected root and canonical policy schema name. |
| Format check fails | Use `fmt FILE` to preview, then `fmt --write` for intended files; it is independent of semantic admission. |
| A resource waits indefinitely | Inspect upstream `.data` readiness, gates and initialization dependencies. A fallback expression does not remove the dependency. |
| Async result does not update UI | Check owner disposal, action/resource generations, captured versions and pending mutation status. |
| Unknown mutation outcome | Reconcile under the operation contract; do not treat cancellation or missing receipt as rollback. |
| UIX syntax rejected | Confirm `--target-profile=web-uix-1` and that the exact subprofile is implemented. |
| Browser startup rejects assets | Check emitted profile/features and adapter release pins; rebuild as one coherent bundle. |
| Windows cannot replace executable | Stop your own preview or use another target directory; do not terminate unrelated running installations. |

The [tutorial tests](../../tests/developer_guide.rs) check Hello World's published
files, composed language-tour fragments, the tutorial's flow contract and the
edits that violate it. The
explicit browser group exercises Hello World and the notebook/noticeboard app.
They are a small starting point for
application-specific tests, not a substitute for testing your own workflows.

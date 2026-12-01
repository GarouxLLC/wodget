# Portable notes provider

Provider-neutral example using ABI `pn2` with `"custody": "browser"` on the
provider configuration (see [provider-neutral building](../../docs/provider-neutral-building.md)).
This uses only this repository, Rust and a browser. Data is synthetic, held in
memory and lost when the process ends. No external backend, credentials,
database, Node or package-manager runtime is needed.

Build the compiler, then run the Rust example (PowerShell):

```powershell
cargo build --locked --target-dir target/uix-family
cargo run --locked --target-dir target/uix-family --example provider_neutral_notes -- target/uix-family/debug/wodget.exe test-output/portable-notes runtime confined_adapter anonymous
```

On Linux/macOS omit `.exe`. Open the printed loopback URL; Ctrl+C stops the
process. The arguments after the owned output directory are:

| Argument | Choices |
|---|---|
| Delivery | `runtime`, `bundled` |
| Trust | `trusted_host`, `confined_adapter` |
| Host continuity | `anonymous`, `session` |

Use a separate output directory for each running instance. The driver invokes
the actual `providers-compile --experimental` CLI and retains:

- `inputs/`: source, language policy, supplier package, fixed synthetic operator
  approval, build manifest, implementation and license inventory.
- `compiled/`: the unmodified CLI output.
- `site/`: a separate host installation with `index.html` and `app.js`, preserving
  the compiled module and its source/license inventory.

The host starts with an empty root, loads the pinned SES runtime and stylesheet,
and passes its independently prepared approval identity and plans to `mount`.
Runtime trusted mode injects a callable; runtime confined mode supplies pinned
source. Bundled modes inject no implementation override. The same app, contract
and provider source run in every mode.

Save a note, filter the list, and observe the three streamed messages. Enter
`!deny` to exercise a confirmed refusal without creating a note. **Dispose**
removes the app; **Mount** performs fresh admission. In session mode, **Change
session** retires the previous generation immediately; use Mount to install the
new generation. This simulates continuity only, not real authentication.

## Files and responsibilities

| File | Role |
|---|---|
| [app.wodget](app.wodget), [types.wodget](types.wodget) | Typed actor, query/mutation/stream resources and HTML/CSS view |
| [provider.js](provider.js) | Self-contained factory translating semantic values and approved transport offers |
| [fixture.rs](fixture.rs) | Fixed synthetic contract, explicit operator choices, plans and mode-specific source pins |
| [driver.rs](driver.rs) | CLI invocation and host setup, kept outside the compiler |
| [service.rs](service.rs) | Bounded local HTTP/NDJSON service and orderly test teardown |
| [../provider_neutral_notes.rs](../provider_neutral_notes.rs) | Executable Rust example entry point |

The example deliberately constructs approval for one known actor and three known
operations. It is **not** a requirements-to-approval tool for arbitrary apps.
Its port grants, loopback destinations, allowed receipt rules and zero-
credential plans are synthetic operator decisions. A real deployment must review
and authenticate its own package, operator policy, implementation, server
semantics and host plans. Do not copy this fixture's approval into production.

The service permits local cross-origin calls for this synthetic example, keeps
at most 128 notes of 256 UTF-8 bytes each, and bounds request parsing and worker
count. It is not a production HTTP or authorization server. Trusted provider code
still has host ambient authority; choosing bundled delivery does not confine it.
Confined delivery uses fresh SES compartments, with the documented semantic and
synchronous-CPU premises.

See [provider-neutral building](../../docs/provider-neutral-building.md).

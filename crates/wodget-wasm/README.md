# Browser compiler

`wodget-wasm` runs the Wodget compiler in a browser. It reads one JSON
request on standard input and writes one JSON response on standard output:

```json
{"target": "wasm", "per_actor_isolation": true, "entry": "app.wodget", "sources": {"app.wodget": "app \"Hi\" { ... }"}, "policy": "{...}", "flow_contract": "{...}", "profile": "web-uix-1", "application_base": "/"}
```

`target` is optional and defaults to `"wasm"`:

- `"wasm"` (default): compiles with the WebAssembly target (`compile-wasm`),
  emitting text artifacts (`index.html`, `app.css`, `dom-shell.mjs`,
  `manifest.json`, `flow-contract.evidence.json`, `modules.json`) into `files`
  and base64-encoded binary WIR slices (`actor-0.wir` .. `actor-{N-1}.wir` in
  default per-actor isolation mode, or `app.wir` with a `WASM_SHARED_ACTOR_VM`
  warning when `"per_actor_isolation": false`) into `binary_contents` and
  `binary_files`, with zero `app.js`, zero `ses.js`, and a strict
  `'wasm-unsafe-eval'` CSP.
- `"web"`: compiles with the legacy JavaScript + SES web target
  (`compile-web`), emitting `index.html`, `app.css`, `app.js`, `ses.js`,
  `ir.json`, etc.
- Any other value is rejected with `REQUEST_FORMAT`.

`per_actor_isolation` is an optional boolean on `wasm` compile requests
(defaulting to `true`). Non-boolean values, or passing `per_actor_isolation` on
`discover` or `web` requests, are rejected with `REQUEST_FORMAT`.

The default isolated output uses the staged 6C host, just like the CLI.
Serve it with the `candidate-host` broker described in the
[runtime setup instructions](../../docs/developers/setup.md). The shared VM
option uses the immediate broker. Both broker builds have the same filename.

The response is:

```json
{
  "status": "compiled",
  "target": "wasm",
  "files": {"index.html": "...", "app.css": "...", "dom-shell.mjs": "...", "manifest.json": "...", "flow-contract.evidence.json": "...", "modules.json": "..."},
  "binary_files": ["actor-0.wir", "actor-1.wir"],
  "binary_contents": {"actor-0.wir": "<base64>", "actor-1.wir": "<base64>"},
  "warnings": [],
  "flow": {"identity": "...", "status": "not_requested", "rules": []}
}
```

(`binary_contents` is omitted when there are no binary files.) On error, the
response is `{"status": "rejected", "diagnostics": [...]}` (with `"flow"` when
a flow rule failed). Diagnostics keep the compiler's codes, messages, lines,
columns and byte ranges.

`flow_contract` is optional. When it is present, the program is checked against
the contract before it is compiled, as `check --flow-contract` does, and `flow`
gives the contract's identity, its status (`checked` or `not_requested`) and
each rule's status. A program that breaks a rule is `rejected` with the
`FLOW_CONTRACT_VIOLATION` diagnostics and a `flow` whose status is `failed`. A
malformed contract is rejected with a diagnostic whose `source` is
`flow.contract.json`. Without the member, no flow rule is checked.

`"operation": "discover"` reads no policy. It links the sources and returns
`{"status": "discovered", "input_sites": [...], "capabilities": [{"name", "kind"}]}`:
the named input sites the compiler's own input-site pass records, and every
shared write capability (`write`) and operation (`query`, `mutation`, `stream`
or `view`). It proposes no flow rule. The playground's visual contract editor
uses it.

It calls the same linker, checker, flow-contract analysis, WASM backend and web
backend as `check`, `compile-wasm` and `compile-web`. Sources come from the
request instead of the file system, so imports resolve only within `sources`.
Programs that declare assets are rejected, because no asset bytes are supplied.

## Build

```text
rustup target add wasm32-wasip1
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/wodget-wasm/Cargo.toml
```

The module is written to
`crates/wodget-wasm/target/wasm32-wasip1/release/wodget-wasm.wasm` (about
5 MiB). Native builds of the same crate run the tests:

```text
cargo test --locked --manifest-path crates/wodget-wasm/Cargo.toml
```

On `wasm32-wasip1` the standard library exports the entry point, so the crate
keeps `unsafe_code = "forbid"` and needs no wasm-bindgen or hand-written
exports. `build.rs` reserves the 64 MiB stack the CLI gives its compiler
thread, because this target has no threads.

## Browser host

[`site/host/compiler.mjs`](../../site/host/compiler.mjs) provides only the
WASI calls the program uses: standard input and output, a clock, random bytes
and exit. Every file-system and other call returns `ENOSYS`, so the compiler
sees no files, network or environment. Each compilation uses a fresh instance.

This is test evidence of compiler behavior in another host, not a separate
compiler or a security boundary. Checked kernels and the vendor runtime are
unchanged.

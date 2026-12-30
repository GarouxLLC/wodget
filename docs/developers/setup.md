# Set up your development environment

[Guide index](README.md) · Next: [Hello World](hello-world.md)

You need a repository checkout, Rust/Cargo and a browser to build your first
Wodget app. The compiler, formatter, WebAssembly runtimes and local development
server are Rust. Your `.wodget` source compiles primarily to WebAssembly
bundles (`app.wir`, `app.css`, `dom-shell.mjs`, `index.html`, `manifest.json`,
and `.wasm` runtime modules, without `app.js` or `ses.js`), with
classic JavaScript + SES retained as a legacy compatibility target. You do not
need to write JavaScript or install Node, npm, TypeScript, Python or Docker.

`.wodget` is the canonical source extension. Existing `.ifc` files remain
supported, and a project can import both. See [source extensions](../source-extensions.md)
for module identity and migration details.

## 1. Install the tools

Install Rust and Cargo using the [official Rust installer](https://rust-lang.org/tools/install/).
On Windows, follow its prompts for the Visual Studio C++ build tools. On Linux
or macOS, follow the installer instructions for your OS and its native linker.
Open a new terminal after installation, then check:

```text
rustc --version
cargo --version
```

The repository pins Rust/Cargo **1.99.1**, also the supported Rust floor for the
compiler and public release tooling. The scoped formal/native gates have run on
Windows and Linux x86-64. GitHub candidate-wide CI and Linux Chromium acceptance
are still pending; macOS remains unaccepted. Rustup reads `rust-toolchain.toml`
automatically. Normal builds use proof-erasure Rust libraries but do not launch
Verus or an SMT solver. See the [release ledger](../releases/README.md).

To build the WebAssembly runtime modules locally (`actor_wasm_runtime_core.wasm`,
`actor_wasm_runtime.wasm` and `fetch_broker_wasm.wasm`), also add the
`wasm32-wasip1` target to your pinned Rust toolchain:

```text
rustup target add wasm32-wasip1
```

Use a current Chromium-based browser for the documented browser checks. Compiling
does not require a browser; opening the generated app does. Firefox/WebKit are
not part of the repository's current acceptance suite.

## 2. Get the source

If you already have a checkout, open a terminal in its root directory. Otherwise,
clone the repository:

```text
git clone https://github.com/GarouxLLC/wodget.git
cd wodget
```

You should see `Cargo.toml`, `Cargo.lock`, `src`, `examples` and `docs`. All guide
commands run from this directory. There is no published package installation
assumed by this guide; build the checked-out compiler revision.

## 3. Build and check the example

These commands work in PowerShell and common Unix shells:

```text
cargo build --locked
cargo run --locked -- check examples/hello-world/app.wodget examples/hello-world/policy.json
```

`--locked` uses the checked-in dependency versions. The first build may download
Rust dependencies. Once they are cached, you can add `--offline`; it cannot obtain
missing dependencies. Build output lives in `target/` and may occupy several GB.

The `check` command should finish successfully and print `Admitted program`,
followed by the flow contract's status. It checks source and policy without
launching a browser or invoking a provider.

Cargo's `--` separates Cargo options from compiler arguments. For example,
`--locked` belongs before it; `check` belongs after it. The binary is named
`wodget` (`target/debug/wodget.exe` on Windows).

## 4. Build the local WebAssembly runtimes and open Hello World

Build the actor and the staged 6C broker for the default isolated CLI target.
Keep the immediate broker in a separate directory because both builds use
the same filename and export different functions.

```text
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml --features candidate-host --target-dir crates/fetch-broker-wasm/target/candidate
```

Copy the built binaries into `dist-runtime/`:

- `crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm` -> `dist-runtime/actor_wasm_runtime.wasm`
- `crates/fetch-broker-wasm/target/candidate/wasm32-wasip1/release/fetch_broker_wasm.wasm` -> `dist-runtime/fetch_broker_wasm.wasm`

For `--immediate-shell` or `--shared-actor-runtime`, build the same broker
without `--features candidate-host` or `--target-dir`. Copy its output from
`crates/fetch-broker-wasm/target/wasm32-wasip1/release/` and the same actor
into `dist-immediate/`. Pass `--runtime-dir=dist-immediate` for those builds.

Now compile Hello World to WebAssembly and serve it locally:

```text
cargo run --locked -- --runtime-dir=dist-runtime compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello
cargo run --locked -- serve dist-hello 4000
```

Keep the second command running and open [http://127.0.0.1:4000](http://127.0.0.1:4000).
Expect a greeting, a name field, **Add one**, **Reset**, **Post the count**, a
counter and a board below. Change the name and click the buttons: the board
shows the count you post, never the name. Stop the local server with **Ctrl+C** when finished.
Use HTTP through the server rather than opening `index.html` with a `file:` URL.
`wodget serve` automatically detects standalone WebAssembly bundles
(`manifest.json` + `app.wir` + `dom-shell.mjs`), serves allowlisted files and
`.wasm` modules with `application/wasm`, and sends a strict `'wasm-unsafe-eval'`
CSP without JavaScript `'unsafe-eval'`. The server binds loopback and this
example has no external provider operations.

If you need the legacy JavaScript + SES target (`compile-web`) without building
the `wasm32-wasip1` runtime modules, see
[Legacy JavaScript + SES target](building.md#legacy-javascript--ses-target).

Continue with [Hello World explained](hello-world.md), which includes every
source, policy and flow-contract declaration and a small exercise.

## If something goes wrong

| Symptom | Next step |
|---|---|
| `cargo` or `rustc` is not found | Restart your terminal and check the Rust installer's PATH setup. |
| `wasm32-wasip1` target is not installed | Run `rustup target add wasm32-wasip1` for the pinned `1.99.1` toolchain. |
| Browser fails to load `actor_wasm_runtime*.wasm` or `fetch_broker_wasm.wasm` | Build the two WASM runtime crates, copy them into `dist-runtime/`, and pass `--runtime-dir=dist-runtime` to `compile-wasm`. |
| Windows cannot find a linker | Install the C++ build tools requested by the Rust installer. |
| Offline dependency resolution fails | Build once with network access without `--offline`, retaining `--locked`. |
| Source/policy file not found | Run from the repository root; CLI file paths are relative to your current directory. |
| Port 4000 is busy | Use another port, such as `serve dist-hello 4001`, and open that URL. |
| Output replacement is rejected | Choose a new output directory. The compiler refuses to overwrite unrelated or modified files in a nonempty directory. |
| Source edits do not appear | Re-run `compile-wasm` (or `compile-web` for the legacy JS target), then refresh the browser. There is no automatic rebuild or hot reload. |
| Windows cannot replace the compiler executable | Stop your own running preview before rebuilding compiler code, or use a separate Cargo target directory. |

For a separate build cache, add `--target-dir target/my-build` before Cargo's
`--` consistently in build/run/test commands. Rebuilding `.wodget` files does not
require changing the Rust compiler. See [build workflow](building.md) for the
full CLI and test-driver prerequisites.

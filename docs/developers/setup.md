# Set up your development environment

[Guide index](README.md) · Next: [Hello World](hello-world.md)

You need a repository checkout, Rust/Cargo and a browser to build your first
Wodget app. The compiler, formatter and local development server are Rust.
Your `.wodget` source compiles to HTML, CSS and JavaScript; you do not need to write
JavaScript or install Node, npm, TypeScript, Python or Docker.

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

## 4. Open Hello World

```text
cargo run --locked -- compile-web examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello
cargo run --locked -- serve dist-hello 4000
```

Keep the second command running and open [http://127.0.0.1:4000](http://127.0.0.1:4000).
Expect a greeting, a name field, **Add one**, **Reset**, **Post the count**, a
counter and a board below. Change the name and click the buttons: the board
shows the count you post, never the name. Stop the local server with **Ctrl+C** when finished.
Use HTTP through the server rather than opening `index.html` with a `file:` URL.
The server binds loopback and this example has no external provider operations.

Continue with [Hello World explained](hello-world.md), which includes every
source, policy and flow-contract declaration and a small exercise.

## If something goes wrong

| Symptom | Next step |
|---|---|
| `cargo` or `rustc` is not found | Restart your terminal and check the Rust installer's PATH setup. |
| Windows cannot find a linker | Install the C++ build tools requested by the Rust installer. |
| Offline dependency resolution fails | Build once with network access without `--offline`, retaining `--locked`. |
| Source/policy file not found | Run from the repository root; CLI file paths are relative to your current directory. |
| Port 4000 is busy | Use another port, such as `serve dist-hello 4001`, and open that URL. |
| Output replacement is rejected | Choose a new output directory. The compiler refuses to overwrite unrelated or modified files in a nonempty directory. |
| Source edits do not appear | Re-run `compile-web`, then refresh the browser. There is no automatic rebuild or hot reload. |
| Windows cannot replace the compiler executable | Stop your own running preview before rebuilding compiler code, or use a separate Cargo target directory. |

For a separate build cache, add `--target-dir target/my-build` before Cargo's
`--` consistently in build/run/test commands. Rebuilding `.wodget` files does not
require changing the Rust compiler. See [build workflow](building.md) for the
full CLI and test-driver prerequisites.

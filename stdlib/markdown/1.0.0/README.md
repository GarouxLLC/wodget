# std/markdown 1.0.0

This is a frozen distribution of the repository's Apache-2.0
[Markdown engine](../../../crates/doc-capabilities/markdown/src/engine.rs)
and [layout ABI](../../../crates/layout-capabilities/layout-cap-abi/src/lib.rs).
The catalog version identifies this package and its ABI, independently of
the Cargo workspace version. See the [resolver rules](../../../docs/functional-package-decisions.md#p2-offline-standard-packages).

The artifact is 103,402 bytes. Its SHA-256 digest is
`e9e2964adfb31d5ea95893e031237355db8726cb644b502ab98ef6c29f2935db`.
It was built on Windows from the PR 38 source tree with Rust 1.99.1 and
the locked release profile.

```sh
cargo build --locked --manifest-path crates/doc-capabilities/Cargo.toml --release --target wasm32-unknown-unknown -p doc-markdown-v1
```

Compare the output under `crates/doc-capabilities/target/wasm32-unknown-unknown/release/`
to the pinned artifact. Compiler and platform differences may change the
bytes. Never replace the distributed bytes implicitly with a local build.
To update, review the engine, ABI, local operation ports and budgets, create
a new catalog version and digest, and rerun the resolver and browser tests.
The compiler includes this artifact for inspection. Embed hosts provide
the same bytes when mounting an app that explicitly selects the package.

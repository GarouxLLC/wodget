# std/charts 1.0.1

The package distributes the Apache-2.0 [Sankey engine](../../../crates/layout-capabilities/sankey/src/layout.rs)
with the [layout ABI](../../../crates/layout-capabilities/layout-cap-abi/src/abi.rs).
Its only public operation is `charts.sankey`. The [contract](../../../src/providers/neutral/sankey.rs)
uses binding `platform.layout.sankey.v1`, export `compute_sankey`, operation ID 0.

The pinned module is 49,668 bytes. Its SHA-256 is
`9a0c09e75cbc793ea0bb90fc8d79dee3298b24346600b8cd66ed19a62448733e`.
This version checks stage and iteration limits before conversion to WASM indices.
It was built from the linked sources on Windows with Rust 1.99.1.

```sh
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/layout-capabilities/Cargo.toml -p sankey-layout-v1
```

Compare the build under `crates/layout-capabilities/target/wasm32-unknown-unknown/release/`
with this artifact. Toolchains and build environments can affect the digest.
Review the engine, bounds, invocation grants and ABI before changing the
catalog version and pin. The compiler checks the distributed module. The
[embedding host](../../../docs/standard-package-examples.md) supplies those
same bytes separately.

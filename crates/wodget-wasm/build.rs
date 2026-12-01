fn main() {
    // The CLI runs the compiler on a worker thread with the `compiler_stack_bytes`
    // default (64 MiB). WASI preview 1 has no threads, so reserve the same main
    // stack at link time instead of depending on the 1 MiB WebAssembly default.
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm") {
        println!("cargo:rustc-link-arg-bins=-zstack-size=67108864");
    }
}

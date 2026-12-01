# Wodget Agent Instructions

This is the standalone open-source Wodget repository. All compiler, developer
tooling, website-builder, and test-driver source is Rust. HTML/CSS/JS are
compilation targets; SES is a pinned third-party runtime.

Keep deterministic checks separate from browser/IO effects. Update
`docs/contracts.md` and `docs/systems.json` when a boundary changes. Contracts
are C1 only: **do not write proofs**, invoke proof tooling, claim verified
noninterference, or imply production acceptance. Tests are test evidence. Keep
sample data synthetic and local-only. Any real backend or provider retains
server-side authorization.

## Scoped formal-work exception (owner authorized 2026-11-17)

Proof development and verification tooling are authorized only for
`crates/flow-kernel-checked/`, `crates/fetch-boundary-checked/`,
`verification/flow-kernel/`, and `verification/actor-fetch/`, plus their Rust
integration, evidence harness, and CI gates. The targets are `FG-01..04` and
`FM-01..03`. `FM-JS` remains conditional on the explicit, unproved `F-A1..F-A6`
runtime/host premises. Register targets prospectively and report pending,
failed, and verified obligations accurately. No whole-compiler, graph-lowering,
JavaScript-refinement, noninterference, or production-security claim follows
from this exception. The C1-only rule continues everywhere else. Use the same
executable checker source in verification and ordinary Cargo builds; do not
introduce project-owned assumptions or bypasses to discharge obligations.

Use focused Rust tests and the explicit real-browser suite when changing emitted
behavior. Run `cargo fmt --check`, strict `cargo clippy --locked --all-targets -- -D warnings`,
and `cargo run --locked -- registry-check`. Do not introduce Node, TypeScript,
or Python build/test dependencies. Never modify the vendor runtime casually;
retain exact version, digest, and upstream licenses.

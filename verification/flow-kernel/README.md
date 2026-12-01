# Graph checker: statement, production connection, and trusted base

Status: universal core verification, same-snapshot ordinary production builds and
both independent review rounds are complete locally on Windows/Linux. The full
RH-05 application evidence gate is also complete; see
[compiler evidence](compiler-evidence.md). This is not production acceptance.
See [the review and validation record](reviews.md).

## Mathematical scope

`model.rs` defines finite graph paths independently of solver output. A derivation
starts with an actual seed and follows directed edges, applying their ordered
Select/Wrap/Flatten/Whole/Control operations. `reachable` existentially quantifies
over all finite derivations. Cycles and zero-edge paths are admitted. Wrap widens
to the first twelve segments. Different names of the same segment kind are
disjoint; incompatible structural kinds are conservatively compatible. These
are specified abstract semantics, not a proof about concrete browser values.

| Obligation | Exact statement and implementation |
| --- | --- |
| FG-01 | `check_slice` acceptance establishes backward closure and root inclusion. `slice_preserves_graph_path` proves every node on **any** finite graph path ending at a root lies in the slice, including paths whose transfers discard all facts. |
| FG-02 | `check` acceptance implies `solution_closed` and that every seed-derived reachable fact at every slice node occurs in the candidate. `certificate_coverage` proves this by induction over a finite derivation, using only checked seed inclusion and edge closure. |
| FG-03 | `graph_exclusion` combines coverage, preservation of seed identity, and `excludes`' exhaustive negative probe check. No compatible reachable source fact exists at the queried slice node. |
| FG-04 | `check_witness` acceptance implies a derivation with the claimed source, final node and final fact, using exactly the recorded edges. Candidate membership alone cannot establish this. |

The candidate may overapproximate reachability. Neither minimality, shortest
witnesses nor the worklist solver is assumed. Certificate slot indices are
untrusted hints: the checker validates each against the actual transferred fact.
Malformed indices, omitted seeds, nonclosed slices and missing edge consequences
reject. Aggregate budget exhaustion returns `Exhausted`, never acceptance. The
work allowance is not a bound on allocator/OS behavior or wall-clock execution.

## Connection to the production compiler

The root Cargo manifest has an unconditional path dependency on this crate.
Ordinary Cargo and Verus consume the same executable source; only proof/spec
annotations erase. There is no executable feature switch in the checked crate.
The repository Rust toolchain is pinned to the verifier-compatible `1.99.1`.

`src/flow_contract/kernel.rs` delegates transfer, compatibility, slice validation,
solution validation and witness validation. `analysis::Engine::solved` cannot
construct its accepted run without checker acceptance. Its retained run owns the
exact encoded graph, seeds, certificate and slice. Negative probes check both
source bounds and membership in that slice and inspect that retained certificate;
positive reports replay against that same retained graph. Rejection produces
`FLOW_CONTRACT_INCOMPLETE`. Normal compilation without a requested contract still
checks no flow rules; linking the checker does not create a default flow policy.

The bridge in `verified_bridge.rs` remains unproved Rust. It interns field/variant
names, preserves edge order and all facts, builds untrusted lookup hints, and
maps results to diagnostics. Tests exercise malformed candidates, retained-state
identity, Unicode/name/segment distinctions and forged witnesses. Endpoint
resolution, graph lowering, the worklist solver, feature-gated evidence export,
serialization and emitted JavaScript also remain outside these proofs. A missing
edge in lowering can produce a valid certificate for the wrong graph. Only the
separate correspondence tests/inventory address that gap in this milestone.

## Reproducing verification

Install the exact Rust and official Verus archive named in `toolchain.json`.
Verify its archive checksum before extraction. `tool-files.json` pins the entire
distributed tool directory on Windows/Linux, including solver, metadata, builtins,
macros, vstd library and launcher. These hashes were recorded from those
checksum-verified archives. They are integrity pins, not proof of upstream tools.

From the repository root, with an absolute `VERUS` path and a **new** output path:

```text
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- formal . VERUS NEW_OUTPUT
cargo test --locked --manifest-path crates/flow-kernel-checked/Cargo.toml
cargo clippy --locked --manifest-path crates/flow-kernel-checked/Cargo.toml --lib -- -D warnings
```

The driver audits parsed Verus/Rust source, rejects unverified executable bodies,
assumptions, custom derives/attributes and executable configuration switches,
verifies a source snapshot, and checks source identities again before reporting.
It uses whole-crate verification with lifetime/erasure checks enabled,
`--no-cheating`, Z3, resource limit 10 and one verification thread. It admits no
user-supplied verifier flags. `function-inventory.json` freezes every observed
project and imported function; target/inventory changes require review. Function
details are a selection/inventory check, not a claim that imported functions were
proved by this invocation. The positive run must have nonzero successful checked
obligations, no errors and whole-crate selection.

Every gate also requires failure of a false postcondition, rejection of a project
assumption by both the source audit and verifier, and failed verification after
changing the **actual** Control transfer to drop control provenance. These controls
use disposable snapshots; they do not alter production sources. A fourth control
demonstrates nested `cfg!` can verify true and return false under ordinary Cargo;
the parsed source audit must reject it, including inside `matches!`/`seq!`.

The driver validates both Cargo manifests, rejects alternate library paths,
custom build scripts, features on the checked crate and Cargo configuration or
dependency overrides. It snapshots the complete production Rust source and
compile-time assets, runs Cargo metadata on that snapshot, verifies the exact
selected checked-library path, and builds the ordinary compiler **in release
mode** from fresh target artifacts. The report records resolved features, the
production binary and checked-library hashes, lock/source hashes, and the driver
executable hash. It rechecks original and copied inputs after the build. Use a
short output path on Windows (for example `target/fw01`), since MSVC tools can
still reject excessively long intermediate filenames. The gate fails in that
case; it never substitutes a prior artifact. Reports are
written only after all gates finish. Existing output directories are refused.

## Trusted dependencies and remaining bridges

This work does not verify Verus, Rust, SMT, hardware, OS, Cargo or proc-macro
erasure. The trusted base is explicitly:

- The pinned Verus translator/driver, its Rust front end and erasure/type/lifetime
  checks; Z3's answers and Verus' encoding of integer/sequence/set logic.
- The complete pinned `vstd.vir` and executable/spec correspondence in vstd,
  including its trusted `std_specs::vec` models for length, indexing, creation,
  push, insert, remove, truncate and clone, Option specifications, builtin equality,
  sequence/set axioms and arithmetic library lemmas. The imported-function list
  records the transitive names exposed by this build, including library axioms;
  it does **not** reclassify those axioms as project proofs.
- The pinned builtin/macros implementation (including `verus!`, `Structural`,
  `View`, enum projection generation and proof erasure), normal Rust compilation,
  standard library/allocator behavior, and dependency checksums in Cargo.lock.
- The audit/driver, source-to-build identity binding, symbol/collection conversion,
  caller checks, and production control flow: reviewed/tested, not formally proved.

There are no project-owned `assume`, `admit`, external bodies, foreign wrappers or
assumed specifications. Additional trusted dependencies or changed imported
functions must be reviewed and pinned before updating the inventory. A gate
report is a build attestation, not a self-authenticating proof object or a claim
of complete browser information-flow coverage.

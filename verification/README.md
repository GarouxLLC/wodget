# Limited formal subprojects

Owner authorized implementation on 2026-11-17. The governing requirements are
section 4 of `docs/experimental-alpha-release-spec.md` and RH-04, RH-05 and RH-05F
of its implementation plan. **FG-01..04 are verified in the shared graph core**,
with two independent reviews. RH-05 production compiler evidence is complete
locally on both supported targets. **FM-01..03 are verified in the executable
fetch reference model**, with two independent review/fix rounds. Its effect-plan
validator is used by ordinary compiler admission; FM-JS remains conditional.
The scoped exception is in root `AGENTS.md`; other repository contracts remain C1.

The graph checker must establish FG-01..04 on arbitrary admitted graphs and
certificates and be the implementation called by the normal compiler. The fetch
model must establish FM-01..03; FM-JS stays conditional on F-A1..F-A6. Neither
result proves lowering completeness, JavaScript refinement or noninterference.

Downloaded verifier/source distributions are local-only under `.tools/`; raw
verification outputs are under `.evidence/`. Tool identities and reproducible
commands belong in tracked manifests. No test or empty verifier run establishes
a theorem. Do not change a pending status until the complete executable contract
and corresponding theorem verify with the audited toolchain and source identity.

## Completion ledger

| Requirement | Status |
| --- | --- |
| Scoped repository authorization and prospective obligations | Recorded |
| Pinned Verus/Rust/vstd/SMT identity gates on Windows and Linux | Passed locally on both supported targets |
| Graph declarative semantics and transfer/probe executable correspondence | Verified and independently reviewed |
| Checked public graph boundary, slice/solution/witness contracts, FG-01..04 | Verified and independently reviewed |
| Actual compiler integration; no unverified success path | Wired into normal kernel; RH-05 supported-target gates and reviews complete |
| Independent oracle and core mutation/negative controls | Passed on Windows and Linux |
| Complete compiler evidence export and application corpus | Complete locally on Windows/Linux; 16 paired cases, representative CRM measurement and two review/fix rounds |
| Fetch policy, authority/lifecycle machine, FM-01..03 | Verified and independently reviewed; 46 obligations on Windows/Linux |
| Production effect-plan validation and profile eligibility | Unconditional shared checker call; same-snapshot ordinary compiler builds and closed applicability report |
| F-A1..F-A6 inventory/mapping and observed Chromium correspondence | Documented unproved premises; 40 fetch and 8 graph Chromium runs passed locally |
| Trust/selection/build-identity audit and negative controls | Passed locally; remote CI jobs defined but not run |
| Two consecutive clean-context review/fix rounds per implementation stage | Complete for graph core, RH-05 and RH-05F |

Publication, licensing choices and release tags are not authorized by the request
to implement the models. Their separate release-plan gates remain separate.

## Current evidence, not release acceptance

The graph core has passed 55 verifier obligations on Windows and Linux with
Verus `0.2026.11.02.8bf68ee`, Rust `1.99.1`, and Z3 `4.16.0`. Its same-source
Cargo tests include all 512 directed graphs
on three nodes under identity/control edge modes, malformed certificates,
exhaustion, conservative extra facts, forged witnesses and field/widening cases.
The exhaustive small-graph oracle is limited to two source IDs, empty field paths
and a control bit. A separate independent oracle now covers 34,476 ordered
transfer cases, 2,601 compatibility pairs, 11/12/13/32-segment inputs and thirteen
128-node graphs. All nine core tests pass on Windows and Linux.

The default compiler depends on this crate and the kernel delegates transfer,
probe compatibility, slice checking, solution checking and final witness replay
through `src/flow_contract/verified_bridge.rs`. No proof-tool process is launched
by ordinary compiler builds or checks. This adapter is unproved; RH-05 supplies
the required integration evidence and negative controls. Mere linking would not
establish that obligation.

`harnesses/release-hardening` implements whole-crate verification with pinned tool
file identities, a parsed-source audit, project/imported function inventories,
source snapshots and four mandatory negative controls (false postcondition,
project assumption, mutation of the actual Control transfer, and a nested
configuration that verifies differently from ordinary Cargo). Both platforms
have built optimized production compiler binaries from the verified snapshot;
reports record resolved Cargo targets/features and hashes of the binary and
checked library. The gate rejects alternate manifests, build scripts, Cargo
configuration and dependency overrides. First-round findings in macro traversal
and Cargo target identity were fixed before the clean second review.
See `flow-kernel/README.md` for the exact trusted base and
unproved production bridges. Its report explicitly does not claim release
acceptance. GitHub Actions CI jobs are defined for Windows and Linux runners; a
remote CI run is not claimed. The actor-fetch model has its separate evidence below.

RH-05 now has an opt-in recorder at the actual analysis boundary, strict data-only
replay through the shared checker, sixteen synthetic capability cases, output
parity checks, and two Chromium correspondence tests (eight runs). See
[compiler evidence](flow-kernel/compiler-evidence.md) and its portable validation
record. Matching supported-target gates and two clean-context review/fix rounds
close RH-05. The formal driver builds instrumented/uninstrumented compiler runners
from its immutable snapshot and compares dependency selections. All 317 recorded
source identities match across the final Windows/Linux runs. No lowering or
JavaScript proof follows from their sixteen successful application cases.

RH-05F now includes the ordinary-compiler effect-plan call, a closed runtime
applicability report, an exact verifier function inventory and thirteen negative
controls. Both final supported-target gates passed 46 obligations, ordinary
compiler builds and sixteen paired graph cases, with 327 matching source identities.
The graph regression gates passed 55 obligations and their four controls on both
targets, with 329 matching source identities. All twelve fetch and nine graph core
tests passed on both platforms. Five conversion/inventory, 45 provider/scope,
155 compiler flow-contract and five evidence-driver tests passed locally, together
with formatting, Clippy and the 41-obligation C1 registry check.

The final Chromium gates passed forty fetch runs and eight graph runs, each bound
to source identities and the observed browser identity. Earlier startup,
navigation and teardown failures were not counted as passes; the final complete
rerun passed. Fresh per-run validation reports are generated by
`harnesses/release-hardening` in hosted CI; see the
[coverage map](actor-fetch/coverage.md) and [two review rounds](actor-fetch/reviews.md).
The first review led to stronger historical lifecycle and data-only transfer
contracts; the second found no substantive issues.

See [production applicability](production-applicability.md) for the
exact distinction between a production-used checker and executable reference
semantics, and [runtime premises](actor-fetch/trusted-assumptions.json) for F-A1..F-A6.

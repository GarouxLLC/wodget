# Graph-core implementation and review record

Date: 2026-11-17. Base commit `53835e8`. Scope: RH-04 shared graph checker and
the initial RH-05 production call integration. No changes to emitted JavaScript
or the public flow-contract schema. At this commit the full RH-05 evidence
export/corpus and RH-05F remained pending. RH-05's subsequent completed review
record is [compiler evidence](compiler-evidence.md); RH-05F remains pending.

## Round one — independent, clean context

The reviewer received the governing specification, base/source paths and actual
check commands/results, without implementation conclusions or previous findings.
They reviewed source and reported two P1 gate defects. They found no mathematical
soundness defect in the current FG-01..04 definitions or executable checks.

1. **Nested configuration in allowed macros.** The audit skipped `matches!` and
   `seq!` argument tokens, allowing executable/proof divergence through `cfg!`.
   **Fixed before round two:** both macro grammars are parsed and recursively
   visited; every other macro position is rejected. Attributes, nested items and
   custom trait implementations are also checked. Unit regressions cover nested
   configuration. Each gate additionally verifies a deliberately divergent
   function, runs its ordinary Cargo version, observes their different results,
   and requires the source audit to reject it.
2. **Cargo target not bound to audited source.** Hashing manifests alone did not
   prevent alternate `[lib]` paths, build scripts or dependency/configuration
   overrides. **Fixed before round two:** validate both manifests and resolved
   Cargo metadata; reject unreviewed selection/configuration; build the optimized
   production compiler from the same complete source snapshot verified by Verus.
   Record selected target/features, binary/checker hashes, driver identity and
   original/snapshot hashes. Tests reject alternate targets/scripts/dependencies.

The reviewer also requested broader independent transfer evidence and remaining
stage evidence. Added an independent tuple-based oracle for all transfer families,
ordering, shapes and widening, and larger deterministic graphs. Production-scale
corpus/headroom evidence is continued under RH-05; the initial CRM check below is
a timing observation, not a universal performance guarantee.

## Round two — independent, fresh context, after fixes

A different reviewer assessed the current source without being supplied the first
review's findings. **No actionable correctness findings.** They independently ran
all nine core tests, inspected the Windows verification/build report, and checked
every recorded source digest. After the Linux run completed, they also inspected
that report and confirmed all **304 source identities** matched both the current
workspace and the Windows report, with no missing files or mismatches.

They confirmed the finite-derivation coverage proof, explicit seed preservation,
total checked boundaries, witness replay, retained production certificates,
recursive source audit and ordinary-build identity gate. They explicitly left
application correspondence, remote CI execution, fetch verification, publication
and production acceptance outside this conclusion. No second-round code fix or
additional review round was necessary.

## Local validation

Both latest gates used fresh target artifacts; fresh per-run reports are
produced by `harnesses/release-hardening formal` in hosted CI (raw Cargo
metadata and verifier logs are not public release manifests). These are build
attestations, not independently checked proof terms.

- Windows x86-64/MSVC and Linux x86-64: **55 verified obligations**, zero errors,
  whole-crate verification; all four required negative controls behaved as
  expected; optimized ordinary compiler and checked-library artifacts produced
  from the same audited snapshot.
- Ordinary checked-crate tests: **9 per target**. Includes 512 three-node graphs
  under two edge modes, 34,476 ordered transfer cases, 2,601 compatibility pairs,
  thirteen 128-node graphs, malformed/exhausted certificates and forged witnesses.
- Production kernel/bridge unit tests: **17 passed**. Flow analysis, coverage and
  freeze suites: **138 passed**, one pre-existing publication test ignored.
- Rust 1.99's `fetch_update` rename required a behavior-preserving `try_update`
  change in document retention. Its focused suite: **7 passed**.
- Root/core/harness formatting, scoped Clippy, and registry check passed. Existing
  registry obligations remain C1. Harness unit tests: **4 passed**.

The Windows release binary checked the modular CRM under `web-legacy`, with an
explicit prohibition from the whole `list_companies` result to `update_company`'s
argument. It returned the expected `FLOW_CONTRACT_VIOLATION` with a nine-edge
witness in approximately **1.5 seconds**, without checker exhaustion. This is an
end-to-end timing observation for one contract, not a measured worst-case budget
margin. The same example under `web-uix-1` was rejected earlier by its existing
host-selector stylesheet restriction; no graph result is claimed for that run.

No Chromium suite was run for this extraction: emitted browser behavior was not
changed. Required browser correspondence tests remain part of RH-05/RH-05F.
GitHub Actions CI jobs are defined; no remote pipeline, release or deployment is claimed.

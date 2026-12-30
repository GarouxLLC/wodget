# Stable releases

For the next language release, use the [workstream backlog](../language-stability-plan.md)
to select features, freeze author-visible behavior and rehearse compatibility.
Track 6C promotion and backend retirement separately. Keep web/SES and shared
VM coverage in the release matrix.

Use **Release Wodget** on main. The operator supplies a stable version
and may select Dry run. The workflow runs compiler CI, creates an annotated
tag and publishes generated notes. Keep version tags protected against
updates and deletion. See [the release contract](../contracts.md#wodget-stable-release).
Package rehearsal remains a separate workflow.

## Historical alpha release preparation (`0.1.0-alpha.1`)

The alpha plan below is historical. The current workflow accepts stable
versions only and does not publish an alpha.

Status: clean-history public release candidate preparation for
`https://github.com/GarouxLLC/wodget`. Owner decisions are recorded in
[`alpha-decisions.md`](alpha-decisions.md). Publication and tagging remain
separate owner-authorized actions.

## What is prepared

- **Ownership and licensing:** Project-owned code is Copyright 2026 Garoux LLC
  and licensed under Apache-2.0 (`LICENSE`, `NOTICE`, all Cargo manifests).
  `THIRD_PARTY_NOTICES.md` documents retained upstream notices (SES 2.3.0,
  Outfit OFL-1.1, Roboto Mono Apache-2.0, Jiff/IANA tzdb 2026e, and permissive
  Cargo dependencies). The third-party ISO 4217 XML file has been replaced by
  a project-authored static minor-unit table in `src/values/formatting/pinned.rs`.
- **Security contact:** [`SECURITY.md`](../../SECURITY.md) names
  `wodget-security@garoux.com` and GitHub Private Vulnerability Reporting, supporting
  the latest `0.1.0` alpha on a best-effort basis with no SLA.
  `CONTRIBUTING.md` is intentionally deferred for `0.1.0`.
- **GitHub CI and rehearsal workflows:**
  - `.github/workflows/ci.yml` runs native, Chromium, and sharded per-target
    Verus formal matrix jobs (`flow-kernel`, `actor-fetch`), including strict
    `--all-targets` Clippy and tests across all twelve manifests (root compiler,
    all eight `crates/` manifests including `crates/gateway-capability-wasm` and
    the `crates/layout-capabilities` workspace, both `harnesses/`, and `site/`),
    `release-hardening ledger-check`, `crates/wodget-wasm` (`wasm32-wasip1`),
    and the `site/` build + link check.
  - `.github/workflows/rehearsal.yml` runs after CI, builds native and source
    `.tar.gz` archives, records OS/runtime baselines, verifies unpacked CLI and
    isolated source builds, generates GitHub Artifact Attestations
    (`actions/attest-build-provenance`), and uploads workflow artifacts only.
    No GitHub Release or tag is created automatically.

## Local commands

Use the pinned Rust **1.99.1** toolchain (`rust-toolchain.toml`). Normal
compiler installation requires neither Verus nor Z3.

```text
cargo build --locked --release
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- package . target/release/wodget NEW_OUTPUT
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- verify-package NEW_OUTPUT/native
cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- release-browser . NEW_BROWSER_OUTPUT
```

On Windows append `.exe` to the binary argument. Add `--candidate` to require a
clean git checkout.

## Remaining acceptance steps before public launch

| Step | Remaining result | Current disposition |
| --- | --- | --- |
| Hosted CI execution | Pass native, Chromium (including Linux Chromium), and both Verus formal jobs on `ubuntu-24.04` and `windows-2022` | Runs against private `GarouxLLC/wodget` before public visibility |
| Hosted package rehearsal | Pass source/native rehearsals + provenance attestations on both platforms and inspect `runtime-baseline.txt` and `dependency-licenses.json` | Runs against private `GarouxLLC/wodget` |
| Outsider acceptance | Independent user completes spec section 5 using only public instructions | Human-only gate before public launch |
| Final authorization | Owner reviews green CI/rehearsal artifacts, flips `GarouxLLC/wodget` public, enables protected release/tagging, and publishes `v0.1.0-alpha.1` | Explicitly gated on owner approval |

The scoped proofs do not establish graph-construction completeness, JavaScript
refinement, all-network isolation, noninterference, or production security. See
[`verification/production-applicability.md`](../../verification/production-applicability.md).

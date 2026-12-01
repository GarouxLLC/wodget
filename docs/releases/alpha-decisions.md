# Experimental Alpha Decisions (`0.1.0-alpha.1`)

Recorded owner decisions for the public open-source release of **Wodget**
(`RH-01` / `ALPHA-01..03`).

| Decision | Owner Selection |
| --- | --- |
| Repository strategy | Brand-new clean-history public GitHub repository (`GarouxLLC/wodget`) |
| Legal owner | Garoux LLC |
| Project license | Apache License, Version 2.0 (`LICENSE`, `NOTICE`, all Cargo manifests) |
| Public project / crate / CLI name | Wodget / `wodget` |
| Prerelease version policy | Package version `0.1.0`; first public prerelease tag `v0.1.0-alpha.1` (authorized separately after all gates pass) |
| Supported alpha targets & hosted CI | Hosted CI starts on Linux x86-64 (`ubuntu-24.04`, Chromium); Windows x86-64 builds/tests/formal verification are supported and locally verified (re-enabling `windows-2022` in the CI matrix is optional once public). macOS and Firefox/WebKit remain unaccepted |
| Minimum & pinned Rust toolchain | `1.99.1` (`rust-toolchain.toml` and `rust-version` across crates) |
| Distribution contract | Source `.tar.gz` and native Windows/Linux `.tar.gz` archives via GitHub Releases; crates.io publication deferred (`publish = false`) |
| Signing / attestation policy | Unsigned native binaries + `SHA256SUMS` + GitHub Artifact Attestations (`actions/attest-build-provenance`); unsigned-binary OS warnings documented |
| Security reporting contact | `wodget-security@garoux.com` and GitHub Private Vulnerability Reporting (`SECURITY.md`); latest `0.1.0` alpha supported, best-effort triage with no SLA |
| `CONTRIBUTING.md` | Explicitly deferred for the `0.1.0` alpha |
| `AGENTS.md` | Retained in public form for contributors and coding agents |
| Third-party currency data | Replaced third-party ISO 4217 XML with a clean-room project-authored static minor-unit table in `src/values/formatting/pinned.rs` |
| Bundled font fixtures | Retained `Outfit` (SIL OFL 1.1) and `Roboto Mono` (Apache-2.0) with complete license files and provenance recorded in `THIRD_PARTY_NOTICES.md` |
| Cargo dependencies | Standard permissive licenses (MIT / Apache-2.0 / BSD / ISC / Unicode-3.0 / Zlib) pre-approved; any `needs_review` entry in `dependency-licenses.json` requires explicit owner review before publication |
| Quality & formal gate bar | Full `experimental-alpha-release-spec.md` gates enforced (`FG-01..04`, `FM-01..03`, `FM-JS` conditional on `F-A1..F-A6`, both OSes, Linux Chromium, strict `--all-targets` Clippy, two clean-context review rounds, independent outsider walkthrough) |
| Publication staging | Push to private `GarouxLLC/wodget` first, pass all hosted CI/formal/rehearsal gates on both OSes, then stop for explicit owner approval before flipping visibility public or creating the tag |

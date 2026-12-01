# Third-Party Material

Apache-2.0 applies to Garoux LLC project-owned code. It does not replace
separate upstream licenses, copyright notices, or redistribution terms.

| Material | Retained evidence | Release disposition |
| --- | --- | --- |
| SES 2.3.0 and incorporated upstream material | `vendor/README.md`, exact runtime digest, all `vendor/SES-LICENSE*` files | Preserve runtime bytes and all notices in source and native distributions |
| Rust dependencies, including Verus proof-erasure libraries | Locked Cargo metadata and package license files collected by `harnesses/release-hardening` | Permissively licensed crates retained with generated `dependency-licenses.json` and copied notice texts |
| Jiff / IANA timezone data (`tzdb 2026e`) | `fixtures/formatting/README.md`, `fixtures/formatting/jiff-tzdb-LICENSE-MIT.txt`, locked crate licenses | Preserve attribution and pinned data identities |
| Currency minor-unit table (`src/values/formatting/pinned.rs`) | Project-authored static table of ISO 4217 3-letter codes and minor-unit decimal places | No third-party XML distribution included |
| Outfit font fixtures (`Regular`, `Medium`, `SemiBold`) | `fixtures/uix-assets/OFL.txt`, `examples/uix-presentation/assets/OFL.txt`, `examples/components/assets/OFL.txt` (SIL Open Font License 1.1; Copyright 2021 The Outfit Project Authors, `https://github.com/Outfitio/Outfit-Fonts`) | Preserve font files and `OFL.txt` alongside distributed assets |
| Roboto Mono font fixture (`v5 Latin`) | `fixtures/uix-assets/RobotoMono-LICENSE.txt` (Apache License 2.0; Copyright 2015 Google Inc.) | Preserve font file and Apache-2.0 license notice |
| Synthetic test images (`synthetic.jpg`, `synthetic.webp`) | `fixtures/uix-assets/README.md` (locally generated 16x12 two-color canvas fixtures) | Project-generated synthetic fixtures |
| Provider-neutral example | `examples/provider-neutral/LICENSE.txt` | Retain its separate license notice |
| Verus and Z3 verification tools | `verification/flow-kernel/toolchain.json` and `tool-files.json` pins | CI/maintainer-only downloads; not included in compiler, native, or source archives |

The generated `dependency-licenses.json` records declared Cargo license
expressions and copied notice texts for every locked compiler dependency.
Where a dependency is dual-licensed (for example, `self_cell 1.3.0` under
`Apache-2.0 OR GPL-2.0-only`, `ryu`/`ryu-js` under `Apache-2.0 OR BSL-1.0`,
and `jiff*`/`memchr` under `Unlicense OR MIT`), Wodget elects the permissive
option (`Apache-2.0` or `MIT`). Upstream crates.io packages that declare
`license = "MIT"` in `Cargo.toml` without shipping a separate per-crate
`LICENSE` file in their crate tarball (`convert_case 0.4.0`, `oxc_*`,
`verus_*`, `vstd`) are flagged `needs_review: true` by the license collector
for audit visibility; each has been verified to carry a standard MIT license
expression.

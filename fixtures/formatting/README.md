# UIX-13 data and shared golden fixtures

`goldens.json` is the shared Rust/Chromium oracle for all eleven formatting
functions. Inputs use exact strings and closed option records. Each case declares
either exact output bytes or a closed error category. The current corpus has 118
cases; tests additionally reject malformed tables/options and source spellings.

Currency minor-unit decimal places are defined directly in the project-authored
static table in `src/values/formatting/pinned.rs` (`ISO-4217-2026-09-17`, mapping
3-letter currency codes to minor-unit counts or `None` where no minor unit
applies, requiring explicit fraction digits for formatting). No third-party XML
distribution is checked in or embedded.

Timezones are generated from **IANA tzdb 2026e**, embedded by the exact
`jiff-tzdb = 0.1.9` dependency, parsed by `jiff = 0.2.38` with default features
disabled and only `std` enabled. Generation uses `TimeZone::tzif` on explicit
embedded bytes, never system lookup. The dependencies and transitive checksums
are pinned by `Cargo.lock`. See the
[upstream data-generation documentation](https://docs.rs/jiff-tzdb/0.1.9/jiff_tzdb/)
and retained [MIT notice](jiff-tzdb-LICENSE-MIT.txt).

The v1 instant range is **1900-01-01T00:00:00Z inclusive through
2101-01-01T00:00:00Z exclusive**, for UTC, fixed offsets and named zones alike.
Named transitions, including recurring tzdb rules, are materialized only within
that window. Outside it, instant-based formatters reject. Zone-free dates support
years 0001–9999. Converted local dates also reject year overflow. A fixed offset
uses `+HH:MM`/`-HH:MM` with hours 00–23 and minutes 00–59; `utc` is the zero-offset
nominal spelling. Named zones require exact IANA spelling and an explicit selected
table. The default selection contains no named zones.

Regenerate the two-zone golden data using only embedded inputs:

```text
cargo run --locked -- format-data fixtures/formatting/tables.json America/New_York Europe/London
```

`tables.json` is deterministic compact JSON with no trailing newline. Its current
SHA-256 is `45c0e36f9560d3c72e2f2a9eaea06a0d9ba388b1e1b656ceb8e54f408ba2d4a2`.
It contains locale strings, currency digits, selected transition vectors, version
identifiers and hashes of each input. `.gitattributes` preserves the digested
output bytes across checkouts. Regeneration is not a network operation. A data
upgrade requires deliberately updating the pinned table, version checks, digests
and golden evidence together.

These tests exercise the pure Rust API and emitted JavaScript routines. Language
type admission, policy selection, constant folding, feature negotiation and
application bundle integration also have compiled-source Rust/Chromium regressions
in `tests/uix_formatting.rs` and `tests/support/uix_formatting_browser.rs`. The
current milestone status and review evidence are recorded in
the Presentation ledger.

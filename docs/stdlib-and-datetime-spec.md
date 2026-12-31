# Wodget Two-Tier Standard Library and Datetime Specification

**Status:** Proposed specification (open-source Wodget standard library architecture).  
**Target profile:** Default `web-uix-1` (100% additive via namespaced modules; zero breaking changes to existing `.wodget` programs).  
**Implementation language:** 100% Rust (including `wasm32-unknown-unknown` zero-import standard library modules; zero Node/TS/Python dependencies).  
**Verification scope:** C1 engineering specification. Keeping heavy standard libraries in Tier 1 `ConfinedWasm` modules keeps `actor_wasm_runtime` minimal for Stage 6A and Stage 7A Verus verification.

---

## 1. Architectural Rationale: Two-Tier Standard Library

A common pitfall for verifiable UI languages is bloating the core VM with hundreds of complex builtins (IANA timezone databases, Markdown parsers, CSV parsers, chart layout engines, regex engines). Every opcode added to `actor_wasm_runtime.wasm` increases cold-start binary size and expands the Stage 6A (WIR admission) and Stage 7A (Verus interpreter) proof surface.

Wodget solves this with a **two-tier standard library**:

1. **Tier 0 — Small Pure Core Builtins (inside the actor VM):** Tiny, universal, total, deterministic operations (civil date/instant arithmetic, basic UTF-8 text manipulation, exact numeric math, safe structured parsing) that are trivial to evaluate, AOT-compile, and verify in Verus.
2. **Tier 1 — Official Zero-Import `ConfinedWasm` Standard Packages (`use std/...`):** Richer or table-heavy libraries (`std/tz`, `std/markdown`, `std/csv`, `std/json_schema`, `std/charts`, `std/encoding`) compiled as official, pinned, `local_only`, **zero-import** `wasm32-unknown-unknown` modules — giving developers one-line import ergonomics without adding a single opcode or byte to `actor_wasm_runtime.wasm`.

---

## 2. Core Invariants

1. **Zero ambient browser state:** Standard library functions never read `Date.now()`, `Math.random()`, `navigator.language`, or host `Intl` defaults. Current time arrives strictly as an explicit policy-bound clock/resource input (`relative_clock` / host clock), guaranteeing byte-identical SSR rendering, client hydration, AOT execution, and deterministic replay.
2. **Namespaced to prevent shadowing breaks:** All new Tier 0 builtins use explicit module namespaces (`Instant.*`, `Date.*`, `Time.*`, `Text.*`, `Parse.*`, `Math.*`), guaranteeing zero collisions with existing user-defined functions or variables.
3. **Total, trap-free error handling:** Parsing and arithmetic overflow never silently truncate or trap unpredictably — parsers return `Option<T>` / tagged `Result`, and checked calendar/numeric bounds fail deterministically.
4. **Full flow-contract transparency:** Both Tier 0 builtins and Tier 1 `std/*` pure `ConfinedWasm` queries propagate data and control dependencies cleanly through `flow-kernel-checked` (`forbid` and `allow_only`), with zero unchecked host side effects.

---

## 3. Tier 0 — Pure Core Standard Library (VM Builtins)

### 3.1 Datetime and Calendar Arithmetic (`Instant`, `Date`, `Time`)

Complements Wodget's existing typed scalars and UIX-13 formatters (`format_date`, `format_time`, `format_instant`, `format_elapsed`, `format_relative_day`).

| Namespace & Function | Signature | Semantics |
|---|---|---|
| `Instant.add_seconds` | `(i: Instant, secs: Number) -> Option<Instant>` | Exact integer-second offset; returns `None` outside representable range. |
| `Instant.diff_seconds` | `(a: Instant, b: Instant) -> Number` | Exact signed difference `a - b` in seconds. |
| `Instant.compare` | `(a: Instant, b: Instant) -> Number` | Returns `-1`, `0`, or `1`. |
| `Date.add_days` | `(d: Date, days: Number) -> Option<Date>` | Proleptic Gregorian civil date arithmetic (exact leap-year rules). |
| `Date.add_months` | `(d: Date, months: Number) -> Option<Date>` | Clamps day-of-month to end of target month (e.g., Jan 31 + 1 month → Feb 28/29). |
| `Date.diff_days` | `(a: Date, b: Date) -> Number` | Exact signed civil day count `a - b`. |
| `Date.day_of_week` | `(d: Date) -> Number` | ISO-8601 weekday (`1 = Monday .. 7 = Sunday`). |
| `Date.days_in_month` | `(year: Number, month: Number) -> Option<Number>` | Exact days in month (`28..=31`), `None` for invalid month. |
| `Date.start_of_month` / `Date.end_of_month` | `(d: Date) -> Date` | First / last civil date of `d`'s month (useful for calendar grids & billing periods). |
| `Date.parse_iso` / `Date.to_iso` | `(s: Text) -> Option<Date>` / `(d: Date) -> Text` | Strict `YYYY-MM-DD` validation (rejects invalid calendar dates like `2026-02-30`). |
| `Time.parse_iso` / `Time.to_iso` | `(s: Text) -> Option<Time>` / `(t: Time) -> Text` | Strict `HH:MM[:SS]` 24-hour wall-time parsing and serialization. |

### 3.2 Pure Text, Structured Parsing, and Exact Numeric Helpers

- **`Text.*`** (Unicode scalar-safe, bounded output lengths):
  - `Text.trim`, `Text.trim_start`, `Text.trim_end`
  - `Text.to_lower`, `Text.to_upper` (explicit ASCII or Unicode case-folding semantics documented per function)
  - `Text.starts_with`, `Text.ends_with`, `Text.contains`
  - `Text.split(text, sep) -> List<Text>` (bounded by collection limit)
  - `Text.replace(text, from, to) -> Text` (linear-time, bounded output bytes)
  - `Text.slice_chars(text, start, end) -> Text` (Unicode scalar indices, never splits UTF-8 code points)
- **`Parse.*`** (linear-time, ReDoS-free parsers returning `Option<T>`):
  - `Parse.int(s: Text) -> Option<Number>`
  - `Parse.decimal(s: Text, scale: Number) -> Option<Decimal>`
  - `Parse.uuid(s: Text) -> Option<Text>` (canonical lowercase RFC 4122 validation)
  - `Parse.http_url(s: Text) -> Option<Text>` (safe `http://`/`https://` validation aligned with `wodget-dom-vocab`)
  - `Parse.email(s: Text) -> Option<Text>` (practical syntactic validation for client-side forms)
- **`Math.*`** (exact integer/decimal semantics compatible with Stage 7 numeric verification):
  - `Math.min`, `Math.max`, `Math.clamp`, `Math.abs`, `Math.floor`, `Math.ceil`, `Math.round`

---

## 4. Tier 1 — Official Zero-Import `ConfinedWasm` Standard Packages (`use std/...`)

### 4.1 Zero-Boilerplate Language Integration

**Implementation status.** [P2](functional-package-decisions.md#p2-offline-standard-packages)
supports the pinned Markdown package in WASM embeds with explicit manifest
selection and actor grants. The multi-package and time examples below are
proposals.

Today, calling a `ConfinedWasm` capability (like `doc_markdown_v1.wasm` or `sankey.wasm`) requires manually wiring a neutral provider package, approval policy, and SHA-256 digest in JSON. For **official open-source Wodget standard library packages**, the language adds ergonomic sugar:

```wodget
use std/tz;
use std/markdown;

actor Scheduler {
  // Strongly typed call resolved automatically against the pinned zero-import WASM module
  resource zoned = tz.instant_to_zoned({ instant: now, zone: "America/New_York" });
}
```

#### Compiler Resolution Rules
1. `use std/<name>;` resolves strictly against the **built-in official stdlib manifest** bundled with the `wodget` toolchain (fixed version, exact `wasm32-unknown-unknown` binary digest, `allowed_imports: []` verified by `wasmparser`, `local_only` execution).
2. The compiler automatically synthesizes the read-only `ConfinedWasm` provider binding, record/union schemas, and `fetch_profile` `ApplicableConditional` metadata — zero manual JSON boilerplate.
3. Because official `std/*` modules are pure `query` capabilities with **zero WASM imports**, they cannot touch network, storage, DOM, or ambient clocks, and their inputs/outputs remain fully governed by flow contracts (`forbid` / `allow_only`).
4. Applications that do not declare `use std/<name>;` pay **0 bytes** in their emitted bundle.

### 4.2 Official Tier 1 Standard Package Catalog

| Package | Crate / Module | Key Operations | Why Tier 1 (`ConfinedWasm`) |
|---|---|---|---|
| **`std/tz`** | `crates/std-capabilities/tz` (`std_tz_v1.wasm`) | `instant_to_zoned`, `zoned_to_instant` (with explicit DST gap/overlap strategy: `Earlier` / `Later` / `Reject`), `list_zones`, `expand_rrule` (bounded recurring schedule dates) | Keeps the multi-hundred-KiB pinned IANA tzdb out of `actor_wasm_runtime.wasm` and Stage 7A proofs. |
| **`std/markdown`** | `crates/doc-capabilities/markdown` (`doc_markdown_v1.wasm`, *already built*) | `parse_document`, `export_document` (with `references: bool`), `normalize_command`, `validate_range` | Rich AST parsing/export already isolated with 0 imports (`~102 KiB`). |
| **`std/csv`** | `crates/std-capabilities/csv` (`std_csv_v1.wasm`) | `parse_csv` (RFC 4180, bounded rows/columns), `export_csv` (formula-injection-safe option) | Bulk tabular parsing/serialization with bounded memory. |
| **`std/json_schema`** | `crates/std-capabilities/json_schema` (`std_json_schema_v1.wasm`) | `validate_json` (bounded subset of JSON Schema returning structured field errors) | Dynamic form/config validation without bloating the core VM. |
| **`std/charts`** | `crates/layout-capabilities/*` (*already started*) | `sankey`, `force`, `hierarchy`, `treemap`, `contour`, `geo_project`, `chord` | Heavy numeric/geometry layouts stay out of Stage 7A numeric proofs. |
| **`std/encoding`** | `crates/std-capabilities/encoding` (`std_encoding_v1.wasm`) | `base64url_encode` / `decode`, `sha256_hex`, `hmac_sha256_hex`, `url_encode_query` | Clean cryptographic/encoding helpers with zero ambient state. |

---

## 5. Compatibility with SSR, AOT, and Formal Verification

- **SSR & Hydration:** Tier 0 builtins execute identically in SSR and browser WASM. Tier 1 `std/*` modules execute identically in-process during SSR (via Wasmtime/embedded WASM runner) and in the browser (instantiated with an empty import object `{}`), so SSR output and client hydration match deterministically.
- **Option B AOT Compilation:** Tier 0 builtins lower directly to inline Rust/WASM functions; Tier 1 `std/*` modules remain separate pre-compiled zero-import WASM modules linked or invoked through the same bounded ABI.
- **Formal Verification (Stages 6–7):**
  - Tier 0 builtins are intentionally tiny and total so each adds a small, self-contained specification to Stage 7A.
  - Tier 1 `std/*` modules remain C1-tested behind the zero-import confinement boundary (`FM-08`) and do not delay Stage 6 or Stage 7; individual `std/*` modules can be formally verified later ("Beyond Stage 8") if required.

---

## 6. Phased Implementation and Acceptance Criteria

### Phase 1 — Tier 0 `Instant` / `Date` / `Time` + `Text` / `Parse` / `Math`
- Implement namespaced Tier 0 builtins across resolver, flow lowering, WIR, `actor_wasm_runtime`, and web target.
- Acceptance: Leap-year & month-end boundary tests (e.g., 2000/2024/2100, Jan 31 + 1 month, invalid `2026-02-30`), UTF-8 scalar slicing tests, SSR/WASM/web parity, and flow-contract propagation tests.

### Phase 2 — `use std/...` Compiler Sugar + `std/markdown` & `std/charts`
- Add `use std/<name>;` resolution and automatic zero-import `ConfinedWasm` binding for the already-built `doc_markdown_v1.wasm` and `crates/layout-capabilities/*` modules.
- Acceptance: Existing `examples/uix-document-editor` and `sankey` work via `use std/markdown;` / `use std/charts;` with 0 manual provider JSON boilerplate, verified 0 WASM imports via `wasmparser`, and `fetch_profile` `ApplicableConditional`.

### Phase 3 — `std/tz`, `std/csv`, `std/encoding`, `std/json_schema`
- Implement pure Rust zero-import `wasm32-unknown-unknown` crates for `std/tz` (pinned IANA tzdb + DST gap/ambiguity + bounded RRULE), `std/csv`, `std/encoding`, and `std/json_schema`.
- Acceptance: Deterministic DST transition tests (spring-forward gap, fall-back ambiguity), bounded memory/output negative controls, 0-import `wasmparser` gates, and SSR + real-Chromium parity.

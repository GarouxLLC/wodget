# Configurable compiler, language and runtime limits (C1)

The 328-entry registry in `src/limits.rs` owns the defaults, option names, descriptions,
accepted parameter ranges and effective settings. Run `limits` to enumerate it.
The scope includes source acquisition, parsing, expansion, schema and flow work,
language value rules, assets, document codecs, browser services and runtime work.
Existing exported constants remain **default aliases** for source compatibility;
admission and generation use the selected getters.

## Using the CLI

```text
cargo run --locked --offline -- limits
cargo run --locked --offline -- limits --limit=text_bytes=8192
cargo run --locked --offline -- compile-web app.wodget policy.json output --limit=actor_derives=512 --limit=list_items=5000 --limit=text_bytes=8192 --limit=fold_steps=200000
```

Repeat `--limit=NAME=VALUE` for distinct names. Unknown names, duplicate options,
noninteger values and out-of-range values reject before compilation.
`limits` lists each option's default, effective value, minimum and maximum.
Most accept 1 through 4,294,967,295 on 64-bit targets. On 32-bit targets,
ordinary allowances stop at 4,294,967,294 to reserve an overflow/rejection sentinel. Decimal precision and formatting fraction
counts retain their u16/u8 representation ceilings. Browser timer ceilings
cannot exceed the signed 32-bit timer range. Editor deduplication storage
must hold one 2,048-byte receipt. Aggregate evidence replay work uses u64, including on 32-bit targets. The CLI stack has a 1 MiB minimum;
its default remains 64 MiB. Ordered-list starts retain the seven-digit Markdown
grammar maximum.

## Optional IR limits

The CLI and Rust API default to `0` for the four settings below. Zero removes
the corresponding cap. All other settings still require a positive value.

| Setting | Counts | Previous default |
| --- | --- | ---: |
| `actor_derives` | Computed fields in one actor | 128 |
| `derive_depth` | Computed fields along one dependency chain | 32 |
| `metadata_work` | Expression and dependency entries in one resolver | 2,000,000 |
| `metadata_total_work` | Expression and dependency entries across a checking pass | 32,000,000 |

Large apps can use more build time and memory. Hosted builders can opt back
into the previous budgets with
`--limit=actor_derives=128 --limit=derive_depth=32 --limit=metadata_work=2000000 --limit=metadata_total_work=32000000`.
Each cap works independently. These settings affect compilation only.

The compiler still checks for cycles. Combined expression and evaluation
depth (`resolution_depth`, default 64) applies across computed fields and
function calls. Source, expansion, list and runtime limits also remain in
effect. A deep expression or oversized list literal can still produce `IR_SIZE`.

Overrides are builder/operator inputs, never Wodget declarations or browser input.
They do not grant capabilities, weaken ownership checks, allow recursive
schemas/functions, alter transfer operations, or turn exhausted work into a
successful analysis. Provider contract limits and approvals remain independently
checked; raising a ceiling does not raise a contract's requested value.

Limits are independent. For example, a larger source may also need more tokens,
module-total bytes and expansion work. Larger text/list values may need a larger
aggregate value byte/node bound. Document transport, per-document admission and
retention have separate allowances. Markdown nesting/flattening thresholds are
separate from the final document depth check.

## Rust API and lifetime

```rust,ignore
let mut limits = wodget::limits::CompilerLimits::default();
limits.set("actor_derives", 512)?;
limits.set("text_bytes", 8192)?;
let result = limits.run(|| wodget::compile(source, policy));
```

`compile_with_limits(source, policy, &limits)` is a convenience wrapper.
For linking, custom profiles, provider admission and independent codec operations,
scope the full synchronous pipeline with `run`. Scopes are thread-local, nest,
and restore their caller even during panic unwinding. New threads start with
defaults. Futures do not retain a scope after the closure returns.

Checked programs retain a settings snapshot; every web emitter reinstalls it.
Artifacts also retain their settings for later manifest validation and writes.
Callers constructing `Artifacts` directly can use `..Default::default()` or
supply its new `limits` field. A settings change does not mutate an already
checked program. Standalone stateful codec/model APIs must be used consistently
within the same caller-owned scope.

## Runtime and IR boundary

Runtime limits are compiled to numeric constants. Generation replaces only
JavaScript identifier references in trusted templates, using the existing Rust
JavaScript parser; application strings, comments and regular expressions are
not interpreted as configuration.

Nondefault runtime settings select IR 52 (ordinary) or 53 (provider-neutral)
and add a sorted `runtime_limits` map containing only overrides. These versions
extend 50/51. Programs using only compiler-work overrides retain their previous
IR versions. Default programs omit the field and retain previous versions.
The existing complete-value profile continues to omit ordinary volume checks
where its contract explicitly does so; changing a bounded-profile ceiling does
not add a new check to that profile. Provider-requested limits remain separate.
The compiler propagates matching limits to Rust admission, emitted value checks,
standalone document/provider codecs, and the web/embedded/static emitters.
Hosts consuming custom-limit IR must understand the new versions; a provider or
remote service may still enforce its own stricter contract.

## Inventory and intentional distinctions

| Family | Examples |
| --- | --- |
| Acquisition and syntax | Source bytes, module graph, tokens, syntax depth, attributes |
| Expansion and checking | Actors, derives, components, generic instances, metadata/origins, schema work |
| Analysis/evidence | Flow graph and solver work, checked-checker allowance, contract/evidence size and replay |
| Values and actions | Text/list/value bounds, named text, fold steps, action loops/concurrency/outputs |
| Resources and rendering | Cache/cursor bounds, scheduling jobs, render inspections, scope instances |
| Presentation | CSS size/complexity/numeric ranges, native attributes, image dimensions |
| Documents | Tree/text/wire/import limits, tables/media, ownership retention, editor receipts/history, readers/anchors |
| Browser services | Navigation, preferences, countdown/clock, references, observations, drag |
| Providers and bundles | Provider metadata/material/plans/value ceilings, authority identifiers, assets, output paths |
| Developer tooling | Formatter/migration inputs, style audit and baseline capture |

Fixed protocol facts are not resource knobs: hash lengths, integer bit widths,
Unicode/calendar rules, JSON syntax, HTTP status codes, CSS percentages/font
weights and closed enum/tag vocabularies. Checked-kernel path widening and
lowering precision thresholds also remain fixed; changing those changes the
analysis algebra rather than its available work. Rendering geometry constants,
accounting multipliers and scheduling heuristics retain their meanings.
Synthetic CRM fixture business rules and the local HTTP server's network
framing limits are not compiler or emitted-language settings.

Library callers still own process memory/time containment and worker stack size.
The CLI exposes its worker size through `compiler_stack_bytes`.
Increasing recursion or allocation limits can exhaust native/browser resources;
finite configurable bounds are not a promise that a selected setting is feasible.

## Evidence

Tests exercise lowered and raised bounds, defaults, nested/unwinding scopes,
thread isolation, CLI validation, retained settings, IR selection, protected
application strings and standalone generated codecs. Chromium exercises text
above the old ceiling plus exact/overflow fold limits.

Validation on Windows (2026-11-27):

- `cargo fmt --check`, scoped Clippy with `-D warnings`, and registry check pass
  (43 C1 obligations).
- Final focused run: 112 library + 13 configuration + 17 provider-neutral +
  23 document + 11 formatting tests pass; one explicit publication test is ignored.
- Six distinct Chromium tests pass: configurable text/fold bounds, provider value
  parity, document normalization parity, Markdown parity, all provider delivery
  modes, and observation-budget parity. The initial sandbox browser startup
  failure was a crash-handler permission failure; the permitted rerun passed.
- Full native run: 1,046 passed, 26 failed and 580 ignored among suites that
  finished; six additional targets aborted on the default test-thread stack.
  Socket/junction/WebSocket tests passed when rerun with local IO permissions.
  All six stack-affected suites pass with `RUST_MIN_STACK=67108864` (24 passes,
  three ignored). CRM stack overflows also reproduce in the starting compiler.
- Earlier baseline assertions (including snapshot/digest fixtures and flow
  fixture assertions) were verified separately from the configurable-limits
  changes.
- The optional `release-evidence` feature cannot compile because its recorder
  does not handle `Place::Selection`/`Place::Layout`. The identical error
  reproduces on `ffc4fd7`; that unrelated recorder is not changed here.
- Direct old/new default compilation of a fold fixture produces byte-identical
  AST, IR, JS, HTML and CSS. The existing legacy artifact baseline also passes
  with the larger test stack. No legacy artifact golden was rewritten.
- Source inventory regenerated (307 files); inventory currentness passes.
  Browser profiles and temporary baseline build artifacts are removed afterwards. Source inventory
regeneration records source provenance only. No proof tooling is run, and
checked kernels, transfer algebra and vendor runtime are unchanged. This is C1
test evidence, not a new proof, noninterference claim or production acceptance.

## Independent review rounds (2026-11-28)

Round 1 used a fresh-context Astra 6.2 reviewer. Its findings and fixes:

- Limit-dependent formatting preparation no longer poisons a process-wide cache:
  the shared cache is built under defaults and only used by default scopes.
- Nested action work saturates the child-count increment as well as products.
  Diagnostics state the selected action/text/list limits.
- Browser text-control maxlength hints clamp to the signed Web IDL range when
  large text limits are selected; actual value checks keep the configured bound.
  Default runtime bytes remain unchanged.
- Focus/reference ancestor walks now use render_depth. Diagnostic name/excerpt
  limits have registry entries instead of standalone hardcoded cutoffs.
- Aggregate replay accounting remains u64 on every target. Ordinary 32-bit
  allowances reserve a sentinel, so saturated counts still reject and limit+1
  readers do not overflow. Only the installed x86_64 target was executed.

The first reviewer rechecked these fixes and reported closure. Sixteen focused
tests and two Chromium journeys passed after the fixes.

Round 2 used a different fresh-context Astra 6.2 reviewer. Its findings and fixes:

- Numeric append folds use the general per-step validator whenever list/value
  allowances differ from the relationships assumed by the optimization. Defaults
  retain the original fast path and generated bytes.
- Contract JSON pre-parsing uses the largest configured node/edge/path array
  allowance instead of assuming edges are always the largest.
- Autocomplete has an accurately named limit; table spans and textarea rows
  have independent limits with their existing u16 representation ceiling.
- Document frame arithmetic saturates before applying its byte ceiling.
- Document schema traversal counts reachable visits consistently with JavaScript,
  including payloadless union variants. Rust index construction has a separate
  constant-time declaration count guard using schema_work, including for public
  codec callers supplying unadmitted Program values. Unrelated declarations no
  longer spend the document traversal budget.

The second reviewer checked the fixes and reported all findings closed by source
inspection. Neither reviewer ran the validation commands independently.


Post-review validation: 189 native tests passed (112 library, 19 configuration,
15 flow-contract freeze, 9 fold/join, 23 document and 11 native HTML); two manual
tests were ignored. Formatting (11) and provider catalog (5, one ignored) also
passed during the review cycle. The source inventory currentness check passes
with regenerated pins. The final default fixture remains byte-identical for AST,
IR, JavaScript, HTML and CSS; no legacy golden was changed.

The document-union browser fixture initially selected the legacy profile and was
corrected to web-uix-1. Its next run passed all page assertions but timed out
during Chromium shutdown; this is recorded separately from language behavior.


Final review-cycle gates: cargo fmt --check, scoped Clippy (-D warnings),
registry-check (43 C1 obligations), and git diff --check passed. Three targeted
Chromium tests passed normally: configured text/fold ceilings, large DOM
maxlength, and optimized/general fold plus document-work parity.

The two separate union-work Chromium tests could not achieve clean runner exits:
the two-visit rejection and three-visit acceptance page assertions were each
observed passing, but Windows Chromium shutdown timed out; another retry failed
CDP navigation (OS error 10060). These are failed browser commands, not passing
tests. Evidence is retained under
test-output/compiler-limits-review-browser-evidence. Cleanup removed twelve
completed browser-run directories; three profiles remain locked after targeted
termination attempts. More than 300 GiB of disk space remains. No other browser
sessions or repositories were changed. The checked-kernel/vendor sources remain
untouched, and 32-bit execution remains unverified.

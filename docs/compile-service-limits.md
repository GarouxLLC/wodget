# Compiler limits and hosted compilation

Status: findings and recommendations. Measurements are local test evidence on one
Windows workstation, not a bound proof. Nothing here changes language semantics.

## Finding

Declared limits are explicit diagnostics: view nesting 32
(`src/language/template.rs`), action blocks 16, literals 32 and types 16
(`src/language/parser.rs`), plus the expression depth limit. Thread stack size is
not a declared limit, but on unoptimized builds it binds first.

`views::nodes` (`src/language/views.rs`) checks every element, `{#if}` and
`{#each}` by recursion. It is one large function, so a debug build gives each
level a large frame. The composed CRM (`examples/crm/app.wodget`) measured:

| Build | Phase | Current CRM | One extra element level |
| --- | --- | --- | --- |
| debug | parse and link | ~640 KiB | ~640 KiB |
| debug | check | ~928 KiB | ~992 KiB |
| release | check | ≤128 KiB | ≤128 KiB |

Each extra view level costs about 64 KiB of debug stack. The CLI runs on the main
thread, which on Windows has a 1 MiB stack. Wrapping the company, opportunity or
task view in one `<div>` overflowed `check` and `compile-web`. A debug build
therefore fails at about 15 view levels, well before the declared 32. The CRM's
theme classes sit on existing top-level elements for this reason.

Measured by checking the CRM on spawned threads of fixed stack size, one process
per size. An overflow aborts the process rather than panicking, so in-process
retry cannot detect it.

## Consequences for a hosted compile service

A platform MCP server, or any long-lived service, that compiles submitted `.wodget`
source inherits these properties:

- An overflow aborts the whole process. One deeply nested view would end every
  request in flight. Submitted source is untrusted, whether a user or an agent
  wrote it, so this is a denial-of-service path.
- An aborted compile returns no diagnostic. An agent author can act on "view
  nesting exceeds prototype limit"; it cannot act on a closed connection.
- Results depend on how the compiler was built. A debug build rejects, by
  crashing, source that a release build accepts. Development and platform
  results can disagree.
- Release builds measured ≤128 KiB here. Default worker stacks (2 MiB for Rust
  spawned threads and for tokio workers) are probably sufficient, but the worst
  case permitted by all declared limits together has not been measured.

## Recommendations

1. Compile each hosted request in a separate sandboxed process with wall-clock,
   memory and CPU limits. An overflow or runaway then fails one request. Untrusted
   input needs these resource bounds regardless.
2. If compiling in-process, run each compile on a dedicated thread with an
   explicit stack, for example 32–64 MiB, never on a default async worker.
   External integration harnesses already use 32 MiB threads.
3. Done for the CLI: `src/main.rs` runs all commands on a 64 MiB thread. With
   it, the CRM with one extra wrapper level passes `check` in a debug build.
   Heavy tests still run on default 2 MiB test threads; give them a dedicated
   thread or `RUST_MIN_STACK`.
4. Add a regression program that sits at every declared limit together, and
   check it in debug and release builds. Declared limits must be the ones that
   bind, reporting diagnostics, for every accepted input.
5. Later, split `views::nodes` into small per-node helpers or make it iterative,
   so stack use per level does not depend on optimization level.
6. Ship release compiler builds on the platform.

## Endpoint inventory and flow-contract budgets

The label system's flow graph (`src/analysis/provenance.rs`) was removed in
IFC-FLOW4 (LAB-043), together with its 2,000,000-edge ceiling and the
`flow.json` and `flow.svg` artifacts. Two bounds exist now:

- Every compilation builds an endpoint inventory (`src/analysis/inventory.rs`)
  of declared reads, operation results and capability uses, which provider and
  shared-location admission refer to. It holds no dependency and is not a flow
  report. A program with more than 16,384 endpoints is rejected with `FLOW_SIZE`.
- `check --flow-contract=FILE` builds a dependency graph only when the contract
  has rules. Its defaults are 400,000 graph edges (`MAX_GRAPH_EDGES` in
  `src/flow_contract/lower.rs`) and 20,000,000 solve steps
  (`src/flow_contract/analysis.rs`). Exceeding either is
  `FLOW_CONTRACT_INCOMPLETE`, never a pass. No other command builds that graph.

Both are derived from program text: the number of stored records does not
affect them. They are finite work bounds, not semantic limits.

### History: the label system's flow graph

The rest of this section was measured on the removed label graph. It is kept as
a record of that graph's cost. None of these numbers was measured again after
the removal, and none describes the endpoint inventory or the flow-contract
graph. Costs of the flow-contract analysis are recorded in
[flow-contract-analysis.md](flow-contract-analysis.md).

The endpoint bound was 2,048. The composed CRM reached 2,047, so one further
action failed to compile. The bound became 16,384 endpoints and 2,000,000 edges.

The CRM at the old bound, 2,047 endpoints:

| Source | Endpoints | Cause |
| --- | --- | --- |
| Query resources | 725 | 63 resources × 11 status fields (`data`, `pending`, `error`, `status`, `settled`, `complete`, `capped`, `appending`, `refreshing`, `initial_loading`; `entries` for families) |
| Actions | 488 | 244 actions × `.pending` and `.error` |
| Action parameters | 196 | One per parameter |
| Local state | 150 | One per state field |
| Capabilities | 145 | One per capability per actor that uses it |
| Awaited results | 95 | One per `let x = await …` |
| Shared workspace fields | 77 | 7 fields × 11 actors that read `workspace` |
| Event payloads and other | ~170 | `event:click`, host events and other fields |

By actor: opportunity 313, person 277, company 274, task 244, favorite 236,
note 217, search 148, board 105, shell 91, saved 71, members 71. Actors are the
isolation boundary, so the six entity actors each repeat the list, record, editor,
inline-edit, bulk-delete, undo, favorite, picker and timeline pattern.

### Known issue: eager endpoints

Every resource receives all of its status fields and every action receives
`.pending` and `.error`, whether or not anything reads them. A single-shot lookup
still carries `.appending` and `.capped`. Many of these endpoints have no edges.
Creating endpoints only when a view, action or derive references them would
shrink the graph without changing any admitted flow. An unreferenced endpoint
has no edges, so the check has nothing to report for it. Expected saving: a
third to half of the CRM's endpoints. This is an estimate; it has not been
measured.

### Edge headroom and retained artifact cost

The earlier CRM measurement was 2,050 endpoints and 45,729 edges: 46% of the
historical 100,000-edge ceiling and about 2.3% of the current 2,000,000 ceiling.
Of these, 28,707 were `allowed` edges, which over-approximate
policy-permitted movement between an actor's sources and its sinks. That count
grows with sources × sinks per actor, faster than linearly. The synthetic
100-control workload reached the old edge ceiling after its generic, resolver,
origin and candidate-control checks passed. The generous new ceiling leaves
application headroom while keeping an explicit aggregate bound; the endpoint
ceiling remains unchanged. The exact last admitted edge and overflow refusal
are tested without allocating a two-million-edge fixture.

### Artifact size and cost

At 2,050 endpoints the debug build checks the CRM in about 1.8 s and compiles it
in about 2.0 s. `flow.json` is 7.3 MB and `flow.svg` 4.1 MB. The SVG draws one
88-pixel row per endpoint, so at the new bound it would be about 1.4 million
pixels tall. It needs a summary or a separate size cap before graphs approach the
new bound.

### Follow-up work

Items 1 to 4 were written for the removed label graph and are kept as history.

1. Create endpoints lazily, then remeasure endpoints and edges.
2. Summarise `allowed` edges per actor rather than per source and sink pair;
   a larger admission ceiling does not remove the Cartesian artifact cost.
3. Cap or summarise `flow.svg` independently of the analysis bound.
4. Retain exact capacity tests and representative large-program regressions as
   the graph representation changes.
5. A hosted compile service keeps a bound. Sandboxed time and memory limits remain
   the primary protection against hostile input.

Retiring bespoke local scaffolds is related. A hosted compiler receives `.wodget` source
and operator policy directly. Schemas that local test harnesses derive today, including
`records`/`unions` maps and wire configurations, must come from the
operator or from a separately reviewed step. Compilation never writes grants into
policy.

# Wodget Recursive Types, Bounded Recursive Views, and Extended Collection Combinators Specification

**Status:** Proposed specification (open-source Wodget language extension).  
**Target profile:** Default `web-uix-1` (additive, backwards-compatible with existing `.wodget` programs, `schema_version: 1/2` flow contracts, and WIR1/WASM bundles).  
**Verification scope:** C1 engineering specification. Formal Verus proofs remain scoped to the authorized crates in `AGENTS.md`; any future formal extension for recursive flow summaries or tree execution must be registered prospectively.

---

## 1. Motivation and Design Goals

Wodget already provides pure, terminating list transforms (`map`, `filter`, `fold`, sorting, joining) that operate over arbitrary bounded lists without hitting the `1..=100` limit reserved for effectful `for` loops inside `action`s. Two expressiveness gaps remain for first-class business and developer UIs:

1. **Flat-collection ergonomics:** Authors occasionally fall back to awkward nested `fold` expressions or imperative action loops because common total list combinators (`group_by`, `index_by`, `zip`, `scan`, `unique_by`, `partition`, `take`, `drop`, `flat_map`) are missing or incomplete.
2. **Hierarchical data and UI:** Real UIs frequently represent nested trees — rich document ASTs (nested lists/blockquotes/formatted spans), boolean filter and query builders (`AND`/`OR` expression trees), file/folder explorers, threaded comments, hierarchical tables/financial rollups, and dockable split-pane layouts. Modeling these with flat arrays and manual parent-ID joins creates boilerplate and breaks type safety.

### Core Invariants to Preserve

Every feature in this specification must preserve Wodget's foundational properties:

- **Totality and predictable termination:** No general user-defined recursive functions and no unbounded `while` loops. Recursive data is consumed via structural combinators and bounded-depth view expansion.
- **Sound, finite information-flow checking:** `forbid` and `allow_only` flow contracts (including `capability_occurrence`, structural guards, and `FG-05` independent evidence replay) must remain finite, monotonic, and fail-closed — with zero silent truncation at depth limits.
- **Per-actor WASM confinement and closed DOM safety:** Per-actor linear memory isolation, broker-mediated `WFRM` frame validation, `wodget-dom-vocab` allowlists, and `HydrationGate` semantics remain intact.
- **Deterministic resource ceilings:** Explicit depth, node-count, and work limits enforced consistently across compiler, WIR codec, SSR, actor runtime, and broker.

---

## 2. Part A — Extended Pure Collection Combinators

All pure collection combinators run in expressions and derived values with no `1..=100` action-loop restriction (subject only to standard runtime collection, memory, and expression-work limits). Imperative `for x in items limit N { ... }` remains a convenience strictly for small, bounded effectful workflows (`1..=100`); bulk server writes should use pure combinators to construct a typed batch payload and issue one batch capability call.

### 2.1 Combinator Catalog

| Combinator | Signature (conceptual) | Semantics | Complexity |
|---|---|---|---|
| `flat_map` | `flat_map(xs: List<A>, x => List<B>) -> List<B>` | Maps each element to a list and concatenates in order, charging output length against the collection ceiling before allocation. | $O(n + m)$ |
| `zip` | `zip(xs: List<A>, ys: List<B>, (a, b) => C) -> List<C>` | Combines elements pairwise up to `min(len(xs), len(ys))`. | $O(\min(n, m))$ |
| `take` / `drop` | `take(xs: List<A>, n: Number) -> List<A>` / `drop(xs, n)` | Prefix/suffix slicing; non-positive `n` yields empty / full list deterministically (no trap). | $O(n)$ |
| `unique_by` | `unique_by(xs: List<A>, x => K) -> List<A>` | Preserves first occurrence per scalar key `K` (`Text`, `Number`, `Bool`, `Id`, or scalar enum) in input order. | $O(n \log n)$ |
| `partition` | `partition(xs: List<A>, x => Bool) -> { matched: List<A>, rest: List<A> }` | Splits a list in one pass preserving relative order. | $O(n)$ |
| `group_by` | `group_by(xs: List<A>, x => K) -> List<{ key: K, items: List<A> }>` | Groups elements by scalar key `K` in deterministic first-seen key order (no hash-order nondeterminism). | $O(n \log n)$ |
| `index_by` | `index_by(xs: List<A>, x => K) -> Map<K, A>` *(or sorted key-value list lookup)* | Builds a deterministic lookup table (first-wins or explicit conflict policy) for $O(\log n)$ keyed lookups without $O(n^2)$ nested `find`. | $O(n \log n)$ |
| `scan` | `scan(xs: List<A>, init: S, (acc, x) => S) -> List<S>` | Running prefix accumulation (e.g., running balances, cumulative chart series) in one pass. | $O(n)$ |
| `map_accum` | `map_accum(xs: List<A>, init: S, (acc, x) => { state: S, item: B }) -> { state: S, items: List<B> }` | Single-pass stateful map returning both final accumulator and transformed list. | $O(n)$ |

### 2.2 Flow-Analysis Lowering for Combinators

- Element value flows lower through existing `Step::Each` edges (preserving field-level precision inside `List<Record>`).
- Predicates (`filter`, `partition`), keys (`group_by`, `unique_by`, `index_by`), counts (`take`, `drop`), and `zip` partner lengths add control/cardinality edges into `Step::Whole` (`RequestListStructure`), so secret-dependent filtering, grouping, or truncation cannot leak list cardinality past an `allow_only` rule that permits only `.each` payloads.

---

## 3. Part B — Strictly-Positive Recursive Data Types

### 3.1 Syntax and Admission Rules

Records and tagged unions may reference themselves (directly or mutually) **only in strictly positive, guarded positions**:

```wodget
// Valid: guarded by List<T>
record TreeNode {
  id: Text,
  label: Text,
  expanded: Bool,
  children: List<TreeNode>,
}

// Valid: guarded by Option<T> or a base-case union variant
union FilterExpr {
  Leaf { field: Text, op: Text, value: Text },
  Not { inner: FilterExpr },
  And { items: List<FilterExpr> },
  Or { items: List<FilterExpr> },
}

// Valid: mutual recursion through List/Option/Union
record Folder {
  name: Text,
  entries: List<FsEntry>,
}

union FsEntry {
  File { name: Text, size: Number },
  Dir { folder: Folder },
}
```

#### Admission Constraints (Compile-Time Fail-Closed)

1. **Inhabitance / guardedness check:** Every strongly connected component (SCC) of recursive types must be **well-founded** (inhabited by at least one finite value). Direct unguarded cycles such as `record Infinite { next: Infinite }` or a union where *every* variant unconditionally requires itself are rejected with a clear compile-time diagnostic (`RECURSIVE_TYPE_UNINHABITED`).
2. **Strict positivity:** Recursive type parameters/references are permitted only in data fields (`Record`, `Union`, `List`, `Option`). Recursive function types are rejected.
3. **Explicit recursion annotation (optional opt-in or inferred):** The resolver detects recursive SCCs deterministically and tags them in IR (`TypeMeta::is_recursive = true`) so WIR codecs, JSON validators, and flow lowering handle them uniformly.
4. **No cyclic runtime references:** Values remain immutable, acyclic finite trees (no mutable pointer cycles, no shared mutable aliasing).

### 3.2 Structural Tree Combinators (Total Expressions)

Because Wodget forbids general recursive user functions, recursive data is transformed and aggregated through total structural combinators whose termination is guaranteed by structural descent over the finite value:

- **`fold_tree(root, (node, child_results) => R)`** (bottom-up catamorphism): Evaluates `child_results` for every recursive child first, then combines the current node's fields with `child_results` to produce `R`. Ideal for budget rollups, filter-tree evaluation, Markdown export, and counting selected descendants.
- **`map_tree(root, (node, mapped_children) => NewNode)`**: Structure-preserving transformation producing a new tree (e.g., toggling a node by ID, normalizing labels, annotating computed subtotals).
- **`filter_tree(root, (node, kept_children) => Option<NewNode>)`**: Bottom-up pruning (e.g., searching a folder tree and keeping folders that match or contain matching descendants).
- **`flatten_tree(root, (node, depth) => Item) -> List<Item>`**: Deterministic pre-order flattening with `depth: Number` for virtualized flat tables, CSV export, or batch action payloads.

For mutual recursion (e.g., `Folder` / `FsEntry`) and multi-variant recursive unions (e.g., `FilterExpr`), `fold_tree` accepts a `match`-shaped arm table covering every variant of the recursive type (exhaustively checked by the existing `match_patterns` exhaustiveness checker).

---

## 4. Part C — Bounded Recursive View Components

To render recursive data without manual flattening, a `component` may invoke itself (or mutually invoke sibling components in a view SCC) when annotated with an explicit depth ceiling or bound to the runtime view-depth limit:

```wodget
component TreeBranch(node: TreeNode, depth: Number) max_depth 32 {
  <li data-depth={depth}>
    <span>{node.label}</span>
    if length(node.children) > 0 {
      <ul>
        each child in node.children key child.id {
          <TreeBranch node={child} depth={depth + 1} />
        }
      </ul>
    }
  </li>
}
```

### 4.1 Semantics and Safety Rules

1. **Bounded depth:** Every recursive component cycle must specify `max_depth N` where `1 <= N <= compiler_limits::max_recursive_view_depth()` (default cap: `32`, configurable up to `64` matching `fetch-broker-wasm`'s nesting bound).
2. **Deterministic overflow behavior:** If a value exceeds `max_depth` at render time, rendering fails closed with a deterministic `VIEW_DEPTH_EXCEEDED` fault (or invokes an explicit `on_depth_limit` fallback branch if declared on the component — never silent truncation or stack overflow).
3. **Keying and `data-wodget-cid` uniqueness:** Control IDs (`encode_control_id_into` in `crates/wodget-dom-vocab`) incorporate the full recursive call-path / key chain so form controls inside nested branches (e.g., checkboxes in nested task lists or inputs in nested filter clauses) remain collision-free across SSR, hydration, CSR recovery, and `preHydrateJournal`.
4. **Closed DOM vocabulary and `dom_broker` parity:** Emitted nodes remain standard `WFRM` patches validated per-frame by `fetch-broker-wasm`, respecting `wodget-dom-vocab`, `AI-03` ownership, and `O(subtree)` removal when a branch collapses.
5. **No recursive `action` calls:** Recursive self-calls are allowed in pure view expansion (bounded by `max_depth`), not in `action` call graphs. Actions triggered from a nested branch pass the node's key/path (e.g., `toggle_node(node.id)`) and update the tree in one pure `map_tree` assignment (`set root = map_tree(root, ...)`).

---

## 5. Part D — Information-Flow Soundness (`forbid`, `allow_only`, and Replay)

### 5.1 Recursive Path Quotient (`Step::Rec`)

Today, `src/flow_contract/lower.rs` and `analysis.rs` guard type traversal with `visiting: BTreeSet<String>` and bounded path depth. For recursive types under `allow_only` contracts, finite unrolling alone is unsound if a secret can flow into a field beyond the unroll depth.

To keep static flow checking both **exact on non-recursive fields** and **sound across arbitrary recursion depth**, we extend the flow path algebra with a recursive summary segment `Step::Rec(TypeSym)` (analogous to `Step::Each` for `List<T>`):

1. **Finite folded type graph:** When a field path re-enters an ancestor type `T` in the same SCC, the edge folds onto the canonical recursive summary path using `Step::Rec(T)` rather than unrolling further.
2. **Contract endpoint syntax (`schema_version: 2`, additive):**
   - Existing non-recursive paths remain unchanged.
   - Recursive traversal in contract paths uses a single explicit wildcard segment `.rec` (or `.children.each` folded into the recursive type summary), e.g., `submit_tree.request.root.rec.label` permits `label` at any depth while forbidding `submit_tree.request.root.rec.secret_note` at *all* depths.
   - Allowing a recursive child subtree without allowing its shape still preserves structural/cardinality probes (`Step::Whole` on `RequestListStructure` and option/union tags), preventing a secret from controlling tree shape or branching factor.
3. **Finite `FieldTrie` complement:** Because every recursive SCC folds into a finite quotient graph, `build_expansion_plan` and standalone `reference_expand.rs` terminate in $O(|T_{\text{SCC}}| + |F|)$ with zero depth-truncation soundness holes, preserving monotonicity ($A \subseteq B \implies \text{Permitted}(A) \subseteq \text{Permitted}(B)$).
4. **Independent `FG-05` replay:** `ProgramMetadata` records recursive type SCC metadata; `reference_expand.rs` reconstructs identical folded complement probes independently without invoking `analysis.rs`.

---

## 6. Part E — Resource Bounds, Wire Codec, and Runtime Limits

All recursive values and combinators enforce explicit, deterministic bounds before allocation:

| Limit | Default | Hard Ceiling | Enforced At |
|---|---:|---:|---|
| `max_tree_depth` | `32` | `64` | JSON decode, `fetch-broker-wasm` replay/data admission, WIR decode, runtime `fold_tree`/`map_tree` |
| `max_tree_nodes` | `10,000` | `65,536` | JSON decode, runtime allocation, `flatten_tree` |
| `max_recursive_view_depth` | `32` | `64` | Compiler admission (`max_depth N`), SSR renderer, actor VDOM |
| `max_collection_output` | existing list limit | existing list limit | `flat_map`, `zip`, `group_by`, `scan`, `flatten_tree` |

- **WIR1 versioning:** Recursive type tags and `fold_tree`/`map_tree`/`filter_tree`/`flatten_tree` opcodes require an explicit WIR minor/version bump with fail-closed rejection on older runtimes.
- **Iterative runtime execution:** `actor_wasm_runtime` implements `fold_tree`, `map_tree`, `filter_tree`, `flatten_tree`, and recursive view expansion using an **explicit heap-bounded work stack** (not native WASM call-stack recursion) so WASM stack exhaustion cannot trap unpredictably.

---

## 7. Phased Rollout and Acceptance Criteria

### Phase 1 — Extended Flat Collection Combinators
- Implement `flat_map`, `zip`, `take`, `drop`, `unique_by`, `partition`, `group_by`, `index_by`, `scan`, `map_accum` across parser, resolver, flow lowering, WIR, `actor_wasm_runtime`, and JS/web target.
- Acceptance: unit tests, flow-contract value + cardinality (`RequestListStructure`) tests, SSR/WASM parity, and O($n \log n$) scaling tests at 10,000 rows.

### Phase 2 — Strictly-Positive Recursive Types & Tree Combinators
- Implement guardedness/positivity checking, recursive type representation in IR/WIR/JSON codecs, iterative `fold_tree`/`map_tree`/`filter_tree`/`flatten_tree` in `actor_wasm_runtime`, and `Step::Rec` flow lowering + `reference_expand.rs` parity.
- Acceptance: reject uninhabited/negative cycles; positive & negative flow-contract tests (depth 1, 5, 32, and 64 secret leaks caught under both `forbid` and `allow_only`); depth-limit overflow tests (`32` passes, `33` fails closed).

### Phase 3 — Bounded Recursive Views & Reference UI Examples
- Implement `max_depth N` recursive view components in compiler, SSR, hydration, and `dom_broker` with hierarchical `data-wodget-cid` keys.
- Reference synthetic examples & real-Chromium tests:
  1. **Boolean query/filter builder** (nested `AND`/`OR`/`NOT` clauses with live form inputs surviving SSR hydration & CSR fallback).
  2. **File/folder explorer & hierarchical budget rollup** (collapse/expand verifying O(subtree) `dom_broker` cleanup and zero listener/node leaks).
  3. **Nested Markdown AST showcase** (demonstrating multi-level nested lists/blockquotes rendered directly via recursive views).

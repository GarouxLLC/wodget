# L1 evidence for the language freeze

These are targeted observations for the [inventory](language-inventory.md).
The most important result is six accepted expressions whose outcomes depend
on the runtime. They include both an ordinary data-size boundary and invalid
arguments that can arise from form input or arithmetic.

## Scope and provenance

- Reviewed main at `0a28ef7`. Checked adjacent CSS work at `1425ec9` and
  staged 6C at `20e9771` separately. Neither branch was merged for this review.
- Rechecked the initial local CLI results with a clean, locked debug build
  of main in a separate Cargo target directory. All 39 admission results
  or diagnostic codes matched. The clean compiler reproduced the web
  `app.js` and `ses.js` and all three `actor-0.wir` inputs byte for byte
  (original, expanded view and larger text). The policy requested no flow
  rules. Repeat these cases after integration.
- Built the actor runtime from the checkout for native Rust and release
  `wasm32-unknown-unknown` with `cargo build --locked --manifest-path crates/actor-wasm-runtime/Cargo.toml --lib`,
  adding `--release --target wasm32-unknown-unknown` for the latter.
  All inputs were synthetic and local. No proof or production claim follows.

## Where the runtimes disagree

Here `xs` is `[10,20,30]`, `n` is zero, `word` is `"abcd"` and `source`
contains 1,001 ASCII letters. Web rejection means `VALUE_REJECTED`.
The last two rows are controls.

| Expression | Web actor in Chrome | Native actor VM | WASM actor in Chrome | Recommended result under default limits |
| --- | --- | --- | --- | --- |
| `length(split(source, ""))` | Rejected | 1001 | 1001 | Reject the oversized intermediate list |
| `length(chunk(xs,n))` | Rejected | 3 | 3 | Reject a zero chunk width |
| `length(take(xs,n+1.5))` | Rejected | 1 | 1 | Reject a fractional count |
| `length(drop(xs,n - 1))` | Rejected | 3 | 3 | Reject a negative count |
| `item_at(xs,n - 1)` | Rejected | null | 99 via fallback | Reject an invalid index. Reserve absence for valid indices past the data |
| `substring(word,n - 1,2)` | Rejected | "ab" | "ab" | Reject a negative start |
| `substring(word,1,2)` | "bc" | "bc" | "bc" | Keep start and count semantics |
| `length(zip_with(xs,[10],(x,y)=>x+y))` | Rejected | Length mismatch | Unmeasured | Keep equal-length validation |

A second native-only run used 8,193 letters with a named text bound of
10,000 UTF-8 bytes and UTF-16 units. The split returned **8,192** entries.
A report can lose data silently. The [public defaults](../src/limits.rs#L542),
[actor value profile](../crates/actor-wasm-runtime/src/value.rs#L408) and
wire budgets serve different purposes. Compare the [web helpers](../src/backends/web/javascript.rs#L629)
and [validation](../src/values/javascript.rs#L73) with the actor's
[collection](../crates/actor-wasm-runtime/src/vm.rs#L2414) and
[text operations](../crates/actor-wasm-runtime/src/vm.rs#L2494).
The bounded actor takes up to 8,192 items here. The default public limit
is 1,000. The wire limit is independently 1,000.

For L4, enforce the selected program limit before retaining excess output.
Count separators or scalars correctly even when the result is immediately
consumed. Keep transport checks at the transport boundary. Test the default,
an override and the complete profile separately, including the current web
index ceiling of 999. Test zero, exact limit, limit plus one, empty input,
astral characters and well-formed ranges extending beyond the data. Resolve
the conflicting nonpositive-count proposal explicitly and document the
compatibility impact for actor apps that relied on clamping.

### Reproduction recipe

Replace `SOURCE` in this template with exactly 1,001 lowercase ASCII a characters.
Use spaces around subtraction because `n-1` can resolve as a single identifier.

```wodget
app "Collection boundaries" {
  layout workspace;
  actor main {
    state xs: list<number> = [10,20,30];
    state word: text = "abcd";
    state source: text = "SOURCE";
    state n: number = 0;
    derive pieces: number = length(split(source, ""));
    derive zero: number = length(chunk(xs,n));
    derive fraction: number = length(take(xs,n+1.5));
    derive negative: number = length(drop(xs,n - 1));
    derive missing: option<number> = item_at(xs,n - 1);
    derive start: text = substring(word,n - 1,2);
    derive short: text = substring(word,1,2);
    derive zipped: number = length(zip_with(xs, [10], (x,y) => x + y));
    view { <p>{pieces}</p> }
  }
}
```

Use this policy with `wodget compile-web bounds.wodget policy.json web` and
`wodget compile-wasm bounds.wodget policy.json wasm`.

```json
{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}
```

1. For web, load a local copy of the emitted actor with SES in headless Chrome.
   Resolve script paths locally. Instrument the copy to evaluate each original
   `computed()(i)` independently and record the result or caught error code.
   The template's default view alone cannot expose all eight results.
2. For native, read `actor-0.wir` with `ir_bin::decode_program`, clone
   `program.actors[0].derived`, construct `Vm::new(program)` and run
   `eval_expr_fresh(0, &expr, &[], None, "")` for each derived expression.
3. For WASM, leave the unequal zip unreferenced and recompile with the view below.
   In Chrome, load the release module and compiled program, bind actor 0
   (`main`) and mount using `actor_load_program`, `actor_bind_isolated_actor`
   and `actor_mount`. Decode the response with Rust `decode_response_frame`.
   The `CreateText` patches gave `1001|3|1|3|99|ab|bc`.

```wodget
view { <p>{pieces}|{zero}|{fraction}|{negative}|{value_or(missing,99)}|{start}|{short}</p> }
```

These probes isolate expression evaluation. Full app mounts, the shared
broker, SSR, hydration, 6C and other browsers require separate L3 coverage.
Use the [browser cases](../tests/support/p1_browser.rs#L31) as a starting point.

## Authoring evidence

The tracked corpus included 112 example and 33 library files ending in
`.wodget`. Counted lexical occurrences with `\bNAME\s*(?:::[^()\r\n]{1,90})?\(`
in the files listed by `git ls-files -- 'examples/*.wodget' 'libraries/*.wodget'`.
These counts may include declarations, comments, styles and strings. They
indicate where to look for repetitive patterns, not user adoption or runtime cost.

| Name | Files | Occurrences |
| --- | ---: | ---: |
| filter | 35 | 200 |
| map | 33 | 153 |
| find | 26 | 86 |
| append | 23 | 282 |
| trim | 16 | 134 |
| flatten | 12 | 37 |
| fold | 8 | 30 |
| distinct_by | 5 | 23 |
| item_at | 3 | 6 |

### Compatibility and documentation findings

- Existing functions can be called `let` and `group_by`. Preserve user
  declarations and imported aliases when adding contextual syntax or builtins.
  Check [existing precedence cases](../tests/collections.rs#L202).
- Unknown callback forms can fail as punctuation errors before type checking.
  Compare [callback parsing](../src/language/parser.rs#L3084),
  [resolution](../src/language/resolver.rs#L2642),
  [module names](../src/language/modules/mod.rs#L746),
  [type checking](../src/language/check.rs#L6085) and
  [completions](../src/ide/completion.rs#L265). Cross-check one catalog,
  including arity, callback binding, target restrictions and diagnostics.
- The [guide](developers/language.md#L648) still uses `document_outline`,
  `document_range_valid` and `document_reader_v2` in its examples.
  Compare [retirement cases](../tests/collections.rs#L18) and
  [document regression coverage](../tests/doc_decouple_regression.rs#L202).
  Point authors to the [editor app](../examples/document-editor/app.wodget)
  and [outline library](../libraries/ui/document-outline.wodget).
  Compile guide examples and check explicitly marked negative cases.

### Compiler spot checks

For each row substitute the declaration fragment for `CASE` in
`app "L1" { layout workspace; CASE actor main {view {<p>Hi</p>}} }`
and run `wodget check case.wodget policy.json` using the policy above.
Of 39 probes, 17 were admitted and 22 rejected.
These deliberately include speculative spellings. Rejection applies to
the specific fragment and position. Admission alone says nothing about
backend execution or the usefulness of an unused declaration.

| Fragment | CLI result |
| --- | --- |
| `fn total(xs:list<number>) -> number = fold(xs,0,(n,x)=>n+x);` | Accepted |
| `fn drop(n:number)->number=n+1; fn f(n:number)->number=drop(n);` | Accepted |
| `fn f(xs:list<number>)->list<number> = flatten(map(xs,x=>[x,x]));` | Accepted |
| `fn f(xs:list<number>)->list<number> = flat_map(xs,x=>[x,x]);` | `PARSE` |
| `fn f(xs:list<number>)->list<number> = zip_with(xs,xs,(a,b)=>a+b);` | Accepted |
| `fn f(x:text) -> text = x \|> trim() \|> lower_ascii();` | `LEX_CHARACTER` |
| `fn f(x:number) -> number = let y = x + 1 in y * y;` | `PARSE` |
| `fn let(x:number)->number = x;` | Accepted |
| `record Row { k:text; x:number; } fn f(r: Row) -> Row = Row { k:r.k, x:r.x+1 };` | Accepted |
| `record Row { k:text; x:number; } fn f(r: Row) -> Row = Row { ..r, x:r.x+1 };` | `PARSE` |
| `fn f(xs:list<option<text>>) -> option<text> = item_at(xs,0);` | `TYPE` |
| `fn f(xs:list<option<text>>) -> option<option<text>> = find(xs,x=>true);` | `TYPE` |
| `fn f(x:number)->number=clamp(round(abs(x)),0,100);` | Accepted |
| `fn f(x:text)->text=Text.trim(x);` | `PARSE` |
| `fn f(x:text)->text=substring(lower_ascii(trim(x)),0,3);` | Accepted |
| `fn f(x:text)->bool=starts_with(x,"ok");` | `TYPE` |
| `type Day = date; fn f(d:Day)->Day=Day::add_days(d,1);` | `TYPE` |
| `use std/charts;` | `PARSE` |
| `fn f(xs:list<text>)->list<text> = map(xs,trim);` | `UNKNOWN_STATE` |
| `fn f(xs:list<text>)->list<text> = group_by(xs,x=>x);` | `PARSE` |
| `record Node { name:text; children:list<Node>; }` | `TYPE_CYCLE` |
| `type Money = decimal { precision: 12; scale: 2; }; fn f(x:Money)->Money=abs(x);` | `TYPE` |
| `type Money = decimal { precision: 12; scale: 2; }; fn f(x:Money) -> option<Money> = checked_add(x,x);` | Accepted |
| `type Money = decimal { precision: 12; scale: 2; }; fn f(x:Money) -> option<Money> = checked_sub(x,x);` | `TYPE` |
| `type Day=date; fn f(d:Day)->number=date_parts(d).weekday;` | Accepted |
| `type Clock=time;` | `PARSE` |
| `type Obj=json; record Row { id:text; } fn f(x:Obj)->option<Row> = decode_json::<Row>(x);` | Accepted |
| `fn f(x:option<text>)->text=match (x) { Some(v) => v; None => ""; };` | Accepted |
| `record Row {id:text;} fn f(x:option<Row>)->text=match (x) { Some({id}) => id; None => ""; };` | `PARSE` |
| `fn f(x:option<text>)->option<text>=map(x,v=>trim(v));` | `TYPE` |
| `type Day=date; fn f(x:text)->option<Day>=Day(x);` | Accepted |
| `fn f(n:number)->number=1%2;` | `LEX_CHARACTER` |
| `fn f(x:text)->bool=ends_with(x,".md");` | `TYPE` |
| `fn f(x:text)->text=replace(x,"a","b");` | `TYPE` |
| `fn group_by(s:text)->text=s;` | Accepted |
| `fn f(xs:list<text>)->list<text>=map(xs,x=>trim(x));` | Accepted |
| `type Id=uuid;fn f(x:text)->option<Id>=Id(x);` | Accepted |
| `fn f(x:text)->text=let(x);fn let(x:text)->text=x;` | Accepted |
| `fn f(xs:list<number>)->list<number>=zip(xs,xs,(a,b)=>a+b);` | `PARSE` |

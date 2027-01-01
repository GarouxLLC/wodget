# Information-flow path coverage inventory

Status: code-reading inventory, 2026-11-14. C1 only: no proofs, no claim of
verified noninterference, exhaustive browser coverage or production acceptance.
No tests, builds or browser probes were run to create this inventory. Test names
below identify existing test source, not results independently reproduced here.

Baseline: commit `89e81ef` (IFC-FLOW4), including both rounds of the
2026-11-14 IFC-FLOW3 coverage fixes. Updated by code inspection after that commit;
no fresh test execution or independent review of those fixes is claimed here.
The implementation record still leaves owner decisions open. Committing the
changes does not by itself establish stage or installed acceptance.

Updated 2026-11-15 for the owner decision on asset requests (analysis
§9.7): rows K08, U18, U20 and H04 and the test list. No family changed
status. The `lower.rs` digest below is the file after that change.

The second round adds reference-budget failure control, synchronous freshness
after resource commands, reference-alias and label fallback dependencies,
shortcut effects on reader links/host reports, wider program-directed focus,
validation focus, pointer capture, program-directed scrolling, document-text
admission and preference cleanup. CSS availability, general render rejection,
external session coupling and provider-neutral contract admission remain gaps.

Source fingerprints at this update (SHA-256 of file bytes):

| File | Digest |
| --- | --- |
| `src/flow_contract/lower.rs` | `0c24f7f587ad3f43c010f767cb4af3bce81e541456952a4054dae120a2594503` |
| `src/flow_contract/vocabulary.rs` | `3ed0ce5abba14691c20f6450f164dfffbafc1e8d63dadc9d4e5d3a312eb5ca32` |

This is the inventory of **known path families**, not every concrete execution
path. Loops, callbacks and shared state compose these families into indefinitely
many paths. A claim that the families cover the runtime would require a separate
runtime-to-model coverage argument; this document does not supply one. Unknown
coverage is recorded explicitly rather than counted as covered.

The [analysis record](flow-contract-analysis.md) describes the implementation and
numbered limits; [v1](flow-contract-v1.md) defines selectable endpoints;
the [boundary inventory](actor-capability-boundary-inventory.md) enumerates B01–B33
effects and ownership targets. This document adds a cross-cutting flow checklist;
it neither expands the accepted contract syntax nor changes the scope decisions
recorded in those documents.

## Reading the inventory

2026-11-17 formal-work note: FG-01..04 concern the supplied abstract graph and
the same-source checker used by normal compilation. They do not establish the
completeness of any path family below. RH-05 records the complete production
graph and retains all intermediate families while initially reporting application
results only for capability endpoints. Capability-seeded focus/activation and
reference-eligibility cases have separate Chromium correspondence evidence.
[Compiler evidence](../verification/flow-kernel/compiler-evidence.md) records the
scope and pending acceptance gates. None of this upgrades the inventory to a
proof of concrete browser-flow coverage.

| Status | Meaning in this document |
| --- | --- |
| Covered | An explicit lowering path was identified for the stated dependency. Not a claim about all behavior of the construct. |
| Coarse | An explicit path exists, but it deliberately merges values, instances, actors or conditions and can reject additional programs. |
| Partial | Some paths of the stated family exist; the remainder is described in the row. |
| Missing | A known runtime influence has no corresponding analysis path. This does not mean an existing scope decision is automatically reversed. |
| Excluded | The current contract deliberately does not model this channel. An exclusion is not isolation or absence of the effect. |
| Assumed | Coverage depends on a deployment/host premise, rather than analysis of the influence. |
| Denied | Existing language/target admission rejects the construct; there is no admitted path of that specific shape. |
| Unassessed | A plausible family or residual case needs a runtime trace before its coverage can be asserted. |

An arrow can carry a value, an occurrence, a choice, an error, cancellation or
retention of an earlier value. For example, refusing a new write can disclose
information through the old value that remains. A value need not appear in an
outgoing payload to influence that outgoing operation.

Each row is scoped to a contract check that actually names its source and sink.
An empty contract seeds nothing. Internal graph places are not necessarily
selectable endpoints. Graph places distinguish actors, but capability endpoint
selectors name a capability across its actor uses; v1 cannot express every
actor-specific distinction of an `(actor, capability)` architecture graph.

## 1. Source inventory

Owners: [site collection](../src/flow_contract/sites.rs), [endpoint resolution](../src/flow_contract/analysis.rs),
[vocabulary](../src/flow_contract/vocabulary.rs), and `lower.rs` functions
`inputs`, `fire`, `arrivals`, `leaf`, `resources` and `relays`.

| ID | Origin → first observable program value | Status | Selection and qualifications |
| --- | --- | --- | --- |
| S01 | Named native input → binding/state | Covered | `user_input`; site must be explicitly named. Includes native binding forms accepted by the checker. |
| S02 | Named native element → event payload → action arguments | Covered | `user_input`; unused payload of a click/key/pointer/focus/blur handler does not seed occurrence (S04). |
| S03 | Named host view → callback payload → action | Covered | `user_input`, including editor, timer/clock/visibility/shortcut/canvas view events. A view has no selectable `capability_result` port. |
| S04 | User chooses to click, focus, press a key or perform a drag → occurrence/target choice | Excluded | The gesture itself is not generally a tracked source; a payload-ignoring click carries no site dependency. Program-controlled routing is separately followed by U12/U19; drag target choice/geometry has no input-site selector. |
| S05 | Unnamed native or editor input → actor state | Excluded | It can affect execution, but no contract endpoint names this input. Its absence from a rule is not evidence of no ingress. |
| S06 | Query/mutation result → local result/resource | Covered | `capability_result`, default result port; request influences are also joined. |
| S07 | Stream item → stream/resource state | Covered | `capability_result` with `port:item`. Item rejection and cumulative limits are P22/F07. |
| S08 | Capability error or stream terminal → outcome/status/continuation | Covered | `port:error` or `port:terminal`; no application field paths. Own-field rejection effects are F03. |
| S09 | Session identity, preference read, history arrival → operation result/item | Covered | Select operation ports when the declared kind permits; historical data enters at the reader, not via reconstruction of a prior page. Session coupling is F11. |
| S10 | Existing shared-store field → actor read | Partial | Internal `Store` relay exists, but there is no source endpoint for an arbitrary actor state/shared field. Trace a named ingress that wrote it; initial source literals are constants. |
| S11 | Clock, visibility, timer, reduced-motion/viewport or browser state → host observation | Partial | Named host-view callback and suitable capability ports can be selected. Ambient observations used internally by the runtime are not all separate sources; see H04/H05/F13. |
| S12 | Editor attachment counter → editor callbacks/replies across actors | Coarse | Page-wide attachment place now carries mount/request influences; no separately selectable counter source. |
| S13 | Provider identity/session/clock/completion/transport endowment → provider implementation | Excluded | Provider effect ports are rejected as contract endpoints. Provider internals are outside the current graph. |
| S14 | Loader, injected host configuration, credentials, restored state → runtime | Assumed | Trusted installation inputs, not arbitrary actor state endpoints. PN custody and authority admission are separate checks, not provenance inference. |
| S15 | Browser autofill, IME, clipboard paste → native/editor payload | Partial | Once delivered through a named input's admitted payload, it follows that input path. Browser/OS interaction before delivery is not analyzed. |
| S16 | Cancellation/cleanup/lifetime signal → operation termination or suppressed delivery | Partial | Explicit resource/action cancellation is modeled; cleanup is not a selectable source port. Full retirement paths remain F12/H06. |

## 2. Sink inventory

Owners: [host effect table](../src/flow_contract/vocabulary.rs), `lower.rs`
functions `request`, `deliver`, `finish`, `guards`, `relays`; concrete effects in
[broker](../src/runtime/broker.rs), [navigation](../src/backends/web/navigation_runtime.rs),
[services](../src/backends/web/services.rs), [assets](../src/backends/web/assets.rs),
and [activation](../src/backends/web/activation.rs).

| ID | Program influence → observable destination | Status | Selection and qualifications |
| --- | --- | --- | --- |
| K01 | Action invoke/await, activation, resource or view input → capability request | Covered | `capability_argument`; covers application values at the operation boundary, not all consequences of executing the provider. |
| K02 | Store-write capability → shared field → other actors | Covered | The write is selectable as `capability_argument`. The read relays dependencies to the receiving actor. For a subsequent K01 send, [the review contract](../examples/document-review/handoff.flow.json) lists both arguments under `allow_only`. |
| K03 | Navigation operation/native external link/reader link → external destination | Covered | `host_effect:external_open`, plus invoked operation requests where applicable; unload consequences are F12. |
| K04 | History push/replace/native route link → page URL | Covered | `host_effect:route_publish`; URL becomes history ingress via P26. |
| K05 | `history_watch` fallback on an invalid location → replacement URL | Covered | Watch request now feeds `route_publish` as control. Static adapter classification alone does not reveal this effect. |
| K06 | Clipboard operation → OS clipboard | Covered | `host_effect:clipboard_write`; native browser copy is K11. |
| K07 | Preference write or retirement cleanup → browser storage | Coarse | `host_effect:preference_store`; write and same-location relay P25, plus session-end/read-registration cleanup P32. Browser quota F10 and error-driven retirement F11 remain missing. |
| K08 | Dynamic image selection/mount, document image, editor command or PDF preview → request | Coarse | `host_effect:asset_request` includes preview identity, revision and the control flow enabling a request. Physical PDF rendering and subsequent viewer range requests are browser effects. By the owner decision of 2026-11-15 (analysis §9.7) the effect is that the actor can request the asset at all: a lazy image counts as requested whenever it is shown, as an eager one does, so scrolling (program or person), `scroll-key` restoration, a class that hides a shown image and drag-preview copies of shown images do not decide the request (limit 46 states what this leaves out). Cache behavior remains outside coverage. |
| K09 | Conditional text/font choice → lazy font request | Partial | `compile` and `compile-web-static` preload fonts unconditionally. The provider-neutral `embed`, `shared_document` and `embed_static` targets all emit through `web::embed` and leave fonts to lazy CSS loading; their conditional font dependency is missing, and none of them is contract-checked (coverage review R2-S4). |
| K10 | Rendered document → `print_page` | Excluded | Request arguments can be selected, but the empty argument does not represent printed DOM content. No print effect endpoint; shared-document packaging separately denies this adapter. |
| K11 | Rendered selection/document → native copy/manual print/screenshot/accessibility consumer | Excluded | Presentation and user/browser-operated extraction are outside v1; no absence-of-egress claim follows. |
| K12 | Rendered DOM/canvas → embedding host or other same-document observer | Excluded | Host contract assertion is a premise, not a flow rule or confinement against arbitrary trusted-host JS. |
| K13 | Field/page text or credentials → spelling, translation, password manager or other browser service | Excluded | Browser settings and admitted attributes can enable transfers; shortcut cancellation of browser commands is also outside the model. The service list is not exhaustive and has no selectable sink. |
| K14 | Request URL/headers/body → actual transport, server log or HTTP cache | Partial | Application argument checked at K01; serialization/credentials/referrer and storage are separate provider/browser behavior. See H01/H02/F14. |
| K15 | Load package/CSS/script/font or install injected/bundled provider | Assumed | Loader/static deployment effects have no actor-level contract endpoint. Resource/authority admission is separate. |
| K16 | Logout, cleanup, abort or release → session/network/host effect | Partial | Operation requests selectable; session-end and preference-read requests now reach storage cleanup P32. Cross-actor retirement, other cleanup triggers and residual provider effects remain incomplete. |
| K17 | Diagnostic/recovery/status UI → host or user | Excluded | No diagnostic/presentation sink. Its effect on later execution is F05, not excused merely because rendering is not a sink. |

## 3. Value and control propagation

The principal owner is [lower.rs](../src/flow_contract/lower.rs). Function names
are stable search anchors in this changing working tree. `Covered` in this table
does not include all failures of evaluation; those are split into section 5.

| ID | Path family | Status | Lowering anchor and limits |
| --- | --- | --- | --- |
| P01 | Local/state/shared read → expression → assignment/derived value | Covered | `leaf`, `eval`, `assign`; facts accumulate rather than killing overwritten origins. |
| P02 | Record construction → field selection → request field | Covered | `eval`, `wrap/select`; path precision ends at configured depth and wrapper types. |
| P03 | List construction/iteration/map → element values | Covered | `eval`, `block`, `view`; elements are joined across positions/instances. |
| P04 | Filter/sort/distinct/find predicates → result choice/order/membership | Coarse | `eval`; predicates become control. `find` over optional elements now includes element-controlled absence. |
| P05 | List length, option presence, variant tag → branch/loop | Partial | `whole` follows whole-value sources; an `each`/field selection does not imply membership/cardinality/tag provenance. Select the containing value to cover it. |
| P06 | Unary/binary operators and builtins → returned value | Coarse | `eval`; generally flatten operands; field-preserving exceptions include `value_or`. Exceptions and budgets are F01/F02. |
| P07 | Expression/action/template conditions → writes, calls, binding and requests | Covered | `control`, `block`, `view`; both branches conservatively accumulated. |
| P08 | Match scrutinee/loop collection → body and post-loop continuation | Covered | `block`; declared loop limit and prior iteration awaits feed continuation. |
| P09 | Function/prop/slot/generic/behavior composition → instantiated body | Covered | Checked/expanded IR plus `eval`, `view`; component instances separately lowered, no reusable per-component summary. |
| P10 | Row/outlet key → instance identity, captured scope and interactions | Coarse | `Env::keyed`, `view`, `fire`; all represented keys conservatively influence instance behavior. |
| P11 | Action arguments → parameters → body/capability | Covered | `call`, `actions`; action admission failures are F01/F06. |
| P12 | Await request → result/error → later statements | Covered | `arrivals`, `block`; settled outcomes preserve returned fields, join failure alternatives and whole-arrival control. |
| P13 | Captured fields changed during await or synchronous resource flush → stale run → later effects/status | Coarse | `written`, `finish`, `fire`, `flushed`; refresh/resource commands/invalidate can run a cached result's ready handler that changes a captured field without an await. Cancel does not flush. Field names can merge scopes; actor-lifetime handlers can receive extra dependencies. |
| P14 | Await occupancy → future dispatch/drop/queue/concurrency | Partial | Control leading to await feeds `Called`; the waited call's own completion timing does not generally control earlier statements in a later run. |
| P15 | Emit payload/arguments → parent output handler | Covered | `block`, `finish`; final control context joined. Render failure remains F05. |
| P16 | Output count across runs/components → emission failure → continuation/status | Coarse | Per-actor outputs place, `block`; new support for 64-per-run/256-undelivered ceilings. |
| P17 | Resource argument/when/watch/parents → request/reissue | Coarse | `resources`; every argument field now controls whole-request occurrence. This intentionally loses field separation within a resource request. |
| P18 | Resource result/error/terminal → data/status/snapshot/family entry | Covered | `resources`; status and data distinguished; terminal/error does not become successful data. |
| P19 | Resource ready handler → resource status → dependent resource | Covered | `resources`, action status in `finish`; ready failure influences descendants. |
| P20 | Refresh/cancel/retry/append/invalidate/keyed commands → requests/continuation | Covered | `resource_request`, `block`, `flushed`; missing family key, append status/next cursor and synchronous ready-handler freshness followed. Cancel does not flush. Other rejection paths remain F02/F06. |
| P21 | Cursor validation/cache size and shared actor cache budget → status/data | Coarse | `resources`, cache place; every relevant result field conservatively controls acceptance; stale-time refresh excluded. |
| P22 | Stream cumulative bytes/items → failure/status/retained data | Coarse | `resources`; every item field feeds acceptance, not just fields affecting encoded size. |
| P23 | Accepted mutation → invalidation → another actor's query refresh | Covered | `relays`; lifecycle arrivals and declared rules connect recipient requests. Session-driven refresh is F11. |
| P24 | Shared write → canonical store field → actor reads | Covered | `deliver`, `leaf`; store initialization is S10. |
| P25 | Preference write → same storage identity → read result/error | Coarse | `preference`, `relays`; actor/application scope, key/version/session/namespace; write/read size checks followed, type identity not fully distinguished. |
| P26 | Published route → every history-watch item | Coarse | `relays`; all publishing actors connected, historical values enter at reader. |
| P27 | Navigation guard inputs → navigation decision; navigation → guard callback | Coarse | `guards`; page-wide coupling, order and mounted condition conservatively joined. Before-unload prompt itself not selectable. |
| P28 | Editor input/commands/initial document → editor events/state/export/images | Coarse | `held`, `aims`, `relays`, `finish`; reference-declaration separation where possible, otherwise actor-wide; image effect included. |
| P29 | Editor mounts → page attachment count → all editor IDs/events/replies | Coarse | `finish`; attachment place across actors, including additional request dependencies through recovery assumptions. |
| P30 | Retained documents/holders → shared ledger → arrivals/resource status, typed document text and editor events | Coarse | `documents`; page-wide, whole-record dependencies. Ledger now controls doc_text/option<doc_text> bound-control state/payload and editor snapshot-rejection events. Rejected state/output/drag paths remain F04. |
| P31 | Reference allocation/mount/key/owner → actor reference budget → statement continuation/status | Coarse | `budget`, `eval`, `block`, `coupled`; tracks 50,000 entries/2 MiB of keys and keyed/component-owned reference reads. A read neither keyed nor owned is still an unmodeled rejection (limit 25). |
| P32 | Session-end request or preference-read registration → retirement deletion → stored preferences | Coarse | `finish` sends these requests to `preference_store`; read keys are registered for deletion too. Does not close arbitrary retirement triggers, later-page lineage or F11. |

## 4. Browser, interaction and rendering paths

Concrete owners: [native runtime](../src/backends/web/native_runtime.rs),
[event runtime](../src/backends/web/dom.rs), [dialogs](../src/backends/web/dialogs.rs),
[view services](../src/backends/web/view_services.rs), [drag](../src/backends/web/drag/mod.rs),
[styles](../src/backends/web/styles/profile.rs), [focus](../src/backends/web/focus_runtime.rs),
[scroll](../src/backends/web/interaction_services.rs), [observer](../src/backends/web/observations.rs).

| ID | Path family | Status | Analysis representation or missing link |
| --- | --- | --- | --- |
| U01 | Native bound value/checked/radio option/select choices → binding/payload | Coarse | `inputs`, `bind`; includes legacy option text when no explicit value, conditional options and named sites. |
| U02 | Form values/constraints → submit versus invalid/change occurrence | Coarse | Payload treated as control for non-gesture events even when ignored; specific validity rules are not simulated. Validation-driven focus is U12. |
| U03 | `disabled`, `hidden`, `inert`, `readonly`, `multiple`, `open`, `popover` → subtree interactions | Coarse | `GATES` in `view`/`policies`; may include events browser does not actually block. |
| U04 | Prevent/stop policy and element existence → descendants/ancestors/default activation | Coarse | `policies`, `fire`; also reaches shortcuts and popup dismissal. External label relationship now included through U05. |
| U05 | Label for/wrapping/fallback, component aliases and host children → control activation/reports | Coarse | Actor-wide label place now receives reference mount/alias inputs and host requests inside labels. An unmounted for target falls back to the label's descendant. Label place reaches host-view reports too. |
| U06 | Dialog/popover/anchor state → modality, dismissal, callbacks and links across actors | Coarse | `layers`, `shows`, `modal`; one page place, including policies that prevent outside-click dismissal. |
| U07 | Shortcut inputs/policies → competing shortcut, native and reader-link activation/host reports | Coarse | `shortcuts`, keys place; reaches every host-view report and reader navigation request as well as element events/native links. Program-directed focus also controls shortcut reports; implicit focus and browser-command cancellation remain exclusions. |
| U08 | Drag role values/keys/order/acceptance/availability → delivered action | Coarse | `drag`, `interaction`; source/target places merge roles. User target choice/geometry excluded. |
| U09 | Drag capture listeners → suppressed click/key/default actions/shortcuts/popups | Coarse | `drag_attributes`, `policies`; typed and legacy drag attributes treated as event policy. |
| U10 | Observer expressions/mounts → changed observation → handler | Coarse | `view`; per-actor queue joins all observer argument/size/count influences. |
| U11 | Reference mount/key/gating/component ref alias → reference target/focus/scroll outcome | Partial | `mounted`, `references`, `view`, `inputs`; aliases evaluated each render feed references, labels and surrounding payloads. Computed styles, actual focus result and degraded-render refusal remain missing; budget is P31. |
| U12 | Program focus-on-mount/autofocus/fallback/focus call or validation → focuswithin and later keyboard/input routing | Partial | Page focus place reaches focuswithin, keydown/keyup/textkeydown/input/change, bindings and shortcuts. Validation contributes form payload/control; legacy forms narrowed to text-validating input types. Keyboard-drop restoration and CSS-driven focus loss remain unmodeled. |
| U13 | Dynamic class/selector attribute → display/visibility/pointer-events → event/call | Missing | Styles compute availability dependencies but validation discards them; lowering does not connect them to interaction control. A payload-ignoring click can send a constant with no edge from the class. |
| U14 | Conditional sibling membership → CSS sibling selector → another element's availability | Missing | Style facts include sibling membership, but the graph does not consume them. Actor-local selectors do not remove this intra-actor path. |
| U15 | CSS/text/layout → overlap, viewport, hit testing, scrolling or browser focus | Excluded | Implicit geometry/occlusion/media/environment channels not generally modeled; program-directed focus/scroll and pointer capture have separate summaries U12/U19/U20. Closed CSS syntax is not complete flow coverage. |
| U16 | Dynamic text/expression/key/attribute → render fault → output/handler suppression | Missing | `view` ignores text as a sink, but failure of evaluating/rendering it still affects F05. |
| U17 | Reader links → granted navigation operation; reader/editor images → request | Covered | Backend `DocumentUse`, `finish`, `relays`; document-content fields conservatively flattened. |
| U18 | Image load/decode/error → native callback/action | Partial | Named site and image-input dependencies follow `inputs`/`fire`; the request itself counts as made whenever the image is shown (K08, analysis §9.7). Full cache/redirect/lazy-observation semantics and retained-scroll restoration are not established. |
| U19 | Delivered pointerdown → pointer capture → later pointer events across the page | Coarse | Page `Pointer` place carries delivery control to pointerup/move/cancel/enter/leave, regardless of captured element. Drag-engine pointer capture is still not followed (limit 24). |
| U20 | Program scroll/focus requests, autofocus/mount or validation focus → visibility reports | Coarse | Page `Scroll` place, created by `visibility` views. Since the owner decision of 2026-11-15 (analysis §9.7) it no longer reaches lazy image requests, which count as made whenever the image is shown (K08). No-scroll focus settings can receive extra dependencies. `scroll-key` restoration and implicit geometry remain excluded for visibility reports (limits 11/46). |

## 5. Failure, lifecycle, shared state and environmental paths

These rows deliberately separate modeled resource ceilings from unmodeled
exceptions. A generic statement that "budgets are covered" would be incorrect.

| ID | Path family | Status | Owner, current boundary and needed follow-up |
| --- | --- | --- | --- |
| F01 | Nonfinite/oversize typed state, handler argument or output → failed action → later calls/status/output suppression | Missing | `runtime/execution.rs`, `runtime/authority.rs`, `lower::block`; analysis limit 25, explicitly left excluded by earlier owner decision. Model failure control or make the unsupported semantic scope explicit. |
| F02 | Builtin range/item/work or reference read failure → aborted action/resource argument/render | Partial | Builtin failures remain missing (limit 25); keyed/component-owned reference budget continuation is now P31. Unkeyed/unowned reference refusal and other evaluator rejection paths still need tracing. |
| F03 | Result fields → outcome retyping/document-wire budget → success/failure arm | Missing | `runtime/outcomes.rs`, `runtime/document_wire.rs`; whole-arrival control does not necessarily carry selected-field influence on rejection. |
| F04 | Document retention refusal during set/argument/emit/editor snapshot/drag → rejected work | Partial | P30 now covers arrivals/resources, bound document-text state/payload and editor snapshot rejection events. Local action termination and drag refusal remain untraced; the direct editor-ledger edge has no isolating regression case. |
| F05 | Render failure → `lastRenderSucceeded`/degraded actor → dropped output/rejected interaction | Missing | `runtime/outputs.rs`, `backends/web/recovery.rs`, `dom.rs`; needs explicit render-admission dependencies, including retained older views. |
| F06 | Action queue/full active-run limit/owner retirement → dispatch or delivery refusal | Partial | `runtime/execution.rs`, `runtime/lifetime.rs`; await/freshness modeled, full admission/retirement semantics not established. Do not treat every `ACTION_LIMIT` as covered. |
| F07 | Loop/keyed-resource/cursor/cache/stream/output/observer/reference bound → refused continuation/delivery | Coarse | Individually represented by P08/P16/P20–22/P31/U10. These do not justify coverage of other failures in F01–F06. |
| F08 | Field/instance/session revision → stale receipt/result/host callback dropped | Partial | Freshness/key dependencies modeled; every adapter-specific revision/receipt rejection not exhaustively matched to graph edges. `reference_registry`, resources, host event delivery. |
| F09 | Competing cache/observer/output/document/reference users → shared ceiling → another operation | Partial | Explicit places exist for actor cache, observer/output/reference budgets and page document ledger; other shared pools and transient activation F19 remain outside these summaries. |
| F10 | Browser storage quota/access failure caused by other keys/pages → old preference retained/error | Missing | `services.rs`; only own declared write/read bounds and same-location relay modeled. Ambient browser storage capacity is not a graph place. |
| F11 | Auth-required arrival or request queue → renewal/retirement → other actors' calls, retries and storage cleanup | Missing | External session/queue coupling is unmodeled. P32 covers only session-end/read-registration paths, not external retirement triggers (limit 40). |
| F12 | Session end/external navigation/page unload → retire actors → suppress later effects or delete preferences | Partial | Later-sink suppression and synthetic logout lineage remain excluded by limit 42. Explicit session-end/read-registration influence on preference deletion is now P32; other retirement triggers remain F11/F17. |
| F13 | Clock/timeout/staleness/scheduler/user timing → request/delivery order or availability | Excluded | Timers/resources/navigation/concurrency; request parameters and named callbacks can be tracked without modeling elapsed-time influence. |
| F14 | Published URL → request/navigation Referer → external observer | Assumed | Standalone meta and emitted fetches use no-referrer. Mounted images/fonts, location.assign and modified/middle-click links rely on host policy. PN real-history/path routes can enter Referer. Standalone/static artifact test exists; mounted targets untested. |
| F15 | Author-selected font/layout → lazy provider-neutral font fetch | Missing | PN embed/shared_document/embed_static all emit through `web::embed` without unconditional font preload; none is contract-checked. Add preload or font-request summary before enabling contracts for them. |
| F16 | Transport failure/serialization/response limit → errors/status or refused outgoing request | Partial | Error ports modeled; wire statement calls can be refused because of one argument field with no whole-request/continuation control dependency (N1, limit 25). Resource requests are already coarse P17. Session and cross-request effects remain missing. |
| F17 | Resource/actor dispose → abort/iterator cleanup/late receipt → retained external mutation | Partial | Explicit cancel modeled; complete residual-effect and late-receipt lineage is not part of selectable v1 cleanup ports. PN runtime has separate lifetime/authority checks. |
| F18 | Arbitrary browser/adapter state shared between two operations | Unassessed | No completeness claim from the known shared-place list. Audit global maps, counters, queues, listeners, storage and browser state when adding adapters. |
| F19 | A page effect consumes transient user activation → another activated operation succeeds/fails | Missing | Browser state shared by the page; no graph place tracks consumption/availability (limit 1, V2-N1(d)). Tracking clipboard/print arguments does not cover this coupling. |

## 6. Trust boundaries, denials and integration gaps

| ID | Path family | Status | What prevents or limits a claim |
| --- | --- | --- | --- |
| H01 | Provider request → internal effects/state → later result of same/other provider | Excluded | Only same-actor/same-capability request-to-arrival plus enumerated in-page relays. No inferred server database lineage, provider side-effect summary or cross-page provenance. |
| H02 | Bundled/injected provider → endowments/transport/credentials | Assumed | PN confinement/independent approval and trusted-host contracts are distinct from flow checking. No PN contract-admission entry point yet. |
| H03 | Build-time module/file/asset read → compiled artifact/install | Excluded | Compiler IO and loader boundary rather than actor execution. Literal constants are not automatically sensitive source nodes. |
| H04 | Browser media/viewport/reduced motion/visibility → layout/host measurements | Partial | Named callback can be a source; explicit program-directed scroll/focus influences visibility reports (U20); lazy images count as requested whenever shown (K08, analysis §9.7). Ambient CSS/geometry, cross-root layout and retained-scroll restoration remain excluded. |
| H05 | User/browser/OS observes display, copies, prints, translates, retypes or uses assistance | Excluded | Rendering is intentionally not a sink; shortcut cancellation of browser commands is also outside the model. v1 is not a no-disclosure model for the rendered document. |
| H06 | Trusted host reads/mutates document, mount environment or disposes app | Assumed | Host assertion and deployment premise, not enforced actor isolation against hostile host JS. |
| H07 | Author arbitrary script/raw browser API/arbitrary CSS URL/import → external effect | Denied | Closed admitted syntax/adapters/CSS block these shapes; generated/trusted code and browser defaults still require the other rows. This is not a general JavaScript sandbox claim for static mode. |
| H08 | Unauthorized actor use/read or unapproved provider destination → access | Denied | Actor/capability/provider admission independent of flow rules. Authorization does not establish lineage or restrict all permitted data combinations. |
| H09 | Provider-neutral compilation, worker, compile commands → flow evidence | Missing | Contract checking only on standalone `check` APIs/CLI; most compilation paths have no supplied contract. Standalone checked-IR emission via library API is distinct from CLI wiring. |
| H10 | Lowering encounters an unexplained value → `Unknown`/`Lost` → relevant rule | Partial | Explicit fallback can yield `unsupported`. A forgotten edge need not touch either place and can still yield `passed`. |
| H11 | Graph/slice/propagation/witness inconsistency or budget → contract result | Covered | `kernel::closed`, `certifies_within`, witness replay and budget checks fail incomplete; none detects a runtime edge omitted from the input graph. |
| H12 | Beyond the paired transfer profile, future file/media/map/chart/streaming adapter → browser/native effects | Unassessed | Use the same inventory process when implemented. An exhaustive Rust adapter match demands a classification, not a correct behavioral summary. |

## 7. Every current built-in adapter

This index reconciles all 25 names in [providers/host.rs](../src/providers/host.rs)
with the rows above. It is an index of declared adapters, not a complete list of
browser effects. In particular `NoOutwardEffect` in the vocabulary does not imply
no transitive effect: history fallback and session polling are counterexamples.

| Adapter(s) | Principal rows |
| --- | --- |
| `document_editor`, `editor_command`, `editor_state` | S03/S12, P28–30, U17, F04/F05 |
| `document_reader` | K08, U17, P27, F05 |
| `document_parse`, `document_export` | S06/S08, P12/P30, F02–04 |
| `clipboard_write` | K06, P12, U03–07 |
| `print_page` | K10, F05, H05 |
| `focus`, `scroll_to` | U11/U12/U15/U20, P31, F05, H04 |
| `shortcut`, `visibility` | S03/S11, U06/U07, H04 |
| `session_info`, `session_end` | S09, K16, P32, F11/F12 |
| `relative_clock`, `timer_once`, `timer_countdown` | S03/S11, F13, H04 |
| `navigation_guard` | P27, U06, F12/F13 |
| `external_open` | K03, P27, F12/F14 |
| `preference_read`, `preference_write` | S09, K07, P25/P32, F10/F11 |
| `history_watch`, `history_push`, `history_replace` | S09, K04/K05, P26/P27, F14 |
| `canvas_points` | S03, K12, U07/U15, H04/H05 |

## 8. Boundary inventory reconciliation

All B01–B33 families have a home below. The old boundary inventory contains
historical label-era descriptions; its supersession notes apply. Matching every
ID establishes documentary correspondence only, not semantic completeness.

| Boundary family | Rows |
| --- | --- |
| B01 package/bootstrap; B02 mounting/static execution | S14, K09/K15, H02/H03/H06/H09 |
| B03 broker; B04 transport; B05 provider adapter | S06–08, K01/K14, P12, F11/F14/F16/F17, H01/H02 |
| B06 shared state; B07 invalidation/cache | S10, K02, P17–24, F08/F09/F13 |
| B08 preferences | S09, K07, P25/P32, F10/F11 |
| B09 session; B10 identity/logout | S09/S14/S16, K16, P32, F11/F12 |
| B11 DOM; B12 native controls | S01–05/S15, U01–06/U10–12/U16/U19, P31, F05, H05/H07 |
| B13 CSS; B14 assets | K08/K09/K14, U13–15/U18/U20, F14/F15, H04 |
| B15 focus; B16 scroll; B17 dialogs/popovers | U06/U11/U12/U15/U20, P31, F05/F08, H04 |
| B18 drag | S04, U08/U09/U12/U15, F04/F08 |
| B19 canvas; B20 shortcut/visibility | S03/S11, U07, H04/H05 |
| B21 editor; B22 reader; B23 document services/retention | S03/S12, K08, P28–30, U17, F03–05 |
| B24 clipboard/print and paired transfers | K06/K10/K11, F05/F19, H05. [Transfer overlay](t5-t7-transfer.md) covers step payload, occurrence, metadata, content and save sinks in the closed profile. Ambient activation and observable browser timing remain host premises. |
| B25 navigation; B26 navigation initialization/guards | K03–05, P26/P27, F12–14 |
| B27 timers; B28 media/environment | S11, F13, H04 |
| B29 runtime clocks/IDs/entropy | S12, P29, F08/F13, H01/H02/H04; other counters/entropy remain F18 |
| B30 diagnostics/recovery; B31 bootstrap/session UI | K17, U16, F05/F11, H06 |
| B32 page lifecycle; B33 retirement | S16, K16, P31/P32, F06/F08/F11/F12/F17, H06 |

## 9. Evidence index and remaining work

Existing source evidence:

| File | Coverage to inspect there; no execution claimed here |
| --- | --- |
| [flow_contract_analysis.rs](../tests/flow_contract_analysis.rs) | Expression/action/resource/relay/editor/interaction cases; narrow and broad rule consistency; known limits pinned as well as violations. |
| [flow_contract_coverage.rs](../tests/flow_contract_coverage.rs) | `every_kind_of_input_site_is_followed`, `each_expression_form_carries_what_it_reads`; legacy option text, labels, drag suppression, focus mount, shortcut activation, observer queue, popup dismissal, fallback navigation, editor attachment count, stream limits, document ledger, emit ceiling, resource reissue and optional-element find. |
| [flow_contract_apps.rs](../tests/flow_contract_apps.rs) | CRM and report-editor selected source/sink pairs, rule locality and cost shapes. Not an exhaustive pairwise runtime oracle. |
| [kernel.rs](../src/flow_contract/kernel.rs), [analysis.rs](../src/flow_contract/analysis.rs) | Graph solution/slice/witness checks and hand-built unknown/incomplete cases. Graph properties do not establish compiler/runtime correspondence. |
| [analysis record §9.6](flow-contract-analysis.md#96-coverage-reviews-of-2026-11-14) | Earlier reviewers' probes, changes, test attribution and owner points. These reported runs were not repeated for this inventory. |

Second-round test-source index (all in
[flow_contract_coverage.rs](../tests/flow_contract_coverage.rs), except where noted):

| Updated rows | Existing test names |
| --- | --- |
| P13/P20 | `a_resource_command_can_run_a_ready_handler_that_stops_the_run` |
| P31 | `a_keyed_reference_read_can_spend_the_reference_budget` |
| U05/U11 | `a_label_for_an_unmounted_element_activates_its_own_control`, `an_alias_on_a_component_instance_decides_what_a_reference_names`, `a_host_view_inside_a_label_decides_and_reports_what_the_label_activates` |
| U07 | `an_enabled_shortcut_decides_document_links_and_host_view_reports` |
| U12 | `program_directed_focus_decides_where_key_presses_go`, `what_decides_validation_decides_where_focus_goes` |
| U19/U20 | `a_captured_pointer_decides_which_element_a_release_reaches`, `program_directed_scrolling_decides_what_a_visibility_view_reports` |
| K01/K02 | `review_data_crosses_only_the_declared_store_and_send` and `preview_evidence_round_trip` in [document_review.rs](../tests/document_review.rs) |
| K08 | `a_lazy_image_is_requested_whenever_it_is_shown` (owner decision of 2026-11-15) and `preview_identity_and_visibility_reach_the_asset_request_sink` in [document_review.rs](../tests/document_review.rs) |
| P30/F04 | `the_document_ledger_decides_whether_typed_text_is_stored`; no isolated case for the direct ledger-to-editor-snapshot rejection edge |
| P32 | `retiring_the_page_decides_what_it_leaves_in_preference_storage` |
| F14 | `standalone_and_static_pages_send_no_referrer` in [compiler.rs](../tests/compiler.rs); mounted targets not tested |

The [second-round record](flow-contract-analysis.md#second-round) reports
switch-off checks, their exceptions and unresolved owner points. It explicitly
says the second-round fixes themselves have not had another review. This update
does not independently reproduce those checks or grant acceptance.

The coverage fixes were not browser-executed in those reviews. Some edges are
deliberately broad enough to mask whether another edge is missing. Keep a
counter-case and, where practical, an edge-specific case that cannot be satisfied
through a different coarse place. The attachment/retention overlap documented
in §9.6 is an example. No coverage percentage is justified by counting these rows
or tests.

Prioritized closure work (proposed; no implementation or scope approval implied):

1. **CSS availability (U13/U14):** feed checked style dependencies and selector
   membership into interactions, links and adapter availability; explicitly
   decide how much of U15 is excluded. Test constant-payload handlers as well as
   handlers that read event data.
2. **Failure and commit admission (F01–06, U16):** enumerate each runtime refusal
   at evaluation, typing, dispatch, commit and output delivery. Add continuation
   and retained-value dependencies, or report unsupported for affected rules.
   Changing the limit-25 owner decision requires an explicit scope decision;
   this inventory does not make it.
3. **Session and global state (F08–12/F18/F19):** map every page/actor shared queue,
   counter, map, activation state and browser storage location to readers,
   writers and failures.
   Resolve the exclusion of session renewal/retirement separately from ordinary
   elapsed-time channels. Existing document, observer, output, reference, pointer
   and scroll summaries are models to reuse, not evidence that no other shared
   state exists.
4. **Provider/mount coverage (H01/H02/H09, F14/F15):** wire contracts into PN and
   target-specific admission, close font-loading/referrer premises, and specify
   optional provider state/effect summaries. Do not silently assume that checking
   standalone source covers a different embedding environment.
5. **Selectable scope (S04/S05/S10/S13, K10–13):** decide whether to add gesture,
   state, print/document, provider-effect or browser-service endpoints. Retain
   explicit exclusions where that is the intended product contract; document
   them as channels outside the guarantee, not impossible flows.
6. **Correspondence evidence:** for each modeled family, compare controlled
   synthetic source variations with externally observed requests, storage,
   navigation and delivery/withholding in the emitted app. Add failure and
   cross-actor cases, and record target/profile. Tests remain test evidence.

Maintenance rule: a new adapter, native element/default action, selector feature,
resource mechanism, shared runtime allocation or rejection code needs an
inventory disposition. Record source, observable destination, scope, graph
place/edge, rejection/retention behavior, evidence and owner of any exclusion.
An unassessed row stays unassessed until that trace is done. `checked` continues
to mean the supplied rules were checked against the constructed graph; it does
not certify this inventory complete.

## Dynamic-anchor paths (reader phase, C1)

Added: actor reference identity/mount → range/key target; accepted document revision
and decoration range/key membership → popover availability, descendants and loss;
shared Layers → modal/stack eligibility; popup descendant eligibility and host
keyboard targets → F6 consumed keys, Focus and Selection. `anchorlost` carries only
its constant reason and the semantic control dependency. Conditional/alias cycles
and per-actor popover bounds are preflight rejection paths under limits 25/26.
Geometry-only clipping/movement/occlusion remain limits 11/37. Multiple hosts share
actor-level conservative target places; the pre-existing document ledger still
merges whole request dependencies. Editor-only retained-selection paths remain
Phase 2. See the contract/evidence ledger.

Editor selection anchors use the retained committed model selection and same-actor
editor reference. F6 enters controls without discarding that selection; Shift+F6
restores it after editor focus returns. Async input updates suspend positioning,
reset/replacement retires the opening, and IME transient DOM is not interpreted as
model data. This internal bridge is negotiated by UIX-07.editor.anchors (IR 50/51);
it exposes no rectangles, DOM nodes or native Selection to source code.

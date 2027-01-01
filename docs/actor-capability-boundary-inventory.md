# Actor/capability boundary inventory

**Transfer update to B24.** The [paired runtime](t5-t7-transfer.md) owns
opaque references, invocation state, upload steps and local operation budgets
per actor. The host owns native activation, File retention, Fetch, streams
and temporary download URLs. Operator approval and runtime pins are required
before installation. Ordinary compiler output remains unchanged. See the
[transition tables](t1-transfer-lifecycle.md) for lifecycle rules.

For current IFC-FLOW analysis coverage, see the
[information-flow path inventory](flow-path-inventory.md). Its B01–B33 crosswalk
distinguishes modeled dependencies, missing paths and environmental assumptions
from the ownership targets and historical mechanisms recorded here.

## Current flow-analysis overlay — commit `89e81ef`

Updated by code inspection on 2026-11-14. The historical ownership inventory below
keeps its original baseline. This overlay records both rounds of subsequent
IFC-FLOW coverage fixes, not new runtime behavior or completed boundary targets.
No tests were run for this documentation update, and commit status does not
establish acceptance. The second-round fixes have no further independent review
recorded in the [analysis record](flow-contract-analysis.md#second-round).

| Boundary families | Current flow coverage and remaining gap |
| --- | --- |
| B07 resources; B33 references/lifetimes | Resource commands that synchronously run ready handlers now carry freshness into continuation. Keyed/component-owned reference reads carry actor reference-budget failures. Other evaluation, admission and retirement failures remain incomplete (P13/P20/P31, F01–08). |
| B11/B12 native events; B15 focus | Reference aliases, label fallback and host content inside labels are followed. Validation and program-directed focus reach later keyboard/input delivery; pointer capture from delivered pointerdown reaches later pointer events. Drag capture/restoration and CSS-driven focus changes remain gaps (U05/U11/U12/U19). |
| B14 images; B16 scroll; B20 visibility/shortcuts | Program-directed scrolling reaches visibility reports. Since the owner decision of 2026-11-15 a lazy image counts as requested whenever it is shown, as an eager one does, so scrolling does not reach image requests ([analysis §9.7](flow-contract-analysis.md#97-owner-decision-of-2026-11-15-an-asset-request-is-its-possibility), limit 46). Shortcut state reaches reader links and all host-view reports. Implicit geometry, scroll-key restoration and browser-command effects remain excluded or incomplete (U07/U20). |
| B21/B23 editor/document retention | The ledger now controls bound document-text admission and editor snapshot-rejection payloads. Local action termination and drag refusal remain incomplete; the direct ledger-to-editor edge has no isolating regression case (P30/F04). |
| B08 preferences; B09/B10 session; B32 retirement | Session-end and preference-read requests reach preference storage because retirement deletes registered keys. Error-driven external retirement, renewal, queue coupling and later-sink suppression remain unmodeled (P32/F11/F12). |
| B01/B02 loading/mount; B13/B14 styles/assets; B25 navigation | PN embed/shared_document/embed_static all retain lazy-font and contract-admission gaps. Mounted element and navigation referrers depend on host policy. CSS availability and render-failure control remain missing (K09, U13/U14/U16, F14/F15, H09). |
| B24 activation | Transient user activation is shared browser state with no analysis place; capability argument checking does not cover consumption by another effect (F19). |

IDs refer to the [path inventory](flow-path-inventory.md), which now has 116
known path families and a B01–B33 crosswalk. Covered and coarse rows describe
explicit graph edges, not exhaustive correspondence with browser execution.

## Historical ownership inventory and revision notes

> **Note, 2026-11-13 (IFC-FLOW4, LAB-043).** The revision note below says the
> public/private label system "remains implemented in the compiler until
> IFC-FLOW4". IFC-FLOW4 has since removed it. Where this document says a
> mechanism is label-based in current code ("label-based today"), or names
> `flow_enforcement`, clearance or a classification as existing, it describes
> code that no longer exists. The
> label removal record gives the outcome for
> each row of the dispositions. This note changes nothing else in the document
> and makes no new claim; the targets remain unproved.

Status: source-audited design inventory, 2026-11-03. Runtime source baseline:
commit 3b1a5b7; companion AM/CB documents add no runtime changes.
This completes the inventory deliverable for the
[boundary spec](actor-capability-boundary-spec.md), not implementation acceptance
or a proof of exhaustive effect coverage. The
implementation plan assigns every row
to a delivery step. All new port names and system roles below are proposed.

Revision note, 2026-11-10 (IFC-FLOW1): revised to agree with the flow contract
specification ([flow-contract-v1.md](flow-contract-v1.md)). Classification, audience and flow
policy are removed from the definitions of authority, AM, CB and port
contracts, so the required-ownership column no longer asks for them. The
public/private label system has since been removed from the compiler.
The revision changes no code, makes no new claim, and the targets remain
unproved. The per-statement record is
flow-contract-amcb-revision.md. "Strict
profile" names the proposed AM/CB profile, not the `flow_enforcement` strict
mode. "Classify" in the catalog sense (assigning an effect to a row) is not a
data classification.

The provider-neutral plan supplies concrete
work for B01–05, B09–10, B29/B33 and provider-facing relays. Runtime injection,
bundled factory loading and cleanup must be catalogued under these entries;
neither delivery mode creates a new authority exception. Other native/browser
entries remain subject to the full boundary plan.

PN01 maintains a [Rust catalog](../src/boundary/catalog.rs) and
[closed built-in adapter registry](../src/providers/host.rs) for this inventory.
Catalog coverage tests are structural evidence, not admission of the proposed
ports or proof of complete concrete-effect coverage. See the
PN implementation ledger.

PN02–03 now implement the provider contract/operation model and independent
supplier/operator admission contribution for B01–05/B09/B29/B33. Inspection emits
owned port identities, conservative argument/status influences and explicit
operator disclosures in JSON/SVG (the `disclosures` map is label-conditional
today; disposition at IFC-FLOW4: removed (dispositions N10; the owner
alternative of keeping it renamed is §9.3), see
flow-contract-dispositions.md).
Factories/endowments are not loaded by this
checker; concrete runtime custody remains PN04–06. This does not complete native
or system-role admission for BC03, nor expose the strict AM/CB profile.

PN04 implements internal concrete B01–05/B09–10/B29/B33 custody in
`src/runtime/provider.rs`, `src/runtime/provider_transport.rs` and
`src/backends/web/embed.rs`. Pure host plan/session validation remains under
`src/providers/neutral`. Its internal runtime contract
records complete-registry admission, session retirement and private receipt
custody. Focused browser evidence includes independent loopback HTTP. PN04
integration and both review/fix rounds passed; PN05–06 also have internal acceptance below. Native/system entries retain their
separate BC gates.

PN07 separates the neutral [shared-document handoff](../src/backends/web/embed.rs),
adding shared-document admission to the generic embed target (B02/B24) and
retaining print denial regardless of packaging. Generic binding/receipt/lifetime
authority is unchanged. Synthetic artifact and independent CDP request checks
are test evidence; local validation and both reviews are complete.

PN08's reviewed experimental developer path adds explicit compilation/material acquisition
for the same B01/B02 boundary, portable host installation, and independent
network/navigation/storage/lifecycle observations for provider conformance.
Its limit ledger and
conformance contract distinguish tested bounds
and observations from trusted-host premises. No new effect family is introduced;
native/CSS/resource/system-role closure and the strict profile retain their
separate BC gates. Stage acceptance belongs to the PN implementation ledger.

PN05 extends B01/B02 with explicit source acquisition, independent digest
matching, deterministic bundled factories and fresh per-invocation confined
compartments. Source delivery records phase ownership,
host trust, licenses, and CPU/preemption limits. Four-mode and denied-effect browser
tests passed, together with reentrant transport denial; final stage checks and
both consecutive independent review/fix rounds are closed.

PN06 implements B03–05 stream delivery and B33 retirement: the internal
broker acknowledges an item only after resource-state commit, queues ready
handlers separately, bounds cumulative stream data and checks a distinct terminal
receipt constraint. `pn_stream1` adds bounded incremental host transport with
actual EOF receipt sealing and four-mode delivery-before-EOF observations.
B06–10 now have independently approved shared-field/application-preference/
invalidation endpoint records and graph edges, actor-local cache ownership and
five-second already-complete late-receipt custody. See
relay contracts. PN06's focused gates and both
consecutive review/fix rounds are complete internally; see the PN implementation
ledger. Native/system strict-profile completeness remains separate.

## Reading the inventory

An entry describes a semantic boundary, not one JavaScript API. Shared browser
APIs can implement several entries. Conversely, one adapter can exercise several
entries. Egress includes presentation and request occurrence; ingress includes
native observations, errors and control signals. Schemas and flow checks (the
Public/Private label rules implemented today, or a flow contract) do not by
themselves establish ownership or destination authority. Authority is actor
grants plus approved bindings. The optional flow contract
([flow-contract-v1.md](flow-contract-v1.md)) is a third, independent check: it
cannot grant or withhold authority, AM and CB establish no flow property, and
an empty contract leaves every row's AM/CB requirement exactly as it is.

Ownership abbreviations: A = requesting application actor generation;
L = package loader; S = session manager; H = host status surface;
C = surface/navigation coordinator. L/S/H/C are proposed bounded system actors,
not current runtime actor instances. Every transfer between one of these roles
and A needs grants at both ends; assigning a system owner after the fact is not
admission. Component, keyed-view, request and reference lifetimes attenuate A.

Common lifecycle contract for all rows: install or open only after checking the
grant, binding and root trigger; deliver only after validating the port schema
and current owner/generation. Errors use closed ports, not raw
exceptions. Retirement forbids new actor delivery/issuance, cancels owned work and
allows only specified residual cleanup. It cannot undo an issued remote mutation,
an already displayed value, a copied clipboard value or an issued browser load.
Each row states additional triggers, cleanup and gaps. BC numbers refer to the
plan; no row is implicitly exempt from those common rules.

## Package, transport and state boundaries

| ID / source anchor | Current path and checks | Required ownership, ports and lifecycle / remaining work |
|---|---|---|
| B01 — [html::emit_at](../src/backends/web/html.rs), [css emission](../src/backends/web/css.rs), [bootstrap::startActor](../src/backends/web/bootstrap.rs) | HTML loads app CSS, SES and app JS; emitted font preloads enumerate admitted assets. Startup installs checked initial actor configuration. Chrome is trusted host markup. | L package.read/install and A initialization receive. Exact approved manifest, origin, request metadata and deployment identity precede load, including automatic loads before JS. Constants are program structure; supplied/restored data needs an ingress contract. Disable unapproved chrome resources. Failure goes to B31, cleanup B33. BC04. |
| B02 — [embed::emit_shared_document](../src/backends/web/embed.rs), [static execution](../src/backends/web/static_execution.rs) | Shared-document mount injects host session/transport/adapter bindings, imports assets relative to module, and retires on mount abort. Checked AOT is trusted generated code, not an arbitrary-JS sandbox. | L mount/configuration ports; S session ports; A provider operations. Pin injected implementations and mount identity, constrain surrounding document and root ownership, release owned links/listeners on abort. Define host admission before calling mount; no authority inherited from an arbitrary embedding page. BC04/05/11. |
| B03 — [broker::operation/request](../src/runtime/broker.rs), [providers::admit](../src/providers/mod.rs) | Uses intersect actor declarations and policy; typed input/output; Host, Json, Ndjson, and Wire are the closed transport variants. Bounded response decoding and cancellation. | A request/result/item/error/status ports, immutable binding and per-operation phase. Validate response before actor delivery; bounded raw transport staging is not actor ingress. Request metadata and failure occurrence are effects. Share one model across all transports without erasing their differences. BC05. |
| B04 — [broker::request](../src/runtime/broker.rs), [wire admission](../src/providers/wire.rs) | Wire constructs checked path/query/body and uses fetch with omitted credentials and redirect:error. Json/Ndjson use fixed provider routes. | A transport request authority covers method, full destination, body, headers, credential/referrer behavior and redirect prohibition. Ndjson each item/status is a delivery, bounded and generation checked; reader cancellation is residual cleanup. Local fixture routes remain external to actor state. BC05. |
| B05 — [provider runtime](../src/runtime/provider.rs), [provider admission](../src/providers/neutral/admission.rs) | Release/approval binding and pinned provider adapter dispatch. UUIDs supply request identities. | A request/result ports through a pinned adapter implementation; S supplies only permitted session metadata. Server authorization remains an environmental obligation. Extra adapter IO is forbidden even if the expected request is logged. Queue, replay, receipt, failure category and cancellation are explicit phases; entropy is B29. BC05. |
| B06 — [authority::apiFor](../src/runtime/authority.rs) | Shared read intersects declared and approved reads, checks fixed store/field. Shared writes use declared/approved capabilities. | A shared.read/result and shared.write ports identify canonical locations. A write may cause a distinct, granted recipient notification/read. Initialization of a shared store must identify its approved origin. AM/CB add no flow restriction on shared values or control dependencies; the current restrictions are label-based today (disposition at IFC-FLOW4: label check removed, the store is followed as an in-page relay by flow contract analysis; see flow-contract-dispositions.md). BC06. |
| B07 — [invalidation::mutationAccepted](../src/runtime/invalidation.rs), [queries](../src/runtime/queries.rs), [scheduler](../src/runtime/scheduler.rs) | Accepted mutations invalidate matching query families across live actors; dirty scheduling refreshes queries. Cache uses staleness time and generation/liveness checks. | A mutation receipt -> explicit shared invalidation relay -> each recipient A refresh trigger. Query cache result is an ingress with original source/operation provenance, not a fresh ambient read. Reject ungranted notification edges; initial strict profile uses actor-local caches, no cross-actor transport coalescing. Record timeout/staleness observations via B29. BC06. |
| B08 — [services::browserRequest](../src/backends/web/services.rs) | preference_read/write use typed bounded sessionStorage values; namespace, version, session/storage scope and application/actor scope determine keys. | A read/result/write/error ports bind exact canonical keys. Application scope is a cross-actor shared channel, not actor-private storage. Enumerate writers/readers and relay edges; session retirement erases registered entries through S cleanup. Denied access/quota/malformed value is closed error ingress. BC06. |
| B09 — [provider session](../src/runtime/provider.rs), [embed mount](../src/backends/web/embed.rs) | Host session snapshot subscription and retirement on session change. | S fixed session snapshot/subscription ports and exact host binding. Project identity/status to individually granted A recipients; never expose raw credentials. Late/invalid snapshots fail closed; retirement is terminal. BC05. |
| B10 — [services](../src/backends/web/services.rs) | session_info/end services, synthetic sessionStorage status in fixtures, and global retirement. | A session.info/end; S status events; H status presentation/control. Fixture mode remains explicitly synthetic. Screen removal at session end, status visibility and resulting actor retirement are modeled cross-role events. BC05/10. |

### B09/B10 detail: session snapshots and retirement

Provider-neutral bundles read host session snapshots and retire all mounted
actors on session change. Standalone synthetic fixture sessions read local
sessionStorage status without issuing external authentication or renewal calls.

BC05 will reject redirect-based renewal in the initial strict profile before
invoking any returned redirect, aggregating dirty state or approving unload.
External sign-in is an explicitly unsupported renewal path, not a navigation
exception. Renewal completion becomes S completion.status plus a one-shot
session-UI cleanup port. Its implementation/allowed effects are approved when
the renewal attempt opens, not adopted from a returned function value. It may
release only that attempt's registered login surface and receive a closed status;
it cannot navigate, open a request or read actor state. Late/invalid results may
trigger this already-open bounded cleanup after retirement, never fresh authority.
Existing profiles retain the current callback protocol. B30 below specifies the
replacement for native confirmation; BC10 removes the strict renewal dirty-state
aggregation that exists solely to support the rejected redirect path.

## Native surfaces, resources and interaction

| ID / source anchor | Current path and checks | Required ownership, ports and lifecycle / remaining work |
|---|---|---|
| B11 — [dom](../src/backends/web/dom.rs), [patch](../src/backends/web/patch.rs), [lowering](../src/backends/web/lowering.rs) | Checked templates (including closed local SVG presentation elements `ellipse`, `tspan`, `defs`, `linearGradient`, `radialGradient`, `stop`, `clipPath`, `marker` with static structural/scope checks and actor-scoped `localId` rewriting for static `url(#id)` refs), typed bindings, fail-closed runtime validation (`VALUE_REJECTED`) of dynamic SVG presentation attributes (`d`, `points`, `viewBox`, strict local `paint()` with dynamic `url(...)` forbidden, bounded `transform`/`stroke-dasharray`, closed enums, and numeric ranges), owned DOM/keyed instances and event payload extraction; raw browser events stay in host. | A surface.present/control and input/key/pointer/selection ports and exact surface scope. Installation precedes native editing, autofill or default action; absence of a handler is not absence of browser IO. Implicit browser edits and subsequent canonical reconciliation are part of the surface contract. Retiring a surface removes native delivery. No external URLs, scripts, SMIL, `<use>`, or `<filter>`/`<fe*>` primitives are admitted. BC07. |
| B12 — [native_runtime](../src/backends/web/native_runtime.rs), [native admission](../src/backends/web/native.rs) | Closed native elements/attributes, native selection/range/date plans, validation and ARIA relationships; submit is intercepted. | A native validity/value/focus ingress and accessibility presentation egress. Include constraint-validation focus, default control state and browser-assisted input as declared ports. Model native occurrence/control inputs; never grant general DOM reads. Browser/OS assistance is a declared surface environment premise. BC07. |
| B13 — [styles](../src/backends/web/styles.rs), [style selectors](../src/backends/web/styles/selectors.rs), [CSS emission](../src/backends/web/css.rs) | Closed CSS grammar (including local-only SVG presentation properties, `radial-gradient(...)`, and bounded signed `@parameter` offset/translation properties with zero URL grammar), positive author anchors, reserved host markers, availability/focus flow restrictions (label-based today; disposition at IFC-FLOW4: strict-only gates removed, see flow-contract-dispositions.md); CSS remains app-wide. | A presentation and environment observation requirements derive from selectors, media conditions, layout and generated resource use. Shared style definitions are pure, effects are owned. Existing admission does not establish isolation of all geometry/occlusion; cross-root influence must be constrained or explicitly joined into recipient control dependencies. No CSS-originated arbitrary URLs/imports or uncatalogued effects in the strict profile. BC08. |
| B14 — [assets::installImage/activateImages](../src/backends/web/assets.rs), [asset admission](../src/assets/mod.rs) | Asset IDs resolve admitted descriptors; image source assignment/decode callbacks use node/revision liveness; image request sinks already include selection/lazy controls (sinks of the label-based flow analysis today; disposition at IFC-FLOW4: see flow-contract-dispositions.md). | A resource.use/request and load/decode/error ports. Exact asset identity plus metadata; actor selection, responsive/lazy occurrence and cancellation remain observable even if cache serves bytes. Font preload is L/B01; font selection/presentation remains A/B13. Browser redirects must be denied by deployment/resource contract, not assumed intercepted by JS. BC08. |
| B15 — [focus runtime](../src/backends/web/focus_runtime.rs), [focus effects](../src/backends/web/focus_effects.rs), [focus restoration](../src/backends/web/focus_restoration.rs) | Same-actor registered references, queued focus and restoration, modality constraints; native focus suppression avoids unintended actor handlers. | A focus.request/state/event; C focus arbitration/restore, limited to admitted targets and the closed coordination metadata its ports declare. Native validation, patch restoration and degradation recovery also need originating authority. Suppressing callbacks does not erase the browser focus effect. BC07/10. |
| B16 — [scroll services](../src/backends/web/interaction_services.rs), [view services](../src/backends/web/view_services.rs) | Owned reference/scroll-root checks, geometric validation, reduced-motion preference, scrollTo/end/timeout; keyed retained scroll state and popover placement. | A scroll.request/position/completion and viewport/preference observations; C permitted placement/arbitration. Reading ancestor geometry does not grant reading ancestor app data or scrolling those ancestors. Dispose listeners/observers and stop only the owned motion; specify restoration effects separately. BC07/10. |
| B17 — [dialogs](../src/backends/web/dialogs.rs), [view services](../src/backends/web/view_services.rs) | Global modal stack, showModal/close, popovers, dismissal and focus coordination. Open visibility participates in current flow checks (label-based today; disposition at IFC-FLOW4: strict-only gates removed, see flow-contract-dispositions.md). | A modal present/dismiss/input, C top-layer coordination. Global modality affects other actors' event availability; use explicit coordination edges with their control dependencies recorded conservatively, not a free system effect. Exact registered targets only; nested ownership and teardown transitions required. BC10. |
| B18 — [drag engine](../src/backends/web/drag/mod.rs), input/geometry/scroll/presentation/delivery modules in that directory | Owned drag sessions and revisions, hit testing, scroll invalidation, pointer capture, keyboard placement, preview/marker, animations, announcements and focus restore. | A drag input/presentation/drop plus geometry/scroll ports. C owns only registered overlay placement and cross-root coordination. A-to-A drop needs both grants; internal component drop remains same actor. Frame flush/revision, release/cancel and reduced-motion preference are explicit; remove preview/capture/announcement on cleanup. BC07/08/10. |
| B19 — [host adapters](../src/backends/web/host_adapters.rs), [services](../src/backends/web/services.rs) | canvas_points, canvas_board, force_graph, and tile_map draw owned canvases and emit checked pointer/keyboard events; resize observation drives redraw. canvas_board is a zero-network bounded spatial whiteboard emitting typed node/edge/viewport actions (`BoardScene -> BoardEvent`). tile_map is a bounded C1 view adapter whose slippy-tile image URLs are constructed exclusively from policy-owned `tile_origin` (`'self'` or canonical HTTPS/loopback origin) and `tile_path_template` (`/{z}/{x}/{y}...` with strictly clamped integer tile coordinates, never actor text) under tight CSP `img-src` scoping and `no-referrer`. | A canvas.present/selection/size ports. No arbitrary canvas plugin or actor-controlled tile URL is implied (`canvas_points`, `canvas_board`, and `force_graph` perform zero network IO; `tile_map` issues image loads only to its policy-admitted `tile_origin` + `tile_path_template`, scoped by `img-src`). Resize is environment ingress; typed nodes/points/markers/arcs and their text labels remain application data with their own origins, not environment ingress, and `<host>` inputs remain selectable `capability_argument` flow-contract sinks. Dispose handlers/observer/cache/animation on view replacement. BC07. |
| B20 — [services](../src/backends/web/services.rs) | shortcut listens at document level with scope/modal/editor checks; visibility uses owned IntersectionObserver. | A shortcut/key and visibility ports; C dispatches only admitted scope facts. Document listener does not authorize observing another actor's typed content. Visibility may depend on external geometry and must carry declared control dependencies. Unsubscribe on owner retirement. BC07/10. |

## Documents, navigation and host operations

### B12/B33 detail: document-wide reference discovery

[referenceWebPrepare](../src/backends/web/references.rs) currently scans every
foreign DOM ID with document.querySelectorAll, charging a global 50,000-ID / 1 MiB
budget and checking collisions. Other actors' conditional IDs and host IDs can
therefore affect candidate success, REFERENCE_LIMIT or REFERENCE_ID_COLLISION.
This is a concrete foreign-state observation/control dependency, not just a
same-actor handle check or a geometry issue.

BC04/07 replace that scan in strict mode with preapproved disjoint namespaces for
each mount/system role/actor and actor-local reference validation. The embedding
host must reserve those namespaces as an installation premise. Lower author IDs
and ID-reference/selector uses consistently to scoped identities; reject an
unrewritable use rather than scanning foreign DOM. Local budgets cannot depend on
foreign ID counts. Dynamic host collision is a violated embedding premise,
handled by C through a fixed host-integrity failure contract if detected, not by
allowing A to inspect arbitrary host IDs. BC10 classifies that status/retirement
path; it must not export collision strings or raw foreign IDs to A.

### B14/B18 detail: cloned preview and animation resources

[safeDragClone](../src/backends/web/drag/presentation.rs) clones descendant images
with src intact and copies computed styles, including font styles. Preview and
reparent animation install those clones outside the actor container. Shadow DOM
and inert prevent neither resource use nor all resource requests. This path
bypasses installImage/activateImages and is explicitly part of BC08 as well as
BC07/10: each cloned resource use/request remains owned by the initiating A,
with its exact approved resource identity, request-occurrence dependencies and
view/animation lifetime. Overlay/C authority grants placement only; it never
substitutes for A's image/font grant. Strict lowering must rebuild resource-bearing
clone fields from approved descriptors, or omit the preview/fail the requested
feature when it cannot account for them. Computed styles must pass the same
resource-effect classification. Cancellation/retirement removes owned clones;
issued loads remain trace events. Cache hits do not erase resource authorization.

| ID / source anchor | Current path and checks | Required ownership, ports and lifecycle / remaining work |
|---|---|---|
| B21 — [editor DOM](../src/backends/web/document_editor_dom.rs), [editor runtime](../src/backends/web/document_editor_runtime.rs), [controller](../src/backends/web/document_editor_controller.rs) | Owned contenteditable, native input/selection/IME, plain clipboard paste, task controls, editor commands/snapshots/revisions and acknowledgement. Rich clipboard HTML and unsupported drop are rejected. | A editor.present/input/selection/command/state ports; paste is clipboard-event ingress even though navigator.clipboard.read is absent. Global selection listener must observe only the owned editor. Revision, composition buffering, snapshot/digest async completion and retained document lifetime remain checked. No export/reparse on each keystroke required. BC09. |
| B22 — [reader](../src/backends/web/document_reader.rs), [document links](../src/backends/web/document_links.rs), [document runtime](../src/backends/web/documents.rs) | Structured reader, typed media/link/reference events and admitted link targets; current reader input Public (label-based today; disposition at IFC-FLOW4: operation `accepts` label removed, see flow-contract-dispositions.md). | A document.present, media and link activation ports compose B11/B14/B25. A document value is not authorization to fetch its links, images or references. Native modified activation must obey the same navigation rule. Dispose listeners/async media callbacks with view. BC09. |
| B23 — [document services](../src/backends/web/documents.rs), [content retention](../src/runtime/documents.rs), [document wire](../src/runtime/document_wire.rs) | document_parse/export use bounded codecs; actor-local document brands/stores and wire conversion enforce ownership/shape. | Pure conversion itself is local computation; crossing a host-owned document store uses A content.read/create/release ports with exact owner/session and bounded handles. Distinguish retained handle from network authority. Wire export inherits the caller's destination grant. Cleanup releases only owned roots; no needless serialization/reparse for ownership. BC06/09. |
| B24 — [activation](../src/backends/web/activation.rs), [host adapter validation](../src/backends/web/host_adapters.rs), [embed](../src/backends/web/embed.rs) | clipboard_write and print_page require Public operation input (label-based today, a strict-only gate; disposition at IFC-FLOW4: gate removed, `clipboard_write` becomes a selectable flow contract host effect and `print_page` is recorded outside the contract, see flow-contract-dispositions.md) and trusted synchronous activation. Shared-document packaging rejects print_page because it does not own the complete document. | A clipboard.write/result/error; actual selected text is the sink. Print is presentation of all printed surfaces, not its empty argument. Initial strict profile rejects print_page in every target until a bounded snapshot with all contributing actors' grants exists. Clipboard denial/completion is validated ingress; issued write cannot be rolled back. BC09. |
| B25 — [navigation runtime::historyRequest](../src/backends/web/navigation_runtime.rs), [native links](../src/backends/web/dom.rs), [services::browserRequest](../src/backends/web/services.rs) | Typed history_watch/push/replace; route fallback may replace history; external_open validates HTTPS host constraints and guards. Native links have plain/modified/auxiliary behavior. | A route.observe/write and navigation.request; C owns route arbitration. Full URL, query/fragment, new context, referrer/credentials/opener and redirects are separate constraints. Initial strict profile allows only owned same-document navigation and rejects external_open and navigable links that can create/load another document; see plan for the deliberately restricted link lowering. Native form submission remains blocked. BC10. |
| B26 — [navigation initialization](../src/backends/web/navigation_runtime.rs), [services guards](../src/backends/web/services.rs) | Reads history.state/location, creates UUID, unconditionally replaceState; popstate can bounce with history.go. Guards use global registration, beforeunload and asynchronous allowNavigation. | C history.initialize/observe/write and guard.request/reply, exact app-owned document/mount route namespace. Each A guard input and decision requires a port. One actor's dirty state controlling another actor's navigation is a cross-actor control dependency, recorded as an edge. Root authority must predate first history read/write, including programs with no navigation operation. BC04/10. |
| B27 — [timer_once](../src/backends/web/timers.rs), [countdown](../src/backends/web/countdown.rs), [relative clock](../src/backends/web/services.rs) | Owned timeout/countdown state, visibility/admission retry and Date.now relative-clock intervals. | A timer.subscribe/tick/complete/status and clock.observe ports. Counts, ordering and expiry are modeled, not just numeric payload. Pause/degrade/retry and token bounds survive cancellation; no post-retirement delivery. BC07. |
| B28 — [scroll preference](../src/backends/web/interaction_services.rs), [drag presentation](../src/backends/web/drag/presentation.rs), [styles](../src/backends/web/styles.rs) | matchMedia, viewport/rect/size/scroll reads, computed styles for owned previews, CSS media queries and native platform preferences. | A environment.observe tied to a surface, field and permitted precision; C bounded coordination observations. Include values affecting request or event occurrence even if no explicit payload reaches actor code. No general computed-style/DOM inspection API. BC07/08/10. |
| B29 — [provider runtime](../src/runtime/provider.rs), [outcomes](../src/runtime/outcomes.rs), [queries](../src/runtime/queries.rs), [navigation](../src/backends/web/navigation_runtime.rs), [lifetime](../src/runtime/lifetime.rs) | crypto.randomUUID for protocol/outcome/history identifiers; performance.now/Date.now and timers for deadline, cache, dedup and retries; deterministic digest computations over supplied data. | A or the owning system role gets narrow entropy/clock/deadline ports where used. Protocol IDs, cache decisions and outcome tokens are observations, not pure constants. Scheduler microtasks are internal unless they produce a boundary event. Deterministic hashes are pure; entropy is not. Inherit operation bounds; no ambient actor randomness API introduced. BC02/05/06/07. |

## Recovery, teardown and non-boundary paths

### B21/B24 detail: native clipboard and browser-owner commands

The editor admits native deleteByCut as edit ingress and implements paste
ingress; it does not implement its own native copy/cut clipboard payload handler.
Browser default copying/cutting of an already presented selection, and manual
browser-menu printing/saving, are trusted browser-owner actions after the
presentation handoff, outside the app execution trace under spec section 2.
Their contents are not confined by any rule on the programmatic clipboard
operation (its Public-only input rule is label-based today; disposition at
IFC-FLOW4: flow-contract-dispositions.md).
Cut's deletion, paste and subsequent value/selection changes
delivered to A remain granted native ingress. BC09 explicitly tests this split.
Any future app copy/cut handler, synthesized payload or app-controlled print/export
must instead receive its own egress grant; it cannot borrow this environment
exclusion or the display grant. In particular, app-installed native links and
resource loads remain in scope even when triggered by a user.

| ID / source anchor | Current path and checks | Required ownership, ports and lifecycle / remaining work |
|---|---|---|
| B30 — [host](../src/backends/web/host.rs), [recovery](../src/backends/web/recovery.rs), [dom](../src/backends/web/dom.rs) | Host status, actor degradation notices/retry, shadow UI, geometry updates and actor reload preserving other actors. | A failure/status port -> H bounded code presentation; H retry input -> A restart control with new generation. C notice placement/focus. Failure presence is an observation that needs its own port; closed codes still can carry control information. No raw actor errors or inherited network privilege. BC10. |
| B31 — [bootstrap](../src/backends/web/bootstrap.rs), [services](../src/backends/web/services.rs) | Startup rejection reports code or exception message; status notices affect host presentation. | L/S -> H closed status and lifecycle ports. Existing message fallback must not be presumed sanitized: replace it with admitted code projection in strict mode, keep developer diagnostics outside app-data export. Approval must specify the status surface and the permitted trigger. BC04/10. |
| B32 — [dom page lifecycle](../src/backends/web/dom.rs), [embed disposal](../src/backends/web/embed.rs), [provider runtime](../src/runtime/provider.rs) | pageshow persisted can reload document; pagehide/abort retires actors, cancels controllers, removes listeners and clears state. | C page.resume/retire control and L bounded document reload; then new initialization trace. Session removal uses S. A disposal is an explicit incoming lifecycle signal. No fresh IO after retirement except individually authorized residual cleanup; reload is not a silent local step. BC04/10/11. |
| B33 — [runtime lifetime](../src/runtime/lifetime.rs), [resources](../src/runtime/resources.rs), [references](../src/runtime/reference_registry.rs), [document store](../src/runtime/documents.rs) | Actor/execution/view/reference generations, cancellation and retained-root release. | Internal cleanup needs no arbitrary IO grant; browser abort/remove/restore is charged to the originating B-row's attenuated cleanup port. Shared accepted mutation receipt processing must not resurrect a retired actor. Preserve monotonic revocation and distinguish remote unknown outcome from rollback. BC02/05/06/11. |
| B34 — [authority](../src/runtime/authority.rs), [outputs](../src/runtime/outputs.rs), [observations](../src/backends/web/observations.rs), [values](../src/runtime/values.rs), [formatting](../src/backends/web/formatting.rs) | Local state/derive/pure functions, component output queues, accepted-view capture observations and deterministic formatting. | Internal if operands, recipient and retained state remain in the same actor. Accepted-view observations capture checked expressions, not arbitrary DOM reads. Their later boundary effects still require ports. Do not turn every pure function/component into a capability or principal. BC02/06. |

### B30 detail: recovery confirmation

[reloadDirty/recovery](../src/backends/web/recovery.rs) currently reads an actor's
pending/edit/guard state and calls window.confirm before discarding dirty state.
Together with the all-actor check in sessionRenew, this crosses four boundaries:
dirty-state projection, prompt presentation, Boolean user-response
ingress and global browser-modal blocking. A fixed prompt string does not remove
the dependency of prompt occurrence on actor state.

Initial strict mode will not invoke native confirm. BC10 replaces recovery's
prompt with an H-owned, actor-scoped confirmation surface: A dirty/status port ->
H approved fixed prompt code on its status surface -> H typed user reply ->
A restart decision.
C supplies only registered placement/focus coordination; the surface must not
block unrelated actors. Missing dirty/status or reply grants reject
admission. Refusal is a
normal typed outcome. Retirement removes the surface and makes pending replies
inert; approving restart creates a new generation. Any global dirty-state
aggregation retained for other admitted operations must name every A sender,
recipient and control edge. It is not covered by a generic host read privilege.

## Closed implementation coverage index

The current host dispatcher is
[host_adapters::validate](../src/backends/web/host_adapters.rs). Its 28 names map
as follows; related automatic effects remain in the other rows above.

| Admitted adapter names | Rows |
|---|---|
| document_editor, editor_command, editor_state | B21, B23 |
| document_reader, document_reader_v2 | B22 |
| document_parse, document_export | B23 |
| clipboard_write, print_page | B24 |
| focus, scroll_to | B15, B16 |
| shortcut, visibility | B20 |
| session_info, session_end | B09, B10 |
| relative_clock | B27, B29 |
| navigation_guard, external_open | B25, B26 |
| preference_read, preference_write | B08 |
| timer_once, timer_countdown | B27 |
| history_watch, history_push, history_replace | B25, B26 |
| canvas_points, force_graph, tile_map | B19 |

All five Transport variants map to B03–B05. Native templates, emitted CSS/HTML,
bootstrap and system callbacks bypass this dispatcher and are explicitly covered
by B01–B02, B06–B18 and B25–B33. Reviewing just the adapter list is insufficient.

No current admitted general API grants arbitrary fetch, raw DOM/HTML/script,
WebSocket/EventSource, worker/service-worker registration, telemetry, clipboard
read, file picker/upload/download, arbitrary media playback, iframe, arbitrary
map tile provider or arbitrary chart plugin (the bounded `tile_map` B19 view
adapter permits only policy-owned `tile_origin` + `tile_path_template` slippy
tile images under tight `img-src` scoping, with zero actor text in tile URLs).
This is not a ban on future language features:
each needs a new bounded entry and profile version before admission. Native editor
paste and static asset images/fonts are already present and must not be confused
with those absent services. Deployment-installed workers/extensions, resource
redirects, browser auto-requests and surrounding host scripts remain explicit
environment constraints, not evidence of their absence in every deployment.

## Outside the actor execution trace, but part of the trust contract

- Compiler/module/asset acquisition, formatter, bundle writer and developer
  commands do local filesystem IO before the execution handoff. They are not
  application actor actions. Artifact integrity and trusted expected policy bind
  their output to the trace; an attacker-controlled compiler is outside current
  AM/CB premises. See [artifacts writer](../src/artifacts/writer.rs).
- [server](../src/server.rs), local fixtures and external backends are separate
  server principals. Their filesystem, credential and upstream IO require their
  own contracts. An interface proof cannot establish server-side authorization or
  prevent a malicious capability implementation from making extra requests.
  The binding assumption must identify the approved implementation and its
  allowed continuation behavior; integration tests challenge that assumption.
- Browser document delivery, asset redirects, cache, automatic referrer/cookie
  metadata, CSP reporting configuration and embedding chrome must be described
  by the deployment contract. CSP is defense in depth, not actor enforcement.
  Unapproved service workers or injected network/reporting mechanisms invalidate
  strict admission; they are not silently excluded from application effects.
- User/OS/browser actions independent of the app are environment actions. Their
  delivery into the app is nevertheless an admitted ingress; an app-caused
  navigation or resource request is never excluded on that basis.

## Audit method and maintenance

The audit followed emission roots in runtime/mod.rs and web/javascript.rs,
html.rs, static_execution.rs and platform.rs; actor API/broker/host dispatch;
native lowering/DOM/patch; session, recovery, resource and lifecycle code. It
cross-checked source for fetch/navigation/storage/clipboard/print/resource URL,
event/observer, focus/scroll, clock/entropy and page lifecycle calls. Search is
corroboration, not an effect-completeness argument. CSS and native default effects
need semantic review even when they contain no API call.

The inventory is complete as a design classification of those current emission
paths: every entry has an owner proposal, ports, lifecycle rule and implementation
step. It does **not** certify that source review found every concrete effect.
BC01 must turn this index into a maintained manifest with deterministic coverage
checks; BC11 must observe concrete Chromium effects independently. Future source
changes invalidate this baseline until their new paths are classified. Two
independent reviews and actual checks are recorded in the plan's delivery ledger.

## Reusable document interaction extension

B22 gains the opt-in `document_reader_v2` contract: actor-owned document/range input,
controlled decorations, owned-viewport scrolling, and typed selection/activation/
readiness/refusal events. Host lifecycle admission precedes delivery and revision
checks precede DOM mutation. Outline extraction reads the owning actor's immutable
snapshot, not the DOM. Numeric style bindings add a conservative shared-layout
control dependency; no ambient browser value or arbitrary CSS string enters source.
See the implementation inventory and limitations.

B12 also includes opt-in input/textarea rejection notifications, using the existing
FormValidationEvent shape. The rejected buffer remains in the owned native control;
the notification carries only a closed issue code, under normal interaction admission.
Reader-v2 selection events conservatively consume shared editor/native-input and
modeled focus/selection effects across actors. These additions are C1 lowering and
runtime test evidence; they do not expand any checked-kernel proof claim.

## Dynamic anchors: reader phase

B22 gains a runtime-internal semantic target bridge under UIX-02.refs.anchors
(IR 50/51). An actor-owned reference plus ordinary range/key selects an accepted
host target. Only lifecycle occurrence (`anchorlost` with a constant reason) enters
Wodget; rectangles, DOM nodes, scalar/UTF-16 indexes and native Selection stay in the
host. Placement/focus/ARIA writes are renderer effects with generation/lifetime
checks. Host document inputs still require the declared reader capability.
Graph lowering covers semantic availability and keyboard/focus effects; geometry
and rejection exclusions remain explicit. This is C1 evidence; no whole-compiler
proof or expanded formal receipt follows. See anchored-popovers.md.

Editor selection anchors use the retained committed model selection and same-actor
editor reference. F6 enters controls without discarding that selection; Shift+F6
restores it after editor focus returns. Async input updates suspend positioning,
reset/replacement retires the opening, and IME transient DOM is not interpreted as
model data. This internal bridge is negotiated by UIX-07.editor.anchors (IR 50/51);
it exposes no rectangles, DOM nodes or native Selection to source code.

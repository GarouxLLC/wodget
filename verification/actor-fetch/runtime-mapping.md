# Confined actor fetch model: boundary inventory

Status: RH-05F local proof, integration, reviews and correspondence complete.
This inventory is C1 evidence, not a completeness proof or production acceptance.
The governing scope is experimental-alpha-release-spec.md section 4.6.

## Selected execution and real dispatch

The eligible execution candidate is provider-neutral `embed`, with SES actor
compartments and only `confined_adapter` bindings. Both runtime source injection
and bundled source delivery use the same compartment constructor. Static,
trusted-host and mixed binding configurations must be reported ineligible, not
silently assigned this theorem. Unknown profiles or unmatched paths are incomplete.

| Production path | Candidate model mapping / disposition |
| --- | --- |
| `backends/web/embed.rs::emit` target checks | Only Neutral/Host transport is emitted; legacy `session_info`/`session_end` bindings reject. Eligibility additionally checks the closed browser-host operations. |
| `runtime/provider.rs::pnAdmit` | Pins approval, provider source, export and installed plan identities; captures `environment.transport.fetch` or a private alias of `globalThis.fetch`. Neither reference is endowed to actors or adapters. |
| `runtime/provider.rs::CONFINED_INSTANCE` | Each provider invocation gets a fresh SES compartment with empty ambient endowments; the host passes only the selected invocation facets. Source interpretation and SES confinement are F-A1/F-A2. |
| `runtime/provider.rs::operation` and `request` | Check actor's declared uses and policy uses, actor object identity, live context, operation kind and selected resolution; codec validates arguments before factory invocation. These map to capability-call admission. |
| `runtime/provider.rs::facets.transport` | Fresh invocation-scoped transport facet selected by the admitted export and pinned plan. No raw fetch reference is exposed. |
| `runtime/provider_transport.rs::perform` | Reserves the one-shot attempt before inspecting provider objects; checks lifetime before and after request conversion. The linearization point is `Reflect.apply(transportFetch, undefined, [r.url,r.options])`. This is the sole candidate actor-attributable native-fetch dispatch site. |
| `runtime/provider_transport.rs::request` | Closed path/query/header/body fields; origin/method and credential mode come from the plan; size bounds and GET body rule checked; redirect/cache/referrer policy fixed by host. Conversion to the model's normalized request remains unproved. |
| `runtime/provider_transport.rs::read`, `seal`, `verify` | Continuations validate live state and bounded response data; stream reads do not invoke fetch again. Receipt custody cannot issue a fetch. |
| `runtime/provider.rs::finish`, `cleanup`, `pnDispose` | Retire before cancellation listeners/disposers; retained facets reject. Cancellation after dispatch does not erase the historical dispatch. Late receipts can invalidate a resource but cannot fetch. |
| `runtime/provider.rs::pnActivateSession` | Reads and subscribes to the host snapshot; changes retire the entire mount. Its installed interface has no renewal/logout method. F-A4 must require these synchronous host callbacks and their cleanup to perform no actor-triggered fetch outside the broker. |
| `runtime/provider.rs::pnNavigationIO` and host navigation callbacks | Separate navigation effects are outside the fetch theorem, but a host callback implementing them by native fetch would be actor-attributable. Such behavior violates the selected host contract; it cannot be called autonomous background activity. |
| `runtime/broker.rs` native wire/fixture fetch | Replaced by `runtime::emit_provider()` in the selected emitter, not reachable through the selected broker. Emitter inspection and bundle tests must check this. |
| `backends/web/services.rs` standalone services | Standalone targets only; embedded services and target binding checks exclude standalone host services. This must be asserted against emitted bundle bytes/AST, not only source file names. |
| `backends/web/javascript.rs` actor `probe` fields | `typeof fetch`/`typeof WebSocket` inspection is an authority probe, not invocation. SES actors have no such ambient endowments. Static lexical masking in this file and `static_execution.rs` is outside the claim. |
| Runtime-injected or bundled provider material | Arbitrary selected source is bound by its manifest/source digest and evaluated in fresh confined compartments. Its indirect calls are covered only conditionally by SES/endowment and broker premises. String-searching compiler files cannot prove this provider code confined. |

The closed `fetch-mediation.profile.json` report is now emitted from this boundary.
It records selected delivery/trust and execution mode, approval/provider identities,
compiled source fingerprints, bundle hashes and explicit assumptions. It excludes
static, trusted and mixed modes and detects changed candidate source pins. The
strict reader rejects unknown schemas/tags and inconsistent eligibility. Its
`applicable_conditional` status is a candidate classification, not review acceptance.
The production source inventory completeness test also checks newly added files.
The source-pin generator (`harnesses/release-hardening fetch-inventory`) updates candidate pins in place (with an explicit review-before-adopting notice) or emits them into a fresh directory when `fetch-inventory ROOT OUTPUT` is supplied.

This inventory and its scoped adversarial correspondence suite have been reviewed.
It does not assert that a text search proves absence of indirect calls. The
eligibility producer, JavaScript interpretation, host callback behavior and
mapping completeness remain reviewed/tested premises F-A1..F-A6.

## Model structure and production connection

`fetch-boundary-checked::effect_plan` defines an independent grant-membership
policy and a total executable validator. Candidate indices are untrusted lookup
hints: the validator compares the complete actor/capability/binding/export/plan/
operation-kind identity in both independently supplied sets. Unknown and ambient
effects have explicit rejecting variants. The validator has no caller
preconditions; exhaustion is a distinct non-success result. Ordinary provider
admission now calls it unconditionally through `providers/neutral/fetch_effects.rs`
before creating `Approved`; inspection includes `capabilities.fetch-plan.json`.
The bridge, profile detector and final supported-target identity gate are not
proved merely by linking the crate.

The executable reference authority machine distinguishes ordinary data from actor APIs,
invocation transport handles, native fetch, browser globals and evaluators.
Aliases and closures retain reachable handles rather than granting authority by
identifier spelling. A stale retained handle may still exist, but every dispatch
must recheck its instance, generation, invocation, grant and live-state association.
The executable reference machine is not presented as browser runtime code.

A finite-trace theorem now quantifies over calls, reentry, continuations/retries,
delivery, cancel, generation replacement and disposal. Dispatch records preserve
the pre-dispatch state, so later retirement cannot retroactively turn a valid
dispatch into an unauthorized one. The runtime's one-shot facet is stricter than
a general multiple-invocation retry trace; there is no promise of one request per
high-level action. Slots hold reachable authority explicitly: aliasing/closure
capture copies only the physical caller's existing slots. No input frame can
mint a native/global/evaluator handle. Enter creates only its actor API; an
authorized call creates only the invocation's transport handle. The report retains
all created values, and `execute` proves each confined to its owner. `execute`
also proves the independent trace predicate; `finite_trace_mediation` extracts
the earlier authorized call for any dispatch. Its historical predicates exclude
earlier cancellation, terminal return, disposal, generation replacement and a
previous dispatch by the same invocation. State invariants relate executable
flags to these independently defined event histories. `finite_trace_transfer`
requires each successful return/delivery to match the authorized, historically
live invocation and the actual frame's data-only payload. These transfers are
not omitted from authority confinement merely because they create no stored slot.
No untrusted caller supplies initial machine state.

Physical caller context is supplied by the abstract scheduler, not by authored
request arguments. Its connection to JS closures/object identity is F-A3. Rust
normalized requests are inert, so request inspection is atomic in the model.
Reentrant JS activity during inspection must map before the dispatch step; the
actual broker's post-inspection live check is essential. Stream deliveries keep
the invocation live but pass the same data-only boundary as terminal returns.

The final audited gates verify 56 obligations on Windows/Linux, reject thirteen
negative controls each, and build the ordinary compiler plus sixteen paired graph
cases from matching snapshots (327 source identities). Twelve native model tests
on each target include 512 combinations in an independently computed dispatch truth
table. Five production conversion/inventory and 45 provider/scope tests pass.
Forty fetch Chromium runs, including the four-mode trusted-provider scope control,
and eight graph browser regression runs passed. The graph formal regression gate
also passed on both targets. Both clean-context review/fix rounds are complete.
See [reviews.md](reviews.md); fresh per-run validation reports are produced by
`harnesses/release-hardening formal --target actor-fetch` in hosted CI (the
legacy `fetch-formal` alias remains supported).

The `formal --target actor-fetch` gate uses the same pinned trust audit and clean-source
ordinary compiler build as the graph gate, with a separate exact function
inventory. Thirteen negative controls cover a false postcondition, a forbidden
assumption, executable/proof configuration divergence, and ten actual checked
executable mutations (actor, approval, lifetime guard, ambient authority,
cancellation/completion/disposal/generation/issued updates, and return/delivery
data-only validation). The
production build includes both checked libraries with no selectable features.
The recording feature parity corpus remains graph evidence; it is not relabeled
as fetch-specific evidence. See [production applicability](../production-applicability.md).

## Scope after completion

RH-05F's local proof, integration, correspondence and review requirements are
complete. Source collection/conversion and JavaScript refinement remain unproved.
An execution can carry only the explicitly conditional FM-JS claim, with every
F-A1..F-A6 premise retained. These gates do not constitute publication or production
security acceptance, and no remote CI run is claimed.

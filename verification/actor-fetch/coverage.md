# RH-05F requirement-to-evidence map

Status: both independent review/fix rounds and final local gates complete;
fresh per-run validation reports are produced by `harnesses/release-hardening fetch-formal`
in hosted CI. This is a coverage map, not production acceptance or a
JavaScript refinement theorem.

| Requirement | Evidence and its scope |
| --- | --- |
| FM-01, aliases/closures/retained handles | `authority.rs::confined_has_no_ambient`, `closure_preserves_authority`; `mediation.rs::execute` and `Machine::step` preserve confinement of every created slot. `finite_trace_transfer` and `machine_trace_transfer` cover successful return/delivery payloads and their authorized live invocation. Native machine tests exercise capture/aliasing, caller ownership and retirement. |
| FM-02, grant/identity/lifetime/request checks | `effect_plan.rs::check_grant` and `dispatch.rs::admit_dispatch` prove independent set membership, current invocation/instance/generation and normalized request predicates. The private machine also checks actual stored handles and selects the stored plan. Native guard oracle covers 512 combinations. |
| FM-03, every finite trace | `execute` and incremental `O(1)` `Machine::new`/`Machine::step` establish `trace_mediated` / `trace_mediated_seq` from internally constructed initial state for arbitrary input frames (`Ghost<Seq<Observation>>` history with zero runtime replay); `finite_trace_mediation` and `machine_trace_mediation` (bridged by `machine_matches_finite_trace`) extract an earlier authorized invocation and exclude prior cancellation/completion, disposal, generation replacement and repeated dispatch. Historical predicates are independent of executable live flags. Explicit budget exhaustion latches `Incomplete` and cannot certify a partial successful trace or later dispatch. |
| Proof implementation relevance | The compiler unconditionally invokes `effect_plan::check_plan`. Private `CheckedEffects` construction follows its accepted result. Direct conversion tests mutate requested identities and separately supplied policy ports; the interner tests distinguish tuple/domain boundaries. Both checked crates compile into ordinary release builds from the verified snapshot. Authority/dispatch/trace execution remains a reference model. |
| Authorized query/mutation/stream and retry | Chromium `confined_fetch_query_mutation_and_stream_match_model_in_both_deliveries`: four runs, including a fresh repeated query invocation and native loopback fetch, in both source-delivery modes. Reference traces require the new invocation rather than reusing a one-shot facet. |
| Wrong actor/capability/binding/export/plan/kind | Native `real_slots_and_calls_cannot_be_rebound_to_foreign_authority` challenges real stored calls/slots and an independently approved other actor. The closed-plan tests and production conversion/admission tests reject unapproved and undeclared uses. Browser malformed requests containing a forged actor are rejected. This latter case is a request-schema test; it is not claimed to forge a physical actor closure. |
| Wrong installed binding/implementation/source/plan/approval | Chromium `confined_fetch_mount_rejects_wrong_binding_plan_and_approval_before_startup`: seven runtime and four bundled installation mutations reject before actor/factory activity, followed by a valid native-fetch control. |
| Cancellation/disposal before and after native dispatch | Chromium `confined_fetch_retirement_before_and_after_dispatch_matches_model`: twelve runs across abort signal, explicit disposal, session generation replacement, before/after dispatch and both delivery modes. Native/CDP/server observations retain the earlier dispatch after retirement, and show none before dispatch. Cancellation callbacks and disposers attempt retained-facet reuse. |
| Generation replacement | The same browser test records the host generation-change stimulus and actual mount retirement; reference replay models generation change followed by disposal. Native `replacement_requires_a_new_api_and_invocation` additionally checks a continuing abstract instance's new-generation API and rejection of its old handles. The current JS mount retires completely, a stricter behavior. |
| Cross-instance reuse/forged invocation | Chromium `confined_fetch_instances_cannot_share_facets_or_reuse_invocation_strings`: two real mounts, fresh adapter lexical state, a foreign invocation string passed through ordinary typed data, one mount's retirement, and successful continued use of the other. Actual callable transfer is rejected separately at the return codec; no test endowment exposes another compartment's handles. Native machine tests explicitly challenge ownership with genuine stored slots and foreign instance/caller identities. |
| Reentry and one-shot use | Chromium Proxy request inspection reenters the actual facet; neither attempt dispatches. Native retry/reentry tests reject repeated issue on the old facet while admitting a fresh invocation. |
| Direct/global/aliased/evaluator fetch authority | Sixteen Chromium denial runs include direct fetch, a global alias, constructor/evaluator escape, callable return, malformed GET body, forged actor, Proxy reentry, and retained disposer use in both delivery modes. Independent CDP observations and the loopback server check absence of native requests. |
| Trusted-provider scope exclusion | The mandatory extra four-mode `pn_conformance_observes_trusted_ambient_violations_and_confined_denial` control observes ambient requests from trusted providers and requires their emitted profile to be ineligible. Both confined modes deny these attempts. No unconditional fetch-impossibility claim is made for trusted code. |
| Legacy session exclusion | `tests/actor_fetch_mediation.rs` checks session-info/session-end, synthetic provider configuration and both language profiles. These pass ordinary typing but reject provider-neutral embed emission with `PN_TARGET`; no eligible bundle is produced. |
| Closed profile / identity / changed inputs | Production profile tests check bundled/runtime, confined/trusted/mixed and static modes; strict parsing rejects unknown versions/tags and malformed reports. Source inventory completeness/currentness and changed pin tests fail closed. Original bundle entry hashes are checked before browser observation instrumentation. |
| Actual browser evidence | Forty runs in `release-hardening fetch-browser`: exact case discovery and pass/run counts; original/instrumented module hashes; per-mount and invocation trace identities; independent native request/CDP/server observations; browser product/revision/V8/protocol plus launcher hash; source/test fingerprints checked unchanged across the run. Browser binaries/shared libraries and the host remain trusted. |
| Independent negative proof controls | False postcondition, project assumption, executable/proof configuration divergence, and ten actual executable mutations: actor identity, independent approval, live guard, ambient rejection, cancellation/completion/disposal/generation/issued state updates, and return/delivery data-only validation. All must fail as specified. |

The browser normalizer is intentionally closed to this corpus's GET transport,
literal `records` path, empty query/header/credential maps and omitted body. It
checks observed request values rather than manufacturing a compliant request.
Other request shapes are tested against native model and production plan tests;
they are not claimed covered by this particular browser replay. Physical mount
IDs partition independent machine executions; invocation IDs cannot occur in two
partitions. The reference model's integer identities are a C1 normalization of
the observed strings, not a proof about JavaScript heaps or URL encoding.

Instrumentation appends observations only. It does not expose broker/actor/facet
references to application code, replace authorization checks, alter callback
order, or substitute for a native request. The host's native wrapper calls the
real Fetch API; CDP and the loopback server provide separate observations. A
cancelled connection may be cut off before bytes reach a server; the after-dispatch
fixtures deliberately wait for the real response before retirement to distinguish
that transport fact from the historical dispatch event.

## Final acceptance work

Run both consecutive clean-context independent reviews, fix findings between
rounds, and rerun final Windows/Linux formal/build/graph-regression gates plus
focused native and Chromium gates on the final source. Publish their exact
identities and review dispositions, then commit the stage. F-A1..F-A6 remain
unproved premises even after those gates pass.

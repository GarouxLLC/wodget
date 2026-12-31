# D3 fixture-backed split-screen prototype

Run `cargo run --locked --example document-review` from the repository root.
Open the printed loopback URL. Stop the example with Ctrl+C.
This uses Web/SES with `web-uix-1` and synthetic data only.
There is no sign-in, upload, service-backed save or approval.

## Walkthrough

1. Preview PDF on R2. Compare HERON on page 1 (18 nesting sites) with
   REED on page 2 (8 east, 10 west). Use the native viewer controls.
2. Try saving with a blank field. Complete both fields and save. The
   viewer should stay on the same page. Changes persist in this mount only.
3. Make another edit and choose R1. Cancel, then confirm the switch.
   The previously saved R2 entry stays available. Preview R1 and compare
   its distinct count of 16 sites.
4. Enter notes, narrow the window and close the preview. Reopen it and
   choose the blank-viewer fallback. The draft stays editable. Opening a
   separate tab and downloading each require a separate user action.
5. R0 simulates a published revision with no embedded rendition. Preview
   immediately presents the alternate options without requesting a frame.

## What runs

[The Wodget actor](../examples/document-review/app.wodget) owns the scoped
layout, selection, dirty check, discard warning, editable review, validation,
snapshot keyed by parent and revision, and fallback. A revision change
closes the old view. The next preview requires an explicit request.
The single synthetic parent is also the document identifier. Saving checks
the selected revision locally. Actual concurrency checks, fresh authorization
and durable records belong to D1.

The [policy](../examples/document-review/policy.json) grants only typed
visibility views. The closed registry has no PDF adapter. The
[fixture shell](../examples/document-review/fixture.rs) imports
[a companion module](../examples/document-review/fixture.mjs) for this one
program. It watches the mounted opaque slots for two fixed preview sites
and a separate set of native links. Only Rust chooses the loopback origins,
builds the three revision routes, generates the [two-page PDFs](../examples/document-review/pdf.rs)
and supplies the lookup table. No user bytes or URLs enter the shell.
The app's fixture envelope adds one exact frame origin. Only preview
responses permit this parent to frame them. The Web/SES runtime and
production policy vocabulary are unchanged.

The typed event reports intersection with the viewport. It says nothing
about delivery, rendering, or reading progress. The separate fixture script
has ordinary page privileges. Its use of DOM markers and a mutation
observer is specific to this local experiment and supplies no production
authority, broker acknowledgement, or isolation evidence.

## R1 findings

* A real adapter needs a separately admitted view with a typed identity
  input and a way to report a committed request or local refusal.
  Visibility cannot communicate those events. Keep navigation, download
  and embedding grants independent.
* Expose commit and disposal consistently across targets, including
  generation and owner checks. The companion sees connected DOM nodes
  after a mutation. It cannot enforce reservation, rollback, revocation
  or replay ordering. Test these against the real broker and adapter.
* Scope frame policy to the approved bundle in every emitted envelope and
  server header. The two loopback HTTP origins exercise browser separation
  only. D2 must still provide authenticated HTTPS delivery, range handling
  and containment for approved content.
* Actor focus fallback can target the preview control on close. Native
  keyboard traversal, viewer exit, assistive technology and focus on host
  disposal still need qualification. A parent cannot rely on Escape events
  from inside a cross-origin viewer.

## Test evidence and remaining work

Run `cargo test --locked --test document_review -- --include-ignored --nocapture`
with a local Chromium browser. Set `BROWSER_BIN` if needed.
The [Rust driver](../tests/document_review.rs) records the browser identity,
DOM, network log and a screenshot per journey under
`test-output/document-review-*/`. Inspect `graph.png` in each directory.
The driver checks HTTP 200 responses and child-frame navigations for
each preview. These checks and DOM assertions alone cannot establish PDF
rendering. On Windows, if the browser process stays pending after the
shutdown deadline, the harness warns and preserves the profile and
`cleanup-error.txt` next to the evidence. This does not skip assertions.
The request sequence assumes the tiny fixture's single full response.
Do not apply that assumption to range delivery.

The journey checks a single frame across edits, local validation and save,
a revision switch with both warning choices, close and focus return,
fallback, restoration of saved notes, and reflow at 360 CSS pixels.
The navigation run sends a native click and End before editing and saving.
The driver pairs each preview request with its successful HTTP response
and matching child-frame navigation. It also checks that no window opens
automatically. Focus checks cover the preview toggle, discard warning
and alternate options.

On Windows, headless Chrome 159.0.8154.113 showed the native viewer at
1440 × 1000 alongside the saved R2 form. Inspection of the two captures
showed HERON and 18 sites on page 1, then REED and the 8/10 split on
page 2. These observations cover a local synthetic mount only.

This starts [D3](document-reference-application.md#d3--embedded-pdf-review).
[Qualification](document-reference-application.md#d4--document-viewing-qualification)
remains open, including A12. There is no A1-confirmed attachment, authenticated
D2 service, stale-approval test, shipping adapter, SSR or WASM evidence.

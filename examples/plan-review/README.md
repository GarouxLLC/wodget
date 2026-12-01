# Plan review example

This synthetic, local-only example composes general document, collection, and UI primitives. Plans, annotations, and approval decisions are application records and actions; none are language keywords.

From the repository root:

```powershell
cargo run --locked --offline -- --root . --target-profile=web-uix-1 compile-web examples/plan-review/app.wodget examples/plan-review/policy.json dist-plan-review
cargo run --locked --offline -- serve-fixtures dist-plan-review 4402
```

Open `http://127.0.0.1:4402/`. The fixture serves two immutable synthetic document versions. Select text, choose **Comment on selection** or **Suggest deletion**, add an overall comment, compare versions, copy the feedback, and approve or request changes.

- `app.wodget` owns review state, resource loading, annotation/decision capabilities, and clipboard activation.
- `document-contracts.wodget` declares the versioned reader's structural types.
- `theme.wodget` contains presentation rules.
- `../../libraries/ui/` supplies `SplitPane`, `SelectionToolbar`, `CommentComposer`, and `DocumentOutline`. These components own no capabilities. `../message-workspace.wodget` reuses all four without a review workflow or external capabilities.

Comments retain their document version and range. In these all-text fixtures, whitespace-only selections (including a boundary between blocks) do not enable annotation actions: a semantic gap has no paintable decoration. Overall comments remain available. Moving focus to the composer does not erase the captured annotation range. A nonempty or rejected native draft blocks changing its target or version until it is submitted or discarded. Oversized input stays visible for correction, and cannot submit the previous accepted value. Explicit discard remounts the scoped composer, clearing its native buffer and local validation state. Switching versions remounts the reader; only that version's decorations are supplied. Reader updates for new comments retain the document DOM.

Annotation and decision writes use local shared-state capabilities. They are not durable server storage. The version loader is a synthetic Rust fixture route; clipboard access uses the existing admitted host capability. The displayed comparison contains aligned typed hunks compiled into the example's state, not a new diff algorithm or a response from the version loader. External persistence, sharing, recipient lookup, and hosted deployment are separate integrations.

Feedback includes each annotation's key, version, kind, range, quote, and comment. Each entry is assembled from bounded fragments into named text, so a legal 4,096-byte comment and quote remain exportable together. Export construction happens only during the explicit copy activation. If the aggregate exceeds the 400,000-byte export limit, the operation reports failure without replacing the document or discarding annotations; the reviewer can shorten or remove entries before retrying. Empty feedback cannot be copied.

The splitter is a focusable separator. Its parent can accept or refuse proposed preferred widths. Arrow keys move by 20 pixels, Home/End select the bounds, and primary-pointer dragging proposes widths in the declared range. CSS constrains the first track to the available container width, reserving 240 pixels for the second pane where space permits; narrow viewports stack the panes. Its `aria-disabled` state blocks proposals while keeping cancellation events deliverable. It uses the existing native pointer-capture behavior; cancellation and release for the active pointer end the gesture.

The synthetic policy is reproduced explicitly with:

```powershell
cargo test --locked --offline --test plan_review -- --ignored refresh_plan_review_policy
```

Do not generate production authority by copying this test policy helper. A deployment supplies its own operator-approved capabilities and flow contract.

Stored annotations with stale ranges or duplicate IDs keep their comment rows but do not break the reader. A warning counts excluded highlights. Composer reset explicitly discards refused drafts.

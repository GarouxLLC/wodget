# Reviewing transfer permissions before runtime integration

T1.2 is a deterministic design check. It returns a requirements document or
a diagnostic. No file chooser, network, credential, provider installation,
emitted app or production approval is available through this path. Ordinary
builds still reject `local::file`. This is C1 test evidence.

## Review a proposed deployment

Save the [two-operation example](t1-upload.wodget.txt) as `upload.wodget`
so the module loader recognizes the file extension. Run the first command to inspect it.
The second command requires a separate operator-maintained approval file.

```text
wodget transfer-requirements upload.wodget docs/t1-upload.policy.json docs/t1-upload.plan.json
wodget transfer-check upload.wodget docs/t1-upload.policy.json docs/t1-upload.plan.json APPROVAL.json
```

Both commands resolve source in the UIX profile. The first shows the exact
shape for review. The operator reviews the actor, purpose, every capability,
the complete supplier plan, each endpoint and all permitted flows before
authorizing that manifest in an independently controlled location. Never pipe
a generated report into an authorization step. The second command recomputes
the requirements and requires exact JSON equality, including version, digest,
all steps and all flow entries. Object key order and whitespace are immaterial.
The checker does not authenticate the operator or protect a file from edits.
Deployment must authenticate its inputs.

- [Policy 4](t1-upload.policy.json) lists the actor, purpose, exact ports and
  complete named schemas after specialization. Each port names input, output
  and kind. Selection and upload identify one required file field. Upload
  separately declares whether the adapter may disclose the original name.
  Source declarations, actor uses, grants and bindings must agree in both
  directions. No application-specific status or publication roles are required.
- [Plan 3](t1-upload.plan.json) contains a local profile set at version 1, a
  map of remote operations and, only for network plans, actor and mount
  budgets. All operations share the reviewed actor and purpose. A read or
  upload must refer to the admitted picker. Release is optional. A save can
  be granted independently. Limits describe ceilings for later enforcement.
- Each remote binding contains one ordered protocol at version 1. Compare
  [direct](t1-direct.steps.json) with [delegated](t1-delegated.steps.json)
  by replacing only `network.upload_document.protocol`. The delegated plan
  adds separate approval for prepare, storage PUT and confirmation.
  The [D1 sketch](t1-delegated-put.example.json) is a domain design example
  and cannot substitute for an executable step definition.
- The [offline fixture](t1-local.wodget.txt) uses [this policy](t1-local.policy.json).
  Wrap the [local profiles](t1-local.example.json) as the `local` member of
  a plan with `schema_version` 3 and empty `network`. Omit `network_limits`.
  Its empty `connect_src` set requires no network destinations.
- Requirements and approval use version 3 with `transfer.local.v1`. The
  `actions` map pins each action's explicit await sites to its operations.
  Awaiting actions must use `concurrency drop lifetime actor`. The checker
  permits a single upload on each execution path, counting loops and taking
  the maximum across mutually exclusive branches.
  Earlier draft approvals without these bindings must be reviewed again. The
  SHA-256 digest covers compact serialization of the typed plan in declaration
  order, with sorted map keys. The manifest includes the plan itself.
  Reports include reviewed public route constraints and schema names. They
  omit source literal values, paths on disk, private descriptors and live data.
  Each review document is limited to 1 MiB, 50,000 JSON nodes and 8,192
  entries per array. Duplicate keys and unknown fields fail closed.

## Reading flows

Review the native host as well as the authored view. The selection,
capacity, controls and announcement sinks cover implicit filename and
size display, picker delivery and the control effects of retaining and
releasing rows. A cancellation can also suppress steps inside a delegated
operation. Include those edges when reviewing PUT and confirmation.
For paired saves, pass the unmodified activation outcome to the handler.
Earlier approvals missing these edges require a new review.

The [analysis](../src/language/transfer/flow.rs) walks resolved dependencies
backwards, tracking payload and control separately through local bindings,
state assignments, action results, pending flags and view events. It stops at
a finite work limit. Cyclic state is visited once per sink, source and mode.
`upload_document.put.dispatch` names the decision to issue a step.
`upload_document.put.payload.file_content` names its body. A private flag
choosing a file can affect the latter even when the two files have equal size.
The picker supplies identity and metadata. Only an admitted upload body or
UTF-8 read introduces original file content. Read results retain that lineage
through state, ordinary calls and save. Removing any required edge rejects
the independent approval. A portable control operation has its own POST
and disclosed fields, even when the upload adapter omits names.

This is a conservative may-flow analysis. Copies and derived projections
can carry dependencies for the entire selected row. Separate
`projection:SelectedFile.name` facts distinguish explicit field access
from other projections of that row. Control paths can
include both branches. The plan's `discloses` lists exact adapter fields.
A dependency on the choice of a file does not itself send its name. Review
both lists. Unsupported analysis is a diagnostic.

## Limits of this slice

The review covers a single actor and purpose, one picker family, top-level
required file fields, a literal multiplicity option, bounded named UTF-8 text,
and explicit activation or settled calls. Additional actors, resources,
unmodeled host effects, component composition, shared stores and behavior
scopes are rejected. The closed protocols cover direct upload, delegated
prepare/PUT/confirm, and ordinary portable control requests. This review is
separate from the shipping provider and flow-contract formats. Do not infer
runtime support from proposed version numbers.

[Regression cases](../tests/transfer_admission.rs) exercise the review inputs.
T1.3 [lowers approved inputs](../src/language/transfer/admission/model.rs)
for pure resource accounting, private descriptors and dispatch decisions.
T1.4 must bind installed digests, typed delivery, CSP and runtime
versions before enabling a bundle. Real services always retain authorization.
See the [architecture](t1-file-transfer-design.md) and
[lifecycle](t1-transfer-lifecycle.md).

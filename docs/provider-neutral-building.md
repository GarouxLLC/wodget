# Experimental provider-neutral compilation

Status: implemented experimental provider-neutral support, ABI `pn2`. `pn2` is
the `pn1` member set without the label and classification members, which were
removed with the label system in IFC-FLOW4 (LAB-043), and with one member added:
each provider configuration carries the required `custody` member, whose only
accepted value is `"browser"` (see
[Versions, upgrades and migration](#versions-upgrades-and-migration)). The stage evidence below
was recorded for `pn1`. Portable four-mode/mixed-binding
journeys, conformance observations, rendered capacity, compatibility, standalone
builds and both consecutive stage reviews pass. See the
release evidence.
This is not strict-profile or production acceptance.

The executable command explicitly selects experimental provider-neutral support:

```text
wodget [--root SOURCE_ROOT] [--target-profile=web-uix-1] providers-compile --experimental SOURCE POLICY PACKAGE APPROVAL BUILD MATERIAL_ROOT OUT
```

`SOURCE` is the application entry file. `POLICY` is its language policy; `PACKAGE`
is the independently identified supplier contract/binding package; `APPROVAL` is
the separate operator policy. None is inferred from another input. `BUILD` is an
operator-selected packaging manifest. `MATERIAL_ROOT` is the explicit directory
containing bundled source/license files. `OUT` is the output directory. The
compiler writes only after admission, acquisition, source checks and emission
succeed; existing artifact-writer ownership/failure rules apply. An existing
non-bundle file is never replaced by this command.

`--root` scopes application imports/assets, not provider source. Provider paths
are relative to `MATERIAL_ROOT` and use the existing contained snapshot loader;
imports, network downloads and compilation-time provider execution are absent.
Neutral builds select an optional `application_base` in `BUILD`, not through the
standalone `--application-base` CLI flag. It defaults to `/` and uses Wodget's existing
`ApplicationBase` grammar for every neutral target. The compiler retains the
location in `application.json` and applies it to navigation. Preserve the module's
relative asset/material layout.
For self-contained previews, `BUILD` may select `"asset_delivery":"inline"`.
The default `"files"` retains relative asset delivery. Inline delivery uses only
compiler-checked bundled bytes for image and font data URLs; it preserves asset
identities, manifests, binary outputs and licenses. The host installs the emitted
module and stylesheet without rewriting them. This changes packaging, not
actors, relationships or grants.
The default source profile remains `web-legacy`; UIX applications select
`--target-profile=web-uix-1` explicitly. Neither selection is the strict AM/CB
profile, which remains unavailable.

## Build manifest, schema 2

The [machine-readable shape](../fixtures/provider-neutral/build.schema.json) is
separate from package/approval. A runtime-only example is:

```json
{"schema_version":2,"target":"embed","materials":{}}
```

A bundled selection names each selected binding exactly once:

```json
{
  "schema_version": 2,
  "target": "embed",
  "materials": {
    "local.service": {
      "source": "./factory.js",
      "licenses": {"local": "./LICENSE.txt"},
      "dependencies": []
    }
  }
}
```

The targets are `embed`, `shared_document` and `embed_static`. The operator chooses according to
the embedding environment; a source author cannot use this manifest to grant
authority. `shared_document` always applies the shared-document admission check before
material acquisition, including print denial, and emits through the neutral shared-document
handoff (`src/backends/web/embed.rs`). A shared-document host must not treat a
generic embed build as equivalent shared-document admission.

`embed_static` also applies shared-document admission, then rejects all
`confined_adapter` bindings before material IO. It emits static checked actors
and supports both runtime and bundled `trusted_host` factories without dynamic
evaluation. The required `execution.profile.json` identifies
`pn2.embed.static.v1`; the host must authenticate this profile and the complete
bundle before mounting. This is trusted code, not a JavaScript confinement
boundary. The mount environment, grants, codec, outcomes and session lifetime
are those of the other targets. See [the execution contract](contracts.md#ifc-pn-exec-neutral-static-shared-document-profile).

Only selected **bundled** binding IDs may appear in `materials`; missing, unused
or runtime binding entries reject before material IO. Mixed delivery is allowed,
with runtime factories/source supplied at mount and bundled source supplied here.
The package and independent policy determine delivery/trust; the build manifest
cannot override either. Emission checks acquired source against approved digests.
Dependency entries describe code already included in source, never extra paths or
imports. Source, license and cumulative material budgets are those in
source delivery; CLI acquisition additionally checks
the 128 MiB cumulative material budget while collecting bindings, before emission.
Metadata acquisition/parsing is bounded to 128 MiB with aggregate tree work limits.
Normal compilation does not generate or approve policy.

The pure `providers::neutral::build::Plan` parses/checks build selections and
delegates to the sealed checked-AST emitter. `files::load_build_materials` owns
explicit IO. `files::MaterialRequest` remains a compatibility alias for the pure
`material::SourceRequest` data type. Output includes the generic module, CSS,
inspection/requirements/bindings, `modules.json`, provider inventory, licenses and
admitted assets. No HTML host, credentials or runtime binding registry is invented.

`providers-check` remains inspection-only; `providers-report` remains a
non-authorizing compatibility report. Neither command becomes executable emission
implicitly. The mounted host must still authenticate
the expected environment and satisfy its session, credential, stylesheet and
runtime-loading obligations before any actor starts.

## Runnable independent host

The [portable notes example](../examples/provider-neutral/README.md) invokes this
CLI from a Rust driver, then hosts the resulting bundle against a bounded
synthetic Rust service. It demonstrates query, mutation and incremental stream
operations in all four delivery/trust combinations, anonymous/session-bound hosts,
confirmed refusal, disposal and fresh mounting. Its fixed synthetic operator
fixture is not a tool for automatically approving arbitrary applications.

## Versions, upgrades and migration

Provider-neutral documents use ABI `pn2` and codec `pn_value1`. Package,
contract, binding and provider inventory documents are `schema_version` 1;
operator approval, requirements and the build manifest are `schema_version` 2.

The `configuration` of a `pn2` package carries the required member `custody`,
whose only accepted value is `"browser"`:

```json
"configuration": {"contract_digest": "...", "schema": {"kind": "bool"}, "custody": "browser", "value": {"tag": "bool", "value": false}}
```

It is the producer's statement that the configuration value is delivered to the
provider factory in the browser, so the value must not be a secret. A missing
member or any other value is rejected at binding validation with a value error
(`Error::Value`). The member replaces the `pn1` check that a configuration was
classified Public; it reads the declared member and inspects no value, so it
cannot recognize a secret in a string. Porting a `pn1` package therefore means
setting `abi` to `pn2`, deleting every label and classification member, adding
`"custody": "browser"` to the configuration, regenerating the approval,
requirements and build manifest at `schema_version` 2, and approving them
again: no `pn1` digest carries over.
A `pn1` contract or binding, a version 1 approval or requirements document and a
version 1 build manifest are version errors, whether or not a version 1 manifest
carries the removed `flow_enforcement` member. Neutral operations use IR 39. No
flow schema is emitted: no command of this path reads a flow contract, and
`flow-contract.evidence.json` records the status `not_requested`. Exact shapes and their semantic checks
are linked from ABI and
admission; JSON shape alone is not approval.
The capacity ledger lists independent bounds and
measured rendered workloads. A large codec limit does not raise a state/view limit.

To replace an implementation, approve its new exact contract/binding/source and
plan identities, compile a fresh bundle, dispose the old mount, then install and
admit the new environment. Never mutate an installed registry or override a
bundled implementation. Credential replacement also needs a fresh mount because
the host snapshots credentials during installation; credentials remain outside
bundle/configuration identity. Session generation replacement retires old state
and authority before the next mount.

Legacy JSON/NDJSON/Wire policies keep their explicit compiler paths.
Migration is an operator decision: define semantic operation schemas, declare
effect ports and requested bounded plans, supply implementation material, and
independently approve actor, export and relay selections. HTTP headers, routes and wire
decoding belong to that provider/host contract, not new application syntax.
No report automatically converts legacy metadata into approved PN authority.
External producer adoption is tracked outside this repository.

Runtime injection and bundling are independent of trust. Trusted implementations
can physically use ambient host authority and must conform to the approved
contract. Confined implementations receive scoped facets in fresh SES compartments;
domain truth and bounded synchronous execution remain premises. Both need the
host's pinned runtime/style installation, independently authenticated approval,
reliable session notifications and server-side authorization when applicable.
This experimental feature neither selects a repository release license nor enables the strict
actor/capability profile.

The emitted SES runtime remains pinned to **2.3.0**, SHA-256
`2ac48b2cda4e2e466a49a4acc7aab0288567e0c10ce96c0970ef1cadd0cec566`.
Its [upstream license and notice inventory](../vendor/README.md) is retained.
Provider source/licenses have their own exact inventories; bundling does not
replace either the runtime notices or a provider's licensing obligations.

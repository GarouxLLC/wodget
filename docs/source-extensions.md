# Source extensions (C1)

Wodget uses **`.wodget`** as its canonical source extension. **`.ifc` remains
an accepted alternate** for existing integrations and projects.

Both suffixes use the same parser, type checker, capability checks, flow analysis,
formatter, migration tooling and web backends. There is no extension-selected
language mode and no IR or provider ABI version change.

Entry files and imports can mix the two suffixes. Imports remain relative,
extension-explicit and case-sensitive under the existing portable path rules.
There is no automatic suffix inference or fallback: `./button.wodget` does not
resolve to `button.ifc`. Both files may coexist and remain distinct modules.

Module identities retain the actual path. Renaming `ui/types.ifc` to
`ui/types.wodget` therefore changes `M$ui/types.ifc::Record` to
`M$ui/types.wodget::Record`. Update policy schemas and module-owned input IDs in
flow contracts alongside a rename. The structural flow-contract parser and its
published schema patterns accept both suffixes; schema version 1 is retained
because existing documents keep their meaning.

All maintained files under `examples/` use `.wodget`, including local modules.
Shared libraries under `libraries/` retain their existing `.ifc` names and
demonstrate mixed-extension imports. Example policies, source generators, CLI rehearsals, links and test-source maps follow the migrated paths. Frozen historical fixtures, external snapshots and compatibility tests retain their original names.

Implementation: `src/language/source.rs` centralizes suffix admission;
`src/language/modules/mod.rs` applies it to entry/import paths;
`src/flow_contract/contract.rs` and `schema.rs` apply the matching input-owner
grammar. Existing legacy anonymous-source diagnostic names are unchanged.

Validation is test evidence only. See `tests/source_extensions.rs` for both
suffixes, mixed projects, absent-file behavior, CLI tools, owner grammar and the
example import inventory. Module, developer-guide and flow-contract suites cover
the maintained source maps and schema goldens. Checked kernels and vendor runtime
are unchanged; no proof or production-acceptance claim follows.

The legacy artifact test reconstructs the original `.ifc` filenames, imports,
policy identities and CRM branding before compilation. Its pinned artifacts remain
unchanged; the maintained-example suites independently check the new filenames
and branding. The historical stylesheet test resolves its old inventory paths to
the new example paths without changing the pinned stylesheet digests.

Validation on 2026-11-28: formatting, scoped Clippy, all five new extension
tests, module/formatter/CLI checks, schema publication checks, maintained example
checks, and all three selected Chromium journeys passed. The journeys exercise
Hello World, imported components and the existing demo. Registry validation
reported 43 C1 obligations. Browser output from this run was removed.

The full native run also encounters existing failures in `crm_baseline` (8),
`flow_contract_analysis` (4), `flow_contract_coverage` (1), `p1_values` (1)
and `p3` (1). Stale example paths found during that run were fixed and the
affected suites rerun. No legacy artifact or stylesheet digests were refreshed.

The full native command completed 112 test binaries: 1,084 passed, 23 failed
and 587 ignored on its first pass. Eight failures were migration-related and
passed after targeted fixes (`flow_contract_apps`: 4, `fold_join`: 1,
`match_defaults`: 1, `provider_catalog`: 1, `uix_example_migration`: 1).
The 15 baseline failures above remain; this is not a claim of an all-green full run.

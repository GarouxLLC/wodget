# Reading the CRM demo

Start with the feature you want to understand, then follow its actor in
[app.wodget](app.wodget). All Wodget sources use the CLI's standard format.

The profile badge opens **Personalization** for CRM name/email editing and
System/Light/Dark appearance. **Members** is a read-only team directory.
All records and profile saves are served by the local synthetic fixture server.

```text
crm/
  app.wodget                 imports, shared state, capability contracts, actors
  model/
    primitives.wodget        bounded text, UUID, money, dates, stage/status types
    common.wodget            keys, receipts, mutation results, timeline items
    host.wodget              navigation guards, timers, preferences, session records
  navigation/
    routes.wodget            route union, route IDs, sections and new-record routes
  features/
    companies.wodget         company records, forms, validation and query contracts
    people.wodget            person records, forms, validation and query contracts
    opportunities.wodget    opportunity records, forms, validation and queries
    notes.wodget             note records, forms, validation and query contracts
    tasks.wodget             task records, forms, validation and query contracts
    favorites.wodget         favorite records, forms, validation and queries
    members.wodget           membership records, forms and query contracts
    pipeline.wodget          board contracts, optimistic projection and sorting
    search.wodget            cross-entity search result type
  ui/
    notice.wodget            shared status message component
    board-status.wodget      loading/error/completeness component
    icons.wodget             shared SVG components
    theme.wodget             shared CSS, tokens and responsive styling
  policy.json                synthetic fixture bindings and independent grants
```

For example, [features/companies.wodget](features/companies.wodget) defines the server
row, editable values, text-based form draft, filter/query/page types, conversion
and validation functions, and query requirements. The `company` actor in
`app.wodget` owns the form, selected record, resources, pending operations, navigation
guards and view. Its `uses` list binds those requirements to explicitly approved
operations. The same separation applies to the other entity actors.

[features/pipeline.wodget](features/pipeline.wodget) contains the board's pure
projection helpers and request/response types. The `board` actor retains drag
handling, optimistic state, request lifetimes and the shared unknown-outcome lock.
The board changes stages using the declared opportunity mutation operation; it does not
provide persistent card ordering or version-checked writes.

## Actor map

| Actor in `app.wodget` | Responsibility |
| --- | --- |
| `shell` | Workspace navigation, theme, session and search trigger |
| `workspace_member` | Current membership discovery and registration |
| `company`, `person`, `opportunity` | Entity tables, editors, related records and mutations |
| `note`, `task`, `favorite` | Corresponding entity workflows |
| `search` | Debounced cross-entity search and keyboard selection |
| `saved` | Member-scoped saved links and referenced record labels |
| `board` | Pipeline reads, stage moves and optimistic presentation |

Actors, shared data and capability declarations remain together in `app.wodget`:
the existing library-module grammar intentionally cannot declare them. This is
a library/feature-logic refactor, not full per-actor file separation. Importing a
module adds definitions, never an actor grant. A future actor-composition design
would be needed to move these stateful actor bodies into separate files while
keeping their authority explicit.

## Type identities and policies

Each definition lives in exactly one module. Features import shared types;
they do not redeclare structurally identical copies. For example, `Id` is
`M$model/primitives.wodget::Id` and `companyRow` is
`M$features/companies.wodget::companyRow`. Both policies explicitly name the new
canonical types. Moving a defining file requires updating those identities.
Actor grants, capability names, provider operations, routes and wire field names
are unchanged by this organization.

## Working with the sample

Run from the repository root:

```text
cargo run --locked -- check examples/crm/app.wodget examples/crm/policy.json
cargo run --locked -- fmt --check examples/crm/app.wodget examples/crm/features/companies.wodget
cargo run --locked -- compile-web examples/crm/app.wodget examples/crm/policy.json dist-crm
cargo run --locked -- serve-crm dist-crm 4401
```

All records are synthetic and held in memory by the local loopback server.
Browser regressions remain executable test evidence, not a proof or production
acceptance claim.

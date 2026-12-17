# Shared data, components and capabilities

[Guide index](README.md) · Previous: [Language tour](language-tour.md) · Next: [Language model](language.md)

New to the compiler? Complete [setup](setup.md) and [Hello World](hello-world.md)
first. This tutorial extends its state, view, capability and flow-contract ideas
to modules, a shared component, more capabilities and a contract that also
catches decisions made from the data.

This tutorial builds an editor with a notebook and a noticeboard. The editor can
save notes to the notebook and publish announcements to the board. A second actor
can read only the board. A flow contract beside the source states that the note
draft must not reach the board. A shared component provides the presentation
without acquiring either actor's capabilities.

All values are synthetic. Shared stores in this example are browser-host state;
they reset on reload and are not a remote database or persistent secret store.

## 1. Prerequisites and first check

Use the repository's pinned Rust toolchain (`1.99.1`, edition 2024) and the
local WebAssembly runtime directory (`dist-runtime`, built with
`wasm32-wasip1` in [setup](setup.md)). Run commands from the repository root.
`--locked` uses `Cargo.lock`; the first build may need dependency downloads.
Add `--offline` once dependencies are available. No Node, npm, TypeScript or
Python tooling is required.

The complete files are already in [examples/developer-guide](../../examples/developer-guide).
Check them before running:

```powershell
cargo build --locked
cargo run --locked -- check examples/developer-guide/app.wodget examples/developer-guide/policy.json
```

The second command parses modules, resolves types and checks policy grants. It
checks a flow rule only when you give it a flow contract (section 7). Successful
admission does not execute actions or contact a provider.

## 2. Declare the application

[app.wodget](../../examples/developer-guide/app.wodget):

```wodget example=notebook
app "Explicit effects" {
  import {
    Panel
  } from "./ui/panel.wodget";
  layout workspace;
  data notebook {
    note: text = "A synthetic private note.";
  }
  data board {
    message: text = "A public announcement.";
  }
  capability save_note writes notebook.note;
  capability post_message writes board.message;
  actor editor {
    reads notebook;
    uses save_note,
    post_message;
    state draft: text = "An idea that stays private.";
    state announcement: text = "The next release is ready.";
    derive remaining: number = 120 - length(announcement);
    action save() {
      invoke save_note(draft);
    }
    action publish() {
      invoke post_message(announcement);
    }
    view {
      <Panel title="Editor">
        <label for="draft">Private note</label>
        <textarea id="draft" input="draft" bind:value={draft}></textarea>
        <button class="save" on:click={save()}>Save private note</button>
        <p class="saved">{notebook.note}</p>
        <label for="announcement">Public announcement</label>
        <input id="announcement" bind:value={announcement}>
        <p>{remaining} characters remaining</p>
        <button class="publish" disabled={remaining < 0} on:click={publish()}>Publish announcement</button>
      </Panel>
    }
  }
  actor reader {
    reads board;
    view {
      <Panel title="Public board">
        <p class="message">{board.message}</p>
      </Panel>
    }
  }
}
```

Read the declarations from the outside in:

- `app` names the application. The title is presentation metadata, not an identity.
- `import` brings in the `Panel` component. Its local name refers to one definition
  in `ui/panel.wodget`; there is no runtime import or module initialization effect.
- `layout workspace` gives the host application's main element a CSS class.
- `data notebook` and `data board` declare shared stores. The initial strings are
  source literals, visible in artifacts.
- `save_note` and `post_message` each name one writable field. Their targets are
  fixed, not selected by a string supplied to an action.
- `editor` declares the shared store it wants to read and the capabilities it
  wants to use. The policy must separately approve those requests.
- `state` declares local mutable data. `derive remaining` computes a read-only
  value from the announcement.
- `save` and `publish` invoke different capabilities. The grants say which
  capabilities the editor may use; they do not say which values may reach each
  one. Section 7 states that as a rule.
- `view` describes elements and bindings. Input bindings publish accepted values
  into local state; click handlers name actions. `input="draft"` names the draft
  textarea as an input site, so a flow contract can select what is typed there.
- `reader` has no write capabilities and no notebook read. It updates when the
  shared board changes through an admitted write.

The two inputs belong to the same editor actor. Only the draft is a named input
site, because it is the one the contract of section 7 selects.

## 3. Add reusable presentation

[ui/panel.wodget](../../examples/developer-guide/ui/panel.wodget):

```wodget
module {
  export component Panel {
    prop title: text;
    slot children;
    view {
      <section class="panel">
        <h2>{title}</h2>
        <slot></slot>
      </section>
    }
  }
  style {
    body {
      font-family: system-ui, sans-serif;
      background: #eef2f6;
      color: #172b3a;
    }
    .workspace {
      display: grid;
      gap: 24px;
      padding: 24px;
    }
    .panel {
      background: #ffffff;
      padding: 24px;
      border-radius: 12px;
    }
    label {
      display: block;
      margin-top: 16px;
    }
    input, textarea {
      width: 100%;
      padding: 8px;
      margin-bottom: 8px;
    }
    button {
      padding: 8px 16px;
    }
  }
}
```

`title` is a required read-only text prop. `children` is a slot. The editor's slot
content still resolves `draft`, `save` and `notebook` in the editor's scope; the
component does not receive a write capability. The reader uses the same definition
under its own actor. CSS is ordinary checked CSS and remains global to the app.

## 4. Approve authority separately

[policy.json](../../examples/developer-guide/policy.json):

```json
{
  "schema_version": 3,
  "data": {
    "notebook": {"fields": {"note": "text"}},
    "board": {"fields": {"message": "text"}}
  },
  "capabilities": {
    "save_note": {"store": "notebook", "field": "note"},
    "post_message": {"store": "board", "field": "message"}
  },
  "actors": {
    "editor": {"reads": ["notebook"], "uses": ["save_note", "post_message"]},
    "reader": {"reads": ["board"], "uses": []}
  }
}
```

The policy supplies the independent contract for field types, write destinations
and each actor's read/use grants. Source cannot redirect `post_message` to another
field or add a notebook read for `reader` by changing its declaration alone. The
policy is `schema_version` 3. Versions 1 and 2 carried labels and are rejected
with `POLICY_VERSION`.

For an agent workflow, the policy should be an approved input, not a file the
agent can rewrite to repair an authority error. The sample policy is supplied
here for teaching; real approval must come from the environment owner.

## 5. Format, build and run

```powershell
# Apply the standard format; use --check in CI to report differences only.
cargo run --locked -- fmt --write examples/developer-guide/app.wodget examples/developer-guide/ui/panel.wodget
cargo run --locked -- fmt --check examples/developer-guide/app.wodget examples/developer-guide/ui/panel.wodget

# Emit the standalone WebAssembly application (0 B app.js, 0 B ses.js).
cargo run --locked -- --runtime-dir=dist-runtime compile-wasm examples/developer-guide/app.wodget examples/developer-guide/policy.json dist-first-app

# Keep this process running and open http://127.0.0.1:4400/.
cargo run --locked -- serve dist-first-app 4400
```

Choose another port if 4400 is occupied. Stop the foreground server with Ctrl+C.
The local development host detects standalone WebAssembly bundles automatically,
serves allowlisted bundle files and `.wasm` runtimes under a strict
`'wasm-unsafe-eval'` CSP, and is not a production deployment setup. If you need
the legacy JavaScript + SES target instead, see
[Build, test and integrate](building.md#legacy-javascript--ses-target).

Try saving a note: only the saved-note display changes. Then change the
announcement and publish it: the second actor's board changes. The note does not
need to be shared to implement either interaction.

`remaining` and the disabled state are UI affordances. A disabled button is not
a substitute for domain validation in an action or authorization on the server.
This example intentionally focuses on grants, effect routing and one flow rule
rather than a production announcement length rule.

## 6. Inspect the compiler's output

```powershell
cargo run --locked -- ast examples/developer-guide/app.wodget
cargo run --locked -- ir examples/developer-guide/app.wodget examples/developer-guide/policy.json
```

The standalone WebAssembly output directory contains `index.html`, `app.css`,
`app.wir` (deterministic binary IR), `dom-shell.mjs`, `manifest.json`,
`flow-contract.evidence.json`, `modules.json`, and the runtime `.wasm` modules
copied from `--runtime-dir` (`actor_wasm_runtime_core.wasm` or
`actor_wasm_runtime.wasm`, plus `fetch_broker_wasm.wasm`), with **0 B `app.js`**
and **0 B `ses.js`**. The evidence file and `manifest.json` record the flow
contract's identity and status. Because section 5 ran `compile-wasm` without
`--flow-contract`, the status there is `not_requested`. The AST/IR commands
print source literals; do not treat inspection output as redacted data exports.

## 7. State a flow rule and make the compiler reject a leak

Without a flow contract the compiler checks grants and types and no flow rule.
The rule that the draft stays off the board is written in a contract beside the
source.

[flow.contract.json](../../examples/developer-guide/flow.contract.json):

```json
{
  "schema_version": 1,
  "nodes": [
    {
      "id": "draft",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:editor/draft", "field_path": []}
    },
    {
      "id": "board_message",
      "kind": "sink",
      "endpoint": {"kind": "capability_argument", "capability": "post_message", "field_path": []}
    }
  ],
  "edges": [
    {"id": "draft_stays_off_the_board", "from": "draft", "to": "board_message", "label": "forbid"}
  ]
}
```

The contract selects one source, what the user types at the input site
`actor:editor/draft`, and one sink, the argument of `post_message`, and forbids
the edge between them. Check the program against it (you can also pass the same
`--flow-contract` flag directly to `compile-wasm` or `compile-wasm-embed`):

```powershell
cargo run --locked -- --flow-contract=examples/developer-guide/flow.contract.json check examples/developer-guide/app.wodget examples/developer-guide/policy.json
```

The status line reports `checked (1 rules)`: the rule was checked for this
source and policy, and the analysis found no forbidden flow.

In a copy of `app.wodget`, replace the body of `publish` with:

```wodget
invoke post_message(draft);
```

Run the same command on the copy. It is rejected with `FLOW_CONTRACT_VIOLATION`,
naming the rule `draft_stays_off_the_board`, the source location and a value
dependency. Run `check` without `--flow-contract` and the same copy is admitted:
the `post_message` grant and a `text` argument are all that the authority and
type checks require.

Now try leaking through a decision instead of a value:

```wodget
if (draft == "release") {
  invoke post_message("A fixed sentence.");
}
```

This also violates the rule, through a control dependency. Whether the write
occurs depends on the draft, and the constant argument does not remove that. A
condition on the draft in the button's `disabled` binding contributes to the
interaction's effects in the same way.

Restore the original source before continuing. The repository's tutorial tests
exercise the passing contract and the direct, conditional and UI-gated violations.

## 8. Grow the app deliberately

Move pure formatting and domain validation into functions. Put reusable UI in
components. Use records and named scalar types when plain strings stop expressing
your domain. Add actor-owned resources when data comes from approved operations.
Introduce a new capability only when the feature truly needs a new effect, and
approve its policy contract independently.

Continue with [the language model](language.md), then
[the security and agent-development model](security.md).

# Hello World: state, actions, a capability and a flow rule

[Setup](setup.md) · [Guide index](README.md) · Next: [Language tour](language-tour.md)

This is a complete local application. It greets a name, counts clicks and
resets both values. It can also post the count to a shared board, which a second
actor shows. A flow contract makes one promise about the data: the name you type
never reaches the board. The three files already exist in
[examples/hello-world](../../examples/hello-world); you can edit them directly.
Nothing is saved across a page reload.

## The application

[app.wodget](../../examples/hello-world/app.wodget):

```wodget example=hello-world
app "Hello, Wodget" {
  layout workspace;
  style {
    .hello {
      max-width: 560px;
      margin: 48px auto;
      padding: 24px;
      font-family: system-ui, sans-serif;
      color: #173048;
      background: #f4f7fa;
      border-radius: 12px;
    }
    .name-label {
      display: block;
      margin-bottom: 8px;
    }
    .name-input {
      padding: 8px;
      margin-bottom: 16px;
    }
    .buttons {
      display: flex;
      gap: 8px;
    }
    .button {
      padding: 8px 16px;
    }
    .board {
      max-width: 560px;
      margin: 0 auto 48px;
      padding: 16px 24px;
      font-family: system-ui, sans-serif;
      color: #173048;
      border: 1px solid #c9d6e3;
      border-radius: 12px;
    }
  }
  data board {
    message: text = "Nobody has posted yet.";
  }
  capability post writes board.message;
  actor greeter {
    uses post;
    state name: text = "World";
    state count: number = 0;
    derive greeting: text = "Hello, " + name + "!";
    action increment() {
      set count = count + 1;
    }
    action reset() {
      set name = "World";
      set count = 0;
    }
    action share() {
      invoke post("Someone clicked Add one " + text(count) + " times.");
    }
    view {
      <section class="hello">
        <h1 class="greeting">{greeting}</h1>
        <label class="name-label" for="name">Your name</label>
        <input class="name-input" id="name" input="name" bind:value={name}>
        <div class="buttons">
          <button class="button increment" on:click={increment()}>Add one</button>
          <button class="button reset" on:click={reset()}>Reset</button>
          <button class="button share" on:click={share()}>Post the count</button>
        </div>
        <p>Count: <span class="count">{count}</span>
        </p>
        {#if count == 0}
          <p class="hint">Click Add one to change local state.</p>
        {:else}
          <p class="hint">The view follows your state.</p>
        {/if}
      </section>
    }
  }
  actor reader {
    reads board;
    view {
      <section class="board">
        <h2>Board</h2>
        <p class="board-message">{board.message}</p>
      </section>
    }
  }
}
```

Read it from the outside in:

| Declaration or expression | Meaning |
|---|---|
| `app "Hello, Wodget"` | Names the application and contains its declarations. |
| `layout workspace;` | Selects the application layout container. It is not a component import. |
| `style { ... }` | Contains checked CSS with ordinary class selectors and declarations. |
| `data board` | Declares shared data that actors can be granted. Here it holds one text field. |
| `capability post writes board.message;` | Names the one way to change that field. Writing shared data is an effect, so it needs a capability. |
| `actor greeter` | Owns this state, its actions and its view. It is an application authority boundary, not an authenticated user or an OS thread. |
| `uses post;` | Requests the `post` capability. Only the policy can grant it. |
| `state name: text` | Declares mutable, typed, actor-local data. |
| `derive greeting: text` | Computes a read-only value from state; it is not a second independently mutable cell. |
| `action increment()` | Declares a callable interaction; `set` changes owned local state. |
| `invoke post(...)` | Uses the capability. Here it posts the count, and nothing about the name. |
| `<h1>{greeting}</h1>` | Displays the value as text. It does not interpret it as HTML. |
| `input="name"` | Names this input as a site a flow contract can refer to. It has no effect at run time. |
| `bind:value={name}` | Connects the input's value to the typed state field. Resetting the state also updates the input. |
| `on:click={increment()}` | Connects the button to an action rather than an arbitrary JavaScript handler. |
| `{#if ...}` / `{:else}` | Chooses which template branch exists according to a typed Boolean expression. |
| `actor reader` with `reads board;` | A second actor that may only read the board. It cannot see the greeter's state. |

Changing `name` updates the greeting. Clicking **Add one** changes `count` and the
conditional hint. Clicking **Post the count** writes the board, and the reader's
view follows. The compiler/backend schedules the view updates; you do not write
DOM-diff code or register browser listeners yourself.

Where a value may go is stated in a separate flow contract, below.

## The independent policy

[policy.json](../../examples/hello-world/policy.json):

```json
{
  "schema_version": 3,
  "data": {
    "board": {"fields": {"message": "text"}}
  },
  "capabilities": {
    "post": {"store": "board", "field": "message"}
  },
  "actors": {
    "greeter": {"reads": [], "uses": ["post"]},
    "reader": {"reads": ["board"], "uses": []}
  }
}
```

`data` and `capabilities` approve the board and the one capability that writes
it. `actors` grants `post` to the greeter and a read of the board to the
reader, and nothing else: the reader cannot write the board, and the greeter
cannot read it. Local state edits need no grant. Add `reads board;` to the
greeter or `uses post;` to the reader and the compiler rejects the program with
`READ_DENIED` or `CAP_DENIED`, because the policy grants neither. See the
[security model](security.md) for the scope and limits of those checks.

The policy is separate because source must not grant itself new authority. For
this tutorial you can inspect both files. In a real agent workflow, the environment
owner controls policy changes independently of routine application edits.

## The flow contract

The policy says the greeter may post to the board. It does not say what it may
post. [flow.contract.json](../../examples/hello-world/flow.contract.json) adds
one rule, written by the owner like the policy:

```json
{
  "schema_version": 1,
  "nodes": [
    {
      "id": "name",
      "kind": "source",
      "endpoint": {"kind": "user_input", "input": "actor:greeter/name", "field_path": []}
    },
    {
      "id": "board_message",
      "kind": "sink",
      "endpoint": {"kind": "capability_argument", "capability": "post", "field_path": []}
    }
  ],
  "edges": [
    {"id": "name_stays_off_the_board", "from": "name", "to": "board_message", "label": "forbid"}
  ]
}
```

The source node is what is typed at the `name` input of the `greeter` actor. The
sink is the argument of `post`. The edge forbids any flow from one to the other,
whether the value is passed on directly or decides what is posted. The program
as written passes: `share()` posts only the count.

## Check, format, compile and run

Run from the repository root (using the `dist-runtime` directory of local
`.wasm` runtime modules built in [Setup](setup.md)):

```text
cargo run --locked -- fmt --check examples/hello-world/app.wodget
cargo run --locked -- --flow-contract=examples/hello-world/flow.contract.json check examples/hello-world/app.wodget examples/hello-world/policy.json
cargo run --locked -- --runtime-dir=dist-runtime --flow-contract=examples/hello-world/flow.contract.json compile-wasm examples/hello-world/app.wodget examples/hello-world/policy.json dist-hello
cargo run --locked -- serve dist-hello 4000
```

The first command checks standard formatting. The second checks types,
authority and the contract's rule, and reports `checked (1 rules)`. The third
emits the standalone WebAssembly bundle, checking the same flow contract and
recording its identity and `checked` status in `manifest.json` and
`flow-contract.evidence.json`. Without `--flow-contract`, neither `check` nor
`compile-wasm` checks any flow rule (recording `not_requested`). Formatting
does not substitute for admission. To apply formatting, use
`fmt --write examples/hello-world/app.wodget`.

Open [http://127.0.0.1:4000](http://127.0.0.1:4000). Type `Ada`: the heading becomes
**Hello, Ada!**. Click **Add one** twice: the count becomes **2**. Click
**Post the count**: the board shows **Someone clicked Add one 2 times.** Click
**Reset**: the field becomes **World**, the greeting resets and the count becomes
**0**. The board keeps the last post.

`compile-wasm` produces the standalone WebAssembly application with **0 B
`app.js`** and **0 B `ses.js`**. The output directory contains `index.html`
(strict `'wasm-unsafe-eval'` CSP, zero inline scripts), `app.css`, `app.wir`
(deterministic binary IR), `dom-shell.mjs` (tree-shaken ES module DOM shell),
`manifest.json` (SHA-256 artifact digests and broker metadata),
`flow-contract.evidence.json`, `modules.json`, and — when `--runtime-dir` is
supplied — the runtime `.wasm` modules (`actor_wasm_runtime_core.wasm` or
`actor_wasm_runtime.wasm`, plus `fetch_broker_wasm.wasm`). Use `compile-wasm-embed`
to omit `index.html` for host mounting, or see
[Build, test and integrate](building.md#legacy-javascript--ses-target) for the
legacy JavaScript + SES target (`compile-web` / `compile`).
Do not edit generated files; change the `.wodget` source and compile again. The
development server does not perform automatic rebuilds.

## Try a small change

Change `count + 1` to `count + 2`, reformat/check/compile, then refresh. Each click
now adds two. Try assigning `"two"` to `count`: type checking rejects text where a
number is required. Restore the valid expression before continuing.

Keep spaces around arithmetic: identifiers can contain hyphens, so `count-1`
can be a name rather than subtraction. The formatter establishes the shared
style but cannot infer a different expression from valid identifier syntax.

Now make the change the contract forbids. In `share()`, post the name:

```wodget
invoke post("Hello from " + name + "!");
```

Run `check` (or `compile-wasm`) with `--flow-contract` again. It rejects the
program with `FLOW_CONTRACT_VIOLATION`: the rule `name_stays_off_the_board` is
violated through a value dependency, and the report lists each step from the
input to the argument of `post`. Posting `greeting` instead is rejected too,
because the greeting is computed from the name. Run `check` or `compile-wasm`
without `--flow-contract` and both edits are admitted: the policy grants
`post`, and its argument is text. Only the contract states where the name must
not go. Restore `share()` before continuing.

Next, take the [language tour](language-tour.md) or build the
[two-actor notebook and noticeboard](tutorial.md) to introduce modules,
components, more capabilities and a contract that also catches a decision made
from the data.

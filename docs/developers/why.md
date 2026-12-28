# Why Wodget

AI agents write interface code faster than anyone can review it. In most UI
frameworks, that code holds whatever authority the framework gives it: a
component can call any API it can reach, read any state it is handed, and send
what it holds wherever the browser allows. A layout change can carry a new
network request, and nothing marks it.

Wodget is a typed UI language that agents can write in while the security impact
of their code stays bounded. Its primary WebAssembly target (`compile-wasm` /
`--target=wasm`) compiles actors into binary IR (`actor-*.wir`)
executed in per-actor WebAssembly actor VMs mediated by the
Verus-verified `O(1)` WebAssembly fetch broker (`fetch_broker_wasm.wasm`),
without emitting `app.js` or `ses.js`, under a `'wasm-unsafe-eval'`
CSP without JavaScript `'unsafe-eval'` (with classic `compile-web` JavaScript +
SES retained as a legacy compatibility target). It bounds agent-written code in
three ways.

## Capabilities bound the blast radius

In Wodget source, every security-sensitive effect is a capability: a network
request, a write to shared data, a navigation, a host service such as moving
focus or opening an external page. Reading shared data is a grant too. An actor
declares what it uses, and only a policy grants it. The policy is a separate
document that the environment's owner approves; source cannot grant itself
anything. Views and reusable components hold no capabilities at all.

So an agent can restructure layouts, extract components, add derived values and
rewrite handlers freely, and whatever it writes can use only the authority the
policy already grants. The compiler rejects anything more. Asking for a new
capability is a policy change, which is small and is someone's decision.

## Flow contracts control where data goes

A grant says what an actor may do, not which data it may send there. A flow
contract, also the owner's, adds either deny-list rules (`forbid`: "nothing that
depends on this input may reach that sink", `schema_version: 1`/`2`) or positive
confinement rules (`allow_only` in `schema_version: 2`: "this input may reach
only these allowed outward sinks—or none when `allow` is `[]`—and nothing else,
even if new capabilities are added later"). The compiler follows values and
decisions: it rejects a change that puts the data in a disallowed sink's
argument, and also one that only decides from the data whether to call it. Pass
`--require-flow-contract` in CI to reject builds that omit a contract. The
example below shows both value and control dependencies.

## Built to be verified, with proofs already in place

The checks are closed rules over a typed program, small enough to verify
formally. Two narrow components already have machine-checked proofs in the Verus
verifier:

- **The flow-contract graph checker (`FG-01..04`).** When it finds no forbidden
  flow in a program's dependency graph, none exists in that graph, and a
  violation it reports is a real path in it. The compiler runs this same
  verified Rust code on every check.
- **The fetch-boundary reference machine (`FM-01..03`).** In the model, an actor
  never gains ambient fetch authority, and every fetch it dispatches traces back
  to an authorized capability invocation. Its plan checker runs in the compiler,
  and its `O(1)` incremental step machine compiles unmodified into
  `fetch_broker_wasm.wasm` for the primary WebAssembly target.

This verification is scoped and preliminary. How the compiler builds the
dependency graph from source, `app.wir` lowering, the WebAssembly actor VM
(`actor_wasm_runtime*.wasm`), the tree-shaken DOM shell (`dom-shell.mjs`), the
legacy JavaScript + SES target, and the browser runtime are tested rather than
proved. Runtime guarantees remain conditional on explicit, unproved runtime and
host premises (`W-A1..W-A5` for WebAssembly; `F-A1..F-A6` for legacy JS + SES).
No whole-compiler, JavaScript-refinement, noninterference, or production-security
claim follows from these proofs. The
[verification ledger](../../verification/README.md) records each proved
obligation and what comes next. [Authority and information flow](security.md)
describes what each check covers.

## The same form in two languages

An intake form takes an applicant's SSN. It may file the SSN with a system of
record, and it posts a status to a screen in a public lobby.

In a component framework, the form is code that does both:

```js
function Intake() {
  const [ssn, setSsn] = useState("");
  const [status, setStatus] = useState("A new case was received.");
  const file = () => fetch("/records/ssn", { method: "POST", body: ssn });
  const announce = () => fetch("/lobby/status", { method: "POST", body: status });
  // ...inputs and buttons that call file() and announce()
}
```

Nothing here says the form may reach the lobby screen, or that the SSN must
never appear there. Change `body: status` to `body: "Case received for " + ssn`
and the edit looks like any other. A reviewer, or a test that happens to look,
has to catch it.

In Wodget the same actor requests two capabilities by name:

```wodget example=benefits-intake
actor intake {
  uses store_ssn,
  post_status;
  state ssn: text = "";
  state status: text = "A new case was received.";
  action file() {
    invoke store_ssn(ssn);
  }
  action announce() {
    invoke post_status(status);
  }
```

The policy grants them, and the program cannot use anything it does not grant:

```json
"actors": {
  "intake": {"reads": [], "uses": ["store_ssn", "post_status"]},
  "lobby": {"reads": ["board"], "uses": []}
}
```

The owner's flow contract adds one rule: nothing that depends on what is typed
at the `ssn` input may reach the argument of `post_status`.

```json
"edges": [
  {"id": "ssn_stays_off_the_lobby_screen", "from": "ssn", "to": "lobby_status", "label": "forbid"}
]
```

Now the edit that posts the SSN is rejected by `check --flow-contract=FILE`
(or `compile-wasm --flow-contract=FILE`) with `FLOW_CONTRACT_VIOLATION`, through
a value dependency. So is a quieter edit that posts a fixed sentence only when
the SSN starts with 9, because whether the sentence appears depends on the SSN:
a control dependency. Without passing `--flow-contract=FILE` (including ordinary
`check`, `compile-wasm`, or legacy `compile-web` runs without a contract), both
edits are admitted; the policy grants `post_status`, and its argument is text.

## What is different

| | Component frameworks | Wodget |
| --- | --- | --- |
| Who decides what the interface may do | Its code | A policy the environment owner approves, separate from the code |
| Effects | Any code can call `fetch`, storage and browser APIs | Only the capabilities an actor declares and the policy grants; views perform no effects |
| What an agent's edit can reach | Anything the code can call | Only what is already granted; more needs a policy change |
| Where data may go | Not checked | Checked against a flow contract's rules when one is given, through values and decisions |
| Execution model | Application JS with ambient browser authority | Primary WebAssembly target: per-actor isolated WASM VMs (`actor-*.wir`) mediated by `fetch_broker_wasm.wasm`, without `app.js` or `ses.js`, under a `'wasm-unsafe-eval'` CSP (no JS `'unsafe-eval'`); legacy JS + SES compatibility target available |
| Reviewing a change | Read the code | Read the source diff; authority changes only when the policy changes |
| Reusable components | Can do anything their code does | Hold no capabilities; they report typed events to the actor that uses them |
| Evidence behind the checks | The framework's tests | Verus proofs across four checked Rust crates (854 obligations covering `FG-01..07`, `FM-01..08`, `AI-02..06`, `FL-01..03`, `FS-01`); C1 tests and explicit unproved premises (`W-A1..W-A5`, `F-A1..F-A6`, `L-A1..L-A3`) for the rest |

## Scope

- The language is deliberately bounded: views, state, pure functions, actions
  and declared capabilities, with no arbitrary JavaScript. The default
  `web-uix-1` profile also enforces actor/component-scoped CSS and typed ARIA
  attributes (`--target-profile=web-legacy` remains available as an explicit
  compatibility opt-out).
- **Two layers:** capability isolation via `policy.json` and per-actor WASM
  linear memories is **always on and default-deny** (an actor has zero network,
  storage, or cross-actor access unless granted). Flow contracts
  (`--flow-contract=FILE`, optionally enforced with `--require-flow-contract`)
  add intra-actor value and control-flow rules using `forbid` edges
  (`schema_version: 1`/`2`) and/or positive `allow_only` confinement
  restrictions (`schema_version: 2`, closed over all outward sinks).
- **Scoped TCB:** prefer declarative `neutral` and `confined_wasm` capabilities
  mediated by `fetch_broker_wasm.wasm`; opt-in `trusted_host` JavaScript
  capabilities widen the TCB and must be audited as host code.
- **Current test matrix:** Wodget is a young language; automated CI currently
  runs on Linux (`ubuntu-24.04`) and Chromium. Authentication and server-side
  authorization stay with the host and the server, and a browser capability
  grant works alongside them. See
  [Formal models and proofs](formal-verification.md) for the exact verified
  obligations and runtime premises.

## Where to go next

- [Setup](setup.md) installs the toolchain, and [Hello World](hello-world.md)
  walks through a first program and its policy.
- [Shared data and capabilities](tutorial.md) builds a two-actor app with a
  flow contract.
- [Authority and information flow](security.md) describes what the compiler
  checks.
- The [verification ledger](../../verification/README.md) lists each proved
  obligation.

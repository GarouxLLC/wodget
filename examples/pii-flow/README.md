# Keeping an SSN off a public screen

[`app.wodget`](app.wodget) is an intake form. An applicant types an SSN. The
intake actor can file it with the system of record (`store_ssn`) and post a
status to a lobby screen, which the `lobby` actor shows in public
(`post_status`). [`policy.json`](policy.json) grants both capabilities.

[`flow.contract.json`](flow.contract.json) adds one rule,
`ssn_stays_off_the_lobby_screen`: nothing that depends on what is typed at the
input site `actor:intake/ssn` may reach the argument of `post_status`. Filing the
SSN with the system of record is not forbidden.

```text
cargo run --locked -- --flow-contract=examples/pii-flow/flow.contract.json check examples/pii-flow/app.wodget examples/pii-flow/policy.json
```

The program as written passes, with `checked (1 rules)`. In a copy, try two
edits to `announce()`:

- `invoke post_status("Case received for " + ssn);` is rejected with
  `FLOW_CONTRACT_VIOLATION` through a value dependency.
- Posting a fixed sentence only `if (substring(ssn, 0, 1) == "9")` is rejected
  through a control dependency: whether the sentence appears reveals that the
  number is an ITIN.

Without `--flow-contract`, both edits are admitted. The policy grants
`post_status`, and its argument is text, so the authority and type checks have
nothing to object to. A flow rule is checked only when a contract is given, and
only the rules it states.

The website's home page shows this example and both edits. Its build runs these
checks and fails if an outcome changes. The SSN field is empty by default; use
synthetic values only.

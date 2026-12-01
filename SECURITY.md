# Security Policy

## Reporting a Vulnerability

Please report suspected security vulnerabilities privately rather than opening a
public GitHub issue.

- **GitHub Private Vulnerability Reporting:** Use the **Report a vulnerability**
  action in the **Security** tab of `https://github.com/GarouxLLC/wodget`.
- **Email:** Send details to `wodget-security@garoux.com`.

Include the compiler version or commit SHA, minimal reproduction source/policy
(and flow contract, if applicable), expected vs. observed behavior, and target
OS/browser details when relevant.

## Supported Versions and Response Expectations

Wodget `0.1.0` is maintained by Garoux LLC.

- **Supported window:** Only the latest `0.1.0` / `main` revision is
  supported for security fixes.
- **Triage expectations:** Reports are triaged on a best-effort basis; there is
  no staffed SLA or guaranteed response turnaround.
- **Disclosure:** Once a fix or mitigation is ready, we will publish a release
  note and changelog entry (and a GitHub Security Advisory where appropriate).

## Scope and Assurance Boundaries

- Server-side business authorization always remains the responsibility of your
  provider or backend service.
- Flow-contract rules are checked only when an explicit contract is passed to
  `wodget check --flow-contract=FILE`.
- Scoped Verus proofs cover `FG-01..04` (graph certificate checking) and
  `FM-01..03` (reference actor-fetch authority model). Confined JavaScript fetch
  mediation (`FM-JS`) remains conditional on the documented unproved `F-A1..F-A6`
  premises in `verification/production-applicability.md`.
- Trusted static and trusted-host provider modes are not sandboxed merely
  because their code is bundled.

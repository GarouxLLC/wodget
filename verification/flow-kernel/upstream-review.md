# Pinned upstream/trust review, 2026-11-17

The selected official release is
[Verus 0.2026.11.02.8bf68ee](https://github.com/verus-lang/verus/releases/tag/release%2F0.2026.11.02.8bf68ee),
commit `8bf68ee741df833ea5d0fe6a2255126fdea87e47`. Its release commit strengthens
`--no-cheating` flag restrictions. This gate uses that option and additionally
audits source and build selection; the flag alone does not prevent erasure/config
divergence. The nested-configuration control demonstrates the distinction.

The following documentation was read from that exact source archive, not a
floating main branch. Its SHA-256 values pin the reviewed content:

| Pinned guide path under `source/docs/guide/src/` | SHA-256 |
| --- | --- |
| [tcb.md](https://github.com/verus-lang/verus/blob/8bf68ee741df833ea5d0fe6a2255126fdea87e47/source/docs/guide/src/tcb.md) | `a8d45deeb5028fc505f1e3a411f9599b69115123fb89646a852b4b2abc597a8d` |
| [call-from-unverified-code.md](https://github.com/verus-lang/verus/blob/8bf68ee741df833ea5d0fe6a2255126fdea87e47/source/docs/guide/src/call-from-unverified-code.md) | `ecea63870e461a33f4384827396f37a6f9c383c9dbd7869197546ba7c0fb94d9` |
| [erasure.md](https://github.com/verus-lang/verus/blob/8bf68ee741df833ea5d0fe6a2255126fdea87e47/source/docs/guide/src/erasure.md) | `3d532fb36fa73e7826d1e5b167bbe161c9a451ef4581b411a9dd3c8865bb1c40` |

The corresponding implementation decisions are: no public checker semantic
preconditions; no caller-supplied traits/Drop implementations; no project-owned
assumed/external specifications; no conditional executable code; retained
lifetime/erasure/trait checking; and explicit trust in pinned library axioms.

The upstream issue search also surfaced
[external-trait inherited-spec ordering, #3298](https://github.com/verus-lang/verus/issues/3298).
That example involves custom equality/specification traits. This core uses no
custom executable trait implementations; its explicit implementations are only
specification `View`s. The audit rejects other implementations and nested items.
This is a review of relevant surfaced notices and the pinned guide, not an
assertion that Verus has no unknown soundness defects. The Verus/SMT/Rust trusted
base remains an assumption, as recorded in the model README.

## Dependency license inventory

The ordinary production Cargo resolution supplies vstd, verus_builtin,
verus_builtin_macros and verus_state_machines_macros under MIT; verus_syn and
verus_prettyplease under MIT OR Apache-2.0. All use version
`0.0.0-2026-11-01-0251`. The transitive macro dependencies are convert_case and
synstructure (MIT), equivalent/hashbrown/indexmap/proc-macro2/quote/syn
(MIT OR Apache-2.0), and unicode-ident ((MIT OR Apache-2.0) AND Unicode-3.0).
Exact versions/checksums are retained in the root and standalone Cargo locks;
the actual production resolution is retained in each gate's metadata.

These are declared upstream licenses; the source cache retains their notices.
The official Verus source archive also retains its upstream LICENSE and third
party licenses. Packaging must carry the applicable notices; this gate does not
redistribute the tool archive or select a license for the repository. The owner's
license/publication decisions remain separate release requirements.

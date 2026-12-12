//! C1 conversion into the production-used verified closed effect-plan checker.
//! This does not prove the source inventory or JavaScript lowering complete.
//! Concrete transport bodies are supplied by the host at mount; Rust binds their
//! approved plan identities here, not an invented copy of their runtime values.
use super::{
    Error, Result,
    abi::{Delivery, Trust},
    contract::{Direction, EffectFamily, Kind},
};
use crate::boundary::admission::{OperationRequirement, Policy, PortGrant, Requirements};
use fetch_boundary_checked::effect_plan::{self, Effect, Grant, Verdict};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct CheckedEffects {
    schema_version: u32,
    model: &'static str,
    status: &'static str,
    operations: usize,
    effects: usize,
    transport_ports: usize,
    identities_sha256: String,
    declared_sha256: String,
    approved_sha256: String,
}

#[derive(Default)]
struct Symbols(BTreeMap<String, usize>);
impl Symbols {
    fn intern(&mut self, value: impl Serialize) -> Result<usize> {
        // Length-delimited JSON tuples avoid separator/Unicode collisions.
        let key = String::from_utf8(super::canonical(&value)?).map_err(|_| Error::Encoding)?;
        let next = self.0.len();
        Ok(*self.0.entry(key).or_insert(next))
    }
    fn digest(&self) -> String {
        let mut hash = Sha256::new();
        for (name, index) in &self.0 {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update((*index as u64).to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }
}

fn kind(kind: Kind) -> u8 {
    match kind {
        Kind::Query => 0,
        Kind::Mutation => 1,
        Kind::Stream => 2,
    }
}

fn port_identity(symbols: &mut Symbols, port: Option<(&str, &PortGrant)>) -> Result<usize> {
    let Some((name, port)) = port else {
        return symbols.intern(("no_transport_or_other_ports",));
    };
    // Exhaustive matches force a new effect family/direction through this bridge
    // review rather than silently treating it as a pure operation.
    let family = match port.family {
        EffectFamily::Transport => "transport",
        EffectFamily::Clock => "clock",
        EffectFamily::Identity => "identity",
        EffectFamily::Session => "session",
        EffectFamily::Completion => "completion",
    };
    let direction = match port.direction {
        Direction::Ingress => "ingress",
        Direction::Egress => "egress",
    };
    symbols.intern((
        "port",
        name,
        family,
        direction,
        &port.audience,
        &port.destination,
        &port.plan_digest,
    ))
}

struct Identity<'a> {
    actor: &'a str,
    capability: &'a str,
    binding: &'a str,
    binding_digest: &'a str,
    delivery: Delivery,
    trust: Trust,
    export: &'a str,
    contract: &'a str,
    operation: &'a str,
    kind: Kind,
}
fn trust_label(trust: Trust) -> &'static str {
    // Exhaustive match forces any new Trust mode through this bridge review.
    match trust {
        Trust::TrustedHost => "trusted_host",
        Trust::ConfinedAdapter => "confined_adapter",
        Trust::ConfinedWasm => "confined_wasm",
    }
}

fn grant(
    symbols: &mut Symbols,
    id: Identity<'_>,
    port: Option<(&str, &PortGrant)>,
) -> Result<Grant> {
    Ok(Grant {
        actor: symbols.intern(("actor", id.actor))?,
        capability: symbols.intern(("capability", id.capability))?,
        binding: symbols.intern((
            "binding",
            id.binding,
            id.binding_digest,
            id.delivery,
            trust_label(id.trust),
        ))?,
        export: symbols.intern(("export", id.export, id.contract, id.operation))?,
        plan: port_identity(symbols, port)?,
        kind: kind(id.kind),
    })
}
fn requirement(op: &OperationRequirement) -> Identity<'_> {
    Identity {
        actor: &op.actor,
        capability: &op.capability,
        binding: &op.binding,
        binding_digest: &op.binding_digest,
        delivery: op.delivery,
        trust: op.trust,
        export: &op.export,
        contract: &op.contract_digest,
        operation: &op.operation,
        kind: op.kind,
    }
}
fn rows_digest(rows: &[Grant]) -> String {
    let mut hash = Sha256::new();
    hash.update((rows.len() as u64).to_le_bytes());
    for row in rows {
        for value in [
            row.actor,
            row.capability,
            row.binding,
            row.export,
            row.plan,
            row.kind as usize,
        ] {
            hash.update((value as u64).to_le_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

pub(crate) fn check(requirements: &Requirements, approval: &Policy) -> Result<CheckedEffects> {
    let mut symbols = Symbols::default();
    let mut declared = Vec::new();
    let mut approved = Vec::new();
    let mut effects = Vec::new();
    let mut transport_ports = 0usize;
    for op in &requirements.operations {
        let (actor, uses) = approval
            .actors
            .get_key_value(&op.actor)
            .ok_or(Error::Identity)?;
        let (capability, selected) = uses.get_key_value(&op.capability).ok_or(Error::Identity)?;
        let (binding_name, binding) = approval
            .bindings
            .get_key_value(&selected.binding)
            .ok_or(Error::Identity)?;
        let (export_name, exported) = binding
            .exports
            .get_key_value(&selected.export)
            .ok_or(Error::Identity)?;
        if exported.ports.len() != op.ports.len() {
            return Err(Error::Identity);
        }
        // Every declared port is represented, including clock/session and an
        // explicit no-port operation. The approved side is read independently.
        let ports: Vec<_> = if op.ports.is_empty() {
            vec![None]
        } else {
            op.ports
                .iter()
                .map(|(n, p)| Some((n.as_str(), p)))
                .collect()
        };
        for port in ports {
            if effects.len() >= crate::limits::fetch_effects() {
                return Err(Error::Budget);
            }
            let approved_port = match port {
                None => {
                    if !exported.ports.is_empty() {
                        return Err(Error::Identity);
                    }
                    None
                }
                Some((name, _)) => {
                    let (name, value) =
                        exported.ports.get_key_value(name).ok_or(Error::Identity)?;
                    Some((name.as_str(), value))
                }
            };
            if port.is_some_and(|(_, p)| p.family == EffectFamily::Transport) {
                transport_ports += 1;
            }
            let requested = grant(&mut symbols, requirement(op), port)?;
            let allowed = grant(
                &mut symbols,
                Identity {
                    actor,
                    capability,
                    binding: binding_name,
                    binding_digest: &binding.digest,
                    delivery: binding.delivery,
                    trust: binding.trust,
                    export: export_name,
                    contract: &exported.contract_digest,
                    operation: &exported.operation,
                    kind: exported.kind,
                },
                approved_port,
            )?;
            let at = effects.len();
            declared.push(requested);
            approved.push(allowed);
            effects.push(Effect::Invoke {
                grant: requested,
                declared_slot: at,
                approved_slot: at,
            });
        }
    }
    let policy = effect_plan::Policy { declared, approved };
    // Unconditional ordinary Rust call to the same function verified by Verus.
    // There is no release-evidence feature switch or unverified success branch.
    match effect_plan::check_plan(&policy, &effects, crate::limits::fetch_effects()) {
        Verdict::Accepted => Ok(CheckedEffects {
            schema_version: 1,
            model: "actor-fetch-model-v1",
            status: "checked_effect_plan_only_runtime_refinement_unproved",
            operations: requirements.operations.len(),
            effects: effects.len(),
            transport_ports,
            identities_sha256: symbols.digest(),
            declared_sha256: rows_digest(&policy.declared),
            approved_sha256: rows_digest(&policy.approved),
        }),
        Verdict::Denied => Err(Error::Identity),
        Verdict::Incomplete => Err(Error::Budget),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> (Value, Value) {
        // Two independent fixed fixture declarations. In particular the
        // operator policy is never manufactured from the requirements.
        let requested = json!({"schema_version":2,"operations":[{
            "origin":{"file":null,"line":1,"column":1},"sink":0,
            "trigger":"actor_invocation","lifetime":"invocation",
            "actor":"first","capability":"read","binding":"local.service",
            "binding_digest":"a".repeat(64),"export":"read","contract_digest":"b".repeat(64),
            "operation":"read","kind":"query","delivery":"runtime","trust":"confined_adapter",
            "limits":super::super::contract::Limits::default(),
            "ports":{"wire.request":{"direction":"egress","family":"transport","audience":"service","destination":"https://example.invalid","plan_digest":"c".repeat(64)}},
            "input_sources":[],"control_sources":[]
        }]});
        let allowed = json!({"schema_version":2,
            "actors":{"first":{"read":{"binding":"local.service","export":"read"}}},
            "bindings":{"local.service":{"digest":"a".repeat(64),"delivery":"runtime","trust":"confined_adapter",
                "exports":{"read":{"contract_digest":"b".repeat(64),"operation":"read","kind":"query",
                    "limits":super::super::contract::Limits::default(),
                    "ports":{"wire.request":{"direction":"egress","family":"transport","audience":"service","destination":"https://example.invalid","plan_digest":"c".repeat(64)}}
                }}
            }}
        });
        (requested, allowed)
    }

    fn run(requested: &Value, allowed: &Value) -> Result<CheckedEffects> {
        check(
            &serde_json::from_value(requested.clone()).unwrap(),
            &serde_json::from_value(allowed.clone()).unwrap(),
        )
    }

    #[test]
    fn independent_policy_identity_is_not_copied_from_requirements() {
        let (requested, allowed) = fixture();
        let valid = run(&requested, &allowed).unwrap();
        assert_eq!(valid.effects, 1);
        assert_eq!(valid.transport_ports, 1);
        assert_eq!(valid.declared_sha256, valid.approved_sha256);
        for (member, replacement) in [
            ("actor", "second"),
            ("capability", "write"),
            ("binding", "other.service"),
            ("binding_digest", &"d".repeat(64)),
            ("export", "write"),
            ("contract_digest", &"e".repeat(64)),
            ("operation", "write"),
            ("kind", "mutation"),
            ("delivery", "bundled"),
            ("trust", "trusted_host"),
        ] {
            let mut changed = requested.clone();
            changed["operations"][0][member] = replacement.into();
            assert!(
                run(&changed, &allowed).is_err(),
                "request identity {member}"
            );
        }
        for (member, replacement) in [
            ("direction", "ingress"),
            ("family", "clock"),
            ("audience", "other"),
            ("destination", "https://other.invalid"),
            ("plan_digest", &"f".repeat(64)),
        ] {
            let mut changed = allowed.clone();
            changed["bindings"]["local.service"]["exports"]["read"]["ports"]["wire.request"]
                [member] = replacement.into();
            assert!(
                run(&requested, &changed).is_err(),
                "independent approved port {member}"
            );
        }
        let mut extra = allowed.clone();
        extra["bindings"]["local.service"]["exports"]["read"]["ports"]["other"] =
            allowed["bindings"]["local.service"]["exports"]["read"]["ports"]["wire.request"]
                .clone();
        assert!(run(&requested, &extra).is_err());
    }

    #[test]
    fn every_operation_and_port_and_no_port_use_is_checked() {
        let (mut requested, mut allowed) = fixture();
        for family in ["transport", "clock", "identity", "session", "completion"] {
            requested["operations"][0]["ports"]["wire.request"]["family"] = family.into();
            allowed["bindings"]["local.service"]["exports"]["read"]["ports"]["wire.request"]["family"] =
                family.into();
            for kind in ["query", "mutation", "stream"] {
                requested["operations"][0]["kind"] = kind.into();
                allowed["bindings"]["local.service"]["exports"]["read"]["kind"] = kind.into();
                assert_eq!(run(&requested, &allowed).unwrap().effects, 1);
            }
        }
        requested["operations"][0]["ports"] = json!({});
        allowed["bindings"]["local.service"]["exports"]["read"]["ports"] = json!({});
        assert_eq!(run(&requested, &allowed).unwrap().effects, 1);
        allowed["actors"] = json!({});
        assert!(
            run(&requested, &allowed).is_err(),
            "a port-free operation still needs a grant"
        );
    }

    #[test]
    fn interning_is_injective_across_tuple_boundaries_and_domains() {
        let mut symbols = Symbols::default();
        let first = symbols.intern(("actor", "a|b", "c")).unwrap();
        assert_eq!(first, symbols.intern(("actor", "a|b", "c")).unwrap());
        assert_ne!(first, symbols.intern(("actor", "a", "b|c")).unwrap());
        assert_ne!(first, symbols.intern(("capability", "a|b", "c")).unwrap());
        assert_ne!(
            symbols.intern(("actor", "é")).unwrap(),
            symbols.intern(("actor", "e\u{301}")).unwrap()
        );
    }

    #[test]
    fn confined_wasm_and_mixed_trusted_host_pass_verified_effect_plan_checker() {
        // Pure ConfinedWasm binding
        let (mut req_wasm, mut pol_wasm) = fixture();
        req_wasm["operations"][0]["trust"] = "confined_wasm".into();
        pol_wasm["bindings"]["local.service"]["trust"] = "confined_wasm".into();
        let checked = run(&req_wasm, &pol_wasm).unwrap();
        assert_eq!(checked.operations, 1);
        assert_eq!(checked.effects, 1);
        assert_eq!(checked.transport_ports, 1);
        assert_eq!(checked.declared_sha256, checked.approved_sha256);

        // Trust mismatch (requested confined_wasm vs approved trusted_host / confined_adapter) is denied.
        for wrong in ["trusted_host", "confined_adapter"] {
            let mut bad_pol = pol_wasm.clone();
            bad_pol["bindings"]["local.service"]["trust"] = wrong.into();
            assert_eq!(run(&req_wasm, &bad_pol).err(), Some(Error::Identity));
        }

        // Mixed ConfinedWasm + TrustedHost (injected JS) in the same app
        let req_mixed = json!({
            "schema_version": 2,
            "operations": [
                {
                    "origin": {"file": null, "line": 1, "column": 1},
                    "sink": 0,
                    "trigger": "actor_invocation",
                    "lifetime": "invocation",
                    "actor": "main",
                    "capability": "fetch_items",
                    "binding": "cap.wasm_gateway",
                    "binding_digest": "a".repeat(64),
                    "export": "list",
                    "contract_digest": "b".repeat(64),
                    "operation": "list",
                    "kind": "query",
                    "delivery": "runtime",
                    "trust": "confined_wasm",
                    "limits": super::super::contract::Limits::default(),
                    "ports": {
                        "wire.request": {
                            "direction": "egress",
                            "family": "transport",
                            "audience": "items-api",
                            "destination": "https://items.invalid",
                            "plan_digest": "c".repeat(64)
                        }
                    },
                    "input_sources": [],
                    "control_sources": []
                },
                {
                    "origin": {"file": null, "line": 2, "column": 1},
                    "sink": 1,
                    "trigger": "actor_invocation",
                    "lifetime": "invocation",
                    "actor": "main",
                    "capability": "save_note",
                    "binding": "cap.js_host",
                    "binding_digest": "1".repeat(64),
                    "export": "save",
                    "contract_digest": "2".repeat(64),
                    "operation": "save",
                    "kind": "mutation",
                    "delivery": "runtime",
                    "trust": "trusted_host",
                    "limits": super::super::contract::Limits::default(),
                    "ports": {
                        "wire.request": {
                            "direction": "egress",
                            "family": "transport",
                            "audience": "notes-api",
                            "destination": "https://notes.invalid",
                            "plan_digest": "3".repeat(64)
                        }
                    },
                    "input_sources": [],
                    "control_sources": []
                }
            ]
        });
        let pol_mixed = json!({
            "schema_version": 2,
            "actors": {
                "main": {
                    "fetch_items": {"binding": "cap.wasm_gateway", "export": "list"},
                    "save_note": {"binding": "cap.js_host", "export": "save"}
                }
            },
            "bindings": {
                "cap.wasm_gateway": {
                    "digest": "a".repeat(64),
                    "delivery": "runtime",
                    "trust": "confined_wasm",
                    "exports": {
                        "list": {
                            "contract_digest": "b".repeat(64),
                            "operation": "list",
                            "kind": "query",
                            "limits": super::super::contract::Limits::default(),
                            "ports": {
                                "wire.request": {
                                    "direction": "egress",
                                    "family": "transport",
                                    "audience": "items-api",
                                    "destination": "https://items.invalid",
                                    "plan_digest": "c".repeat(64)
                                }
                            }
                        }
                    }
                },
                "cap.js_host": {
                    "digest": "1".repeat(64),
                    "delivery": "runtime",
                    "trust": "trusted_host",
                    "exports": {
                        "save": {
                            "contract_digest": "2".repeat(64),
                            "operation": "save",
                            "kind": "mutation",
                            "limits": super::super::contract::Limits::default(),
                            "ports": {
                                "wire.request": {
                                    "direction": "egress",
                                    "family": "transport",
                                    "audience": "notes-api",
                                    "destination": "https://notes.invalid",
                                    "plan_digest": "3".repeat(64)
                                }
                            }
                        }
                    }
                }
            }
        });
        let mixed_ok = run(&req_mixed, &pol_mixed).unwrap();
        assert_eq!(mixed_ok.operations, 2);
        assert_eq!(mixed_ok.effects, 2);
        assert_eq!(mixed_ok.transport_ports, 2);
        assert_eq!(mixed_ok.declared_sha256, mixed_ok.approved_sha256);

        // Swapping trust modes between the two bindings fails closed.
        let mut swapped = pol_mixed.clone();
        swapped["bindings"]["cap.wasm_gateway"]["trust"] = "trusted_host".into();
        assert_eq!(run(&req_mixed, &swapped).err(), Some(Error::Identity));
    }
}

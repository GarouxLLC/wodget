use super::*;
use crate::flow_contract::{analysis::Inputs, kernel, lower};
use flow_kernel_checked::model as checked;

pub(crate) fn atom(s: &checked::Segment) -> Atom {
    match s {
        checked::Segment::Field(i) => Atom::Field(*i),
        checked::Segment::Each => Atom::Each,
        checked::Segment::Variant(i) => Atom::Variant(*i),
    }
}
pub(crate) fn step(s: &checked::Step) -> Transfer {
    match s {
        checked::Step::Select(s) => Transfer::Select(atom(s)),
        checked::Step::Wrap(s) => Transfer::Wrap(atom(s)),
        checked::Step::Flatten => Transfer::Flatten,
        checked::Step::Whole => Transfer::Whole,
        checked::Step::Control => Transfer::Control,
    }
}
pub(crate) fn graph(g: &checked::Graph) -> NumericGraph {
    NumericGraph {
        nodes: g.nodes,
        edges: g
            .edges
            .iter()
            .map(|e| NumericEdge {
                from: e.from,
                to: e.to,
                steps: e.steps.iter().map(step).collect(),
            })
            .collect(),
    }
}
pub(crate) fn seed(s: &checked::Seed) -> NumericSeed {
    NumericSeed {
        node: s.node,
        path: s.path.iter().map(atom).collect(),
    }
}
pub(crate) fn fact(f: &checked::Fact) -> NumericFact {
    NumericFact {
        seed: f.seed,
        path: f.path.iter().map(atom).collect(),
        control: f.control,
    }
}
fn location(p: &lower::Place) -> Location {
    use lower::Place as P;
    match p {
        P::State { actor, scope, name } => Location::State {
            actor: actor.clone(),
            scope: *scope,
            name: name.clone(),
        },
        P::Store(field) => Location::Store {
            field: field.clone(),
        },
        P::Member {
            actor,
            owner,
            member,
        } => Location::Member {
            actor: actor.clone(),
            owner: owner.clone(),
            member: (*member).into(),
        },
        P::Request { actor, capability } => Location::Request {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestPayload { actor, capability } => Location::RequestPayload {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestListStructure { actor, capability } => Location::RequestListStructure {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::RequestOccurrence { actor, capability } => Location::RequestOccurrence {
            actor: actor.clone(),
            capability: capability.clone(),
        },
        P::Port {
            actor,
            capability,
            port,
        } => Location::Port {
            actor: actor.clone(),
            capability: capability.clone(),
            port: port.name().into(),
        },
        P::Called { actor, action } => Location::Called {
            actor: actor.clone(),
            action: action.clone(),
        },
        P::Parameter {
            actor,
            action,
            name,
        } => Location::Parameter {
            actor: actor.clone(),
            action: action.clone(),
            name: name.clone(),
        },
        P::Site(identity) => Location::Site {
            identity: identity.clone(),
        },
        P::Derived { actor, index } => Location::Derived {
            actor: actor.clone(),
            index: *index,
        },
        P::Effect(effect) => Location::Effect {
            effect: effect.name().into(),
        },
        P::DirectEffect(effect) => Location::DirectEffect {
            effect: effect.name().into(),
        },
        P::Preference(identity) => Location::Preference {
            identity: identity.clone(),
        },
        P::Navigation => Location::Navigation,
        P::Layers => Location::Layers,
        P::Keys => Location::Keys,
        P::Focus => Location::Focus,
        P::Pointer => Location::Pointer,
        P::Scroll => Location::Scroll,
        P::Selection => Location::Selection,
        P::Layout => Location::Layout,
        P::Attachments => Location::Attachments,
        P::Documents => Location::Documents,
        P::Lost => Location::Lost,
        P::Unknown => Location::Unknown,
        P::Temp(index) => Location::Temp { index: *index },
    }
}

pub(super) fn implementation() -> Vec<Source> {
    macro_rules! files { ($($path:literal),+ $(,)?) => { vec![$(Source {
        path:$path.into(),
        sha256:crate::artifacts::digest(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path))),
    }),+] }; }
    files!(
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "crates/flow-kernel-checked/Cargo.toml",
        "crates/flow-kernel-checked/src/lib.rs",
        "crates/flow-kernel-checked/src/model.rs",
        "crates/flow-kernel-checked/src/transfer.rs",
        "crates/flow-kernel-checked/src/soundness.rs",
        "crates/flow-kernel-checked/src/certificate.rs",
        "crates/flow-kernel-checked/src/decide.rs",
        "crates/flow-kernel-checked/src/interning.rs",
        "crates/flow-kernel-checked/src/budget.rs",
        "crates/flow-kernel-checked/src/witness.rs",
        "src/flow_contract/kernel.rs",
        "src/flow_contract/verified_bridge.rs",
        "src/flow_contract/lower.rs",
        "src/flow_contract/analysis.rs"
    )
}

impl Capture {
    pub(crate) fn context(&self, inputs: &Inputs<'_>, lowered: &lower::Lowered) {
        if !self.reserve(&lowered.graph, 1) {
            return;
        }
        let mut place_bytes = 0usize;
        for place in lowered.places.keys() {
            use lower::Place as P;
            let bytes = match place {
                P::State { actor, name, .. } => actor.len().saturating_add(name.len()),
                P::Store(s) | P::Site(s) | P::Preference(s) => s.len(),
                P::Member {
                    actor,
                    owner,
                    member,
                } => actor
                    .len()
                    .saturating_add(owner.len())
                    .saturating_add(member.len()),
                P::Request { actor, capability }
                | P::RequestPayload { actor, capability }
                | P::RequestListStructure { actor, capability }
                | P::RequestOccurrence { actor, capability }
                | P::Port {
                    actor, capability, ..
                } => actor.len().saturating_add(capability.len()),
                P::Called { actor, action } => actor.len().saturating_add(action.len()),
                P::Parameter {
                    actor,
                    action,
                    name,
                } => actor
                    .len()
                    .saturating_add(action.len())
                    .saturating_add(name.len()),
                P::Derived { actor, .. } => actor.len(),
                _ => 0,
            };
            // Worst-case JSON escaping plus the closed tag/key/number overhead.
            place_bytes = place_bytes.saturating_add(bytes.saturating_mul(6).saturating_add(512));
        }
        let mut request_caps: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for place in lowered.places.keys() {
            if let lower::Place::Request { capability, .. } = place {
                request_caps.insert(capability.as_str());
            }
        }
        let capabilities: Vec<CapabilityClassification> = request_caps
            .into_iter()
            .map(|capability| {
                let effect = if inputs.policy.capabilities.contains_key(capability) {
                    CapabilityEffect::Outward
                } else {
                    match inputs
                        .bindings
                        .get(capability)
                        .and_then(|binding| binding.adapter.as_deref())
                        .and_then(crate::providers::host::HostAdapter::parse)
                    {
                        Some(adapter) => match crate::flow_contract::vocabulary::host_adapter_effect(
                            adapter,
                        ) {
                            crate::flow_contract::vocabulary::AdapterEffect::NoOutwardEffect => {
                                CapabilityEffect::NoOutwardEffect {
                                    adapter: adapter.name().into(),
                                }
                            }
                            crate::flow_contract::vocabulary::AdapterEffect::Selectable(eff) => {
                                CapabilityEffect::Selectable {
                                    adapter: adapter.name().into(),
                                    effect: eff.name().into(),
                                }
                            }
                            crate::flow_contract::vocabulary::AdapterEffect::OutsideContract(_) => {
                                CapabilityEffect::Outward
                            }
                        },
                        None => CapabilityEffect::Outward,
                    }
                };
                CapabilityClassification {
                    capability: capability.to_owned(),
                    effect,
                }
            })
            .collect();
        if !self.reserve_bytes(place_bytes.saturating_add(1024))
            || !self.reserve(
                &(&lowered.ungranted, &lowered.instantiated, &capabilities),
                1,
            )
        {
            return;
        }
        let context = (|| -> Result<Context, String> {
            Ok(Context {
                ir_sha256: hash(inputs.ir)?,
                checked_ast_sha256: hash(inputs.source)?,
                admitted_policy_sha256: hash(inputs.policy)?,
                bindings_sha256: hash(inputs.bindings)?,
                schemas_sha256: hash(inputs.schemas)?,
            })
        })();
        let Ok(context) = context else {
            self.failed.set(true);
            return;
        };
        self.update(|data| {
            data.context = Some(context);
            data.asset_files = inputs.asset_files;
            data.graph = Some(lowered.graph.clone());
            data.places = lowered
                .places
                .iter()
                .map(|(p, node)| Place {
                    node: *node,
                    location: location(p),
                })
                .collect();
            data.capabilities = capabilities;
            data.lowering = Some(Lowering {
                overflow: lowered.overflow,
                ungranted: lowered.ungranted.iter().cloned().collect(),
                instantiated: lowered.instantiated.iter().cloned().collect(),
                unplaced_generic: lowered.unplaced_generic,
            });
        });
    }
    pub(crate) fn prepare_graph(&self, graph: &checked::Graph) -> bool {
        let mut ready = false;
        self.update(|data| {
            if let Some(old) = &data.numeric_graph {
                if old.nodes != graph.nodes
                    || old.edges.len() != graph.edges.len()
                    || old.edges.iter().zip(&graph.edges).any(|(a, b)| {
                        a.from != b.from
                            || a.to != b.to
                            || a.steps.len() != b.steps.len()
                            || a.steps.iter().zip(&b.steps).any(|(a, b)| *a != step(b))
                    })
                {
                    self.failed.set(true);
                    return;
                }
            } else {
                let mut size = 128usize;
                for edge in &graph.edges {
                    size = size.saturating_add(
                        200usize.saturating_add(edge.steps.len().saturating_mul(100)),
                    );
                }
                if !self.reserve_bytes(size) {
                    return;
                }
                data.numeric_graph = Some(self::graph(graph));
            }
            ready = true;
        });
        ready
    }
    pub(crate) fn run(&self, run: Run) -> Option<usize> {
        let mut id = None;
        self.update(|data| {
            id = Some(data.runs.len());
            data.runs.push(run);
        });
        id
    }
    pub(crate) fn query(
        &self,
        run: usize,
        probes: &[(usize, Vec<kernel::Seg>)],
        witness: Option<Witness>,
    ) {
        if !self.reserve(&(probes, &witness), 1) {
            return;
        }
        self.update(|data| {
            let Some(run) = data.runs.get_mut(run) else {
                self.failed.set(true);
                return;
            };
            run.queries.push(Query {
                probes: probes
                    .iter()
                    .map(|(node, path)| Probe {
                        node: *node,
                        path: path.clone(),
                    })
                    .collect(),
                witness,
                incomplete: false,
            });
        });
    }
}

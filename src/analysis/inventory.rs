//! Declaration and use endpoints that provider and shared-location admission
//! refer to by handle. This is not a flow report: it holds no dependency and
//! makes no claim about what reaches what.
use crate::{Diagnostic, ast::*, language::authority::Authority};

/// One declared read, operation result, or capability use of one actor.
#[derive(Clone, Debug)]
pub struct Endpoint {
    /// Position in [`Inventory::nodes`].
    pub id: usize,
    pub kind: &'static str,
    pub actor: String,
    pub name: String,
    pub ty: Type,
    pub origin: &'static str,
    pub target: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub nodes: Vec<Endpoint>,
}

/// The bound on the endpoint inventory: the number the label-era flow graph
/// used as its endpoint ceiling in both modes. It is kept because the
/// inventory is still built for every program and provider admission reads
/// it by handle. It counts declaration and use endpoints only, not the
/// status and dependency endpoints that graph also held, and no flow-contract
/// result depends on it. The diagnostic keeps the code `FLOW_SIZE` the graph
/// ceiling had; the graph's edge ceiling went with the graph.
impl Inventory {
    fn push(&mut self, mut node: Endpoint) -> Result<usize, Diagnostic> {
        if self.nodes.len() >= crate::limits::flow_endpoints() {
            return Err(Diagnostic::new(
                "FLOW_SIZE",
                format!(
                    "endpoint inventory exceeds {} endpoints",
                    crate::limits::flow_endpoints()
                ),
                1,
                1,
            ));
        }
        node.id = self.nodes.len();
        let id = node.id;
        self.nodes.push(node);
        Ok(id)
    }
}

/// Per actor, in declaration order: one `field` endpoint for each field of
/// each store it reads, then for each capability it uses either the
/// operation's result (`field`) followed by its argument (`capability`), or
/// the shared field a write capability targets (`capability`).
pub(crate) fn collect(
    p: &Program,
    policy: &Authority<'_>,
    ir: &crate::ir::Program,
) -> Result<Inventory, Diagnostic> {
    let mut inventory = Inventory::default();
    for actor in &ir.actors {
        for store in &actor.reads {
            let data = p.data.iter().find(|data| &data.name == store).unwrap();
            for field in &data.fields {
                let name = format!("{store}.{}", field.name);
                inventory.push(Endpoint {
                    id: 0,
                    kind: "field",
                    actor: actor.name.clone(),
                    name: name.clone(),
                    ty: field.ty.clone(),
                    origin: "shared",
                    target: Some(name),
                })?;
            }
        }
        for capability in &actor.uses {
            let (ty, origin, target) = if let Some(op) = policy.operations.get(capability) {
                inventory.push(Endpoint {
                    id: 0,
                    kind: "field",
                    actor: actor.name.clone(),
                    name: format!("operation:{capability}"),
                    ty: op.output.clone(),
                    origin: "capability-result",
                    target: Some(capability.clone()),
                })?;
                (op.input.clone(), "operation", capability.clone())
            } else {
                let cap = &policy.capabilities[capability];
                let data = p.data.iter().find(|data| data.name == cap.store).unwrap();
                let field = data
                    .fields
                    .iter()
                    .find(|field| field.name == cap.field)
                    .unwrap();
                (
                    field.ty.clone(),
                    "write",
                    format!("{}.{}", cap.store, cap.field),
                )
            };
            inventory.push(Endpoint {
                id: 0,
                kind: "capability",
                actor: actor.name.clone(),
                name: capability.clone(),
                ty,
                origin,
                target: Some(target),
            })?;
        }
    }
    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> Endpoint {
        Endpoint {
            id: 0,
            kind: "field",
            actor: "main".into(),
            name: "synthetic".into(),
            ty: Type::Text,
            origin: "shared",
            target: None,
        }
    }

    #[test]
    fn endpoint_limit_admits_the_last_entry_and_numbers_entries_by_position() {
        let mut inventory = Inventory::default();
        for expected in 0..crate::limits::flow_endpoints() {
            assert_eq!(inventory.push(endpoint()).unwrap(), expected);
        }
        assert_eq!(
            inventory.nodes[crate::limits::flow_endpoints() - 1].id,
            crate::limits::flow_endpoints() - 1
        );
        assert_eq!(inventory.push(endpoint()).unwrap_err().code, "FLOW_SIZE");
        assert_eq!(inventory.nodes.len(), crate::limits::flow_endpoints());
    }
}

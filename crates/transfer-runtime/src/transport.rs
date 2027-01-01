//! Paired, finite upload bindings. No network authority is inferred from a
//! portable action name or a host-supplied request.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(any(target_arch = "wasm32", test))]
mod exchange;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use exchange::*;

#[derive(Serialize, Deserialize)]
pub(crate) struct Plan {
    pub local: bool,
    pub buttons: BTreeMap<String, String>,
    purpose: String,
    digest: Digest,
    routes: BTreeMap<String, Vec<Route>>,
}

#[derive(Serialize, Deserialize)]
struct Route {
    kind: Kind,
    origin: String,
    path: String,
    fields: Vec<String>,
    same_origin: bool,
    send_name: bool,
    fingerprint: Digest,
    statuses: Vec<u16>,
    response_limit: u32,
}

impl Plan {
    pub fn has_network(&self) -> bool {
        !self.routes.is_empty()
    }
    pub fn extend_csp(&self, base: &str) -> String {
        let origins: BTreeSet<_> = self
            .routes
            .values()
            .flatten()
            .map(|r| r.origin.as_str())
            .collect();
        let sources = origins.into_iter().collect::<Vec<_>>().join(" ");
        base.replace(
            "connect-src 'self';",
            &format!("connect-src 'self' {sources};"),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn compile(
        source: &wodget::ast::Program,
        review: &wodget::language::transfer::ReviewedProgram,
        code: &author::Program,
        local: bool,
    ) -> Result<Self> {
        use wodget::{ast, ir};
        fn label(nodes: &[ir::Node], name: &str) -> Option<String> {
            for node in nodes {
                match node {
                    ir::Node::Element {
                        events, children, ..
                    } if events.get("click").is_some_and(|e| e.action == name) => {
                        let [ir::Node::Text { value }] = children.as_slice() else {
                            return None;
                        };
                        let ir::ExprKind::Literal(ast::Value::Text(text)) = &value.kind else {
                            return None;
                        };
                        return (!text.trim().is_empty()).then(|| text.clone());
                    }
                    ir::Node::Element { children, .. } | ir::Node::Fragment { children, .. } => {
                        if let Some(text) = label(children, name) {
                            return Some(text);
                        }
                    }
                    _ => (),
                }
            }
            None
        }
        let b = &review.binding;
        if local
            && ((b.read.is_none() && b.save.is_none())
                || b.read.as_ref().is_some_and(|r| r.file_bytes > 65536)
                || b.save.as_ref().is_some_and(|r| r.max_bytes > 65536)
                || b.save.is_some() != code.save.is_some())
        {
            return Err(Error::Pairing);
        }
        let mut routes = BTreeMap::new();
        for (op, steps) in &b.network {
            let port = source
                .operations
                .iter()
                .find(|p| p.name == *op)
                .ok_or(Error::Pairing)?;
            let ast::Type::Record(name) = &port.input else {
                return Err(Error::Pairing);
            };
            let input = source
                .records
                .iter()
                .find(|r| r.name == *name)
                .ok_or(Error::Pairing)?;
            if input.fields.iter().any(|f| {
                !matches!(
                    f.ty,
                    ast::Type::Local(_) | ast::Type::Bool | ast::Type::Text | ast::Type::Number
                )
            }) {
                return Err(Error::Pairing);
            }
            let facts = review.routes.get(op).ok_or(Error::Pairing)?;
            if facts.len() != steps.len()
                || !matches!(
                    steps.first().map(|s| s.kind),
                    Some(Kind::Direct | Kind::Prepare)
                )
            {
                return Err(Error::Pairing);
            }
            let mut path = Vec::new();
            for (step, fact) in steps.iter().zip(facts) {
                if step.kind == Kind::Put && fact.same_origin {
                    return Err(Error::Pairing);
                }
                path.push(Route {
                    kind: step.kind,
                    fingerprint: step.fingerprint,
                    statuses: step.statuses.clone(),
                    response_limit: step.response_bytes,
                    origin: fact.origin.clone(),
                    path: fact.path.clone(),
                    fields: fact.fields.clone(),
                    same_origin: fact.same_origin,
                    send_name: fact.send_name,
                });
            }
            routes.insert(op.clone(), path);
        }
        let mut buttons = BTreeMap::new();
        let mut covered = BTreeSet::<&String>::new();
        for action in code.clicks.keys() {
            let ops = b.actions.get(action).ok_or(Error::Pairing)?;
            if lower::await_bound(code.actions.get(action).ok_or(Error::Pairing)?) != 1
                || ops.is_empty()
                || ops.iter().any(|op| {
                    if local {
                        !routes.contains_key(op)
                            && Some(op) != code.read.as_ref()
                            && Some(op) != code.release.as_ref()
                    } else {
                        !routes.contains_key(op)
                    }
                })
            {
                return Err(Error::Pairing);
            }
            covered.extend(ops.iter());
            buttons.insert(
                action.clone(),
                label(&review.views, action).ok_or(Error::Pairing)?,
            );
        }
        if routes.keys().any(|op| !covered.contains(op))
            || local && code.read.as_ref().is_some_and(|op| !covered.contains(op))
            || !local
                && (buttons.is_empty()
                    || !covered.iter().copied().eq(routes.keys())
                    || b.read.is_some()
                    || b.save.is_some())
        {
            return Err(Error::Pairing);
        }
        Ok(Self {
            buttons,
            local,
            purpose: b.purpose.clone(),
            digest: b.plan,
            routes,
        })
    }
}

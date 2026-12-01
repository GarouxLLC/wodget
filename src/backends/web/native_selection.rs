//! Static selection tables; unknown branch/row membership is also checked by
//! candidate preparation. Nominal keys never become interchangeable by spelling.
use crate::{
    Diagnostic,
    ast::{Program, Type, Value},
    ir::{ExprKind, Node},
};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone)]
struct Group {
    path: Vec<String>,
    ty: Type,
    literals: BTreeSet<String>,
}
type Groups = BTreeMap<(usize, usize, String), Group>;
pub(crate) fn validate(program: &Program, nodes: &[Node]) -> Result<(), Diagnostic> {
    walk(program, nodes, None, (0, 0), &mut 0, &mut Groups::new())
}
fn walk(
    program: &Program,
    nodes: &[Node],
    key: Option<&Type>,
    owner: (usize, usize),
    serial: &mut usize,
    groups: &mut Groups,
) -> Result<(), Diagnostic> {
    for node in nodes {
        match node {
            Node::Element {
                span,
                tag,
                attributes,
                binding,
                dynamic,
                children,
                ..
            } => {
                let err = |code: &str, message: &str| {
                    Diagnostic::new(code, message, span.line, span.column).at_span(*span)
                };
                let mut owner = owner;
                if tag == "form" {
                    *serial += 1;
                    owner.1 = *serial;
                }
                if tag == "option"
                    && let Some(key) = key
                {
                    if let Some(value) = dynamic.get("value") {
                        if &value.ty != key {
                            return Err(err(
                                "UIX_SELECTION",
                                "option expression must have the select's exact key type; construct its nominal enum explicitly",
                            ));
                        }
                    } else if let Some(value) = attributes.get("value")
                        && key != &Type::Text
                        && crate::values::scalar(program, key)
                            .is_none_or(|s| s.normalize(value).is_none())
                    {
                        return Err(err(
                            "UIX_SELECTION",
                            "static option value is not a member of the select's key type",
                        ));
                    }
                }
                if tag == "input" && attributes.get("type").is_some_and(|t| t == "radio") {
                    let binding = binding.as_ref().expect("checked radio binding");
                    let id = (owner.0, owner.1, attributes["group"].clone());
                    let group = groups.entry(id).or_insert_with(|| Group {
                        path: binding.path.clone(),
                        ty: binding.value.ty.clone(),
                        literals: BTreeSet::new(),
                    });
                    if group.path != binding.path || group.ty != binding.value.ty {
                        return Err(err(
                            "UIX_SELECTION",
                            "all radios in a group must bind the same lvalue and key type",
                        ));
                    }
                    if let ExprKind::Literal(Value::Text(option)) = &dynamic["option"].kind
                        && !group.literals.insert(option.clone())
                    {
                        return Err(err(
                            "UIX_SELECTION",
                            "duplicate radio option; use distinct keys within the group",
                        ));
                    }
                }
                let selected = if tag == "select" {
                    binding
                        .as_ref()
                        .map(|b| &b.value.ty)
                        .or_else(|| dynamic.get("value").map(|e| &e.ty))
                        .map(|t| {
                            if let Type::List(key) = t {
                                key.as_ref()
                            } else {
                                t
                            }
                        })
                } else {
                    key
                };
                walk(program, children, selected, owner, serial, groups)?;
            }
            Node::Scope {
                instance, children, ..
            } => walk(
                program,
                children,
                key,
                (instance.0 + 1, owner.1),
                serial,
                groups,
            )?,
            Node::Fragment { children, .. } => {
                walk(program, children, key, owner, serial, &mut Groups::new())?
            }
            Node::Slot { fallback, .. } => {
                walk(program, fallback, key, owner, serial, &mut Groups::new())?
            }
            Node::If { yes, no, .. } => {
                walk(program, yes, key, owner, serial, &mut groups.clone())?;
                walk(program, no, key, owner, serial, &mut groups.clone())?;
            }
            Node::Each { children, .. } => {
                walk(program, children, key, owner, serial, &mut groups.clone())?
            }
            _ => (),
        }
    }
    Ok(())
}

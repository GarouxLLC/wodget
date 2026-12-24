//! Lower the checked view tree into closed render plans and typed slot/event programs.
use crate::{
    ir::{Expr, Node},
    render::plan,
};
pub(super) enum Slot {
    Scope(crate::ir::UseId, Box<LoweredTemplate>),
    Value(Expr),
    If(Expr, Box<LoweredTemplate>, Box<LoweredTemplate>),
    Each(Expr, String, Box<Expr>, Box<LoweredTemplate>),
}
pub(super) struct EventCode {
    pub arguments: Vec<Expr>,
    pub captures: usize,
}
pub(super) struct LoweredTemplate {
    pub tree: Vec<plan::Node>,
    pub values: Vec<Slot>,
    pub events: Vec<EventCode>,
}
impl LoweredTemplate {
    pub fn diagnostic_bindings(
        &self,
        prefix: &str,
        out: &mut std::collections::BTreeMap<String, crate::ast::Span>,
    ) {
        for (index, slot) in self.values.iter().enumerate() {
            let key = format!("{prefix}{index}");
            match slot {
                Slot::Value(expr) => {
                    out.insert(key, expr.span);
                }
                Slot::Scope(_, body) => {
                    out.insert(key.clone(), crate::ast::Span::default());
                    body.diagnostic_bindings(&format!("{key}/s/"), out);
                }
                Slot::If(condition, yes, no) => {
                    out.insert(key.clone(), condition.span);
                    yes.diagnostic_bindings(&format!("{key}/y/"), out);
                    no.diagnostic_bindings(&format!("{key}/n/"), out);
                }
                Slot::Each(items, _, _, body) => {
                    out.insert(key.clone(), items.span);
                    body.diagnostic_bindings(&format!("{key}/e/"), out);
                }
            }
        }
    }
    pub fn descriptors(&self) -> Vec<plan::Descriptor> {
        self.values
            .iter()
            .map(|s| match s {
                Slot::Scope(id, b) => plan::Descriptor::Scope {
                    instance: id.0,
                    body: b.descriptors(),
                },
                Slot::Value(e) => plan::Descriptor::Value { ty: e.ty.clone() },
                Slot::If(_, y, n) => plan::Descriptor::If {
                    yes: y.descriptors(),
                    no: n.descriptors(),
                },
                Slot::Each(_, _, key, b) => plan::Descriptor::Each {
                    key_type: key.ty.clone(),
                    body: b.descriptors(),
                },
            })
            .collect()
    }
}
pub(super) fn lower(nodes: &[Node]) -> LoweredTemplate {
    let mut events = vec![];
    let mut result = lower_with(nodes, &mut events, &mut 0);
    result.events = events;
    result
}
pub(super) fn lower_surfaces(
    surfaces: &[crate::ir::SurfaceView],
) -> (Vec<(String, LoweredTemplate)>, Vec<EventCode>) {
    let mut events = vec![];
    let mut fragments = 0;
    let lowered = surfaces
        .iter()
        .map(|s| {
            (
                s.slot.clone(),
                lower_with(&s.view, &mut events, &mut fragments),
            )
        })
        .collect();
    (lowered, events)
}
fn lower_with(
    nodes: &[Node],
    events: &mut Vec<EventCode>,
    fragments: &mut usize,
) -> LoweredTemplate {
    let mut values = vec![];
    let tree = template(nodes, &mut values, events, fragments);
    LoweredTemplate {
        tree,
        values,
        events: vec![],
    }
}
fn value(values: &mut Vec<Slot>, e: &Expr) -> usize {
    let i = values.len();
    values.push(Slot::Value(e.clone()));
    i
}
fn argument(e: &Expr, values: &mut Vec<Slot>, captures: &mut Vec<usize>) -> Expr {
    crate::render::event::lower(e, &mut |e| {
        let index = captures.len();
        captures.push(value(values, e));
        index
    })
}
fn template(
    ns: &[Node],
    values: &mut Vec<Slot>,
    codes: &mut Vec<EventCode>,
    fragments: &mut usize,
) -> Vec<plan::Node> {
    ns.iter()
        .map(|n| match n {
            Node::Fragment { children, .. } => {
                let id = *fragments;
                *fragments += 1;
                plan::Node::Fragment {
                    id,
                    children: template(children, values, codes, fragments),
                }
            }
            Node::Host {
                operation,
                argument: input,
                event,
                attributes,
                reference,
                ..
            } => {
                let slot = value(values, input);
                let mut captures = vec![];
                let arguments = event
                    .arguments
                    .iter()
                    .map(|e| argument(e, values, &mut captures))
                    .collect();
                let evaluator = codes.len();
                codes.push(EventCode {
                    arguments,
                    captures: captures.len(),
                });
                plan::Node::Host {
                    operation: operation.clone(),
                    slot,
                    event: plan::Event {
                        activation: None,
                        policy: None,
                        action: event.action.clone(),
                        evaluator,
                        captures,
                        payload: event.payload.clone(),
                        reads_payload: true,
                    },
                    attrs: attributes.clone(),
                    dynamic: reference
                        .iter()
                        .map(|r| ("ref".into(), value(values, r)))
                        .collect(),
                }
            }
            Node::Text { value: e } => plan::Node::Text {
                slot: value(values, e),
            },
            Node::Slot { .. } => unreachable!("slots are filled before actor lowering"),
            Node::Scope {
                name,
                instance,
                definition,
                reference_aliases,
                children,
                ..
            } => {
                let mut body = lower_with(children, codes, fragments);
                let reference_aliases = reference_aliases
                    .iter()
                    .map(|alias| {
                        [
                            value(&mut body.values, &alias.consumer),
                            value(&mut body.values, &alias.exported),
                        ]
                    })
                    .collect();
                let slot = values.len();
                let children = std::mem::take(&mut body.tree);
                values.push(Slot::Scope(*instance, Box::new(body)));
                plan::Node::Scope {
                    reference_aliases,
                    name: name.clone(),
                    instance: instance.0,
                    definition: definition.0,
                    slot,
                    children,
                }
            }
            Node::If {
                condition, yes, no, ..
            } => {
                let yes = lower_with(yes, codes, fragments);
                let no = lower_with(no, codes, fragments);
                let slot = values.len();
                // Plans and slot programs are stored separately.
                let mut yes = yes;
                let mut no = no;
                let plan = plan::Node::If {
                    slot,
                    yes: std::mem::take(&mut yes.tree),
                    no: std::mem::take(&mut no.tree),
                };
                values.push(Slot::If(condition.clone(), Box::new(yes), Box::new(no)));
                plan
            }
            Node::Each {
                items,
                name,
                key,
                children,
                ..
            } => {
                let mut body = lower_with(children, codes, fragments);
                let slot = values.len();
                let plan = plan::Node::Each {
                    slot,
                    body: std::mem::take(&mut body.tree),
                };
                values.push(Slot::Each(
                    items.clone(),
                    name.clone(),
                    Box::new(key.clone()),
                    Box::new(body),
                ));
                plan
            }
            Node::Element {
                tag,
                attributes,
                children,
                binding: typed_binding,
                events: typed_events,
                dynamic: typed_dynamic,
                ..
            } => {
                let attrs = attributes.clone();
                let binding = typed_binding.as_ref().map(|binding| plan::Binding {
                    property: binding.property.clone(),
                    state: binding.path.join("."),
                    slot: value(values, &binding.value),
                    ty: binding.value.ty.clone(),
                });
                let events = typed_events
                    .iter()
                    .map(|(event, e)| {
                        let mut captures = vec![];
                        let arguments = e
                            .arguments
                            .iter()
                            .map(|e| argument(e, values, &mut captures))
                            .collect();
                        let evaluator = codes.len();
                        codes.push(EventCode {
                            arguments,
                            captures: captures.len(),
                        });
                        let policy = e.policy.as_ref().map(|fields| {
                            let mut captures = vec![];
                            let arguments = fields
                                .iter()
                                .map(|e| argument(e, values, &mut captures))
                                .collect();
                            let evaluator = codes.len();
                            codes.push(EventCode {
                                arguments,
                                captures: captures.len(),
                            });
                            plan::EventPolicy {
                                evaluator,
                                captures,
                            }
                        });
                        (
                            event.clone(),
                            plan::Event {
                                activation: e.activation.as_ref().map(|a| {
                                    let mut captures = vec![];
                                    let argument = crate::render::event::lower_activation(
                                        &a.argument,
                                        &mut |e| {
                                            let index = captures.len();
                                            captures.push(value(values, e));
                                            index
                                        },
                                    );
                                    let evaluator = codes.len();
                                    codes.push(EventCode {
                                        arguments: vec![argument],
                                        captures: captures.len(),
                                    });
                                    plan::Activation {
                                        operation: a.operation.clone(),
                                        evaluator,
                                        captures,
                                    }
                                }),
                                policy,
                                action: e.action.clone(),
                                evaluator,
                                captures,
                                payload: e.payload.clone(),
                                reads_payload: e
                                    .arguments
                                    .iter()
                                    .any(crate::render::event::reads_payload),
                            },
                        )
                    })
                    .collect();
                let dynamic = typed_dynamic
                    .iter()
                    .map(|(n, e)| (n.clone(), value(values, e)))
                    .collect();
                plan::Node::Element {
                    tag: tag.clone(),
                    attrs,
                    binding,
                    events,
                    dynamic,
                    children: template(children, values, codes, fragments),
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reference_exports_lower_inside_the_child_scope_with_typed_slots() {
        let mut program = crate::parser::parse(
            r#"app "Lower exports" {
          component Field {ref entry:element_ref<text_input>;export ref entry;state content:text="";action edited(value:text){set content=value;}view {<input ref={entry} value={content} on:input={edited(event.value)}> }}
          actor main {ref field:element_ref<focusable>;view {<Field ref:entry={field}></Field>}}
        }"#,
        )
        .unwrap();
        program.native_profile = true;
        let policy: crate::check::Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let authority = crate::language::authority::Authority::from(&policy);
        let mut resolver = crate::ir::Resolver::new(
            &program,
            &program.actors[0],
            &authority,
            &crate::web::native::TARGET,
        )
        .unwrap();
        let view =
            crate::language::views::nodes(&mut resolver, &program.actors[0].view, false).unwrap();
        let lowered = super::lower(&view);
        let plan = serde_json::to_value(&lowered.tree).unwrap();
        let descriptors = serde_json::to_value(lowered.descriptors()).unwrap();
        let pairs = plan[0]["referenceAliases"].as_array().unwrap();
        assert_eq!(pairs.len(), 1);
        let consumer = pairs[0][0].as_u64().unwrap() as usize;
        let exported = pairs[0][1].as_u64().unwrap() as usize;
        let slot = plan[0]["slot"].as_u64().unwrap() as usize;
        assert_eq!(
            descriptors[slot]["body"][consumer]["type"]["elementref"],
            "focusable"
        );
        assert_eq!(
            descriptors[slot]["body"][exported]["type"]["elementref"],
            "text_input"
        );
        let super::Slot::Scope(_, body) = &lowered.values[slot] else {
            panic!("scope slot")
        };
        let super::Slot::Value(value) = &body.values[exported] else {
            panic!("exported value")
        };
        let crate::ir::ExprKind::Reference {
            owner: Some(owner), ..
        } = &value.kind
        else {
            panic!("owned reference")
        };
        assert!(
            matches!(&owner.kind, crate::ir::ExprKind::Source(crate::ir::SourceRef::Local { name }) if name == "$scope1")
        );
    }
}

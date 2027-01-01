//! Typed traversal of source metadata. Never treats user record keys as metadata.
use super::ast::*;

/// Hooks keep expansion metadata and source relocation on one exhaustive walk.
pub(crate) trait Visitor {
    fn span(&mut self, span: &mut Span);
    fn ty(&mut self, _ty: &mut Type) {}
    fn behavior_use(&mut self, _use_: &mut BehaviorUse) {}
    fn expression(&mut self, _expr: &mut Expr) {}
    fn node(&mut self, _node: &mut Node) {}
    fn action(&mut self, _action: &mut Action) {}
}
impl<F: FnMut(&mut Span)> Visitor for F {
    fn span(&mut self, span: &mut Span) {
        self(span);
    }
}
pub(crate) fn program(program: &mut Program, visit: &mut impl Visitor) {
    visit.span(&mut program.span);
    if let Some(span) = &mut program.local_type_span {
        visit.span(span);
    }
    if let Some(span) = &mut program.host_contract_span {
        visit.span(span);
    }
    layout_nodes(&mut program.layout_nodes, visit);
    for asset in &mut program.assets {
        visit.span(&mut asset.span);
    }
    for font in &mut program.fonts {
        visit.span(&mut font.span);
    }
    for token_block in &mut program.tokens {
        visit.span(&mut token_block.span);
        for tok in token_block
            .light
            .iter_mut()
            .chain(token_block.dark.iter_mut())
        {
            visit.span(&mut tok.span);
        }
    }
    for style in &mut program.styles {
        visit.span(&mut style.span);
        visit.span(&mut style.selector_span);
        for span in style
            .property_spans
            .iter_mut()
            .chain(&mut style.media_spans)
            .chain(&mut style.container_spans)
        {
            visit.span(span);
        }
    }
    for span in program.scalar_spans.values_mut() {
        visit.span(span);
    }
    for record in &mut program.records {
        visit.span(&mut record.span);
        for p in &mut record.type_parameters {
            visit.span(&mut p.span);
        }
        parameters(&mut record.fields, visit);
    }
    for union in &mut program.unions {
        visit.span(&mut union.span);
        for p in &mut union.type_parameters {
            visit.span(&mut p.span);
        }
        for (_, ty) in &mut union.variants {
            if let Some(ty) = ty {
                visit.ty(ty);
            }
        }
        for span in &mut union.variant_spans {
            visit.span(span);
        }
    }
    for operation in &mut program.operations {
        visit.span(&mut operation.span);
        if let Some(host) = &mut operation.host {
            visit.span(&mut host.span);
        }
        visit.ty(&mut operation.input);
        visit.ty(&mut operation.output);
    }
    for capability in &mut program.capabilities {
        visit.span(&mut capability.span);
    }
    for data in &mut program.data {
        visit.span(&mut data.span);
        for field in &mut data.fields {
            visit.span(&mut field.span);
            visit.ty(&mut field.ty);
        }
    }
    for query in &mut program.queries {
        visit.span(&mut query.span);
        visit.ty(&mut query.input);
        visit.ty(&mut query.output);
    }
    for function in &mut program.functions {
        visit.span(&mut function.span);
        for p in &mut function.type_parameters {
            visit.span(&mut p.span);
        }
        parameters(&mut function.parameters, visit);
        visit.ty(&mut function.result);
        expression(&mut function.body, visit);
    }
    for component in &mut program.components {
        component_spans(component, visit);
    }
    for actor in &mut program.actors {
        actor_spans(actor, visit);
    }
    for behavior in &mut program.behaviors {
        visit.span(&mut behavior.span);
        for p in &mut behavior.type_parameters {
            visit.span(&mut p.span);
        }
        parameters(&mut behavior.parameters, visit);
        for operation in &mut behavior.requires {
            visit.span(&mut operation.span);
            visit.ty(&mut operation.input);
            visit.ty(&mut operation.output);
        }
        actor_spans(&mut behavior.body, visit);
    }
}

fn parameters(parameters: &mut [Parameter], visit: &mut impl Visitor) {
    for parameter in parameters {
        visit.span(&mut parameter.span);
        visit.ty(&mut parameter.ty);
    }
}

fn references(references: &mut [Reference], visit: &mut impl Visitor) {
    for reference in references {
        visit.span(&mut reference.span);
        if let Some(key) = &mut reference.key {
            visit.ty(key);
        }
    }
}

pub(crate) fn actor_spans(actor: &mut Actor, visit: &mut impl Visitor) {
    visit.span(&mut actor.span);
    for state in &mut actor.state {
        visit.span(&mut state.field.span);
        visit.ty(&mut state.field.ty);
    }
    references(&mut actor.references, visit);
    for use_ in &mut actor.behavior_uses {
        visit.behavior_use(use_);
        visit.span(&mut use_.span);
        for origin in &mut use_.origins {
            visit.span(&mut origin.span);
        }
        for argument in &mut use_.arguments {
            expression(argument, visit);
        }
    }
    for derived in &mut actor.derived {
        visit.span(&mut derived.span);
        visit.ty(&mut derived.ty);
        expression(&mut derived.value, visit);
    }
    for resource in &mut actor.resources {
        visit.span(&mut resource.span);
        visit.ty(&mut resource.ty);
        expression(&mut resource.argument, visit);
        for expr in [&mut resource.when, &mut resource.watch]
            .into_iter()
            .flatten()
        {
            expression(expr, visit);
        }
    }
    for interaction in &mut actor.interactions {
        visit.span(&mut interaction.span);
        visit.ty(&mut interaction.source);
        visit.ty(&mut interaction.target);
        if let Some((_, _, accept)) = &mut interaction.accept {
            expression(accept, visit);
        }
    }
    actions(&mut actor.actions, visit);
    for style in &mut actor.styles {
        visit.span(&mut style.span);
        visit.span(&mut style.selector_span);
        for span in style
            .property_spans
            .iter_mut()
            .chain(&mut style.media_spans)
            .chain(&mut style.container_spans)
        {
            visit.span(span);
        }
    }
    nodes(&mut actor.view, visit);
    for surface in &mut actor.surfaces {
        visit.span(&mut surface.span);
        nodes(&mut surface.view, visit);
    }
}

fn layout_nodes(items: &mut [LayoutNode], visit: &mut impl Visitor) {
    for node in items {
        match node {
            LayoutNode::Element { children, span, .. } => {
                visit.span(span);
                layout_nodes(children, visit);
            }
            LayoutNode::Text { span, .. } | LayoutNode::ActorSlot { span, .. } => {
                visit.span(span);
            }
        }
    }
}

fn actions(actions: &mut [Action], visit: &mut impl Visitor) {
    for action in actions {
        visit.action(action);
        for origin in &mut action.origins {
            visit.span(&mut origin.span);
        }
        visit.span(&mut action.span);
        parameters(&mut action.parameters, visit);
        statements(&mut action.body, visit);
    }
}

fn statements(statements_: &mut [Statement], visit: &mut impl Visitor) {
    for statement in statements_ {
        visit.span(statement.span_mut());
        match statement {
            Statement::Emit { argument, .. }
            | Statement::Invoke { argument, .. }
            | Statement::Await { argument, .. } => expression(argument, visit),
            Statement::Deliver {
                argument,
                arguments,
                ..
            } => {
                expression(argument, visit);
                for argument in arguments {
                    expression(argument, visit);
                }
            }
            Statement::For { items, body, .. } => {
                expression(items, visit);
                statements(body, visit);
            }
            Statement::ResourceCommand { key, .. } => {
                if let Some(key) = key {
                    expression(key, visit);
                }
            }
            Statement::Invalidate { predicate, .. } => expression(predicate, visit),
            Statement::InvokeUpdate { value, .. }
            | Statement::Update { value, .. }
            | Statement::Set { value, .. } => expression(value, visit),
            Statement::Match { value, arms, .. } => {
                expression(value, visit);
                for arm in arms {
                    visit.span(&mut arm.span);
                    statements(&mut arm.body, visit);
                }
            }
            Statement::If {
                condition, yes, no, ..
            } => {
                expression(condition, visit);
                statements(yes, visit);
                statements(no, visit);
            }
            Statement::Refresh(_, _) | Statement::Cancel(_, _) | Statement::CancelAction(_, _) => {}
        }
    }
}

pub(crate) fn expression(expr: &mut Expr, visit: &mut impl Visitor) {
    visit.expression(expr);
    visit.span(&mut expr.span);
    for origin in &mut expr.origins {
        visit.span(&mut origin.span);
    }
    match &mut expr.kind {
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            expression(items, visit);
            if let Some(other) = other {
                expression(other, visit);
            }
            expression(body, visit);
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => {
            expression(a, visit);
            expression(b, visit);
        }
        ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            expression(items, visit);
            expression(initial, visit);
            expression(body, visit);
        }
        ExprKind::Transform {
            items,
            body,
            syntax_spans,
            ..
        } => {
            for key in syntax_spans {
                visit.span(key);
            }
            expression(items, visit);
            expression(body, visit);
        }
        ExprKind::Variant { value, .. } => {
            if let Some(value) = value {
                expression(value, visit);
            }
        }
        ExprKind::Match { value, arms } => {
            expression(value, visit);
            for arm in arms {
                visit.span(&mut arm.span);
                expression(&mut arm.body, visit);
            }
        }
        ExprKind::If(a, b, c) => {
            expression(a, visit);
            expression(b, visit);
            expression(c, visit);
        }
        ExprKind::Unary(_, value) | ExprKind::Length(value) | ExprKind::Field(value, _) => {
            expression(value, visit)
        }
        ExprKind::Record(_, fields) | ExprKind::Patch(_, fields) => {
            for (_, value) in fields {
                expression(value, visit);
            }
        }
        ExprKind::List(values)
        | ExprKind::Call(_, values)
        | ExprKind::AssociatedCall {
            arguments: values, ..
        } => {
            for value in values {
                expression(value, visit);
            }
        }
        ExprKind::Literal(_) | ExprKind::Name(_) | ExprKind::Data(_, _) => (),
    }
}

pub(crate) fn nodes(nodes_: &mut [Node], visit: &mut impl Visitor) {
    for node in nodes_ {
        visit.node(node);
        if !matches!(node, Node::Text { .. }) {
            visit.span(node.span_mut());
            for origin in node.origins_mut() {
                visit.span(&mut origin.span);
            }
        }
        match node {
            Node::Outlet {
                bindings, children, ..
            } => {
                for (parameter, value) in bindings {
                    visit.span(&mut parameter.span);
                    visit.ty(&mut parameter.ty);
                    expression(value, visit);
                }
                nodes(children, visit);
            }
            Node::If {
                condition, yes, no, ..
            } => {
                expression(condition, visit);
                nodes(yes, visit);
                nodes(no, visit);
            }
            Node::Each {
                items,
                key,
                children,
                ..
            } => {
                expression(items, visit);
                expression(key, visit);
                nodes(children, visit);
            }
            Node::Element {
                attributes,
                children,
                ..
            } => {
                for attribute in attributes {
                    visit.span(attribute.span_mut());
                    match attribute {
                        Attribute::Dynamic { value, .. } => expression(value, visit),
                        Attribute::Event { arguments, .. } => {
                            for argument in arguments {
                                expression(argument, visit);
                            }
                        }
                        Attribute::Types { .. }
                        | Attribute::Static { .. }
                        | Attribute::Bind { .. } => (),
                    }
                }
                nodes(children, visit);
            }
            Node::Text { value } => expression(value, visit),
        }
    }
}

pub(crate) fn component_spans(component: &mut Component, visit: &mut impl Visitor) {
    visit.span(&mut component.span);
    for p in &mut component.type_parameters {
        visit.span(&mut p.span);
    }
    parameters(&mut component.props, visit);
    parameters(&mut component.events, visit);
    for slot in &mut component.slots {
        visit.span(&mut slot.span);
        parameters(&mut slot.parameters, visit);
    }
    for state in &mut component.state {
        visit.span(&mut state.field.span);
        visit.ty(&mut state.field.ty);
    }
    references(&mut component.references, visit);
    for default in component.defaults.values_mut() {
        expression(default, visit);
    }
    actions(&mut component.actions, visit);
    for style in &mut component.styles {
        visit.span(&mut style.span);
        visit.span(&mut style.selector_span);
        for span in style
            .property_spans
            .iter_mut()
            .chain(&mut style.media_spans)
            .chain(&mut style.container_spans)
        {
            visit.span(span);
        }
    }
    nodes(&mut component.view, visit);
}

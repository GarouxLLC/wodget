//! Bounded may-flow analysis over resolved dependencies. Traverse backwards
//! from each observable sink, keeping payload and control reachability distinct.
//! Internal cycles (state writes, pending flags) converge by node and mode.
use super::{
    Resolved,
    admission::Plan,
    ports::{Kind, Policy},
};
use crate::{Diagnostic, ast::Span, check::err, ir::*};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(super) struct Sink {
    to: String,
    payload: BTreeSet<String>,
    control: BTreeSet<String>,
}

type Inputs = BTreeSet<String>;
#[derive(Default)]
struct Graph {
    edges: BTreeMap<String, BTreeSet<(String, bool)>>,
    sinks: Inputs,
    calls: Inputs,
    work: usize,
}

fn unsupported(span: Span) -> Diagnostic {
    err(
        "TRANSFER_FLOW",
        "unsupported effect or unbound dependency in transfer review",
    )
    .at_span(span)
}

fn deps(expr: &Expr) -> Result<Inputs, Diagnostic> {
    let mut inputs = expr
        .dependencies
        .iter()
        .map(|(key, dep)| {
            let source = match &dep.source {
                SourceRef::State {
                    scope: None, name, ..
                } => format!("state:{name}"),
                SourceRef::Action { name, .. } => format!("status:{name}"),
                SourceRef::Interaction { event } => format!("event:{event}"),
                SourceRef::Local { .. }
                    if key.starts_with("parameter:") || key.starts_with("result:") =>
                {
                    key.clone()
                }
                _ => return Err(unsupported(expr.span)),
            };
            Ok(if dep.control {
                format!("guard:{source}")
            } else {
                source
            })
        })
        .collect::<Result<Inputs, Diagnostic>>()?;
    // Root dependencies may include the whole row. Pin projections as
    // separate facts so exchanging two fields requires fresh review, even
    // inside a transform, a pure helper or a derived definition.
    let mut pending = vec![expr];
    while let Some(value) = pending.pop() {
        match &value.kind {
            ExprKind::Field(base, field) => {
                if let crate::ast::Type::Record(record) = &base.ty {
                    inputs.insert(format!("projection:{record}.{field}"));
                }
            }
            ExprKind::Derived { name, .. } => {
                inputs.insert(format!("derive:{name}"));
            }
            _ => (),
        }
        crate::language::resolver::push_children(value, &mut pending);
    }
    Ok(inputs)
}

impl Graph {
    fn charge(&mut self, n: usize) -> Result<(), Diagnostic> {
        self.work = self.work.saturating_add(n);
        if self.work > 250_000 {
            return Err(err("TRANSFER_FLOW", "transfer flow work limit exceeded"));
        }
        Ok(())
    }
    fn add(&mut self, to: &str, data: &Inputs, control: &Inputs) -> Result<(), Diagnostic> {
        self.charge(1 + data.len() + control.len())?;
        let edges = self.edges.entry(to.to_owned()).or_default();
        for (inputs, guard) in [(data, false), (control, true)] {
            for n in inputs {
                let alias = n.strip_prefix("guard:");
                edges.insert((alias.unwrap_or(n).to_owned(), guard || alias.is_some()));
            }
        }
        Ok(())
    }
    fn sink(&mut self, to: &str, data: &Inputs, control: &Inputs) -> Result<(), Diagnostic> {
        self.sinks.insert(to.into());
        self.add(to, data, control)
    }
    fn finish(mut self) -> Result<Vec<Sink>, Diagnostic> {
        let mut result = Vec::new();
        for to in std::mem::take(&mut self.sinks) {
            let mut pending = vec![(to.clone(), false)];
            let mut visited = BTreeSet::new();
            let mut payload = Inputs::new();
            let mut control = Inputs::new();
            while let Some((n, guard)) = pending.pop() {
                if !visited.insert((n.clone(), guard)) {
                    continue;
                }
                let count = self.edges.get(&n).map_or(0, BTreeSet::len);
                self.charge(1 + count)?;
                if let Some(edges) = self.edges.get(&n) {
                    pending.extend(edges.iter().map(|(src, c)| (src.clone(), guard || *c)));
                }
                if n.starts_with("parameter:")
                    || n.starts_with("result:")
                    || n.starts_with("trigger:")
                {
                    if count == 0 {
                        return Err(err(
                            "TRANSFER_FLOW",
                            "unbound action argument, result or trigger",
                        ));
                    }
                } else if n != to
                    && !n.starts_with("cancel:")
                    && !n.starts_with("derive:")
                    && (count == 0 || n.starts_with("state:") || n.starts_with("status:"))
                {
                    if guard {
                        control.insert(n);
                    } else {
                        payload.insert(n);
                    }
                }
            }
            result.push(Sink {
                to,
                payload,
                control,
            });
        }
        Ok(result)
    }
}

struct Analysis<'a> {
    picker_handlers: Inputs,
    policy: &'a Policy,
    plan: &'a Plan,
    ir: &'a Resolved,
    graph: Graph,
    sites: &'a mut BTreeMap<String, BTreeSet<String>>,
}

impl Analysis<'_> {
    fn operation(
        &mut self,
        name: &str,
        arg: &Expr,
        guard: &Inputs,
        activation: bool,
    ) -> Result<Inputs, Diagnostic> {
        let port = self
            .policy
            .ports
            .get(name)
            .ok_or_else(|| unsupported(arg.span))?;
        if activation != matches!(port.kind, Kind::Select { .. } | Kind::Save) {
            return Err(err(
                "TRANSFER_ACTIVATION",
                "picker and save require fresh activation. Other operations require settled await",
            )
            .at_span(arg.span));
        }
        self.graph.calls.insert(name.into());
        let inputs = deps(arg)?;
        let mut outcome = Inputs::from([format!("{name}.outcome")]);
        let mut condition = guard.clone();
        // Input choice can also determine dispatch, validity, and timing.
        condition.extend(inputs.clone());
        match &port.kind {
            Kind::Select { file, .. } => {
                let row = port
                    .output
                    .strip_prefix("list<")
                    .and_then(|s| s.strip_suffix('>'))
                    .unwrap_or(&port.output);
                for field in self.policy.records[row].keys() {
                    if field != file {
                        outcome.insert(format!("{name}.{field}"));
                    }
                }
                for fact in ["occurrence", "cancel", "count", "order", "identity"] {
                    outcome.insert(format!("{name}.{fact}"));
                }
                self.graph
                    .sink(&format!("{name}.picker"), &inputs, &condition)?;
                // Host UI is observable even with a constant author view.
                let facts = |fields: &[&str]| {
                    fields
                        .iter()
                        .map(|f| format!("{name}.{f}"))
                        .filter(|f| outcome.contains(f))
                        .collect::<Inputs>()
                };
                self.graph.sink(
                    "host.selection",
                    &facts(&["name", "size", "count", "order", "identity"]),
                    &condition,
                )?;
                self.graph.sink(
                    "host.announcement",
                    &facts(&["occurrence", "cancel", "count", "outcome"]),
                    &condition,
                )?;
                self.graph.sink(
                    "host.capacity",
                    &Inputs::from([format!("{name}.count"), format!("{name}.size")]),
                    &condition,
                )?;
            }
            Kind::Save | Kind::Release | Kind::Read => {
                let mut values = inputs;
                let sink = match port.kind {
                    Kind::Read => {
                        let picker = self.picker()?;
                        let content = format!("{picker}.file_content");
                        values.insert(content.clone());
                        outcome.insert(content);
                        "read"
                    }
                    Kind::Release => {
                        let mut changed = condition.clone();
                        changed.extend(outcome.clone());
                        for sink in [
                            "host.selection",
                            "host.capacity",
                            "host.controls",
                            "host.announcement",
                        ] {
                            self.graph.sink(sink, &Inputs::new(), &changed)?;
                        }
                        "release"
                    }
                    _ => "save",
                };
                self.graph
                    .sink(&format!("{name}.{sink}"), &values, &condition)?;
            }
            Kind::Control(_) | Kind::Upload { .. } => {
                let remote = &self.plan.network[name];
                condition.extend(["principal", "session", "purpose"].map(String::from));
                for (step, fields) in remote.protocol.disclosures() {
                    let dest = format!("{name}.{step}");
                    self.graph
                        .sink(&format!("{dest}.dispatch"), &Inputs::new(), &condition)?;
                    for field in fields {
                        let mut data = Inputs::new();
                        if let Some(picker) = &remote.picker {
                            match field.as_str() {
                                "file_content" | "size" | "media_type" | "name" => {
                                    data.insert(format!("{picker}.{field}"));
                                    data.insert(format!("{picker}.identity"));
                                }
                                "request_id" | "upload_id" | "purpose" => {
                                    data.insert(format!("{name}.{field}"));
                                }
                                _ => {
                                    data = self.field(arg, &field)?;
                                }
                            }
                        } else {
                            data = self.field(arg, &field)?;
                        }
                        self.graph
                            .sink(&format!("{dest}.payload.{field}"), &data, &condition)?;
                    }
                    let status = format!("{dest}.status");
                    condition.insert(status.clone());
                    outcome.insert(status);
                    if step == "prepare" {
                        condition.insert(format!("{name}.descriptor"));
                    }
                }
                outcome.insert(format!("{name}.receipt"));
            }
        }
        outcome.extend(condition);
        Ok(outcome)
    }

    fn picker(&self) -> Result<&str, Diagnostic> {
        self.policy
            .ports
            .iter()
            .find_map(|(n, p)| matches!(p.kind, Kind::Select { .. }).then_some(n.as_str()))
            .ok_or_else(|| err("TRANSFER_PORT", "read requires a picker"))
    }

    fn field(&self, arg: &Expr, name: &str) -> Result<Inputs, Diagnostic> {
        if let ExprKind::Record(fields) = &arg.kind
            && let Some((_, field)) = fields.iter().find(|(n, _)| n == name)
        {
            return deps(field);
        }
        deps(arg)
    }

    fn statements(
        &mut self,
        action: &Action,
        stmts: &[Statement],
        mut guard: Inputs,
    ) -> Result<Inputs, Diagnostic> {
        for s in stmts {
            self.graph.charge(1 + guard.len())?;
            match s {
                Statement::Set {
                    scope: None,
                    path,
                    value,
                    ..
                }
                | Statement::Update {
                    scope: None,
                    path,
                    value,
                    ..
                } => {
                    let state = path.first().ok_or_else(|| unsupported(s.span()))?;
                    // Retained files are the roots of committed picker state.
                    // A branch or transform in the handler can remove a row.
                    if self.picker_handlers.contains(&action.name) {
                        let mut changed = guard.clone();
                        changed.extend(deps(value)?);
                        for sink in [
                            "host.selection",
                            "host.capacity",
                            "host.controls",
                            "host.announcement",
                        ] {
                            self.graph.sink(sink, &Inputs::new(), &changed)?;
                        }
                    }
                    self.graph
                        .add(&format!("state:{state}"), &deps(value)?, &guard)?;
                }
                Statement::Await {
                    operation,
                    name,
                    argument,
                    settled: true,
                    ..
                } => {
                    self.sites
                        .entry(action.name.clone())
                        .or_default()
                        .insert(operation.clone());
                    // Cancellation may suppress later steps within one await.
                    let mut interruptible = guard.clone();
                    interruptible.insert(format!("cancel:{}", action.name));
                    let outcome = self.operation(operation, argument, &interruptible, false)?;
                    if let Some(var) = name {
                        self.graph.add(
                            &format!("result:{}.{var}", action.name),
                            &outcome,
                            &guard,
                        )?;
                    }
                    self.graph
                        .add(&format!("status:{}", action.name), &outcome, &guard)?;
                    guard.extend(outcome);
                    // A cancellation in another action can suppress any
                    // resumed work, irrespective of reads of .pending.
                    guard.insert(format!("cancel:{}", action.name));
                }
                Statement::Match { value, arms, .. } => {
                    let mut branch = guard.clone();
                    branch.extend(deps(value)?);
                    for arm in arms {
                        guard.extend(self.statements(action, &arm.body, branch.clone())?);
                    }
                }
                Statement::If {
                    condition, yes, no, ..
                } => {
                    let mut branch = guard.clone();
                    branch.extend(deps(condition)?);
                    for arm in [yes, no] {
                        guard.extend(self.statements(action, arm, branch.clone())?);
                    }
                }
                Statement::For {
                    items, body, limit, ..
                } => {
                    let mut branch = guard.clone();
                    branch.extend(deps(items)?);
                    // Model iteration n+1 using a back edge, without unrolling.
                    let previous = format!("repeat:{}", self.graph.work);
                    if *limit > 1 {
                        branch.insert(previous.clone());
                    }
                    let after = self.statements(action, body, branch)?;
                    if *limit > 1 {
                        self.graph.add(&previous, &Inputs::new(), &after)?;
                    }
                    guard.extend(after);
                }
                Statement::CancelAction(target, _) => {
                    self.graph
                        .sink(&format!("cancel:{target}"), &Inputs::new(), &guard)?;
                    self.graph
                        .add(&format!("status:{target}"), &Inputs::new(), &guard)?;
                }
                _ => return Err(unsupported(s.span())),
            }
        }
        Ok(guard)
    }

    fn views(&mut self, nodes: &[Node], guard: &Inputs) -> Result<(), Diagnostic> {
        for node in nodes {
            self.graph.charge(1 + guard.len())?;
            match node {
                Node::Fragment { children, .. } => self.views(children, guard)?,
                Node::If {
                    condition, yes, no, ..
                } => {
                    let mut branch = guard.clone();
                    branch.extend(deps(condition)?);
                    self.graph.sink("view", &Inputs::new(), &branch)?;
                    self.views(yes, &branch)?;
                    self.views(no, &branch)?;
                }
                Node::Each {
                    items,
                    key,
                    children,
                    ..
                } => {
                    let mut branch = guard.clone();
                    branch.extend(deps(items)?);
                    branch.extend(deps(key)?);
                    self.graph.sink("view", &Inputs::new(), &branch)?;
                    self.views(children, &branch)?;
                }
                Node::Text { value } => self.graph.sink("view", &deps(value)?, guard)?,
                Node::Element {
                    events,
                    attributes,
                    dynamic,
                    binding,
                    children,
                    ..
                } => {
                    let mut branch = guard.clone();
                    if attributes.get("role").is_some_and(|v| v == "status") {
                        if let [Node::Text { value }] = children.as_slice() {
                            self.graph.sink("host.announcement", &deps(value)?, guard)?;
                        } else {
                            return Err(unsupported(node.span()));
                        }
                    }
                    for expr in dynamic.values() {
                        let data = deps(expr)?;
                        self.graph.sink("view", &data, guard)?;
                        self.graph.sink("host.controls", &data, guard)?;
                        branch.extend(data);
                    }
                    if let Some(b) = binding {
                        self.graph.sink("view", &deps(&b.value)?, guard)?;
                        let name = b.path.first().ok_or_else(|| unsupported(b.span))?;
                        self.graph.add(
                            &format!("state:{name}"),
                            &Inputs::from(["event:input".into()]),
                            &branch,
                        )?;
                    }
                    for (key, event) in events {
                        if event.policy.is_some() {
                            return Err(unsupported(event.span));
                        }
                        let mut trigger = branch.clone();
                        trigger.insert(format!("event:{key}"));
                        let delivery = if let Some(a) = &event.activation {
                            if self
                                .policy
                                .ports
                                .get(&a.operation)
                                .is_some_and(|p| matches!(p.kind, Kind::Select { .. }))
                            {
                                self.picker_handlers.insert(event.action.clone());
                            }
                            if self
                                .policy
                                .ports
                                .get(&a.operation)
                                .is_some_and(|p| matches!(p.kind, Kind::Save))
                                && !matches!(event.arguments.as_slice(), [v] if v.ty == event.payload &&
                                    matches!(&v.kind,ExprKind::Source(SourceRef::Interaction{event}) if event == &format!("activation:{}",a.operation)))
                            {
                                return Err(err(
                                    "TRANSFER_ACTIVATION",
                                    "save requires the exact activation outcome argument",
                                )
                                .at_span(event.span));
                            }
                            let result =
                                self.operation(&a.operation, &a.argument, &trigger, true)?;
                            trigger.extend(result.clone());
                            Some(result)
                        } else {
                            None
                        };
                        let action = self
                            .ir
                            .actions
                            .iter()
                            .find(|a| a.name == event.action)
                            .ok_or_else(|| unsupported(event.span))?;
                        self.graph.add(
                            &format!("trigger:{}", action.name),
                            &Inputs::new(),
                            &trigger,
                        )?;
                        for (p, arg) in action.parameters.iter().zip(&event.arguments) {
                            let mut data = deps(arg)?;
                            if let Some(value) = &delivery {
                                data.extend(value.clone());
                            }
                            self.graph.add(
                                &format!("parameter:{}.{}", action.name, p.name),
                                &data,
                                &trigger,
                            )?;
                        }
                    }
                    self.views(children, &branch)?;
                }
                _ => return Err(unsupported(node.span())),
            }
        }
        Ok(())
    }
}

// Sequential statements add. Mutually exclusive branches take the maximum.
// Stop counting at two, including loops, without unrolling author code.
fn uploads(body: &[Statement], policy: &Policy) -> usize {
    body.iter()
        .map(|s| match s {
            Statement::Await { operation, .. } => {
                usize::from(matches!(policy.ports[operation].kind, Kind::Upload { .. }))
            }
            Statement::Match { arms, .. } => arms
                .iter()
                .map(|arm| uploads(&arm.body, policy))
                .max()
                .unwrap_or(0),
            Statement::If { yes, no, .. } => uploads(yes, policy).max(uploads(no, policy)),
            Statement::For { body, limit, .. } => uploads(body, policy) * (*limit).min(2),
            _ => 0,
        })
        .fold(0, |n, count| (n + count).min(2))
}

pub(super) fn analyze(
    ir: &Resolved,
    policy: &Policy,
    plan: &Plan,
    sites: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<Sink>, Diagnostic> {
    let mut a = Analysis {
        picker_handlers: Inputs::new(),
        ir,
        policy,
        plan,
        graph: Graph::default(),
        sites,
    };
    for d in &ir.derived {
        a.graph.add(
            &format!("derive:{}", d.name),
            &deps(&d.value)?,
            &Inputs::new(),
        )?;
    }
    a.views(&ir.views, &Inputs::new())?;
    for action in &ir.actions {
        let guard = Inputs::from([format!("trigger:{}", action.name)]);
        a.graph
            .add(&format!("status:{}", action.name), &Inputs::new(), &guard)?;
        a.statements(action, &action.body, guard)?;
        if a.sites.contains_key(&action.name) {
            if action.concurrency != crate::ast::Concurrency::Drop
                || action.lifetime != crate::ast::Lifetime::Actor
            {
                return Err(err(
                    "TRANSFER_ACTION",
                    "transfer awaits require concurrency drop lifetime actor",
                )
                .at_span(action.span));
            }
            if uploads(&action.body, policy) > 1 {
                return Err(err("TRANSFER_ACTION", "at most one upload may execute per action. Start a fresh action for another upload").at_span(action.span));
            }
        }
    }
    if !a.graph.calls.iter().eq(policy.ports.keys()) {
        return Err(err(
            "TRANSFER_PORT",
            "every granted operation requires an explicit invocation site",
        ));
    }
    a.graph.finish()
}

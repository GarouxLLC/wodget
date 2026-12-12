//! Encodes real Wodget compiler checked IR (`ir.json` + AST data/operation metadata)
//! into the compact `WIR1` binary IR format executed by `actor_wasm_runtime.wasm`.

use serde::Deserialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use wodget::{
    ast::{self, OperationKind},
    check::Policy as WodgetPolicy,
    values::Scalar,
};

pub const WIR_MAGIC: &[u8; 4] = b"WIR1";
pub const WIR_VERSION: u32 = 2;

fn op_kind_code(kind: OperationKind) -> u8 {
    match kind {
        OperationKind::Query => 0,
        OperationKind::Mutation => 1,
        OperationKind::Stream => 2,
        OperationKind::View => 3,
    }
}

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
        }
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn usize_u32(&mut self, v: usize) -> Result<(), String> {
        let val = u32::try_from(v).map_err(|_| format!("u32 overflow encoding {v}"))?;
        self.u32(val);
        Ok(())
    }

    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn str(&mut self, s: &str) -> Result<(), String> {
        self.usize_u32(s.len())?;
        self.buf.extend_from_slice(s.as_bytes());
        Ok(())
    }

    fn opt<T>(
        &mut self,
        opt: Option<&T>,
        f: impl FnOnce(&mut Self, &T) -> Result<(), String>,
    ) -> Result<(), String> {
        match opt {
            None => {
                self.u8(0);
                Ok(())
            }
            Some(v) => {
                self.u8(1);
                f(self, v)
            }
        }
    }

    fn slice<T>(
        &mut self,
        items: &[T],
        mut f: impl FnMut(&mut Self, &T) -> Result<(), String>,
    ) -> Result<(), String> {
        self.usize_u32(items.len())?;
        for item in items {
            f(self, item)?;
        }
        Ok(())
    }

    fn finish(self) -> Vec<u8> {
        self.buf
    }
}

// ---- Deserialization structs matching `wodget::ir::Program` serde output ----

#[derive(Deserialize)]
struct IrProgram {
    #[serde(default)]
    scalars: BTreeMap<String, Scalar>,
    #[serde(default)]
    functions: Vec<IrFunction>,
    #[serde(default)]
    actors: Vec<IrActor>,
}

#[derive(Deserialize)]
struct IrParam {
    name: String,
}

#[derive(Deserialize)]
struct IrFunction {
    name: String,
    #[serde(default)]
    parameters: Vec<IrParam>,
    body: IrExpr,
}

#[derive(Deserialize)]
struct IrField {
    name: String,
    initial: JsonValue,
}

#[derive(Deserialize)]
struct IrState {
    field: IrField,
}

#[derive(Deserialize)]
struct IrDerived {
    name: String,
    value: IrExpr,
}

#[derive(Deserialize)]
struct IrCacheOptions {
    entries: usize,
    max_bytes: usize,
    stale_ms: usize,
}

#[derive(Deserialize)]
struct IrCursorOptions {
    #[serde(default)]
    revision: Option<String>,
    input: String,
    items: String,
    key: String,
    next: String,
    more: String,
    max_pages: usize,
    max_items: usize,
    max_bytes: usize,
}

#[derive(Deserialize)]
struct IrFamilyOptions {
    key: String,
    max_instances: usize,
}

#[derive(Deserialize, Default)]
struct IrQueryOptions {
    #[serde(default)]
    cache: Option<IrCacheOptions>,
    #[serde(default)]
    cursor: Option<IrCursorOptions>,
    #[serde(default)]
    family: Option<IrFamilyOptions>,
}

#[derive(Deserialize)]
struct IrResource {
    name: String,
    operation: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    options: IrQueryOptions,
    argument: IrExpr,
    #[serde(default)]
    when: Option<IrExpr>,
    #[serde(default)]
    watch: Option<IrExpr>,
    #[serde(default)]
    ready: Option<String>,
}

#[derive(Deserialize)]
struct IrInteraction {
    name: String,
    action: String,
    accept: IrExpr,
}

#[derive(Deserialize)]
struct IrAction {
    name: String,
    #[serde(default)]
    scope: Option<usize>,
    concurrency: String,
    lifetime: String,
    #[serde(default)]
    parameters: Vec<IrParam>,
    #[serde(default)]
    body: Vec<IrStatement>,
}

#[derive(Deserialize, Default)]
struct IrReactivity {
    #[serde(default)]
    resource_order: Vec<String>,
    #[serde(default)]
    data_parents: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Deserialize)]
struct IrActor {
    name: String,
    #[serde(default)]
    reads: Vec<String>,
    #[serde(default)]
    uses: Vec<String>,
    #[serde(default)]
    state: Vec<IrState>,
    #[serde(default)]
    scope_fields: BTreeMap<String, Vec<IrState>>,
    #[serde(default)]
    derived: Vec<IrDerived>,
    #[serde(default)]
    resources: Vec<IrResource>,
    #[serde(default)]
    interactions: Vec<IrInteraction>,
    #[serde(default)]
    actions: Vec<IrAction>,
    #[serde(default)]
    view: Vec<IrNode>,
    #[serde(default)]
    reactivity: IrReactivity,
}

#[derive(Deserialize)]
struct IrMatchArm<T> {
    variant: String,
    #[serde(default)]
    binding: Option<String>,
    body: T,
}

#[derive(Deserialize)]
struct IrCapabilityRef {
    name: String,
    store: String,
    field: String,
}

#[derive(Deserialize)]
enum IrStatement {
    Set {
        #[serde(default)]
        scope: Option<usize>,
        path: Vec<String>,
        value: IrExpr,
    },
    Update {
        #[serde(default)]
        scope: Option<usize>,
        path: Vec<String>,
        binding: String,
        current: IrExpr,
        value: IrExpr,
    },
    If {
        condition: IrExpr,
        yes: Vec<IrStatement>,
        no: Vec<IrStatement>,
    },
    Match {
        value: IrExpr,
        arms: Vec<IrMatchArm<Vec<IrStatement>>>,
    },
    For {
        binding: String,
        items: IrExpr,
        limit: usize,
        body: Vec<IrStatement>,
    },
    Await {
        settled: bool,
        effect: OperationKind,
        #[serde(default)]
        name: Option<String>,
        operation: String,
        argument: IrExpr,
    },
    Refresh(String, serde::de::IgnoredAny),
    Cancel(String, serde::de::IgnoredAny),
    CancelAction(String, serde::de::IgnoredAny),
    ResourceCommand {
        command: String,
        name: String,
        #[serde(default)]
        key: Option<IrExpr>,
    },
    Invalidate {
        query: String,
        input: String,
        result: String,
        predicate: IrExpr,
        targets: Vec<String>,
    },
    Invoke {
        capability: IrCapabilityRef,
        argument: IrExpr,
    },
    InvokeUpdate {
        capability: IrCapabilityRef,
        binding: String,
        current: IrExpr,
        value: IrExpr,
    },
    Emit {
        binding: String,
        #[serde(default)]
        target: Option<String>,
        argument: IrExpr,
        #[serde(default)]
        arguments: Vec<IrExpr>,
    },
}

#[derive(Deserialize)]
struct IrExpr {
    kind: IrExprKind,
    ty: JsonValue,
}

impl IrExpr {
    fn is_option_ty(&self) -> bool {
        self.ty
            .as_object()
            .is_some_and(|m| m.contains_key("option"))
    }
}

#[derive(Deserialize)]
enum IrSourceRef {
    State {
        #[serde(default)]
        scope: Option<usize>,
        index: usize,
        name: String,
    },
    Local {
        name: String,
    },
    Resource {
        name: String,
        member: String,
    },
    Action {
        name: String,
        member: String,
    },
    Data {
        store: String,
        field: String,
    },
    Interaction {
        event: String,
    },
}

#[derive(Deserialize)]
enum IrExprKind {
    Literal(JsonValue),
    Source(IrSourceRef),
    Derived {
        index: usize,
        name: String,
    },
    Binary(String, Box<IrExpr>, Box<IrExpr>),
    Unary(String, Box<IrExpr>),
    If(Box<IrExpr>, Box<IrExpr>, Box<IrExpr>),
    Length(Box<IrExpr>),
    Record(Vec<(String, IrExpr)>),
    List(Vec<IrExpr>),
    Field(Box<IrExpr>, String),
    Call(String, Vec<IrExpr>),
    UserCall {
        name: String,
        arguments: Vec<IrExpr>,
    },
    Let {
        bindings: Vec<(String, IrExpr)>,
        body: Box<IrExpr>,
    },
    Match {
        value: Box<IrExpr>,
        arms: Vec<IrMatchArm<IrExpr>>,
    },
    Transform {
        name: String,
        items: Box<IrExpr>,
        binding: String,
        body: Box<IrExpr>,
    },
    PairTransform {
        name: String,
        items: Box<IrExpr>,
        #[serde(default)]
        other: Option<Box<IrExpr>>,
        first: String,
        second: String,
        body: Box<IrExpr>,
    },
    Fold {
        items: Box<IrExpr>,
        initial: Box<IrExpr>,
        accumulator: String,
        binding: String,
        body: Box<IrExpr>,
    },
    Reference {
        #[serde(default)]
        owner: Option<Box<IrExpr>>,
        declaration: usize,
        #[serde(default)]
        key: Option<Box<IrExpr>>,
    },
}

#[derive(Deserialize)]
struct IrBinding {
    property: String,
    path: Vec<String>,
    value: IrExpr,
}

#[derive(Deserialize)]
struct IrEvent {
    #[serde(default)]
    policy: Option<[IrExpr; 2]>,
    action: String,
    #[serde(default)]
    arguments: Vec<IrExpr>,
}

#[derive(Deserialize)]
struct IrReferenceAlias {
    consumer: IrExpr,
    exported: IrExpr,
}

#[derive(Deserialize)]
enum IrNode {
    Text {
        value: IrExpr,
    },
    Element {
        tag: String,
        #[serde(default)]
        attributes: BTreeMap<String, String>,
        #[serde(default)]
        binding: Option<IrBinding>,
        #[serde(default)]
        events: BTreeMap<String, IrEvent>,
        #[serde(default)]
        dynamic: BTreeMap<String, IrExpr>,
        #[serde(default)]
        children: Vec<IrNode>,
    },
    If {
        condition: IrExpr,
        #[serde(default)]
        yes: Vec<IrNode>,
        #[serde(default)]
        no: Vec<IrNode>,
    },
    Each {
        items: IrExpr,
        name: String,
        key: IrExpr,
        #[serde(default)]
        children: Vec<IrNode>,
    },
    Fragment {
        #[serde(default)]
        children: Vec<IrNode>,
    },
    Scope {
        name: String,
        instance: usize,
        #[serde(default)]
        reference_aliases: Vec<IrReferenceAlias>,
        #[serde(default)]
        children: Vec<IrNode>,
    },
    Slot {
        name: String,
        #[serde(default)]
        fallback: Vec<IrNode>,
    },
    Host {
        operation: String,
        argument: IrExpr,
        event: Box<IrEvent>,
        #[serde(default)]
        reference: Option<IrExpr>,
        #[serde(default)]
        attributes: BTreeMap<String, String>,
    },
}

// ---- Encoding helpers matching `WIR1` spec ----

fn encode_json_value(w: &mut BinWriter, val: &JsonValue) -> Result<(), String> {
    match val {
        JsonValue::Null => {
            w.u8(0);
            Ok(())
        }
        JsonValue::Bool(b) => {
            w.u8(1);
            w.bool(*b);
            Ok(())
        }
        JsonValue::Number(n) => {
            w.u8(2);
            w.f64(n.as_f64().unwrap_or(0.0));
            Ok(())
        }
        JsonValue::String(s) => {
            w.u8(3);
            w.str(s)
        }
        JsonValue::Array(items) => {
            w.u8(4);
            w.slice(items, encode_json_value)
        }
        JsonValue::Object(map) => {
            w.u8(5);
            w.usize_u32(map.len())?;
            for (k, v) in map {
                w.str(k)?;
                encode_json_value(w, v)?;
            }
            Ok(())
        }
    }
}

fn encode_ast_value(w: &mut BinWriter, val: &ast::Value) -> Result<(), String> {
    let json =
        serde_json::to_value(val).map_err(|e| format!("failed to convert ast value: {e}"))?;
    encode_json_value(w, &json)
}

fn encode_scalar(w: &mut BinWriter, s: &Scalar) -> Result<(), String> {
    match s {
        Scalar::Json => {
            w.u8(0);
            Ok(())
        }
        Scalar::Text {
            max_utf8_bytes,
            max_utf16_units,
        } => {
            w.u8(1);
            w.usize_u32(*max_utf8_bytes)?;
            w.opt(max_utf16_units.as_ref(), |w, &u| w.usize_u32(u))
        }
        Scalar::Integer { bits, signed } => {
            w.u8(2);
            w.u8(*bits);
            w.bool(*signed);
            Ok(())
        }
        Scalar::Decimal { precision, scale } => {
            w.u8(3);
            w.u16(*precision);
            w.u16(*scale);
            Ok(())
        }
        Scalar::Date => {
            w.u8(4);
            Ok(())
        }
        Scalar::Instant => {
            w.u8(5);
            Ok(())
        }
        Scalar::Uuid => {
            w.u8(6);
            Ok(())
        }
        Scalar::Enum { values } => {
            w.u8(7);
            w.slice(values, |w, v| w.str(v))
        }
    }
}

fn binary_op_code(op: &str) -> Result<u8, String> {
    match op {
        "Add" => Ok(0),
        "Subtract" => Ok(1),
        "Multiply" => Ok(2),
        "Divide" => Ok(3),
        "Equal" => Ok(4),
        "NotEqual" => Ok(5),
        "Less" => Ok(6),
        "LessEqual" => Ok(7),
        "Greater" => Ok(8),
        "GreaterEqual" => Ok(9),
        "And" => Ok(10),
        "Or" => Ok(11),
        other => Err(format!("unknown BinaryOp `{other}`")),
    }
}

fn unary_op_code(op: &str) -> Result<u8, String> {
    match op {
        "Not" => Ok(0),
        "Negate" => Ok(1),
        other => Err(format!("unknown UnaryOp `{other}`")),
    }
}

fn encode_arm<T>(
    w: &mut BinWriter,
    arm: &IrMatchArm<T>,
    encode_body: impl FnOnce(&mut BinWriter, &T) -> Result<(), String>,
) -> Result<(), String> {
    let is_default = arm.variant == "_";
    w.bool(is_default);
    if !is_default {
        w.str(&arm.variant)?;
    }
    w.opt(arm.binding.as_ref(), |w, b| w.str(b))?;
    encode_body(w, &arm.body)
}

fn encode_expr(w: &mut BinWriter, expr: &IrExpr) -> Result<(), String> {
    match &expr.kind {
        IrExprKind::Literal(val) => {
            w.u8(0);
            encode_json_value(w, val)
        }
        IrExprKind::Source(src) => match src {
            IrSourceRef::State { scope, index, name } => {
                w.u8(1);
                w.opt(scope.as_ref(), |w, &s| w.usize_u32(s))?;
                w.usize_u32(*index)?;
                w.str(name)
            }
            IrSourceRef::Local { name } => {
                w.u8(2);
                w.str(name)
            }
            IrSourceRef::Resource { name, member } => {
                w.u8(3);
                w.str(name)?;
                w.str(member)
            }
            IrSourceRef::Action { name, member } => {
                w.u8(4);
                w.str(name)?;
                w.str(member)
            }
            IrSourceRef::Data { store, field } => {
                w.u8(5);
                w.str(store)?;
                w.str(field)
            }
            IrSourceRef::Interaction { event } => {
                w.u8(6);
                w.str(event)
            }
        },
        IrExprKind::Derived { index, name } => {
            w.u8(7);
            w.usize_u32(*index)?;
            w.str(name)
        }
        IrExprKind::Binary(op, l, r) => {
            w.u8(8);
            w.u8(binary_op_code(op)?);
            encode_expr(w, l)?;
            encode_expr(w, r)
        }
        IrExprKind::Unary(op, inner) => {
            w.u8(9);
            w.u8(unary_op_code(op)?);
            encode_expr(w, inner)
        }
        IrExprKind::If(c, y, n) => {
            w.u8(10);
            encode_expr(w, c)?;
            encode_expr(w, y)?;
            encode_expr(w, n)
        }
        IrExprKind::Length(inner) => {
            w.u8(11);
            encode_expr(w, inner)
        }
        IrExprKind::Record(fields) => {
            w.u8(12);
            w.slice(fields, |w, (k, v)| {
                w.str(k)?;
                encode_expr(w, v)
            })
        }
        IrExprKind::List(items) => {
            w.u8(13);
            w.slice(items, encode_expr)
        }
        IrExprKind::Field(target, name) => {
            w.u8(14);
            encode_expr(w, target)?;
            w.str(name)
        }
        IrExprKind::Call(name, args) => {
            w.u8(15);
            w.str(name)?;
            w.slice(args, encode_expr)
        }
        IrExprKind::UserCall { name, arguments } => {
            w.u8(16);
            w.str(name)?;
            w.slice(arguments, encode_expr)
        }
        IrExprKind::Let { bindings, body } => {
            w.u8(17);
            w.slice(bindings, |w, (k, v)| {
                w.str(k)?;
                encode_expr(w, v)
            })?;
            encode_expr(w, body)
        }
        IrExprKind::Match { value, arms } => {
            w.u8(18);
            w.bool(value.is_option_ty());
            encode_expr(w, value)?;
            w.slice(arms, |w, arm| encode_arm(w, arm, encode_expr))
        }
        IrExprKind::Transform {
            name,
            items,
            binding,
            body,
        } => {
            w.u8(19);
            w.str(name)?;
            encode_expr(w, items)?;
            w.str(binding)?;
            encode_expr(w, body)
        }
        IrExprKind::PairTransform {
            name,
            items,
            other,
            first,
            second,
            body,
        } => {
            w.u8(20);
            w.str(name)?;
            encode_expr(w, items)?;
            w.opt(other.as_deref(), encode_expr)?;
            w.str(first)?;
            w.str(second)?;
            encode_expr(w, body)
        }
        IrExprKind::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            w.u8(21);
            encode_expr(w, items)?;
            encode_expr(w, initial)?;
            w.str(accumulator)?;
            w.str(binding)?;
            encode_expr(w, body)
        }
        IrExprKind::Reference {
            owner,
            declaration,
            key,
        } => {
            w.u8(22);
            w.opt(owner.as_deref(), encode_expr)?;
            w.usize_u32(*declaration)?;
            w.opt(key.as_deref(), encode_expr)
        }
    }
}

fn encode_stmt(w: &mut BinWriter, stmt: &IrStatement) -> Result<(), String> {
    match stmt {
        IrStatement::Set { scope, path, value } => {
            w.u8(0);
            w.opt(scope.as_ref(), |w, &s| w.usize_u32(s))?;
            w.slice(path, |w, p| w.str(p))?;
            encode_expr(w, value)
        }
        IrStatement::Update {
            scope,
            path,
            binding,
            current,
            value,
        } => {
            w.u8(1);
            w.opt(scope.as_ref(), |w, &s| w.usize_u32(s))?;
            w.slice(path, |w, p| w.str(p))?;
            w.str(binding)?;
            encode_expr(w, current)?;
            encode_expr(w, value)
        }
        IrStatement::If { condition, yes, no } => {
            w.u8(2);
            encode_expr(w, condition)?;
            w.slice(yes, encode_stmt)?;
            w.slice(no, encode_stmt)
        }
        IrStatement::Match { value, arms } => {
            w.u8(3);
            w.bool(value.is_option_ty());
            encode_expr(w, value)?;
            w.slice(arms, |w, arm| {
                encode_arm(w, arm, |w, body| w.slice(body, encode_stmt))
            })
        }
        IrStatement::For {
            binding,
            items,
            limit,
            body,
        } => {
            w.u8(4);
            w.str(binding)?;
            encode_expr(w, items)?;
            w.usize_u32(*limit)?;
            w.slice(body, encode_stmt)
        }
        IrStatement::Await {
            settled,
            effect,
            name,
            operation,
            argument,
        } => {
            w.u8(5);
            w.bool(*settled);
            w.u8(op_kind_code(*effect));
            w.opt(name.as_ref(), |w, n| w.str(n))?;
            w.str(operation)?;
            encode_expr(w, argument)
        }
        IrStatement::Refresh(name, _) => {
            w.u8(6);
            w.str(name)
        }
        IrStatement::Cancel(name, _) => {
            w.u8(7);
            w.str(name)
        }
        IrStatement::CancelAction(name, _) => {
            w.u8(8);
            w.str(name)
        }
        IrStatement::ResourceCommand { command, name, key } => {
            w.u8(9);
            w.str(command)?;
            w.str(name)?;
            w.opt(key.as_ref(), encode_expr)
        }
        IrStatement::Invalidate {
            query,
            input,
            result,
            predicate,
            targets,
        } => {
            w.u8(10);
            w.str(query)?;
            w.str(input)?;
            w.str(result)?;
            encode_expr(w, predicate)?;
            w.slice(targets, |w, t| w.str(t))
        }
        IrStatement::Invoke {
            capability,
            argument,
        } => {
            w.u8(11);
            w.str(&capability.name)?;
            w.str(&capability.store)?;
            w.str(&capability.field)?;
            encode_expr(w, argument)
        }
        IrStatement::InvokeUpdate {
            capability,
            binding,
            current,
            value,
        } => {
            w.u8(12);
            w.str(&capability.name)?;
            w.str(&capability.store)?;
            w.str(&capability.field)?;
            w.str(binding)?;
            encode_expr(w, current)?;
            encode_expr(w, value)
        }
        IrStatement::Emit {
            binding,
            target,
            argument,
            arguments,
        } => {
            w.u8(13);
            w.str(binding)?;
            w.opt(target.as_ref(), |w, t| w.str(t))?;
            encode_expr(w, argument)?;
            w.slice(arguments, encode_expr)
        }
    }
}

fn encode_event_body(w: &mut BinWriter, ev: &IrEvent) -> Result<(), String> {
    w.str(&ev.action)?;
    w.slice(&ev.arguments, encode_expr)?;
    w.opt(ev.policy.as_ref(), |w, [prevent, stop]| {
        encode_expr(w, prevent)?;
        encode_expr(w, stop)
    })
}

fn encode_node(w: &mut BinWriter, node: &IrNode) -> Result<(), String> {
    match node {
        IrNode::Text { value } => {
            w.u8(0);
            encode_expr(w, value)
        }
        IrNode::Element {
            tag,
            attributes,
            binding,
            events,
            dynamic,
            children,
        } => {
            w.u8(1);
            w.str(tag)?;
            w.usize_u32(attributes.len())?;
            for (k, v) in attributes {
                w.str(k)?;
                w.str(v)?;
            }
            w.opt(binding.as_ref(), |w, b| {
                w.str(&b.property)?;
                w.slice(&b.path, |w, p| w.str(p))?;
                encode_expr(w, &b.value)
            })?;
            w.usize_u32(events.len())?;
            for (name, ev) in events {
                w.str(name)?;
                encode_event_body(w, ev)?;
            }
            w.usize_u32(dynamic.len())?;
            for (name, expr) in dynamic {
                w.str(name)?;
                encode_expr(w, expr)?;
            }
            w.slice(children, encode_node)
        }
        IrNode::If { condition, yes, no } => {
            w.u8(2);
            encode_expr(w, condition)?;
            w.slice(yes, encode_node)?;
            w.slice(no, encode_node)
        }
        IrNode::Each {
            items,
            name,
            key,
            children,
        } => {
            w.u8(3);
            encode_expr(w, items)?;
            w.str(name)?;
            encode_expr(w, key)?;
            w.slice(children, encode_node)
        }
        IrNode::Fragment { children } => {
            w.u8(4);
            w.slice(children, encode_node)
        }
        IrNode::Scope {
            name,
            instance,
            reference_aliases,
            children,
        } => {
            w.u8(5);
            w.str(name)?;
            w.usize_u32(*instance)?;
            w.slice(reference_aliases, |w, alias| {
                encode_expr(w, &alias.consumer)?;
                encode_expr(w, &alias.exported)
            })?;
            w.slice(children, encode_node)
        }
        IrNode::Slot { name, fallback } => {
            w.u8(6);
            w.str(name)?;
            w.slice(fallback, encode_node)
        }
        IrNode::Host {
            operation,
            argument,
            event,
            reference,
            attributes,
        } => {
            w.u8(7);
            w.str(operation)?;
            encode_expr(w, argument)?;
            encode_event_body(w, event)?;
            w.opt(reference.as_ref(), encode_expr)?;
            w.usize_u32(attributes.len())?;
            for (k, v) in attributes {
                w.str(k)?;
                w.str(v)?;
            }
            Ok(())
        }
    }
}

fn concurrency_code(s: &str) -> Result<u8, String> {
    match s {
        "drop" => Ok(0),
        "latest" => Ok(1),
        "queue" => Ok(2),
        "parallel" => Ok(3),
        other => Err(format!("unknown concurrency `{other}`")),
    }
}

fn lifetime_code(s: &str) -> Result<u8, String> {
    match s {
        "scope" => Ok(0),
        "actor" => Ok(1),
        other => Err(format!("unknown lifetime `{other}`")),
    }
}

/// Encodes a checked Wodget `ir.json` + AST/policy metadata into a `WIR1` binary buffer.
pub fn encode_wir(
    ir_json: &str,
    program: &ast::Program,
    policy: &WodgetPolicy,
) -> Result<Vec<u8>, String> {
    let ir: IrProgram =
        serde_json::from_str(ir_json).map_err(|e| format!("failed to parse ir.json: {e}"))?;

    let mut w = BinWriter::new();
    w.buf.extend_from_slice(WIR_MAGIC);
    w.u32(WIR_VERSION);

    // 1. scalars: Vec<(str, ScalarSpec)>
    w.usize_u32(ir.scalars.len())?;
    for (name, spec) in &ir.scalars {
        w.str(name)?;
        encode_scalar(&mut w, spec)?;
    }

    // 2. operations: Vec<OpSpec>
    let mut op_kinds: BTreeMap<String, u8> = BTreeMap::new();
    w.usize_u32(policy.operations.len())?;
    for (name, op) in &policy.operations {
        let kind = op_kind_code(op.kind);
        op_kinds.insert(name.clone(), kind);
        w.str(name)?;
        w.u8(kind);
        w.slice(&op.invalidates, |w, inv| {
            w.slice(&inv.queries, |w, q| w.str(q))?;
            w.opt(inv.when.as_ref(), |w, when| w.str(when))
        })?;
    }

    // 3. data_stores: Vec<(str, Vec<(str, Value)>)>
    w.slice(&program.data, |w, store| {
        w.str(&store.name)?;
        w.slice(&store.fields, |w, field| {
            w.str(&field.name)?;
            encode_ast_value(w, &field.initial)
        })
    })?;

    // 4. functions: Vec<(str, Vec<str>, Expr)>
    w.slice(&ir.functions, |w, func| {
        w.str(&func.name)?;
        w.slice(&func.parameters, |w, p| w.str(&p.name))?;
        encode_expr(w, &func.body)
    })?;

    // 5. actors: Vec<Actor>
    w.slice(&ir.actors, |w, actor| {
        w.str(&actor.name)?;
        w.slice(&actor.reads, |w, r| w.str(r))?;
        w.slice(&actor.uses, |w, u| w.str(u))?;

        // state: Vec<(str, Value)>
        w.slice(&actor.state, |w, st| {
            w.str(&st.field.name)?;
            encode_json_value(w, &st.field.initial)
        })?;

        // scope_fields: Vec<(u32, Vec<(str, Value)>)> sorted by numeric UseId
        let mut parsed_scopes: Vec<(u32, &[IrState])> =
            Vec::with_capacity(actor.scope_fields.len());
        for (k, v) in &actor.scope_fields {
            let id: u32 = k
                .parse()
                .map_err(|e| format!("invalid scope_fields key `{k}`: {e}"))?;
            parsed_scopes.push((id, v.as_slice()));
        }
        parsed_scopes.sort_by_key(|(id, _)| *id);
        w.slice(&parsed_scopes, |w, (id, fields)| {
            w.u32(*id);
            w.slice(fields, |w, st| {
                w.str(&st.field.name)?;
                encode_json_value(w, &st.field.initial)
            })
        })?;

        // derived: Vec<(str, Expr)>
        w.slice(&actor.derived, |w, d| {
            w.str(&d.name)?;
            encode_expr(w, &d.value)
        })?;

        // resources: Vec<Resource>
        w.slice(&actor.resources, |w, res| {
            w.str(&res.name)?;
            w.str(&res.operation)?;
            let kind = op_kinds.get(&res.operation).copied().unwrap_or(0);
            w.u8(kind);
            w.opt(res.query.as_ref(), |w, q| w.str(q))?;
            encode_expr(w, &res.argument)?;
            w.opt(res.when.as_ref(), encode_expr)?;
            w.opt(res.watch.as_ref(), encode_expr)?;
            w.opt(res.ready.as_ref(), |w, r| w.str(r))?;
            w.opt(res.options.family.as_ref(), |w, fam| {
                w.str(&fam.key)?;
                w.usize_u32(fam.max_instances)
            })?;
            w.opt(res.options.cursor.as_ref(), |w, cur| {
                w.opt(cur.revision.as_ref(), |w, r| w.str(r))?;
                w.str(&cur.input)?;
                w.str(&cur.items)?;
                w.str(&cur.key)?;
                w.str(&cur.next)?;
                w.str(&cur.more)?;
                w.usize_u32(cur.max_pages)?;
                w.usize_u32(cur.max_items)?;
                w.usize_u32(cur.max_bytes)
            })?;
            w.opt(res.options.cache.as_ref(), |w, c| {
                w.usize_u32(c.entries)?;
                w.usize_u32(c.max_bytes)?;
                w.usize_u32(c.stale_ms)
            })?;
            let parents: Vec<&String> = actor
                .reactivity
                .data_parents
                .get(&res.name)
                .map(|s| s.iter().collect())
                .unwrap_or_default();
            w.slice(&parents, |w, p| w.str(p))
        })?;

        // resource_order: Vec<str>
        w.slice(&actor.reactivity.resource_order, |w, name| w.str(name))?;

        // interactions: Vec<(name, action, accept)>
        w.slice(&actor.interactions, |w, inter| {
            w.str(&inter.name)?;
            w.str(&inter.action)?;
            encode_expr(w, &inter.accept)
        })?;

        // actions
        w.slice(&actor.actions, |w, act| {
            w.str(&act.name)?;
            w.opt(act.scope.as_ref(), |w, &s| w.usize_u32(s))?;
            w.u8(concurrency_code(&act.concurrency)?);
            w.u8(lifetime_code(&act.lifetime)?);
            w.slice(&act.parameters, |w, p| w.str(&p.name))?;
            w.slice(&act.body, encode_stmt)
        })?;

        // view: Vec<Node>
        w.slice(&actor.view, encode_node)
    })?;

    // 6. style_params: Vec<(str, str)> (WIR v2 trailing section)
    let style_params: BTreeMap<&str, &str> = program
        .styles
        .iter()
        .filter_map(|s| s.parameter.as_ref())
        .map(|p| (p.name.as_str(), p.unit.as_str()))
        .collect();
    w.usize_u32(style_params.len())?;
    for (name, unit) in style_params {
        w.str(name)?;
        w.str(unit)?;
    }

    Ok(w.finish())
}

//! JavaScript expressions, actor code, runtime configuration and bootstrap.
use crate::{
    ast::{BinaryOp, UnaryOp},
    check::Checked,
    ir::{Actor, Expr, ExprKind, SourceRef},
};
use serde_json::{Value as Json, json};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Default)]
struct TypeInterner {
    entries: Vec<String>,
    indices: BTreeMap<String, usize>,
    counts: Vec<usize>,
    uses_thunk: bool,
    uses_cat: bool,
    uses_app: bool,
    uses_math: bool,
    uses_trunc: bool,
    uses_conversions: bool,
    used_fns: std::collections::BTreeSet<String>,
    fn_lazy_params: BTreeMap<String, Vec<bool>>,
    active_lazy_params: std::collections::BTreeSet<String>,
    has_shared: bool,
    derived_has_call: Vec<bool>,
}

const MATH_HELPER: &str = "(op,...a)=>{const f=()=>{throw Object.assign(new Error('MATH_DOMAIN'),{code:'MATH_DOMAIN'});};if(!a.every(Number.isFinite))f();let r;switch(op){case'abs':r=Math.abs(a[0]);break;case'floor':r=Math.floor(a[0]);break;case'ceil':r=Math.ceil(a[0]);break;case'min':r=Math.min(a[0],a[1]);break;case'max':r=Math.max(a[0],a[1]);break;case'clamp':if(a[1]>a[2])f();r=Math.min(Math.max(a[0],a[1]),a[2]);break;case'sqrt':if(a[0]<0)f();r=Math.sqrt(a[0]);break;case'pow':r=Math.pow(a[0],a[1]);break;case'log':if(a[0]<=0)f();r=Math.log(a[0]);break;case'log10':if(a[0]<=0)f();r=Math.log10(a[0]);break;case'exp':r=Math.exp(a[0]);break;case'sin':r=Math.sin(a[0]);break;case'cos':r=Math.cos(a[0]);break;case'tan':r=Math.tan(a[0]);break;case'atan2':r=Math.atan2(a[0],a[1]);break;default:f();}if(!Number.isFinite(r))f();return r;}";

const MATH_HELPER_TRUNC: &str = "(op,...a)=>{const f=()=>{throw Object.assign(new Error('MATH_DOMAIN'),{code:'MATH_DOMAIN'});};if(!a.every(Number.isFinite))f();let r;switch(op){case'abs':r=Math.abs(a[0]);break;case'floor':r=Math.floor(a[0]);break;case'ceil':r=Math.ceil(a[0]);break;case'trunc':r=Math.trunc(a[0]);if(r===0)r=0;break;case'min':r=Math.min(a[0],a[1]);break;case'max':r=Math.max(a[0],a[1]);break;case'clamp':if(a[1]>a[2])f();r=Math.min(Math.max(a[0],a[1]),a[2]);break;case'sqrt':if(a[0]<0)f();r=Math.sqrt(a[0]);break;case'pow':r=Math.pow(a[0],a[1]);break;case'log':if(a[0]<=0)f();r=Math.log(a[0]);break;case'log10':if(a[0]<=0)f();r=Math.log10(a[0]);break;case'exp':r=Math.exp(a[0]);break;case'sin':r=Math.sin(a[0]);break;case'cos':r=Math.cos(a[0]);break;case'tan':r=Math.tan(a[0]);break;case'atan2':r=Math.atan2(a[0],a[1]);break;default:f();}if(!Number.isFinite(r))f();return r;}";

fn expr_reaches_user_call(e: &Expr, derived_has_call: &[bool]) -> bool {
    match &e.kind {
        ExprKind::UserCall { .. } => true,
        ExprKind::Derived { index, .. } => derived_has_call.get(*index).copied().unwrap_or(false),
        ExprKind::Let { bindings, body } => {
            bindings
                .iter()
                .any(|(_, v)| expr_reaches_user_call(v, derived_has_call))
                || expr_reaches_user_call(body, derived_has_call)
        }
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
            expr_reaches_user_call(a, derived_has_call)
        }
        ExprKind::Binary(_, a, b)
        | ExprKind::Transform {
            items: a, body: b, ..
        } => {
            expr_reaches_user_call(a, derived_has_call)
                || expr_reaches_user_call(b, derived_has_call)
        }
        ExprKind::If(a, b, c)
        | ExprKind::Fold {
            items: a,
            initial: b,
            body: c,
            ..
        } => {
            expr_reaches_user_call(a, derived_has_call)
                || expr_reaches_user_call(b, derived_has_call)
                || expr_reaches_user_call(c, derived_has_call)
        }
        ExprKind::PairTransform {
            items, other, body, ..
        } => {
            expr_reaches_user_call(items, derived_has_call)
                || other
                    .as_deref()
                    .is_some_and(|o| expr_reaches_user_call(o, derived_has_call))
                || expr_reaches_user_call(body, derived_has_call)
        }
        ExprKind::Record(fields) => fields
            .iter()
            .any(|(_, v)| expr_reaches_user_call(v, derived_has_call)),
        ExprKind::List(items) | ExprKind::Call(_, items) => items
            .iter()
            .any(|v| expr_reaches_user_call(v, derived_has_call)),
        ExprKind::Match { value, arms } => {
            expr_reaches_user_call(value, derived_has_call)
                || arms
                    .iter()
                    .any(|a| expr_reaches_user_call(&a.body, derived_has_call))
        }
        ExprKind::Reference { owner, key, .. } => {
            owner
                .as_deref()
                .is_some_and(|o| expr_reaches_user_call(o, derived_has_call))
                || key
                    .as_deref()
                    .is_some_and(|k| expr_reaches_user_call(k, derived_has_call))
        }
        ExprKind::Literal(_) | ExprKind::Source(_) => false,
    }
}

fn expr_has_user_call(e: &Expr) -> bool {
    expr_reaches_user_call(e, &[])
}

fn stmts_have_user_call(stmts: &[crate::ir::Statement]) -> bool {
    use crate::ir::Statement as S;
    stmts.iter().any(|s| match s {
        S::Emit {
            argument,
            arguments,
            ..
        } => expr_has_user_call(argument) || arguments.iter().any(expr_has_user_call),
        S::For { items, body, .. } => expr_has_user_call(items) || stmts_have_user_call(body),
        S::InvokeUpdate { current, value, .. } | S::Update { current, value, .. } => {
            expr_has_user_call(current) || expr_has_user_call(value)
        }
        S::Set { value, .. }
        | S::Invoke {
            argument: value, ..
        }
        | S::Await {
            argument: value, ..
        } => expr_has_user_call(value),
        S::Match { value, arms, .. } => {
            expr_has_user_call(value) || arms.iter().any(|a| stmts_have_user_call(&a.body))
        }
        S::ResourceCommand { key, .. } => key.as_ref().is_some_and(expr_has_user_call),
        S::Invalidate { predicate, .. } => expr_has_user_call(predicate),
        S::If {
            condition, yes, no, ..
        } => expr_has_user_call(condition) || stmts_have_user_call(yes) || stmts_have_user_call(no),
        S::CancelAction(_, _) | S::Cancel(_, _) | S::Refresh(_, _) => false,
    })
}

fn slots_have_user_call(slots: &[super::lowering::Slot]) -> bool {
    use super::lowering::Slot;
    slots.iter().any(|s| match s {
        Slot::Value(e) => expr_has_user_call(e),
        Slot::Scope(_, b) => slots_have_user_call(&b.values),
        Slot::If(c, y, n) => {
            expr_has_user_call(c)
                || slots_have_user_call(&y.values)
                || slots_have_user_call(&n.values)
        }
        Slot::Each(items, _, key, body) => {
            expr_has_user_call(items)
                || expr_has_user_call(key)
                || slots_have_user_call(&body.values)
        }
    })
}

fn actor_has_user_call(
    a: &Actor,
    lowered: &super::lowering::LoweredTemplate,
    surfaces: Option<&[(String, super::lowering::LoweredTemplate)]>,
    shared_events: Option<&[super::lowering::EventCode]>,
) -> bool {
    a.derived.iter().any(|d| expr_has_user_call(&d.value))
        || a.resources.iter().any(|r| {
            expr_has_user_call(&r.argument)
                || r.when.as_ref().is_some_and(expr_has_user_call)
                || r.watch.as_ref().is_some_and(expr_has_user_call)
        })
        || a.interactions.iter().any(|i| expr_has_user_call(&i.accept))
        || a.actions.iter().any(|act| stmts_have_user_call(&act.body))
        || slots_have_user_call(&lowered.values)
        || surfaces.is_some_and(|list| list.iter().any(|(_, l)| slots_have_user_call(&l.values)))
        || shared_events
            .unwrap_or(&lowered.events)
            .iter()
            .any(|e| e.arguments.iter().any(expr_has_user_call))
}

fn reaches_user_call(e: &Expr) -> bool {
    ACTOR_TYPES.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|i| i.has_shared && expr_reaches_user_call(e, &i.derived_has_call))
    })
}

fn wrap_eval_if(needs_run: bool, code: String) -> String {
    if needs_run {
        format!("$run(()=>({code}))")
    } else {
        code
    }
}

fn top_expr(e: &Expr) -> String {
    wrap_eval_if(reaches_user_call(e), expr(e))
}

fn ir_must_eval(e: &Expr, param: &str, fn_lazy_params: &BTreeMap<String, Vec<bool>>) -> bool {
    match &e.kind {
        ExprKind::Source(SourceRef::Local { name }) => name == param,
        ExprKind::Unary(_, a) | ExprKind::Length(a) | ExprKind::Field(a, _) => {
            ir_must_eval(a, param, fn_lazy_params)
        }
        ExprKind::Binary(BinaryOp::And | BinaryOp::Or, a, _) => {
            ir_must_eval(a, param, fn_lazy_params)
        }
        ExprKind::Binary(_, a, b) => {
            ir_must_eval(a, param, fn_lazy_params) || ir_must_eval(b, param, fn_lazy_params)
        }
        ExprKind::If(c, yes, no) => {
            ir_must_eval(c, param, fn_lazy_params)
                || (ir_must_eval(yes, param, fn_lazy_params)
                    && ir_must_eval(no, param, fn_lazy_params))
        }
        ExprKind::Match { value, arms } => {
            ir_must_eval(value, param, fn_lazy_params)
                || (!arms.is_empty()
                    && arms.iter().all(|a| {
                        a.binding.as_deref() != Some(param)
                            && ir_must_eval(&a.body, param, fn_lazy_params)
                    }))
        }
        ExprKind::Let { bindings, body } => {
            bindings
                .iter()
                .any(|(n, v)| !n.starts_with("$letlazy") && ir_must_eval(v, param, fn_lazy_params))
                || (!bindings.iter().any(|(n, _)| n == param)
                    && ir_must_eval(body, param, fn_lazy_params))
        }
        ExprKind::Record(fields) => fields
            .iter()
            .any(|(_, v)| ir_must_eval(v, param, fn_lazy_params)),
        ExprKind::Call(name, items) if name == "value_or" => items
            .first()
            .is_some_and(|v| ir_must_eval(v, param, fn_lazy_params)),
        ExprKind::List(items) | ExprKind::Call(_, items) => {
            items.iter().any(|v| ir_must_eval(v, param, fn_lazy_params))
        }
        ExprKind::Transform { items, .. } => ir_must_eval(items, param, fn_lazy_params),
        ExprKind::PairTransform { items, other, .. } => {
            ir_must_eval(items, param, fn_lazy_params)
                || other
                    .as_deref()
                    .is_some_and(|o| ir_must_eval(o, param, fn_lazy_params))
        }
        ExprKind::Fold { items, initial, .. } => {
            ir_must_eval(items, param, fn_lazy_params)
                || ir_must_eval(initial, param, fn_lazy_params)
        }
        ExprKind::UserCall { name, arguments } => {
            fn_lazy_params.get(name).is_some_and(|lazy_mask| {
                arguments
                    .iter()
                    .zip(lazy_mask)
                    .any(|(arg, &is_lazy)| !is_lazy && ir_must_eval(arg, param, fn_lazy_params))
            })
        }
        _ => false,
    }
}

impl TypeInterner {
    fn intern(&mut self, ty: &crate::ast::Type) -> String {
        let raw = serde_json::to_string(ty).expect("checked type");
        if !raw.starts_with('{') {
            return raw;
        }
        let idx = if let Some(&idx) = self.indices.get(&raw) {
            idx
        } else {
            let idx = self.entries.len();
            self.entries.push(raw.clone());
            self.indices.insert(raw, idx);
            self.counts.push(0);
            idx
        };
        self.counts[idx] += 1;
        format!("\0T{idx}\0")
    }

    fn finish(self, code: String) -> (String, String) {
        let mut table = Vec::new();
        let mut replacements = Vec::with_capacity(self.entries.len());
        for (idx, raw) in self.entries.iter().enumerate() {
            if self.counts[idx] >= 2 {
                let slot = table.len();
                table.push(raw.as_str());
                replacements.push(format!("$t[{slot}]"));
            } else {
                replacements.push(raw.clone());
            }
        }
        // JSON string literals escape NUL as `\u0000`, so raw `\0` bytes in
        // `code` exclusively delimit `\0T{idx}\0` type markers.
        let mut out = String::with_capacity(code.len());
        for (part_idx, part) in code.split('\0').enumerate() {
            if part_idx % 2 == 0 {
                out.push_str(part);
            } else {
                let idx: usize = part
                    .strip_prefix('T')
                    .expect("type marker")
                    .parse()
                    .expect("type index");
                out.push_str(&replacements[idx]);
            }
        }
        debug_assert!(!out.contains('\0'));
        let decl = if table.is_empty() {
            String::new()
        } else {
            format!("const $t=harden([{}]);", table.join(","))
        };
        (decl, out)
    }
}

thread_local! {
    static ACTOR_TYPES: RefCell<Option<TypeInterner>> = const { RefCell::new(None) };
}

fn mark_conversion_runtime() {
    ACTOR_TYPES.with(|cell| {
        if let Some(interner) = cell.borrow_mut().as_mut() {
            interner.uses_conversions = true;
        }
    });
}

fn conversion_runtime(source: String) -> String {
    let helpers = crate::values::javascript::CONVERSION_SOURCE;
    source.replacen(
        "const apiFor=a=>harden({",
        &format!(
            "{helpers}\nconst apiFor=a=>harden({{\n convert:(op,args)=>convertValue(op,args),\n decodeJson:(raw,type)=>decodeJson(raw,type),\n encodeJson:(value,type,alias)=>encodeJson(value,type,alias),"
        ),
        1,
    )
}

fn type_json(ty: &crate::ast::Type) -> String {
    ACTOR_TYPES.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(interner) = slot.as_mut() {
            interner.intern(ty)
        } else {
            serde_json::to_string(ty).expect("checked type")
        }
    })
}

fn js(s: &str) -> String {
    serde_json::to_string(s).expect("string serialization")
}
fn match_case(pattern: &crate::ir::MatchPattern) -> String {
    match pattern {
        crate::ir::MatchPattern::Named(tag) => format!("case {}", js(tag)),
        crate::ir::MatchPattern::Default => "default".into(),
    }
}
fn match_value(value: &Expr) -> String {
    let expression = expr(value);
    if matches!(value.ty, crate::ast::Type::Option(_)) {
        format!(
            "((value)=>value===null?{{tag:'None',value:null}}:{{tag:'Some',value}})({expression})"
        )
    } else {
        expression
    }
}
fn pair_transform(e: &Expr, fold: bool) -> String {
    let ExprKind::PairTransform {
        items,
        other,
        first,
        second,
        body,
        ..
    } = &e.kind
    else {
        unreachable!("paired collection")
    };
    let body = if fold { fold_result(body) } else { expr(body) };
    let other_expression = other.as_deref().map(expr).unwrap_or("null".into());
    let second_expression = if other.is_some() {
        "other[index]"
    } else {
        "index"
    };
    format!(
        "((items,other)=>{{if(items.length>__IFC_LIMIT_list_items__||(other!==null&&(other.length>__IFC_LIMIT_list_items__||other.length!==items.length)))throw Object.assign(Error('collection list limit or unequal lengths'),{{code:'VALUE_REJECTED'}});return harden(items.map((item,index)=>((locals)=>{body})({{...locals,[{}]:item,[{}]:{second_expression}}})));}})({},{other_expression})",
        js(first),
        js(second),
        expr(items)
    )
}
fn emit_let(bindings: &[(String, Expr)], body_js: String) -> String {
    let params = bindings
        .iter()
        .map(|(n, e)| {
            let v = expr(e);
            if n.starts_with("$letlazy") {
                ACTOR_TYPES.with(|cell| {
                    if let Some(interner) = cell.borrow_mut().as_mut() {
                        interner.uses_thunk = true;
                    }
                });
                format!(",[{}]:$th(()=>{v})", js(n))
            } else {
                format!(",[{}]:{v}", js(n))
            }
        })
        .collect::<String>();
    format!("((locals)=>{body_js})({{...locals{params}}})")
}
fn expr(e: &Expr) -> String {
    match &e.kind {
        ExprKind::UserCall { name, arguments } => {
            let lazy_mask = ACTOR_TYPES.with(|cell| {
                if let Some(interner) = cell.borrow_mut().as_mut() {
                    interner.used_fns.insert(name.clone());
                    interner
                        .fn_lazy_params
                        .get(name)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    Vec::new()
                }
            });
            let mut args_js = Vec::with_capacity(arguments.len() + 1);
            args_js.push(format!("$fn[{}]", js(name)));
            for (i, arg) in arguments.iter().enumerate() {
                let a = expr(arg);
                if lazy_mask.get(i) == Some(&true) {
                    ACTOR_TYPES.with(|cell| {
                        if let Some(interner) = cell.borrow_mut().as_mut() {
                            interner.uses_thunk = true;
                        }
                    });
                    args_js.push(format!("$th(()=>{a})"));
                } else {
                    args_js.push(a);
                }
            }
            format!("$call({})", args_js.join(","))
        }
        ExprKind::Let { bindings, body } => emit_let(bindings, expr(body)),
        ExprKind::PairTransform { .. } => pair_transform(e, false),
        ExprKind::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            let ty = type_json(&initial.ty);
            if numeric_append(initial, accumulator, binding, body) {
                // Only this exact numeric append body cannot observe an intermediate
                // accumulator. Scratch storage never escapes to IFC code. Validate
                // each item and charge each step in the original order; all prefix
                // lists then meet the same depth/node/byte bounds as a full check.
                return format!(
                    "(()=>{{const outer=foldBudget===null;if(outer)foldBudget={{steps:0}};try{{const items={};if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('fold list limit'),{{code:'VALUE_REJECTED'}});const acc=api.foldCheck({},{ty});let scratch=null;for(const item of items){{if(++foldBudget.steps>__IFC_LIMIT_fold_steps__)throw Object.assign(Error('fold step limit'),{{code:'VALUE_REJECTED'}});if((scratch??acc).length>=__IFC_LIMIT_list_items__)throw Object.assign(Error('fold list limit'),{{code:'VALUE_REJECTED'}});const value=api.foldCheck(item,'number');if(scratch===null)scratch=[...acc];scratch.push(value);}}return scratch===null?acc:harden(scratch);}}finally{{if(outer)foldBudget=null;}}}})()",
                    expr(items),
                    expr(initial)
                );
            }
            let next = if fold_result_checked(body, &initial.ty) {
                "next".to_owned()
            } else {
                let ty2 = type_json(&initial.ty);
                format!("api.foldCheck(next,{ty2})")
            };
            format!(
                "(()=>{{const outer=foldBudget===null;if(outer)foldBudget={{steps:0}};try{{const items={};if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('fold list limit'),{{code:'VALUE_REJECTED'}});let acc=api.foldCheck({},{ty});for(const item of items){{if(++foldBudget.steps>__IFC_LIMIT_fold_steps__)throw Object.assign(Error('fold step limit'),{{code:'VALUE_REJECTED'}});const next=((locals)=>{})({{...locals,[{}]:acc,[{}]:item}});if(!Object.is(next,acc))acc={next};}}return acc;}}finally{{if(outer)foldBudget=null;}}}})()",
                expr(items),
                expr(initial),
                fold_result(body),
                js(accumulator),
                js(binding)
            )
        }
        ExprKind::Reference {
            owner,
            declaration,
            key,
        } => format!(
            "api.reference({},{},{})",
            owner.as_deref().map(expr).unwrap_or("null".into()),
            declaration,
            key.as_deref().map(expr).unwrap_or("null".into())
        ),
        ExprKind::Transform {
            name,
            items,
            binding,
            body,
        } => {
            if ["take_while", "drop_while"].contains(&name.as_str()) {
                let slice = if name == "take_while" {
                    "0,index"
                } else {
                    "index"
                };
                return format!(
                    "((items)=>{{if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('collection exceeds list limit'),{{code:'VALUE_REJECTED'}});let index=0;for(const item of items){{if(!((locals)=>{})({{...locals,[{}]:item}}))break;index++;}}return items.slice({slice});}})({})",
                    expr(body),
                    js(binding),
                    expr(items)
                );
            }
            if ["sort_by", "sort_desc_by", "distinct_by"].contains(&name.as_str()) {
                return format!(
                    "((items)=>api.project({},items,items.map(item=>((locals)=>{})({{...locals,[{}]:item}})),{}))({})",
                    js(name),
                    expr(body),
                    js(binding),
                    type_json(&body.ty),
                    expr(items)
                );
            }
            let method = match name.as_str() {
                "any" => "some",
                "all" => "every",
                n => n,
            };
            let value = format!(
                "({}).{method}(item=>((locals)=>{})({{...locals,[{}]:item}}))",
                expr(items),
                expr(body),
                js(binding)
            );
            if name == "find" {
                format!("({value}??null)")
            } else {
                value
            }
        }
        ExprKind::Match { value, arms } => {
            let cases = arms
                .iter()
                .map(
                    |crate::ir::MatchArm {
                         variant: pattern,
                         binding,
                         body,
                         ..
                     }| {
                        format!(
                            "{}:return ((locals)=>{})({{...locals{}}});",
                            match_case(pattern),
                            expr(body),
                            binding
                                .as_ref()
                                .map(|n| format!(",[{}]:matched.value", js(n)))
                                .unwrap_or_default()
                        )
                    },
                )
                .collect::<String>();
            format!(
                "((matched)=>{{switch(matched.tag){{{cases}}}}})({})",
                match_value(value)
            )
        }
        ExprKind::Source(SourceRef::Interaction { .. }) => "interaction".into(),
        ExprKind::Literal(v) => serde_json::to_string(v).expect("checked scalar"),
        ExprKind::Source(SourceRef::State { name, scope, .. }) => {
            if let Some(scope) = scope {
                format!(
                    "api.scopeState(locals[{}],{},token)",
                    js(&format!("$scope{}", scope.0)),
                    js(name)
                )
            } else {
                format!("api.state({},token)", js(name))
            }
        }
        ExprKind::Source(SourceRef::Local { name }) => {
            let is_lazy = name.starts_with("$letlazy")
                || ACTOR_TYPES.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .is_some_and(|interner| interner.active_lazy_params.contains(name))
                });
            if is_lazy {
                format!("locals[{}]()", js(name))
            } else {
                format!("locals[{}]", js(name))
            }
        }
        ExprKind::Source(SourceRef::Resource { name, member }) => {
            format!("api.resource({},{},token)", js(name), js(member))
        }
        ExprKind::Source(SourceRef::Action { name, member }) => {
            format!("api.action({},{})", js(name), js(member))
        }
        ExprKind::Record(fields) => format!(
            "({{{}}})",
            fields
                .iter()
                .map(|(n, e)| format!("[{}]:{}", js(n), expr(e)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        ExprKind::List(items) => {
            format!("[{}]", items.iter().map(expr).collect::<Vec<_>>().join(","))
        }
        ExprKind::Field(base, name) => format!("({})[{}]", expr(base), js(name)),
        ExprKind::Call(name, args) => {
            if let Some(target) = name.strip_prefix("$join:") {
                let check_items = if matches!(&args[0].ty, crate::ast::Type::List(item) if **item == crate::ast::Type::Text)
                {
                    "for(const item of items)api.foldCheck(item,'text');"
                } else {
                    ""
                };
                return format!(
                    "((items,separator)=>{{if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('join list limit'),{{code:'VALUE_REJECTED'}});{check_items}api.foldCheck(separator,'text');return foldText(items,separator,{});}})({},{})",
                    type_json(&crate::ast::Type::Record(target.into())),
                    expr(&args[0]),
                    expr(&args[1])
                );
            }
            if name == "split" && args[0].ty != crate::ast::Type::Text {
                // Stop before allocating the 1001st piece. Named text can be much
                // larger than ordinary text; JS split would allocate all pieces first.
                return format!(
                    "((value,separator)=>{{const out=[];const add=piece=>{{if(out.length===__IFC_LIMIT_list_items__)throw Object.assign(Error('split list limit'),{{code:'VALUE_REJECTED'}});out.push(piece);}};if(separator===''){{for(const scalar of value)add(scalar);}}else{{let start=0;for(;;){{const end=value.indexOf(separator,start);if(end<0){{add(value.slice(start));break;}}add(value.slice(start,end));start=end+separator.length;}}}}return api.foldCheck(out,{});}})({},{})",
                    type_json(&e.ty),
                    expr(&args[0]),
                    expr(&args[1])
                );
            }
            if name == "item_at" || name == "drop" {
                let crate::ast::Type::List(item) = &args[0].ty else {
                    unreachable!("checked collection input")
                };
                let (limit, result) = if name == "item_at" {
                    (
                        999,
                        format!(
                            "api.foldCheck(items[index]??null,{})",
                            type_json(&crate::ast::Type::Option(item.clone()))
                        ),
                    )
                } else {
                    (
                        crate::limits::list_items(),
                        format!(
                            "api.foldCheck(items.slice(index),{})",
                            type_json(&args[0].ty)
                        ),
                    )
                };
                let output_limit = if name == "drop" {
                    "if(items.length-index>__IFC_LIMIT_list_items__)throw Object.assign(Error('collection list limit'),{code:'VALUE_REJECTED'});"
                } else {
                    ""
                };
                return format!(
                    "((items,index)=>{{if(!Number.isSafeInteger(index)||index<0||index>{limit})throw Object.assign(Error('collection index limit'),{{code:'VALUE_REJECTED'}});{output_limit}return {result};}})({},{})",
                    expr(&args[0]),
                    expr(&args[1])
                );
            }
            if name == "join" {
                let crate::ast::Type::List(item_type) = &args[0].ty else {
                    unreachable!("checked join input is a list")
                };
                return format!(
                    "((items,separator)=>{{if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('join list limit'),{{code:'VALUE_REJECTED'}});return foldText(items,separator,{});}})({},{})",
                    type_json(item_type),
                    expr(&args[0]),
                    expr(&args[1])
                );
            }
            if name == "format_number"
                || crate::language::formatting::FUNCTIONS.contains(&name.as_str())
            {
                return format!(
                    "api.format({},[{}])",
                    js(name),
                    args.iter().map(expr).collect::<Vec<_>>().join(",")
                );
            }
            if crate::forms::language::BUILTINS.contains(&name.as_str()) {
                return format!(
                    "api.formOp({},{},{})",
                    js(name),
                    type_json(&args[0].ty),
                    args.iter().map(expr).collect::<Vec<_>>().join(",")
                );
            }
            if [
                "trim",
                "lower_ascii",
                "upper_ascii",
                "substring",
                "split",
                "take",
                "chunk",
                "text",
            ]
            .contains(&name.as_str())
            {
                return format!(
                    "api.pure({},[{}],{})",
                    js(name),
                    args.iter().map(expr).collect::<Vec<_>>().join(","),
                    type_json(&e.ty)
                );
            }
            if name == "pi" {
                return "3.141592653589793".into();
            }
            if matches!(
                name.as_str(),
                "abs"
                    | "floor"
                    | "ceil"
                    | "trunc"
                    | "min"
                    | "max"
                    | "clamp"
                    | "sqrt"
                    | "pow"
                    | "log"
                    | "log10"
                    | "exp"
                    | "sin"
                    | "cos"
                    | "tan"
                    | "atan2"
            ) {
                let emitted_args = args.iter().map(expr).collect::<Vec<_>>().join(",");
                let used = ACTOR_TYPES.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    if let Some(interner) = slot.as_mut() {
                        interner.uses_math = true;
                        if name == "trunc" {
                            interner.uses_trunc = true;
                        }
                        true
                    } else {
                        false
                    }
                });
                if used {
                    return format!("$math('{name}',{emitted_args})");
                }
                let helper = if name == "trunc" {
                    MATH_HELPER_TRUNC
                } else {
                    MATH_HELPER
                };
                return format!("(({helper})('{name}',{emitted_args}))");
            }
            let a = expr(&args[0]);
            if name == "changes" {
                return format!(
                    "api.changes({},{a},{})",
                    type_json(&args[0].ty),
                    expr(&args[1])
                );
            }
            if name == "patch_empty" {
                return format!("api.patchEmpty({a})");
            }
            if let Some(alias) = name.strip_prefix("$parse:") {
                return format!("api.parseScalar({},{a})", js(alias));
            }
            if let Some(alias) = name.strip_prefix("$conv_int:") {
                return format!("api.parseScalar({},{a})", js(alias));
            }
            if name == "$decode_json" {
                let crate::ast::Type::Option(inner) = &e.ty else {
                    unreachable!("checked $decode_json returns option<T>")
                };
                mark_conversion_runtime();
                return format!("api.decodeJson({a},{})", type_json(inner));
            }
            if let Some(alias) = name.strip_prefix("$encode_json:") {
                mark_conversion_runtime();
                return format!(
                    "api.encodeJson({a},{},{})",
                    type_json(&args[0].ty),
                    js(alias)
                );
            }
            if name.starts_with("$date_utc:") {
                return format!("({a}).slice(0,10)");
            }
            if name.starts_with("$instant_utc:") {
                return format!("(({a})+'T00:00:00.000Z')");
            }
            if name.starts_with("$date_zone:") {
                return format!("api.format('date_zone',[{a},{}])", expr(&args[1]));
            }
            if name.starts_with("$instant_zone:") {
                return format!("api.format('instant_zone',[{a},{}])", expr(&args[1]));
            }
            if let Some((op, alias)) = name.strip_prefix('$').and_then(|s| s.split_once(':'))
                && matches!(
                    op,
                    "from_number"
                        | "int_to_dec"
                        | "widen_dec"
                        | "dec_from_number"
                        | "dec_rescale"
                        | "int_from_dec"
                        | "parse_int"
                        | "parse_dec"
                        | "parse_dec_rounded"
                        | "from_epoch_ms"
                        | "date_from_parts"
                        | "parse_radix"
                )
            {
                let rest = args[1..]
                    .iter()
                    .map(|arg| format!(",{}", expr(arg)))
                    .collect::<String>();
                mark_conversion_runtime();
                return format!("api.convert({},[{},{a}{rest}])", js(op), js(alias));
            }
            if let Some(op) = name.strip_prefix('$')
                && matches!(
                    op,
                    "parse_number"
                        | "parse_bool"
                        | "to_number"
                        | "exact_number"
                        | "approx_number"
                        | "to_fixed"
                        | "try_text"
                        | "epoch_ms"
                        | "date_parts"
                        | "format_radix"
                        | "code_point_at"
                        | "from_code_point"
                )
            {
                let rest = args[1..]
                    .iter()
                    .map(|arg| format!(",{}", expr(arg)))
                    .collect::<String>();
                mark_conversion_runtime();
                return format!("api.convert({},[{a}{rest}])", js(op));
            }
            if name == "checked_add" || name == "compare" {
                return format!(
                    "api.{}({},{a},{})",
                    if name == "checked_add" {
                        "addScalar"
                    } else {
                        "compareValue"
                    },
                    type_json(&args[0].ty),
                    expr(&args[1])
                );
            }
            match name.as_str() {
                "value_or" => format!("({a}??{})", expr(&args[1])),
                "has_value" => format!("({a}!==null)"),
                "selection_anchor" => format!("api.anchor({}, {a}, null)", js(name)),
                "range_anchor" | "key_anchor" => {
                    format!("api.anchor({}, {a}, {})", js(name), expr(&args[1]))
                }
                "document_range_valid" => format!(
                    "api.contentRangeValid({a},{},{})",
                    expr(&args[1]),
                    expr(&args[2])
                ),
                "document_outline" => format!(
                    "api.foldCheck(api.contentOutline({a}),{})",
                    type_json(&e.ty)
                ),
                "document_value" => format!("api.contentConvert({a},'document_value')"),
                "document_snapshot" => format!("api.contentConvert({a},'document')"),
                "contains" => format!("{a}.includes({})", expr(&args[1])),
                "reverse" => format!("[...{a}].reverse()"),
                "flatten" => format!(
                    "((items)=>{{if(items.reduce((n,row)=>n+row.length,0)>__IFC_LIMIT_list_items__)throw Object.assign(Error('flatten exceeds list limit'),{{code:'VALUE_REJECTED'}});return items.flat();}})({a})"
                ),
                "append" => {
                    let used = ACTOR_TYPES.with(|cell| {
                        let mut slot = cell.borrow_mut();
                        if let Some(interner) = slot.as_mut() {
                            interner.uses_app = true;
                            true
                        } else {
                            false
                        }
                    });
                    if used {
                        format!("$app({a},{})", expr(&args[1]))
                    } else {
                        format!("[...{a},{}]", expr(&args[1]))
                    }
                }
                "round" => format!("Math.round({a})"),
                "text" => format!("String({a})"),
                _ => unreachable!(),
            }
        }
        ExprKind::Source(SourceRef::Data { store, field, .. }) => {
            format!("api.read({},{})", js(store), js(field))
        }
        ExprKind::Derived { index, .. } => format!("d({index})"),
        ExprKind::Binary(op, l, r) => {
            if matches!(
                l.ty,
                crate::ast::Type::Document
                    | crate::ast::Type::DocumentValue
                    | crate::ast::Type::DocText
            ) && matches!(op, BinaryOp::Equal | BinaryOp::NotEqual)
            {
                return format!(
                    "({}api.contentEqual({},{}))",
                    if matches!(op, BinaryOp::NotEqual) {
                        "!"
                    } else {
                        ""
                    },
                    expr(l),
                    expr(r)
                );
            }
            if matches!(op, BinaryOp::Add) && l.ty == crate::ast::Type::Text {
                let used = ACTOR_TYPES.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    if let Some(interner) = slot.as_mut() {
                        interner.uses_cat = true;
                        true
                    } else {
                        false
                    }
                });
                if used {
                    return format!("$cat({},{})", expr(l), expr(r));
                }
            }
            let op = match op {
                BinaryOp::Add => "+",
                BinaryOp::Subtract => "-",
                BinaryOp::Multiply => "*",
                BinaryOp::Divide => "/",
                BinaryOp::Equal => "===",
                BinaryOp::NotEqual => "!==",
                BinaryOp::Less => "<",
                BinaryOp::LessEqual => "<=",
                BinaryOp::Greater => ">",
                BinaryOp::GreaterEqual => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
            };
            format!("({} {op} {})", expr(l), expr(r))
        }
        ExprKind::Unary(op, value) => format!(
            "({}{})",
            if matches!(op, UnaryOp::Not) { "!" } else { "-" },
            expr(value)
        ),
        ExprKind::If(c, a, b) => format!("({}?{}:{})", expr(c), expr(a), expr(b)),
        ExprKind::Length(e) if e.ty == crate::ast::Type::DocText => {
            format!("api.contentLength({})", expr(e))
        }
        ExprKind::Length(e) => format!("Array.from({}).length", expr(e)),
    }
}

fn numeric_append(initial: &Expr, accumulator: &str, binding: &str, body: &Expr) -> bool {
    use crate::ast::Type;
    fn local(e: &Expr, expected: &str) -> bool {
        matches!(&e.kind, ExprKind::Source(SourceRef::Local { name }) if name == expected)
    }
    // The prefix-size reasoning for this optimization uses the default volume
    // relationships. Custom allowances use the fully checked path instead.
    crate::limits::list_items() == crate::limits::DEFAULT.list_items
        && crate::limits::value_nodes() == crate::limits::DEFAULT.value_nodes
        && crate::limits::value_bytes() == crate::limits::DEFAULT.value_bytes
        && crate::limits::value_depth() == crate::limits::DEFAULT.value_depth
        && initial.ty == Type::List(Box::new(Type::Number))
        && matches!(&body.kind, ExprKind::Call(name, args)
            if name == "append" && args.len() == 2
                && local(&args[0], accumulator) && local(&args[1], binding))
}

/// These returned expressions already validate against exactly the accumulator
/// type. A widened option or any enclosing constructor still needs a full check.
fn fold_result_checked(body: &Expr, accumulator: &crate::ast::Type) -> bool {
    use crate::ast::Type;
    match &body.kind {
        ExprKind::Binary(BinaryOp::Add, left, _) => {
            left.ty == Type::Text && *accumulator == Type::Text
        }
        ExprKind::Call(name, args) if name == "join" => {
            matches!(&args[0].ty, Type::List(item) if item.as_ref() == accumulator)
        }
        _ => false,
    }
}
/// Preflight allocations that grow the returned accumulator. Operands keep
/// ordinary expression semantics; the complete result is validated per step.
fn fold_result(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Let { bindings, body } => emit_let(bindings, fold_result(body)),
        ExprKind::PairTransform { .. } => pair_transform(e, true),
        ExprKind::Call(name, args) if name == "join" => {
            let crate::ast::Type::List(item_type) = &args[0].ty else {
                unreachable!("checked join input is a list")
            };
            format!(
                "((items,separator)=>{{if(items.length>__IFC_LIMIT_list_items__)throw Object.assign(Error('join list limit'),{{code:'VALUE_REJECTED'}});return foldText(items,separator,{});}})({},{})",
                type_json(item_type),
                fold_result(&args[0]),
                expr(&args[1])
            )
        }
        ExprKind::Binary(BinaryOp::Add, a, _) if a.ty == crate::ast::Type::Text => {
            fn parts(e: &Expr, out: &mut Vec<String>) {
                if let ExprKind::Binary(BinaryOp::Add, a, b) = &e.kind
                    && a.ty == crate::ast::Type::Text
                {
                    parts(a, out);
                    parts(b, out);
                } else {
                    out.push(expr(e));
                }
            }
            let mut values = vec![];
            parts(e, &mut values);
            format!("foldText([{}],'','text')", values.join(","))
        }
        ExprKind::Call(name, args) if name == "append" => format!(
            "((items,item)=>{{if(items.length>=__IFC_LIMIT_list_items__)throw Object.assign(Error('fold list limit'),{{code:'VALUE_REJECTED'}});return [...items,item];}})({},{})",
            expr(&args[0]),
            fold_result(&args[1])
        ),
        ExprKind::If(c, a, b) => format!("({}?{}:{})", expr(c), fold_result(a), fold_result(b)),
        ExprKind::Match { value, arms } => {
            let cases = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{}:return ((locals)=>{})({{...locals{}}});",
                        match_case(&arm.variant),
                        fold_result(&arm.body),
                        arm.binding
                            .as_ref()
                            .map(|n| format!(",[{}]:matched.value", js(n)))
                            .unwrap_or_default()
                    )
                })
                .collect::<String>();
            format!(
                "((matched)=>{{switch(matched.tag){{{cases}}}}})({})",
                match_value(value)
            )
        }
        ExprKind::Record(fields) => format!(
            "({{{}}})",
            fields
                .iter()
                .map(|(n, e)| format!("[{}]:{}", js(n), fold_result(e)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        ExprKind::List(items) => format!(
            "[{}]",
            items.iter().map(fold_result).collect::<Vec<_>>().join(",")
        ),
        ExprKind::Call(name, args) if name == "value_or" => {
            format!("({}??{})", fold_result(&args[0]), fold_result(&args[1]))
        }
        ExprKind::Field(base, name) => fold_projection(base, &[name.as_str()]),
        ExprKind::Transform {
            name,
            items,
            binding,
            body,
        } if name == "map" => format!(
            "({}).map(item=>((locals)=>{})({{...locals,[{}]:item}}))",
            expr(items),
            fold_result(body),
            js(binding)
        ),
        _ => expr(e),
    }
}

/// Select only the returned field when a constructor is under a branch; other
/// fields are still evaluated normally, including ordinary transient values.
fn fold_projection(e: &Expr, path: &[&str]) -> String {
    let suffix = path
        .iter()
        .map(|name| format!("[{}]", js(name)))
        .collect::<String>();
    format!("({}){suffix}", fold_selected(e, path))
}

/// Keep the enclosing value intact so null-coalescing tests the whole record,
/// while preflighting only the field that reaches the accumulator.
fn fold_selected(e: &Expr, path: &[&str]) -> String {
    if path.is_empty() {
        return fold_result(e);
    }
    match &e.kind {
        ExprKind::Let { bindings, body } => emit_let(bindings, fold_selected(body, path)),
        ExprKind::If(c, a, b) => format!(
            "({}?{}:{})",
            expr(c),
            fold_selected(a, path),
            fold_selected(b, path)
        ),
        ExprKind::Match { value, arms } => {
            let cases = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{}:return ((locals)=>{})({{...locals{}}});",
                        match_case(&arm.variant),
                        fold_selected(&arm.body, path),
                        arm.binding
                            .as_ref()
                            .map(|n| format!(",[{}]:matched.value", js(n)))
                            .unwrap_or_default()
                    )
                })
                .collect::<String>();
            format!(
                "((matched)=>{{switch(matched.tag){{{cases}}}}})({})",
                match_value(value)
            )
        }
        ExprKind::Field(base, name) => {
            let mut nested = vec![name.as_str()];
            nested.extend_from_slice(path);
            format!("({})[{}]", fold_selected(base, &nested), js(name))
        }
        ExprKind::Record(fields) => {
            let values = fields
                .iter()
                .map(|(name, value)| {
                    format!(
                        "[{}]:{}",
                        js(name),
                        if name == path[0] {
                            fold_selected(value, &path[1..])
                        } else {
                            expr(value)
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("({{{values}}})")
        }
        ExprKind::Call(name, args) if name == "value_or" => format!(
            "({}??{})",
            fold_selected(&args[0], path),
            fold_selected(&args[1], path)
        ),
        _ => expr(e),
    }
}

// Included only in actors of programs using the fold/collection runtime tier.
// No ambient API or shared-runtime builtin is introduced; the host supplies validation only.
const FOLD_HELPERS: &str = r#"let foldBudget=null;
const foldUtf8=(s,limit)=>{let n=0;for(const c of s){const p=c.codePointAt(0);n+=p<128?1:p<2048?2:p<65536?3:4;if(n>limit)break;}return n;};
function foldTextBytes(items,separator,bytes,end){
 let n=0;const sb=end>1?foldUtf8(separator,bytes):0;
 for(let i=0;i<end;i++){n+=(i?sb:0);n+=foldUtf8(items[i],bytes-n);if(n>bytes)throw Object.assign(Error('text limit'),{code:'VALUE_REJECTED'});}
}
function foldText(items,separator,type){
 const [bytes,units]=api.foldTextLimits(type);let u=0;
 if(typeof separator!=='string')throw TypeError('fold text separator must be a string');
 for(let i=0;i<items.length;i++){if(typeof items[i]!=='string'){foldTextBytes(items,separator,bytes,i);throw TypeError('fold text operand must be a string');}u+=items[i].length+(i?separator.length:0);if(u>bytes||u>units)throw Object.assign(Error('text limit'),{code:'VALUE_REJECTED'});}
 // UTF-8 uses between one and three bytes per UTF-16 unit. The final validator
 // still checks well-formedness, named constraints and aggregate value budgets.
 if(u*3>bytes)foldTextBytes(items,separator,bytes,items.length);
 return api.foldCheck(items.join(separator),type);
}
"#;
fn output_bindings(
    body: &[crate::ir::Statement],
) -> std::collections::BTreeMap<String, serde_json::Value> {
    use crate::ir::Statement as S;
    let mut out = std::collections::BTreeMap::new();
    for statement in body {
        match statement {
            S::Emit {
                binding,
                target,
                argument,
                ..
            } => {
                out.insert(
                    binding.clone(),
                    serde_json::json!({"target":target,"type":argument.ty}),
                );
            }
            S::If { yes, no, .. } => {
                out.extend(output_bindings(yes));
                out.extend(output_bindings(no));
            }
            S::For { body, .. } => out.extend(output_bindings(body)),
            S::Match { arms, .. } => {
                for crate::ir::MatchArm { body, .. } in arms {
                    out.extend(output_bindings(body));
                }
            }
            _ => (),
        }
    }
    out
}
fn statements(body: &[crate::ir::Statement]) -> String {
    use crate::ir::Statement as S;
    body.iter()
        .map(|s| match s {
            S::Emit { binding, argument, arguments, .. } => format!("((output,outer)=>{{const locals={{...outer,[{}]:output}};api.emit(token,{},output,{});}})({},locals);",js(binding),js(binding),wrap_eval_if(arguments.iter().any(reaches_user_call), format!("[{}]",arguments.iter().map(expr).collect::<Vec<_>>().join(","))),top_expr(argument)),
            S::For{binding,items,limit,body, .. }=>format!("{{const sequence=api.iterate(token,{},{}),outer=locals;for(const item of sequence){{api.current(token);const locals={{...outer,[{}]:item}};{} }}d=computed(token);}}",top_expr(items),limit,js(binding),statements(body)),
            S::InvokeUpdate {capability,binding,current,value, .. } => format!(
                "api.current(token);((locals)=>{{api.invoke(token,{},{});}})({{...locals,[{}]:{}}});d=computed(token);",
                js(&capability.name),top_expr(value),js(binding),top_expr(current)
            ),
            S::Update {scope,path,binding,current,value, .. } => {
                let setter=if let Some(scope)=scope {format!("api.setScope(token,locals[{}],",js(&format!("$scope{}",scope.0)))}else{"api.set(token,".into()};
                format!("api.current(token);((locals)=>{{{setter}{},{});}})({{...locals,[{}]:{}}});d=computed(token);",serde_json::to_string(path).unwrap(),top_expr(value),js(binding),top_expr(current))
            }
            S::Set {
                scope: Some(scope),
                path,
                value, .. } => format!(
                "api.setScope(token,locals[{}],{},{});d=computed(token);",
                js(&format!("$scope{}", scope.0)),
                serde_json::to_string(path).unwrap(),
                top_expr(value)
            ),
            S::Set {
                scope: None,
                path,
                value, .. } => format!(
                "api.set(token,{},{});d=computed(token);",
                serde_json::to_string(path).unwrap(),
                top_expr(value)
            ),
            S::Invoke {
                capability,
                argument, .. } => format!(
                "api.invoke(token,{},{});d=computed(token);",
                js(&capability.name),
                top_expr(argument)
            ),
            S::Await {
                name,
                operation,
                argument,
                settled,
                effect, .. } => format!(
                "{}await api.{}(token,{},{},{});api.current(token);d=computed(token);",
                name.as_ref()
                    .map(|n| format!("locals[{}]=", js(n)))
                    .unwrap_or_default(),
                if *settled {"settled"} else {"mutate"},
                js(operation),
                top_expr(argument),
                serde_json::to_string(effect).unwrap()
            ),
            S::Match {value,arms, .. } => {
                let cases=arms.iter().map(|crate::ir::MatchArm { variant: pattern, binding, body, .. }|format!("{}:{{const locals={{...outer{}}};{}break;}}",match_case(pattern),binding.as_ref().map(|n|format!(",[{}]:matched.value",js(n))).unwrap_or_default(),statements(body))).collect::<String>();
                format!("{{const matched={},outer=locals;switch(matched.tag){{{cases}}}}}",wrap_eval_if(reaches_user_call(value), match_value(value)))
            }
            S::CancelAction(name, _) => format!("api.cancelAction(token,{});d=computed(token);",js(name)),
            S::Cancel(name, _) => format!("api.cancel(token,{});d=computed(token);", js(name)),
            S::Refresh(name, _) => format!("api.refresh(token,{});d=computed(token);", js(name)),
            S::ResourceCommand{command,name,key, .. }=>format!("api.queryCommand(token,{},{},{});d=computed(token);",js(command),js(name),key.as_ref().map(top_expr).unwrap_or("null".into())),
            S::Invalidate{query,input,result,predicate,..}=>format!("{{const localsOuter=locals;api.invalidateQuery(token,{},(queryInput,queryResult)=>{{const locals={{...localsOuter,[{}]:queryInput,[{}]:queryResult}};return {};}});}}d=computed(token);",js(query),js(input),js(result),top_expr(predicate)),
            S::If { condition, yes, no, .. } => format!(
                "if({}){{{}}}else{{{}}}",
                top_expr(condition),
                statements(yes),
                statements(no)
            ),
        })
        .collect()
}
fn slot_program(values: &[super::lowering::Slot], prefix: &str) -> String {
    use super::lowering::Slot;
    format!(
        "[{}]",
        values
            .iter()
            .enumerate()
            .map(|(index, s)| {
                let binding = format!("{prefix}{index}");
                let code = match s {
                    Slot::Scope(id, b) => format!(
                        "((path)=>[path,((locals)=>{})({{...locals,$path:path,[{}]:path}})])(api.scope({},locals.$path+{}))",
                        slot_program(&b.values, &format!("{binding}/s/")),
                        js(&format!("$scope{}", id.0)),
                        id.0,
                        js(&format!("/c{}", id.0))
                    ),
                    Slot::Value(e) => top_expr(e),
                    Slot::If(c, y, n) => format!(
                        "({}? [true,{}]:[false,{}])",
                        top_expr(c),
                        slot_program(&y.values, &format!("{binding}/y/")),
                        slot_program(&n.values, &format!("{binding}/n/"))
                    ),
                    Slot::Each(items, name, key, body) => format!(
                        "{}.map(item=>((locals)=>{{const key={};return [key,((locals)=>{})({{...locals,$path:locals.$path+{}+JSON.stringify(key)}})];}})({{...locals,[{}]:item}}))",
                        top_expr(items),
                        top_expr(key),
                        slot_program(&body.values, &format!("{binding}/e/")),
                        js(&format!("/e{index}:")),
                        js(name)
                    ),
                };
                format!("$slot({},()=>({code}))", js(&binding))
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}
fn uses_drag_nodes(nodes: &[crate::ir::Node]) -> bool {
    let drag_attr = |k: &str| {
        k.starts_with("drag:")
            || matches!(
                k,
                "data-drag-scope"
                    | "data-drag-source"
                    | "data-drop-target"
                    | "data-drag-preview"
                    | "data-drag-disabled"
            )
    };
    nodes.iter().any(|n| match n {
        crate::ir::Node::Element {
            attributes,
            dynamic,
            children,
            ..
        } => {
            attributes.keys().any(|k| drag_attr(k))
                || dynamic.keys().any(|k| drag_attr(k))
                || uses_drag_nodes(children)
        }
        crate::ir::Node::If { yes, no, .. } => uses_drag_nodes(yes) || uses_drag_nodes(no),
        crate::ir::Node::Each { children, .. }
        | crate::ir::Node::Scope { children, .. }
        | crate::ir::Node::Fragment { children, .. } => uses_drag_nodes(children),
        crate::ir::Node::Slot { fallback, .. } => uses_drag_nodes(fallback),
        crate::ir::Node::Text { .. } | crate::ir::Node::Host { .. } => false,
    })
}
fn uses_drag(checked: &Checked<'_>) -> bool {
    checked
        .ir
        .actors
        .iter()
        .any(|a| !a.interactions.is_empty() || a.all_views().any(uses_drag_nodes))
}
fn asynchronous(body: &[crate::ir::Statement]) -> bool {
    body.iter().any(|s| match s {
        crate::ir::Statement::For { body, .. } => asynchronous(body),
        crate::ir::Statement::Await { .. } => true,
        crate::ir::Statement::If { yes, no, .. } => asynchronous(yes) || asynchronous(no),
        crate::ir::Statement::Match { arms, .. } => arms
            .iter()
            .any(|crate::ir::MatchArm { body, .. }| asynchronous(body)),
        _ => false,
    })
}
fn actor_code(
    a: &Actor,
    lowered: &super::lowering::LoweredTemplate,
    surfaces: Option<&[(String, super::lowering::LoweredTemplate)]>,
    shared_events: Option<&[super::lowering::EventCode]>,
    functions: &[crate::ir::Function],
    folds: bool,
    complete_values: bool,
) -> (String, bool) {
    let (template, uses_conversions) = actor_code_template(
        a,
        lowered,
        surfaces,
        shared_events,
        functions,
        folds,
        complete_values,
    );
    (crate::limits::javascript(&template), uses_conversions)
}
fn actor_code_template(
    a: &Actor,
    lowered: &super::lowering::LoweredTemplate,
    surfaces: Option<&[(String, super::lowering::LoweredTemplate)]>,
    shared_events: Option<&[super::lowering::EventCode]>,
    functions: &[crate::ir::Function],
    folds: bool,
    complete_values: bool,
) -> (String, bool) {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTOR_TYPES.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
    }
    let mut fn_lazy_params: BTreeMap<String, Vec<bool>> = BTreeMap::new();
    for f in functions {
        let mask = f
            .parameters
            .iter()
            .map(|p| !ir_must_eval(&f.body, &p.name, &fn_lazy_params))
            .collect();
        fn_lazy_params.insert(f.name.clone(), mask);
    }
    let has_shared =
        !functions.is_empty() && actor_has_user_call(a, lowered, surfaces, shared_events);
    let mut derived_has_call = vec![false; a.derived.len()];
    if has_shared {
        loop {
            let mut changed = false;
            for (i, d) in a.derived.iter().enumerate() {
                if !derived_has_call[i] && expr_reaches_user_call(&d.value, &derived_has_call) {
                    derived_has_call[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    ACTOR_TYPES.with(|cell| {
        *cell.borrow_mut() = Some(TypeInterner {
            fn_lazy_params,
            has_shared,
            derived_has_call,
            ..TypeInterner::default()
        });
    });
    let _guard = Guard;
    let helpers = if folds { FOLD_HELPERS } else { "" };
    let interactions=a.interactions.iter().map(|i|format!("[{}]:(source,target)=>{{const locals={{$dragSource:source,$dragTarget:target}};const d=computed(token);return {};}}",js(&i.name),top_expr(&i.accept))).collect::<Vec<_>>().join(",");
    let values = &lowered.values;
    let events=shared_events.unwrap_or(&lowered.events).iter().map(|e|{
        let locals=(0..e.captures).map(|i|format!("[{}]:captures[{i}]",js(&format!("$capture{i}")))).collect::<Vec<_>>().join(",");
        let args=e.arguments.iter().map(expr).collect::<Vec<_>>().join(",");
        format!("(interaction,captures)=>{{const locals={{{locals}}};const d=computed(token);return {};}}",wrap_eval_if(e.arguments.iter().any(reaches_user_call), format!("harden([{args}])")))
    }).collect::<Vec<_>>().join(",");
    let actions = a
        .actions
        .iter()
        .map(|f| {
            let params = f
                .parameters
                .iter()
                .enumerate()
                .map(|(i, p)| format!("[{}]:args[{i}]", js(&p.name)))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "[{}]:{}(token,...args)=>{{const locals={{{params}}};let d=computed(token);{}}}",
                js(&f.name),
                if asynchronous(&f.body) { "async" } else { "" },
                statements(&f.body)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let definitions = a
        .derived
        .iter()
        .map(|d| format!("()=>{}", top_expr(&d.value)))
        .collect::<Vec<_>>()
        .join(",");
    let resources = a
        .resources
        .iter()
        .map(|r| {
            format!(
                "[{}]:{{enabled:()=>{{const locals={{}};const d=computed(token);return {}; }},inputs:()=>{{const locals={{}};const d=computed(token);return {};}}}}",
                js(&r.name),
                r.when.as_ref().map(top_expr).unwrap_or("true".into()),
                wrap_eval_if(
                    reaches_user_call(&r.argument)
                        || r.watch.as_ref().is_some_and(reaches_user_call),
                    format!(
                        "harden([{}, {}])",
                        expr(&r.argument),
                        r.watch.as_ref().map(expr).unwrap_or("null".into())
                    )
                )
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let slots = if let Some(surface_list) = surfaces {
        format!(
            "[{}]",
            surface_list
                .iter()
                .enumerate()
                .map(|(i, (_, s))| format!(
                    "((locals)=>{})({{...locals,$path:{}}})",
                    slot_program(&s.values, &format!("s{i}/")),
                    js(&format!("/s{i}"))
                ))
                .collect::<Vec<_>>()
                .join(",")
        )
    } else {
        slot_program(values, "")
    };
    let mut emitted_fns: BTreeMap<String, String> = BTreeMap::new();
    loop {
        let pending: Vec<String> = ACTOR_TYPES.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|interner| {
                    interner
                        .used_fns
                        .iter()
                        .filter(|n| !emitted_fns.contains_key(*n))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        });
        if pending.is_empty() {
            break;
        }
        for name in pending {
            let f = functions
                .iter()
                .find(|f| f.name == name)
                .expect("checked ir::Function for UserCall");
            let params = f
                .parameters
                .iter()
                .enumerate()
                .map(|(i, p)| format!("[{}]:$a[{i}]", js(&p.name)))
                .collect::<Vec<_>>()
                .join(",");
            ACTOR_TYPES.with(|cell| {
                if let Some(interner) = cell.borrow_mut().as_mut() {
                    interner.active_lazy_params.clear();
                    if let Some(mask) = interner.fn_lazy_params.get(&f.name).cloned() {
                        for (p, is_lazy) in f.parameters.iter().zip(mask) {
                            if is_lazy {
                                interner.active_lazy_params.insert(p.name.clone());
                            }
                        }
                    }
                }
            });
            let fn_body = expr(&f.body);
            ACTOR_TYPES.with(|cell| {
                if let Some(interner) = cell.borrow_mut().as_mut() {
                    interner.active_lazy_params.clear();
                }
            });
            emitted_fns.insert(
                name,
                format!(
                    "[{}]:(...$a)=>{{const locals={{{params}}};return {fn_body};}}",
                    js(&f.name)
                ),
            );
        }
    }
    let fns_decl = if emitted_fns.is_empty() {
        String::new()
    } else {
        let entries: Vec<&str> = functions
            .iter()
            .filter_map(|f| emitted_fns.get(&f.name).map(String::as_str))
            .collect();
        format!(
            "let $cb=null;const $run=f=>{{const o=$cb===null;if(o)$cb={{n:0}};try{{return f();}}finally{{if(o)$cb=null;}}}};const $call=(f,...a)=>{{const o=$cb===null;if(o)$cb={{n:0}};try{{if(++$cb.n>__IFC_LIMIT_function_steps__)throw Object.assign(Error('function step limit'),{{code:'VALUE_REJECTED'}});return f(...a);}}finally{{if(o)$cb=null;}}}};const $fn=harden({{{}}});",
            entries.join(",")
        )
    };
    let interner = ACTOR_TYPES
        .with(|cell| cell.borrow_mut().take())
        .unwrap_or_default();
    let mut expr_helpers = String::new();
    if interner.uses_thunk {
        expr_helpers.push_str("const $th=f=>{let v,s=0;return()=>s?v:(v=f(),s=1,v)};");
    }
    if interner.uses_cat {
        if complete_values {
            expr_helpers.push_str(
                "const $cat=(a,b)=>{if(a.length+b.length>268435440)throw Object.assign(Error('text limit'),{code:'VALUE_REJECTED'});return a+b;};",
            );
        } else {
            expr_helpers.push_str(
                "const $cat=(a,b)=>{if(a.length+b.length>Math.min(268435440,Math.max(__IFC_LIMIT_value_bytes__,__IFC_LIMIT_text_bytes__,__IFC_LIMIT_named_text_bytes__)*2))throw Object.assign(Error('text limit'),{code:'VALUE_REJECTED'});return a+b;};",
            );
        }
    }
    if interner.uses_app {
        if complete_values {
            expr_helpers.push_str(
                "const $app=(a,b)=>{if(a.length>1000000)throw Object.assign(Error('list limit'),{code:'VALUE_REJECTED'});return[...a,b];};",
            );
        } else {
            expr_helpers.push_str(
                "const $app=(a,b)=>{if(a.length>__IFC_LIMIT_value_nodes__)throw Object.assign(Error('list limit'),{code:'VALUE_REJECTED'});return[...a,b];};",
            );
        }
    }
    if interner.uses_math {
        expr_helpers.push_str("const $math=");
        expr_helpers.push_str(if interner.uses_trunc {
            MATH_HELPER_TRUNC
        } else {
            MATH_HELPER
        });
        expr_helpers.push(';');
    }
    let body = format!(
        "{expr_helpers}{fns_decl}const token=null;const computed=(token=null)=>{{const locals={{}};const cache=[];const f=[{definitions}];const d=i=>Object.hasOwn(cache,i)?cache[i]:(cache[i]=f[i]());return d;}};const $slots=$lazy=>{{const locals={{$path:''}};const d=computed(token);const $slot=(id,fn)=>$lazy?()=>api.viewBinding(id,fn):api.viewBinding(id,fn);return harden({slots});}};return harden({{view:()=>$slots(false),inspect:()=>$slots(true),interactions:{{{interactions}}},events:[{events}],resources:{{{resources}}},actions:{{{actions}}},probe:()=>({{fetch:typeof fetch,document:typeof document,WebSocket:typeof WebSocket,localStorage:typeof localStorage}})}});"
    );
    let uses_conversions = interner.uses_conversions;
    let (types_decl, body) = interner.finish(body);
    (
        format!("(()=>{{{helpers}{types_decl}{body}}})()"),
        uses_conversions,
    )
}
pub(super) fn emit_mode_at(
    checked: &Checked<'_>,
    static_execution: bool,
    base: &super::ApplicationBase,
) -> String {
    emit_environment(checked, static_execution, base, None, None)
}

pub(super) fn emit_embedded(
    checked: &Checked<'_>,
    metadata: &str,
    static_execution: bool,
    base: &super::ApplicationBase,
    asset_urls: Option<&std::collections::BTreeMap<String, String>>,
) -> String {
    emit_environment(checked, static_execution, base, Some(metadata), asset_urls)
}

fn emit_environment(
    checked: &Checked<'_>,
    static_execution: bool,
    base: &super::ApplicationBase,
    embedded: Option<&str>,
    asset_urls: Option<&std::collections::BTreeMap<String, String>>,
) -> String {
    checked
        .limits
        .run(|| emit_environment_scoped(checked, static_execution, base, embedded, asset_urls))
}
fn emit_environment_scoped(
    checked: &Checked<'_>,
    static_execution: bool,
    base: &super::ApplicationBase,
    embedded: Option<&str>,
    asset_urls: Option<&std::collections::BTreeMap<String, String>>,
) -> String {
    let p = &checked.program;
    let mut data = serde_json::Map::new();
    for d in &p.data {
        let fields: serde_json::Map<String, Json> = d
            .fields
            .iter()
            .map(|f| (f.name.clone(), json!({"type":f.ty,"value":f.initial})))
            .collect();
        data.insert(d.name.clone(), json!({"fields":fields}));
    }
    let complete_values = checked
        .neutral
        .as_ref()
        .is_some_and(|n| json!(n.value_profile) == json!("complete"));
    let mut has_conversions = false;
    let mut actors: Vec<_> = checked.ir
        .actors
        .iter()
        .map(|a| {
            let fields: serde_json::Map<String, Json> = a
                .state
                .iter()
                .filter(|s|!s.field.name.starts_with('$') || s.field.name.starts_with("$behavior$"))
                .map(|s| {
                    (
                        s.field.name.clone(),
                        json!({"type":s.field.ty,"value":s.field.initial}),
                    )
                })
                .collect();
            let lowered = super::lowering::lower(&a.view);
            let surface_lowering = (!a.surfaces.is_empty())
                .then(|| super::lowering::lower_surfaces(&a.surfaces));
            let mut view_bindings = std::collections::BTreeMap::from([("view".to_owned(), a.span)]);
            if let Some((lowered_surfaces, _)) = &surface_lowering {
                for (i, (_, surface_lowered)) in lowered_surfaces.iter().enumerate() {
                    surface_lowered.diagnostic_bindings(&format!("s{i}/"), &mut view_bindings);
                }
            } else {
                lowered.diagnostic_bindings("", &mut view_bindings);
            }
            let (code, actor_uses_conversions) = actor_code(
                a,
                &lowered,
                surface_lowering.as_ref().map(|(s, _)| s.as_slice()),
                surface_lowering.as_ref().map(|(_, e)| e.as_slice()),
                &checked.ir.functions,
                checked.ir.base_schema_version >= crate::ir::FOLD_SCHEMA_VERSION,
                complete_values,
            );
            has_conversions |= actor_uses_conversions;
            let mut config = json!({"outputs":a.actions.iter().map(|f|(&f.name,output_bindings(&f.body))).collect::<std::collections::BTreeMap<_,_>>(),"behaviorScopes":a.behavior_scopes,"interactions":a.interactions.iter().map(|i|(&i.name,json!({"name":i.name,"source":i.source,"target":i.target,"placement":i.placement,"keyboard":i.keyboard,"preview":i.preview,"action":i.action,"dependencies":i.accept.dependencies.keys().collect::<Vec<_>>()}))).collect::<std::collections::BTreeMap<_,_>>(),"scopeFields":a.scope_fields.iter().map(|(id,fields)|(id,fields.iter().map(|s|(&s.field.name,json!({"type":s.field.ty,"value":s.field.initial}))).collect::<std::collections::BTreeMap<_,_>>())).collect::<std::collections::BTreeMap<_,_>>(),"actionPolicies":a.actions.iter().map(|f|(&f.name,json!({"scope":f.scope,"concurrency":f.concurrency,"lifetime":f.lifetime}))).collect::<std::collections::BTreeMap<_,_>>(),"reactivity":a.reactivity,"name":a.name,"reads":a.reads,"uses":a.uses,"state":fields,"code":code,"template":lowered.tree,"slots":lowered.values.len(),"descriptors":lowered.descriptors(),"dependencies":a.actions.iter().map(|a|(&a.name,a.dependencies.clone())).collect::<std::collections::BTreeMap<_,_>>(),"actions":a.actions.iter().map(|f|(&f.name,&f.parameters)).collect::<std::collections::BTreeMap<_,_>>(),"resources":a.resources.iter().map(|r|(&r.name,json!({"query":r.query,"options":r.options,"kind":p.operations.iter().find(|o|o.name==r.operation).unwrap().kind,"operation":r.operation,"type":r.ty,"ready":r.ready,"watchType":r.watch.as_ref().map(|e|e.ty.clone()).unwrap_or(crate::ast::Type::Null)}))).collect::<std::collections::BTreeMap<_,_>>()});
            config["viewBindings"] = json!(view_bindings);
            if a.headless {
                config["headless"] = json!(true);
            }
            if let Some((lowered_surfaces, _)) = &surface_lowering {
                config["surfaces"] = json!(
                    lowered_surfaces
                        .iter()
                        .map(|(slot, s)| {
                            json!({
                                "slot": slot,
                                "template": s.tree,
                                "slots": s.values.len(),
                                "descriptors": s.descriptors(),
                            })
                        })
                        .collect::<Vec<_>>()
                );
            }
            if !a.references.is_empty() {
                config["references"] = json!(a.references.iter().map(|r| json!({"kind":r.kind,"key":r.key})).collect::<Vec<_>>());
            }
            if !a.scope_references.is_empty() {
                config["scopeReferences"] = json!(a.scope_references.iter().map(|(scope, refs)| (scope, refs.iter().map(|(index, r)| (index, json!({"kind":r.kind,"key":r.key}))).collect::<std::collections::BTreeMap<_, _>>())).collect::<std::collections::BTreeMap<_, _>>());
            }
            config
        })
        .collect();
    let factories = if static_execution {
        let entries = actors
            .iter_mut()
            .map(|a| {
                let code = a.as_object_mut().unwrap().remove("code").unwrap();
                format!(
                    "[{}]:api=>{{return {};}}",
                    a["name"],
                    code.as_str().unwrap()
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        // Only compiler-generated checked expressions enter these factories.
        // This is AOT execution, not a sandbox for arbitrary authored JavaScript.
        format!(
            "const staticActors=(()=>{{const fetch=undefined,document=undefined,WebSocket=undefined,localStorage=undefined,window=undefined,globalThis=undefined,sessionStorage=undefined,location=undefined,navigator=undefined,program=undefined;return harden({{{entries}}});}})();\n"
        )
    } else {
        String::new()
    };
    let runtime_schemas = super::runtime_schemas::select(checked);
    let is_uix = checked.features.profile == super::profile::Profile::Uix1;
    let native_aria = if is_uix {
        json!({"roles":super::native_aria::roles(),"states":super::native_aria::states()})
    } else {
        json!({"roles":{},"states":{}})
    };
    let config = json!({"nativeAria":native_aria,"features":checked.features,"scalars":runtime_schemas.scalars,"unions":runtime_schemas.unions,"providers":checked.deployment.operations,"records":runtime_schemas.records,"data":data,"actors":actors,"policy":{"actors":checked.authority.actors,"capabilities":checked.authority.capabilities,"operations":checked.authority.operations}});
    let has_feature = |name: &str| checked.features.required_features.iter().any(|f| f == name);
    let has_adapter = |name: &str| {
        checked.deployment.operations.values().any(|b| {
            b.transport == crate::providers::Transport::Host && b.adapter.as_deref() == Some(name)
        })
    };
    let has_editor = has_feature("UIX-07.editor");
    let has_reader_v2 = has_feature("UIX-07.reader.v2");
    let has_document_offsets = has_editor || has_reader_v2;
    let has_reader = has_feature("UIX-07.reader") || has_reader_v2 || has_editor;
    let has_documents = has_feature("UIX-07.values") || has_reader || has_editor;
    let drag = if uses_drag(checked) {
        super::drag::emit()
    } else {
        "const dragOverlaySlots=new WeakMap();function installDrag(){}function snapshotDragMotion(){return null;}function validateDragPlan(){}function publishDrags(){}function animateDragMotion(){}".into()
    };
    let mut config = config;
    let has_layout_features = !p.layout_nodes.is_empty()
        || checked
            .ir
            .actors
            .iter()
            .any(|a| a.headless || !a.surfaces.is_empty());
    if !p.layout_nodes.is_empty() {
        config["layout_nodes"] = json!(p.layout_nodes);
    }
    if let Some(neutral) = &checked.neutral {
        config["valueProfile"] = json!(neutral.value_profile);
    }
    // The host assertion `pnAdmit` makes at mount. Present exactly when the
    // program declares a browser host contract.
    if p.host_contract.is_some() {
        config["presentation"] = json!({"profile":"trusted-document-v1","scope":"document"});
    }
    if embedded.is_some() {
        config["layout"] = json!(p.layout);
        config["navigation"] = json!(checked.deployment.operations.values().any(|binding| {
            binding.transport == crate::providers::Transport::Host
                && binding.adapter.as_deref().is_some_and(|name| {
                    name.starts_with("history_")
                        || matches!(name, "external_open" | "navigation_guard")
                })
        }));
    }
    if super::assets::enabled(checked) {
        config["assets"] = json!(
            checked
                .assets
                .manifest
                .assets
                .iter()
                .map(|asset| (asset.symbol.clone(), asset))
                .collect::<std::collections::BTreeMap<_, _>>()
        );
    }
    if let Some(formatting) = &checked.formatting {
        config["formatting"] = json!(formatting.json().expect("checked formatting data"));
    }
    let navigation = if embedded.is_some() {
        format!(
            "{}\nrouteReserved.add('app.mjs');\n",
            super::navigation_runtime::emit_embedded(base)
        )
    } else {
        super::navigation_runtime::emit(base)
    };
    let host_adapters = super::host_adapters::emit(
        has_adapter("canvas_points"),
        has_adapter("canvas_board"),
        has_adapter("force_graph"),
        has_adapter("tile_map"),
    );
    let web_runtime = [
        super::controls::SOURCE,
        super::native_runtime::SOURCE,
        super::native_dates::SOURCE,
        super::dialogs::SOURCE,
        drag.as_str(),
        if embedded.is_some() {
            super::dom::EMBEDDED
        } else {
            super::dom::SOURCE
        },
        super::recovery::SOURCE,
        crate::render::admission::SOURCE,
        super::observations::emit().as_str(),
        super::references::SOURCE,
        crate::render::focus::emit().as_str(),
        super::focus_restoration::SOURCE,
        super::focus_runtime::SOURCE,
        crate::render::scroll::SOURCE,
        super::interaction_services::SOURCE,
        super::activation::SOURCE,
        super::patch::SOURCE,
        if embedded.is_some() {
            super::host::EMBEDDED
        } else {
            super::host::SOURCE
        },
        host_adapters.as_str(),
        &navigation,
        if has_adapter("timer_once") {
            super::timers::SOURCE
        } else {
            ""
        },
        if has_feature("UIX-06.countdown") {
            super::countdown::SOURCE
        } else {
            ""
        },
        if embedded.is_some() {
            super::services::EMBEDDED
        } else {
            super::services::SOURCE
        },
        if has_documents {
            super::documents::SOURCE
        } else {
            "function documentServiceRequest(){fail('CAP_DENIED');}"
        },
        if has_documents {
            super::document_links::SOURCE
        } else {
            "function documentLinkPolicy(){return {allowsExternal:()=>false,allowsRoute:()=>false};}"
        },
        if has_reader {
            super::document_reader::SOURCE
        } else {
            "function validateDocumentReaders(){}"
        },
        if has_document_offsets {
            super::document_editor_dom::OFFSETS
        } else {
            ""
        },
        if has_editor {
            super::document_editor_dom::SOURCE
        } else {
            ""
        },
        if has_editor {
            super::document_editor_controller::SOURCE
        } else {
            ""
        },
        if has_editor {
            super::document_editor_runtime::SOURCE
        } else {
            "function editorOperation(){return false;}function editorServiceRequest(){fail('CAP_DENIED');}function validateDocumentEditors(){}"
        },
        super::view_services::SOURCE,
    ]
    .join("\n");
    let runtime = if embedded.is_some() {
        format!(
            "const globalStatus=null,report=()=>{{}};\nconst actors=new Map();let commits=0,scopeId=0,scheduled=false;\n{}\ntry{{\npnActivateSession();root.className=program.layout;\n{}\n{}\n{}\n{}\nreturn Object.freeze({{dispose:pnDispose}});\n}}catch(error){{pnDispose();throw error;}}",
            crate::runtime::provider::LIFETIME,
            crate::render::reconcile::SOURCE,
            crate::runtime::emit_provider(has_documents),
            web_runtime,
            super::bootstrap::EMBEDDED,
        )
    } else {
        format!(
            "(() => {{\nconst root=document.getElementById('app'), globalStatus=document.querySelector('[data-web-status]');\nconst report=m=>{{if(globalStatus)globalStatus.textContent=m;}};\nconst fail=code=>{{throw Object.assign(new Error(code),{{code}});}};\nconst actors=new Map();let commits=0,scopeId=0,scheduled=false;\n{}\n{}\n{}\n}})();",
            format_args!(
                "{}\n{}",
                crate::render::reconcile::SOURCE,
                crate::runtime::emit(has_documents)
            ),
            web_runtime,
            super::bootstrap::SOURCE
        )
    };
    let runtime = if super::assets::enabled(checked) {
        if embedded.is_some() {
            match asset_urls {
                Some(urls) => super::assets::extend_inline(runtime, urls, has_reader, has_editor),
                None => super::assets::extend_embedded(runtime),
            }
        } else {
            super::assets::extend(runtime)
        }
    } else {
        runtime
    };
    let runtime = if checked.features.profile == super::profile::Profile::Legacy {
        runtime.replacen(",'UIX-14.v1'", "", 1)
    } else {
        runtime
    };
    let runtime = if checked.ir.base_schema_version >= crate::ir::FOLD_SCHEMA_VERSION {
        runtime.replacen("const apiFor=a=>harden({", r#"const apiFor=a=>harden({
 foldCheck:(value,type)=>harden(typedLocal(a,value,type)),
 foldTextLimits:type=>{if(type==='text')return harden([__IFC_LIMIT_text_bytes__,__IFC_LIMIT_text_bytes__]);const t=type.record&&program.scalars[type.record];if(t?.kind!=='text')fail('TYPE_DENIED');return harden([t.max_utf8_bytes,t.max_utf16_units??t.max_utf8_bytes]);},
"#, 1)
    } else {
        runtime
    };
    let runtime = if has_documents
        && checked.ir.base_schema_version >= crate::ir::COLLECTION_SCHEMA_VERSION
    {
        runtime.replacen(
            "const apiFor=a=>harden({",
            &format!(
                "{}\n{}",
                super::document_outline::RANGES,
                super::document_outline::API
            ),
            1,
        )
    } else {
        runtime
    };
    let runtime = if checked
        .features
        .required_features
        .iter()
        .any(|f| f == "UIX-07.reader.v2")
    {
        super::document_reader_v2::extend(runtime)
    } else {
        runtime
    };
    let runtime = checked.features.extension_runtime(runtime);
    let runtime = if checked
        .features
        .required_features
        .iter()
        .any(|f| f == "UIX-02.refs.anchors")
    {
        super::anchors::extend(
            runtime,
            has_reader_v2,
            has_feature("UIX-07.editor.anchors"),
            has_editor,
        )
    } else {
        runtime
    };
    let runtime = super::control_invalid::runtime(&checked.ir, runtime);
    let runtime = super::patch::svg_runtime(&checked.ir, runtime);
    let runtime = super::typed_styles::runtime(&checked.program, &runtime);
    let runtime = if checked.formatting.is_some() {
        super::formatting::runtime(runtime)
    } else {
        runtime
    };
    let runtime = if has_conversions {
        conversion_runtime(runtime)
    } else {
        runtime
    };
    let runtime = if has_layout_features {
        layout_runtime(
            runtime,
            embedded.is_some(),
            super::assets::enabled(checked),
            has_feature("UIX-02.refs.anchors"),
            has_reader_v2,
        )
    } else {
        runtime
    };
    let runtime = if static_execution {
        runtime.replace("const compartment=new Compartment({api});a.instance=compartment.evaluate(config.code);", "a.instance=staticActors[config.name](api);")
            .replace("SES active / ", "Static checked code / ")
    } else {
        runtime
    };
    let runtime = crate::limits::javascript(&runtime);
    if let Some(metadata) = embedded {
        let admission = crate::limits::javascript(&crate::runtime::provider::admission_source(
            static_execution,
        ));
        let admission = if has_layout_features {
            layout_embed_admission(admission)
        } else {
            admission
        };
        return format!(
            "{}\n{}\n{}\n{}\nconst staticExecution={static_execution};\n{factories}export async function mount(root,environment){{\nconst program=JSON.parse({});\n{}\nconst metadata=harden(JSON.parse({}));\n{}\n{runtime}\n}}\n",
            crate::providers::neutral::javascript::codec_source(),
            admission,
            crate::providers::neutral::javascript::plan_source(),
            crate::limits::javascript(crate::runtime::provider_transport::SOURCE),
            js(&config.to_string()),
            crate::runtime::TYPE_TABLES,
            js(metadata),
            crate::limits::javascript(crate::runtime::provider::MOUNT),
        );
    }
    format!(
        "'use strict';\nlockdown();\nconst staticExecution={static_execution};\n{factories}const program = {config};\n{}\n{runtime}",
        crate::runtime::TYPE_TABLES
    )
}

fn layout_embed_admission(mut source: String) -> String {
    let keys_old = "['credentials','navigation','transport','presentation']";
    assert_eq!(
        source.matches(keys_old).count(),
        1,
        "pnAdmit keys hook changed"
    );
    source = source.replacen(
        keys_old,
        "['credentials','navigation','transport','presentation','surfaces']",
        1,
    );
    let ret_old = "return {installed,plans:checkedPlans,credentials,transportFetch,navigationHost,navigationSnapshot,signal:env.signal,session,snapshot,storageScope};";
    assert_eq!(
        source.matches(ret_old).count(),
        1,
        "pnAdmit return hook changed"
    );
    source = source.replacen(
        ret_old,
        "let admittedSurfaces=null;if(Object.hasOwn(env,'surfaces')){const s=pnObject(env.surfaces);admittedSurfaces=Object.freeze(s);}\n return {installed,plans:checkedPlans,credentials,transportFetch,navigationHost,navigationSnapshot,signal:env.signal,session,snapshot,storageScope,surfaces:admittedSurfaces};",
        1,
    );
    source
}

fn layout_runtime(
    mut source: String,
    embedded: bool,
    has_assets: bool,
    has_anchors: bool,
    has_reader_v2: bool,
) -> String {
    let replace_once = |src: &mut String, old: &str, new: &str| {
        assert_eq!(
            src.matches(old).count(),
            1,
            "layout runtime hook changed: {old}"
        );
        *src = src.replacen(old, new, 1);
    };

    if embedded {
        replace_once(
            &mut source,
            "let pnRetired=false,pnSessionSubscription=null;",
            "const pnMountedSurfaces=[];let pnRetired=false,pnSessionSubscription=null;",
        );
        replace_once(
            &mut source,
            "if(pnMountedRoots.get(root)===reservation)pnMountedRoots.delete(root);",
            "for(const el of pnMountedSurfaces){el.replaceChildren();if(pnMountedRoots.get(el)===reservation)pnMountedRoots.delete(el);}pnMountedSurfaces.length=0;\n if(pnMountedRoots.get(root)===reservation)pnMountedRoots.delete(root);",
        );
    }

    replace_once(
        &mut source,
        "function render(a){\n if(!a.live)return;\n",
        "function render(a){\n if(!a.live)return;\n if(a.config.headless){try{flushResources(a);a.lastRenderSucceeded=true;}catch(e){a.lastRenderSucceeded=false;}return;}\n",
    );
    replace_once(
        &mut source,
        "function setStatus(a,m){a.message=m;if(uix&&a.degraded)return;for(const el of a.root.querySelectorAll('[data-runtime-status]'))el.textContent=m;}",
        "function setStatus(a,m){a.message=m;if(a.config.headless||!a.root||uix&&a.degraded)return;for(const r of actorRoots(a))for(const el of r.querySelectorAll('[data-runtime-status]'))el.textContent=m;}",
    );
    replace_once(
        &mut source,
        "if(uix)a.message='Rejected: '+code;else setStatus(a,'Rejected: '+code);a.root.dataset.runtimeError=code;",
        "if(uix)a.message='Rejected: '+code;else setStatus(a,'Rejected: '+code);if(a.config.headless||!a.root)return;a.root.dataset.runtimeError=code;",
    );
    replace_once(
        &mut source,
        "owned:a.root.contains(element)",
        "owned:actorOwns(a,element)",
    );
    let activate_images = if has_assets { "activateImages();" } else { "" };
    let resolve_anchors = if has_anchors {
        "queueMicrotask(()=>{for(const r of anchorRecords)if(r.serviceActor===a&&r.live&&r.el.isConnected){anchorResolve(r);anchorRetry(r);}anchorSchedule();});"
    } else {
        ""
    };
    let recover_view_new = format!(
        r#"function recoverView(a,focus){{
 if(a.config.headless)return;
 if(a.config.surfaces&&a.config.surfaces.length){{
  a.viewLifetime.dispose();for(const r of a.roots.values())r.replaceChildren();a.trees=[];a.tree=[];a.mounted=false;
  a.viewLifetime=lifetime(a.lifetime);
  if(!a.accepted){{referenceDropAttachments(a);return;}}
  a.preparation={{fresh:[],recovering:true}};
  try{{
   referenceBegin(a);
   const trees=a.config.surfaces.map((s,i)=>s.template.map(n=>mount(a,n,a.accepted[i],'s'+i)));
   const references=referenceWebPrepare(a);
   a.config.surfaces.forEach((s,i)=>{{a.roots.get(s.slot).append(...flat(trees[i]));}});
   a.trees=trees;a.tree=trees.flat();a.mounted=true;referenceWebApply(a,references);
   nativeSync(a);if(!focusManaged(a))for(const r of a.roots.values())restoreFocus(focus,r);
   activateHosts();{activate_images}syncDialogs();syncViewServices();referenceWebPresent(a,references);publishDrags(a);
   if(references)referencePublish(a,references.candidate);
   {resolve_anchors}
   for(const r of references?.records||[])r.focusMounted=true;
  }}catch(e){{referenceDropAttachments(a);a.viewLifetime.dispose();for(const r of a.roots.values())r.replaceChildren();a.trees=[];a.tree=[];a.viewLifetime=lifetime(a.lifetime);throw e;}}
  finally{{a.preparation=null;}}
  return;
 }}"#
    );
    replace_once(
        &mut source,
        "function recoverView(a,focus){",
        &recover_view_new,
    );
    if has_reader_v2 {
        replace_once(
            &mut source,
            "walk(nodes,values);validateDocumentReaderV2Plan(a,nodes,values,count,total);",
            "walk(nodes,values);validateDocumentReaderV2Plan(a,nodes,values,budget);",
        );
        replace_once(
            &mut source,
            "function validateDocumentReaderV2Plan(actor,nodes,values,count=0,total=0){function walk(ns,v){for(const n of ns){if(n.kind==='host'&&program.providers[n.operation]?.adapter==='document_reader_v2'){const plan=documentInteractionPlan(actor,v[n.slot]);if(++count>__IFC_LIMIT_reader_instances__||(total+=plan.snapshot.node_count)>__IFC_LIMIT_reader_nodes__)fail('DOCUMENT_READER_LIMIT');}",
            "function validateDocumentReaderV2Plan(actor,nodes,values,budget={count:0,total:0}){function walk(ns,v){for(const n of ns){if(n.kind==='host'&&program.providers[n.operation]?.adapter==='document_reader_v2'){const plan=documentInteractionPlan(actor,v[n.slot]);if(++budget.count>__IFC_LIMIT_reader_instances__||(budget.total+=plan.snapshot.node_count)>__IFC_LIMIT_reader_nodes__)fail('DOCUMENT_READER_LIMIT');}",
        );
    }

    let refresh_surfaces_new = format!(
        r#"function refreshSurfaces(a){{
 a.rendering=true;const previous=a.instances,accepted=a.accepted,focus=focusSnapshot(a),motion=snapshotDragMotion(a),focusBoundaries=[];let committing=false;
 if(uix){{const visit=records=>{{for(const r of records||[]){{if(r.focusCommitExit&&(r.el.contains(focus.element)||r.focusPending()))focusBoundaries.push({{r,internal:r.focusPending()}});visit(r.children);}}}};visit(a.tree);}}
 const preparation={{fresh:[]}};a.preparation=preparation;
 nativeFocusDepth++;
 try{{
  referenceBegin(a);
  a.nextInstances=new Map();
  const rawSurfaces=a.instance.view();
  const renderBudget={{n:0,actor:a}};
  const vs=a.config.surfaces.map((s,i)=>values(rawSurfaces[i],s.descriptors,renderBudget,a.nextInstances));
  const instances=a.nextInstances;
  preparation.instances=instances;
  contentRetain(a,preparation,vs);
  const dragBudget={{surfaces:0}},readerBudget={{count:0,total:0}},editorBudget={{count:0}};
  for(let i=0;i<a.config.surfaces.length;i++){{
   const s=a.config.surfaces[i],v=vs[i];
   nativePlan(s.template,v);validateDragPlan(a,s.template,v,dragBudget);validateDocumentReaders(a,s.template,v,readerBudget);validateDocumentEditors(a,s.template,v,editorBudget);
  }}
  let commit;
  if(a.mounted){{
   const commits=[];
   a.config.surfaces.forEach((s,i)=>{{
    shape(a.roots.get(s.slot),a.trees[i]);
    for(const r of a.trees[i])commits.push(prepareUpdate(a,r,vs[i]));
   }});
   commit=()=>commits.forEach(apply=>apply());
  }}else{{
   const trees=a.config.surfaces.map((s,i)=>s.template.map(n=>mount(a,n,vs[i],'s'+i)));
   commit=()=>{{
    a.config.surfaces.forEach((s,i)=>{{a.roots.get(s.slot).replaceChildren(...flat(trees[i]));}});
    a.trees=trees;a.tree=trees.flat();a.mounted=true;
   }};
  }}
  const references=referenceWebPrepare(a);
  committing=true;commit();a.instances=instances;referenceWebApply(a,references);
  nativeSync(a);if(!focusManaged(a))for(const r of a.roots.values())restoreFocus(focus,r);
  activateHosts();{activate_images}syncDialogs();syncViewServices();referenceWebPresent(a,references);publishDrags(a);animateDragMotion(a,motion);
  const observationPlans=prepareObservations(a);
  if(references)referencePublish(a,references.candidate);
  referenceCommitAllocation(a);referenceRetireScopes(a);a.accepted=vs;{resolve_anchors}
  if(focusManaged(a))focusRestore(a,focus,references);
  publishObservations(a,observationPlans);
  for(const {{r,internal}} of focusBoundaries)if(r.live){{if(internal)r.focusDeferExit();else queueMicrotask(()=>{{if(a.live&&r.live&&r.lifetime.live&&r.el.isConnected)r.focusCommitExit();}});}}
  contentTransfer(a,preparation,a);contentDisposeScopes(a,previous,instances);
  for(const [path,cell]of previous)if(!instances.has(path))for(const name of Object.keys(cell.state))a.versions.delete('scope:'+path+':'+name);
 }}catch(e){{
  a.focusRecovering=true;
  referenceAbortAllocation(preparation.references);
  a.nextInstances=null;a.preparation=null;
  for(const owner of preparation.fresh)owner.dispose();
  contentDisposeScopes(a,preparation.instances,previous);a.accepted=accepted;
  if(committing){{a.instances=previous;try{{recoverView(a,focus);}}catch{{if(a.root)a.root.dataset.recoveryError='VIEW_RECOVERY_FAILED';}}}}
  throw e;
 }}finally{{contentRelease(a,preparation);nativeFocusDepth--;a.rendering=false;a.nextInstances=null;a.preparation=null;a.focusRecovering=false;}}
}}
function refresh(a){{
 if(a.config.headless)return;
 if(a.config.surfaces&&a.config.surfaces.length){{return refreshSurfaces(a);}}"#
    );
    replace_once(&mut source, "function refresh(a){", &refresh_surfaces_new);

    let embed_surfaces_init = if embedded {
        r#"
 if(admitted?.surfaces){
  const bound=[];
  const usesRoot=(Array.isArray(program.layout_nodes)&&program.layout_nodes.length>0)||program.actors.some(cfg=>!cfg.headless&&!(cfg.surfaces&&cfg.surfaces.length));
  for(const cfg of program.actors){
   for(const s of cfg.surfaces||[]){
    if(!Object.hasOwn(admitted.surfaces,s.slot))fail('SURFACE_MISSING');
    const el=admitted.surfaces[s.slot];
    if(!(el instanceof HTMLElement)||!el.isConnected||el.childNodes.length)fail('PN_ROOT');
    bound.push({actor:cfg.name,slot:s.slot,el});
   }
  }
  const containers=usesRoot?[...bound.map(b=>b.el),root]:bound.map(b=>b.el);
  for(let i=0;i<containers.length;i++){
   for(let j=i+1;j<containers.length;j++){
    const aEl=containers[i],bEl=containers[j];
    if(aEl===bEl||aEl.contains(bEl)||bEl.contains(aEl))fail('SURFACE_NESTING');
   }
  }
  for(const entry of bound){
   if(pnMountedRoots.has(entry.el))fail('PN_ROOT');
  }
  for(const entry of bound){
   pnMountedRoots.set(entry.el,reservation);pnMountedSurfaces.push(entry.el);layoutSlots.set(entry.slot,entry.el);
  }
 }"#
    } else {
        ""
    };

    let start_actor_old = r#"function startActor(initialConfig,existingFrame=null){
 const config={...initialConfig,state:structuredClone(initialConfig.state)};
 for(const f of Object.values(config.state))f.value=formInitValue(f.value,f.type);
 const container=document.createElement('div');container.dataset.compartment=config.name;
 const owner=lifetime();const a={config,initialConfig,instances:new Map(),nextInstances:null,lifetime:owner,viewLifetime:lifetime(owner),root:container,live:true,dirtyView:false,dirtyResources:new Set(Object.keys(config.resources)),rendering:false,versions:new Map(),executions:owner.executions,message:'Ready.',resources:{},actions:{},mounted:false};
 initBehaviorScopes(a);
 for(const name of Object.keys(config.resources))a.resources[name]=queryCell(a);owner.cleanup.add(()=>{for(const r of Object.values(a.resources))queryRetire(r,true);a.errorElement?.remove();a.errorElement=null;clearRecovery(a);});
 for(const name of Object.keys(config.actions))a.actions[name]={pending:false,error:null,active:new Set(),queue:[],generation:0};
 actors.set(config.name,a);const api=apiFor(a);const compartment=new Compartment({api});a.instance=compartment.evaluate(config.code);
 if(Object.values(a.instance.probe()).some(v=>v!=='undefined'))fail('SES_AMBIENT_AUTHORITY');
 const frame=existingFrame||(uix?document.createElement('div'):container);a.frame=frame;
 if(uix){frame.dataset.ifcActor=config.name;frame.style.display='contents';frame.actorOwner=owner;frame.append(container);owner.cleanup.add(()=>{if(frame.actorOwner===owner)frame.remove();});}
 if(!existingFrame)root.append(frame);
 if(uix)render(a);else refresh(a);dirtyActors.add(a);return a;
}"#;
    let implicit_slots_guard = if embedded {
        "!hasLayout&&!admitted?.surfaces"
    } else {
        "!hasLayout"
    };
    let start_actor_new = format!(
        r#"const layoutSlots=new Map();
function buildLayoutTree(nodes,slotMap){{
 const frag=document.createDocumentFragment();
 for(const node of nodes){{
  if(node.Text){{frag.append(document.createTextNode(node.Text.value));}}
  else if(node.ActorSlot){{
   const el=document.createElement('div');
   el.setAttribute('data-wodget-slot',node.ActorSlot.name);
   slotMap.set(node.ActorSlot.name,el);
   frag.append(el);
  }}else if(node.Element){{
   const el=document.createElement(node.Element.tag);
   for(const [k,v]of node.Element.attributes)el.setAttribute(k,v);
   el.append(buildLayoutTree(node.Element.children,slotMap));
   frag.append(el);
  }}
 }}
 return frag;
}}
function initLayoutSlots(){{
 const hasLayout=Array.isArray(program.layout_nodes)&&program.layout_nodes.length>0;
 if(hasLayout){{
  root.append(buildLayoutTree(program.layout_nodes,layoutSlots));
 }}{embed_surfaces_init}
 if({implicit_slots_guard}){{
  for(const cfg of program.actors){{
   for(const s of cfg.surfaces||[]){{
    if(!layoutSlots.has(s.slot)){{
     const el=document.createElement('div');
     el.setAttribute('data-wodget-slot',s.slot);
     root.append(el);
     layoutSlots.set(s.slot,el);
    }}
   }}
  }}
 }}
 for(const cfg of program.actors){{
  for(const s of cfg.surfaces||[]){{
   if(!layoutSlots.has(s.slot))fail('SURFACE_MISSING');
  }}
 }}
}}
function startActor(initialConfig,existingFrame=null){{
 const config={{...initialConfig,state:structuredClone(initialConfig.state)}};
 for(const f of Object.values(config.state))f.value=formInitValue(f.value,f.type);
 const owner=lifetime();
 const isHeadless=!!config.headless;
 const hasSurfaces=Array.isArray(config.surfaces)&&config.surfaces.length>0;
 const container=(isHeadless||hasSurfaces)?null:document.createElement('div');
 if(container)container.dataset.compartment=config.name;
 const a={{config,initialConfig,instances:new Map(),nextInstances:null,lifetime:owner,viewLifetime:lifetime(owner),root:container,roots:hasSurfaces?new Map():null,frames:hasSurfaces?new Map():null,trees:hasSurfaces?[]:null,live:true,dirtyView:false,dirtyResources:new Set(Object.keys(config.resources)),rendering:false,versions:new Map(),executions:owner.executions,message:'Ready.',resources:{{}},actions:{{}},mounted:false}};
 initBehaviorScopes(a);
 for(const name of Object.keys(config.resources))a.resources[name]=queryCell(a);owner.cleanup.add(()=>{{for(const r of Object.values(a.resources))queryRetire(r,true);a.errorElement?.remove();a.errorElement=null;clearRecovery(a);}});
 for(const name of Object.keys(config.actions))a.actions[name]={{pending:false,error:null,active:new Set(),queue:[],generation:0}};
 actors.set(config.name,a);const api=apiFor(a);const compartment=new Compartment({{api}});a.instance=compartment.evaluate(config.code);
 if(Object.values(a.instance.probe()).some(v=>v!=='undefined'))fail('SES_AMBIENT_AUTHORITY');
 if(isHeadless){{
  a.frame=null;flushResources(a);dirtyActors.add(a);return a;
 }}
 if(hasSurfaces){{
  for(const s of config.surfaces){{
   const slotEl=layoutSlots.get(s.slot);if(!slotEl)fail('SURFACE_MISSING');
   const sc=document.createElement('div');sc.dataset.compartment=config.name;sc.dataset.wodgetSurface=s.slot;
   const reused=existingFrame?.get?.(s.slot)||null;
   const frame=reused||(uix?document.createElement('div'):sc);
   if(uix){{frame.dataset.ifcActor=config.name;frame.style.display='contents';frame.actorOwner=owner;frame.append(sc);owner.cleanup.add(()=>{{if(frame.actorOwner===owner)frame.remove();}});}}
   else{{owner.cleanup.add(()=>{{sc.remove();}});}}
   if(!reused)slotEl.append(frame);
   a.roots.set(s.slot,sc);a.frames.set(s.slot,frame);
  }}
  a.root=a.roots.get(config.surfaces[0].slot);a.frame=a.frames.get(config.surfaces[0].slot);
  if(uix)render(a);else refresh(a);dirtyActors.add(a);return a;
 }}
 const frame=existingFrame||(uix?document.createElement('div'):container);a.frame=frame;
 if(uix){{frame.dataset.ifcActor=config.name;frame.style.display='contents';frame.actorOwner=owner;frame.append(container);owner.cleanup.add(()=>{{if(frame.actorOwner===owner)frame.remove();}});}}
 if(!existingFrame)root.append(frame);
 if(uix)render(a);else refresh(a);dirtyActors.add(a);return a;
}}"#
    );
    replace_once(&mut source, start_actor_old, &start_actor_new);
    replace_once(
        &mut source,
        "for(const config of program.actors)startActor(config);",
        "initLayoutSlots();for(const config of program.actors)startActor(config);",
    );
    source
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Span, Type, Value};

    fn mk_expr(kind: ExprKind, ty: Type) -> Expr {
        Expr {
            origins: vec![],
            kind,
            ty,
            span: Span {
                line: 1,
                column: 1,
                file: None,
                range: None,
                generated: true,
            },
            dependencies: crate::ir::DepMap::default(),
            computed_fields: crate::ir::NameSet::default(),
            derived_depth: 0,
            evaluation_depth: 0,
        }
    }

    fn local(name: &str, ty: Type) -> Expr {
        mk_expr(
            ExprKind::Source(SourceRef::Local {
                name: name.to_owned(),
            }),
            ty,
        )
    }

    fn parse_js_ok(code: &str) {
        let alloc = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&alloc, code, oxc_span::SourceType::cjs()).parse();
        assert!(
            parsed.errors.is_empty() && !parsed.panicked,
            "JS parse errors in `{code}`: {:?}",
            parsed.errors
        );
    }

    #[test]
    fn runtime_js_sources_expand_and_parse_cleanly() {
        let values_js = crate::limits::javascript(crate::values::javascript::SOURCE);
        parse_js_ok(&values_js);
        assert!(!values_js.contains("function convertValue("));
        let conv_js = crate::limits::javascript(crate::values::javascript::CONVERSION_SOURCE);
        parse_js_ok(&conv_js);
        let fmt_js = crate::values::formatting::javascript();
        parse_js_ok(&fmt_js);
        let runtime_js = crate::limits::javascript(&crate::runtime::emit(false));
        parse_js_ok(&runtime_js);
        assert!(!runtime_js.contains("convert:(op,args)=>convertValue(op,args),"));
        let runtime_with_conv =
            crate::limits::javascript(&conversion_runtime(crate::runtime::emit(false)));
        parse_js_ok(&runtime_with_conv);
        assert!(runtime_with_conv.contains("convert:(op,args)=>convertValue(op,args),"));
        assert!(runtime_with_conv.contains("decodeJson:(raw,type)=>decodeJson(raw,type),"));
        assert!(
            runtime_with_conv
                .contains("encodeJson:(value,type,alias)=>encodeJson(value,type,alias),")
        );
        let provider_js = crate::limits::javascript(&crate::runtime::emit_provider(false));
        parse_js_ok(&provider_js);
        let math_js = format!("const $math={MATH_HELPER};");
        parse_js_ok(&math_js);
        assert!(!math_js.contains("case'trunc':"));
        let math_trunc_js = format!("const $math={MATH_HELPER_TRUNC};");
        parse_js_ok(&math_trunc_js);
        assert!(math_trunc_js.contains("case'trunc':r=Math.trunc(a[0]);if(r===0)r=0;break;"));
    }

    #[test]
    fn all_tier1_to_tier3_conversion_calls_emit_valid_expected_js() {
        let s = local("s", Type::Text);
        let n = local("n", Type::Number);
        let x = local("x", Type::Record("Int64".into()));
        let d = local("d", Type::Record("Money".into()));
        let r = local("r", Type::Record("Rounding".into()));
        let ts = local("ts", Type::Record("Instant".into()));
        let dt = local("dt", Type::Record("Date".into()));
        let z = local("z", Type::Record("Zone".into()));
        let j = local("j", Type::Record("Json".into()));
        let fmt = local("fmt", Type::Record("DecimalFormat".into()));
        let v = local("v", Type::Record("Payload".into()));
        let lit_two = mk_expr(ExprKind::Literal(Value::Number(2.0)), Type::Number);

        let cases: Vec<(&str, Vec<Expr>, Type, &str)> = vec![
            (
                "$parse_number",
                vec![s.clone()],
                Type::Option(Box::new(Type::Number)),
                "api.convert(\"parse_number\",[locals[\"s\"]])",
            ),
            (
                "$parse_bool",
                vec![s.clone()],
                Type::Option(Box::new(Type::Bool)),
                "api.convert(\"parse_bool\",[locals[\"s\"]])",
            ),
            (
                "$to_number",
                vec![x.clone()],
                Type::Number,
                "api.convert(\"to_number\",[locals[\"x\"]])",
            ),
            (
                "$exact_number",
                vec![x.clone()],
                Type::Option(Box::new(Type::Number)),
                "api.convert(\"exact_number\",[locals[\"x\"]])",
            ),
            (
                "$approx_number",
                vec![x.clone()],
                Type::Number,
                "api.convert(\"approx_number\",[locals[\"x\"]])",
            ),
            (
                "$from_number:Int32",
                vec![n.clone()],
                Type::Option(Box::new(Type::Record("Int32".into()))),
                "api.convert(\"from_number\",[\"Int32\",locals[\"n\"]])",
            ),
            (
                "$conv_int:Int32",
                vec![x.clone()],
                Type::Option(Box::new(Type::Record("Int32".into()))),
                "api.parseScalar(\"Int32\",locals[\"x\"])",
            ),
            (
                "$int_to_dec:Money",
                vec![x.clone()],
                Type::Option(Box::new(Type::Record("Money".into()))),
                "api.convert(\"int_to_dec\",[\"Money\",locals[\"x\"]])",
            ),
            (
                "$widen_dec:BigMoney",
                vec![d.clone()],
                Type::Record("BigMoney".into()),
                "api.convert(\"widen_dec\",[\"BigMoney\",locals[\"d\"]])",
            ),
            (
                "$dec_from_number:Money",
                vec![n.clone(), r.clone()],
                Type::Option(Box::new(Type::Record("Money".into()))),
                "api.convert(\"dec_from_number\",[\"Money\",locals[\"n\"],locals[\"r\"]])",
            ),
            (
                "$dec_rescale:Money",
                vec![d.clone(), r.clone()],
                Type::Option(Box::new(Type::Record("Money".into()))),
                "api.convert(\"dec_rescale\",[\"Money\",locals[\"d\"],locals[\"r\"]])",
            ),
            (
                "$int_from_dec:Int32",
                vec![d.clone(), r.clone()],
                Type::Option(Box::new(Type::Record("Int32".into()))),
                "api.convert(\"int_from_dec\",[\"Int32\",locals[\"d\"],locals[\"r\"]])",
            ),
            (
                "$parse_int:Int32",
                vec![s.clone()],
                Type::Option(Box::new(Type::Record("Int32".into()))),
                "api.convert(\"parse_int\",[\"Int32\",locals[\"s\"]])",
            ),
            (
                "$parse_dec:Money",
                vec![s.clone()],
                Type::Option(Box::new(Type::Record("Money".into()))),
                "api.convert(\"parse_dec\",[\"Money\",locals[\"s\"]])",
            ),
            (
                "$parse_dec_rounded:Money",
                vec![s.clone(), r.clone()],
                Type::Option(Box::new(Type::Record("Money".into()))),
                "api.convert(\"parse_dec_rounded\",[\"Money\",locals[\"s\"],locals[\"r\"]])",
            ),
            (
                "$to_fixed",
                vec![n.clone(), lit_two.clone()],
                Type::Option(Box::new(Type::Text)),
                "api.convert(\"to_fixed\",[locals[\"n\"],2.0])",
            ),
            (
                "format_number",
                vec![n.clone(), fmt],
                Type::Text,
                "api.format(\"format_number\",[locals[\"n\"],locals[\"fmt\"]])",
            ),
            (
                "$try_text",
                vec![x.clone()],
                Type::Option(Box::new(Type::Text)),
                "api.convert(\"try_text\",[locals[\"x\"]])",
            ),
            (
                "$epoch_ms",
                vec![ts.clone()],
                Type::Number,
                "api.convert(\"epoch_ms\",[locals[\"ts\"]])",
            ),
            (
                "$from_epoch_ms:Instant",
                vec![n.clone()],
                Type::Option(Box::new(Type::Record("Instant".into()))),
                "api.convert(\"from_epoch_ms\",[\"Instant\",locals[\"n\"]])",
            ),
            (
                "$date_utc:Date",
                vec![ts.clone()],
                Type::Record("Date".into()),
                "(locals[\"ts\"]).slice(0,10)",
            ),
            (
                "$date_zone:Date",
                vec![ts, z.clone()],
                Type::Option(Box::new(Type::Record("Date".into()))),
                "api.format('date_zone',[locals[\"ts\"],locals[\"z\"]])",
            ),
            (
                "$instant_utc:Instant",
                vec![dt.clone()],
                Type::Record("Instant".into()),
                "((locals[\"dt\"])+'T00:00:00.000Z')",
            ),
            (
                "$instant_zone:Instant",
                vec![dt.clone(), z],
                Type::Option(Box::new(Type::Record("Instant".into()))),
                "api.format('instant_zone',[locals[\"dt\"],locals[\"z\"]])",
            ),
            (
                "$date_parts",
                vec![dt],
                Type::Record("DateParts".into()),
                "api.convert(\"date_parts\",[locals[\"dt\"]])",
            ),
            (
                "$date_from_parts:Date",
                vec![n.clone(), n.clone(), n.clone()],
                Type::Option(Box::new(Type::Record("Date".into()))),
                "api.convert(\"date_from_parts\",[\"Date\",locals[\"n\"],locals[\"n\"],locals[\"n\"]])",
            ),
            (
                "$parse_radix:Int32",
                vec![s.clone(), lit_two.clone()],
                Type::Option(Box::new(Type::Record("Int32".into()))),
                "api.convert(\"parse_radix\",[\"Int32\",locals[\"s\"],2.0])",
            ),
            (
                "$format_radix",
                vec![x, lit_two],
                Type::Option(Box::new(Type::Text)),
                "api.convert(\"format_radix\",[locals[\"x\"],2.0])",
            ),
            (
                "$code_point_at",
                vec![s, n.clone()],
                Type::Option(Box::new(Type::Number)),
                "api.convert(\"code_point_at\",[locals[\"s\"],locals[\"n\"]])",
            ),
            (
                "$from_code_point",
                vec![n.clone()],
                Type::Option(Box::new(Type::Text)),
                "api.convert(\"from_code_point\",[locals[\"n\"]])",
            ),
            (
                "$decode_json",
                vec![j],
                Type::Option(Box::new(Type::Record("Payload".into()))),
                "api.decodeJson(locals[\"j\"],{\"record\":\"Payload\"})",
            ),
            (
                "$encode_json:Json",
                vec![v],
                Type::Option(Box::new(Type::Record("Json".into()))),
                "api.encodeJson(locals[\"v\"],{\"record\":\"Payload\"},\"Json\")",
            ),
        ];

        for (name, args, ty, expected) in cases {
            let e = mk_expr(ExprKind::Call(name.to_owned(), args), ty);
            let emitted = expr(&e);
            assert_eq!(emitted, expected, "mismatch for {name}");
            parse_js_ok(&format!("({emitted});"));
        }

        // Also check trunc emits guarded $math('trunc', ...) when inside an actor scope.
        ACTOR_TYPES.with(|cell| {
            *cell.borrow_mut() = Some(TypeInterner::default());
        });
        let trunc_emitted = expr(&mk_expr(
            ExprKind::Call("trunc".into(), vec![n]),
            Type::Number,
        ));
        let uses_math = ACTOR_TYPES.with(|cell| {
            let interner = cell.borrow_mut().take().unwrap();
            interner.uses_math
        });
        assert_eq!(trunc_emitted, "$math('trunc',locals[\"n\"])");
        assert!(uses_math);
        parse_js_ok(&format!("({trunc_emitted});"));
    }
}

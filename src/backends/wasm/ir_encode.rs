//! Direct typed encoder from checked Wodget IR (`crate::ir::Program`),
//! `crate::ast::Program`, and policy/authority metadata into the compact
//! deterministic `WIR1` v7 binary format (with deduplicated `StringTable`,
//! checked operation `output_type` / `item_type` `TypeSpec`s, and per-parameter
//! `[min, max]` style bounds) executed by `actor_wasm_runtime.wasm` and
//! `actor_wasm_runtime_core.wasm`.
//!
//! No `ir.json` serialization or `serde_json` round-trip is performed.

use crate::{
    Diagnostic,
    ast::{self, BinaryOp, Concurrency, Invalidation, Lifetime, OperationKind, UnaryOp},
    check::{Checked, Policy},
    ir,
    values::Scalar,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Four-byte magic prefix for Wodget binary IR modules.
pub const WIR_MAGIC: &[u8; 4] = b"WIR1";

/// Current `WIR1` binary format version (matches `crates/actor-wasm-runtime`).
pub const WIR_VERSION: u32 = 7;
pub const WIR_PROFILE_VERSION: u32 = 8;
pub const WIR_CONV_VERSION: u32 = 9;
pub const WIR_CAP_TABLE_VERSION: u32 = 10;
pub const WIR_LAYOUT_VERSION: u32 = 11;
pub const WIR_STORE_SCHEMA_VERSION: u32 = 12;
pub const WIR_FORMATTING_VERSION: u32 = 13;

/// Maximum number of deduplicated entries in a `WIR1` v5 `StringTable`.
pub const MAX_STRING_TABLE_LEN: usize = 131_072;

const MAX_TYPE_SPEC_DEPTH: usize = 120;
const INLINE_OP_SPEC_SOFT_LIMIT: usize = 4096;
const INLINE_OP_SPEC_AGGREGATE_LIMIT: usize = 16_384;

fn wir_err(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("WASM_IR_ENCODE", message, 0, 0)
}

fn op_kind_code(kind: OperationKind) -> u8 {
    match kind {
        OperationKind::Query => 0,
        OperationKind::Mutation => 1,
        OperationKind::Stream => 2,
        OperationKind::View => 3,
    }
}

fn binary_op_code(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::Add => 0,
        BinaryOp::Subtract => 1,
        BinaryOp::Multiply => 2,
        BinaryOp::Divide => 3,
        BinaryOp::Equal => 4,
        BinaryOp::NotEqual => 5,
        BinaryOp::Less => 6,
        BinaryOp::LessEqual => 7,
        BinaryOp::Greater => 8,
        BinaryOp::GreaterEqual => 9,
        BinaryOp::And => 10,
        BinaryOp::Or => 11,
    }
}

fn unary_op_code(op: UnaryOp) -> u8 {
    match op {
        UnaryOp::Not => 0,
        UnaryOp::Negate => 1,
    }
}

fn concurrency_code(mode: Concurrency) -> u8 {
    match mode {
        Concurrency::Drop => 0,
        Concurrency::Latest => 1,
        Concurrency::Queue => 2,
        Concurrency::Parallel => 3,
    }
}

fn lifetime_code(mode: Lifetime) -> u8 {
    match mode {
        Lifetime::Scope => 0,
        Lifetime::Actor => 1,
    }
}

struct EncodeCtx<'a> {
    program: &'a ast::Program,
    ir: &'a ir::Program,
}

struct BinWriter {
    buf: Vec<u8>,
    strings: Vec<String>,
    string_index: HashMap<String, u32>,
    type_table: Vec<Vec<u8>>,
    type_table_index: HashMap<Vec<u8>, u32>,
    named_type_index: HashMap<(u8, String), u32>,
    uses_zone_tables: bool,
    needs_v13: bool,
}

impl BinWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
            strings: Vec::with_capacity(256),
            string_index: HashMap::with_capacity(256),
            type_table: Vec::new(),
            type_table_index: HashMap::new(),
            named_type_index: HashMap::new(),
            uses_zone_tables: false,
            needs_v13: false,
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

    fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn usize_u32(&mut self, v: usize) -> Result<(), Diagnostic> {
        let val = u32::try_from(v).map_err(|_| wir_err(format!("u32 overflow encoding {v}")))?;
        self.u32(val);
        Ok(())
    }

    fn f64(&mut self, v: f64) -> Result<(), Diagnostic> {
        if !v.is_finite() {
            return Err(wir_err("cannot encode non-finite floating-point value"));
        }
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    fn intern(&mut self, s: &str) -> Result<u32, Diagnostic> {
        if let Some(&idx) = self.string_index.get(s) {
            return Ok(idx);
        }
        if self.strings.len() >= MAX_STRING_TABLE_LEN {
            return Err(wir_err(format!(
                "WIR1 v4 string table exceeded limit of {MAX_STRING_TABLE_LEN} entries"
            )));
        }
        let idx = u32::try_from(self.strings.len())
            .map_err(|_| wir_err("u32 overflow encoding string table index"))?;
        let owned = s.to_owned();
        self.strings.push(owned.clone());
        self.string_index.insert(owned, idx);
        Ok(idx)
    }

    fn str(&mut self, s: &str) -> Result<(), Diagnostic> {
        let idx = self.intern(s)?;
        self.u32(idx);
        Ok(())
    }

    fn opt<T>(
        &mut self,
        opt: Option<&T>,
        f: impl FnOnce(&mut Self, &T) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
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
        mut f: impl FnMut(&mut Self, &T) -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        self.usize_u32(items.len())?;
        for item in items {
            f(self, item)?;
        }
        Ok(())
    }

    fn intern_type_spec(&mut self, ty: &ast::Type, ctx: &EncodeCtx<'_>) -> Result<u32, Diagnostic> {
        if let Some(idx) = try_intern_named_type(self, ty, ctx.program, ctx.ir)? {
            return Ok(idx);
        }
        let saved = std::mem::take(&mut self.buf);
        let res = encode_type_spec_interned(self, ty, ctx.program, ctx.ir, 0);
        let encoded = std::mem::replace(&mut self.buf, saved);
        res?;
        if let Some(&idx) = self.type_table_index.get(&encoded) {
            return Ok(idx);
        }
        let idx = u32::try_from(self.type_table.len())
            .map_err(|_| wir_err("u32 overflow encoding type table index"))?;
        self.type_table.push(encoded.clone());
        self.type_table_index.insert(encoded, idx);
        Ok(idx)
    }

    fn finish(
        self,
        profile: super::ValueProfile,
        needs_v9: bool,
        needs_v10: bool,
        needs_v11: bool,
        needs_v12: bool,
    ) -> Result<Vec<u8>, Diagnostic> {
        let table_bytes: usize = self.strings.iter().map(|s| 4 + s.len()).sum();
        let mut out = Vec::with_capacity(13 + table_bytes + self.buf.len());
        out.extend_from_slice(WIR_MAGIC);
        if self.needs_v13 {
            out.extend_from_slice(&WIR_FORMATTING_VERSION.to_le_bytes());
            out.push(u8::from(profile == super::ValueProfile::Complete));
        } else if needs_v12 {
            out.extend_from_slice(&WIR_STORE_SCHEMA_VERSION.to_le_bytes());
            out.push(u8::from(profile == super::ValueProfile::Complete));
        } else if needs_v11 {
            out.extend_from_slice(&WIR_LAYOUT_VERSION.to_le_bytes());
            out.push(u8::from(profile == super::ValueProfile::Complete));
        } else if needs_v10 {
            out.extend_from_slice(&WIR_CAP_TABLE_VERSION.to_le_bytes());
            out.push(u8::from(profile == super::ValueProfile::Complete));
        } else if needs_v9 {
            out.extend_from_slice(&WIR_CONV_VERSION.to_le_bytes());
            out.push(u8::from(profile == super::ValueProfile::Complete));
        } else if profile == super::ValueProfile::Complete {
            out.extend_from_slice(&WIR_PROFILE_VERSION.to_le_bytes());
            out.push(1); // WIR6 complete application values.
        } else {
            out.extend_from_slice(&WIR_VERSION.to_le_bytes());
        }
        let count = u32::try_from(self.strings.len())
            .map_err(|_| wir_err("u32 overflow encoding string table length"))?;
        out.extend_from_slice(&count.to_le_bytes());
        for s in &self.strings {
            let len = u32::try_from(s.len())
                .map_err(|_| wir_err(format!("u32 overflow encoding string length {}", s.len())))?;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        out.extend_from_slice(&self.buf);
        Ok(out)
    }
}

fn encode_value(w: &mut BinWriter, val: &ast::Value) -> Result<(), Diagnostic> {
    match val {
        ast::Value::Null => {
            w.u8(0);
            Ok(())
        }
        ast::Value::Bool(b) => {
            w.u8(1);
            w.bool(*b);
            Ok(())
        }
        ast::Value::Number(n) => {
            w.u8(2);
            w.f64(*n)
        }
        ast::Value::Text(s) => {
            w.u8(3);
            w.str(s)
        }
        ast::Value::List(items) => {
            w.u8(4);
            w.slice(items, encode_value)
        }
        ast::Value::Object(map) => {
            w.u8(5);
            w.usize_u32(map.len())?;
            for (k, v) in map {
                w.str(k)?;
                encode_value(w, v)?;
            }
            Ok(())
        }
    }
}

fn encode_scalar(w: &mut BinWriter, s: &Scalar) -> Result<(), Diagnostic> {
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

fn encode_arm<T>(
    w: &mut BinWriter,
    arm: &ir::MatchArm<T>,
    encode_body: impl FnOnce(&mut BinWriter, &T) -> Result<(), Diagnostic>,
) -> Result<(), Diagnostic> {
    match &arm.variant {
        ir::MatchPattern::Default => w.bool(true),
        ir::MatchPattern::Named(variant) => {
            w.bool(false);
            w.str(variant)?;
        }
    }
    w.opt(arm.binding.as_ref(), |w, b| w.str(b))?;
    encode_body(w, &arm.body)
}

fn encode_expr(w: &mut BinWriter, ctx: &EncodeCtx<'_>, expr: &ir::Expr) -> Result<(), Diagnostic> {
    match &expr.kind {
        ir::ExprKind::Literal(val) => {
            w.u8(0);
            encode_value(w, val)
        }
        ir::ExprKind::Source(src) => match src {
            ir::SourceRef::State { scope, index, name } => {
                w.u8(1);
                w.opt(scope.as_ref(), |w, s| w.usize_u32(s.0))?;
                w.usize_u32(*index)?;
                w.str(name)
            }
            ir::SourceRef::Local { name } => {
                w.u8(2);
                w.str(name)
            }
            ir::SourceRef::Resource { name, member } => {
                w.u8(3);
                w.str(name)?;
                w.str(member)
            }
            ir::SourceRef::Action { name, member } => {
                w.u8(4);
                w.str(name)?;
                w.str(member)
            }
            ir::SourceRef::Data { store, field, .. } => {
                w.u8(5);
                w.str(store)?;
                w.str(field)
            }
            ir::SourceRef::Interaction { event } => {
                w.u8(6);
                w.str(event)
            }
        },
        ir::ExprKind::Derived { index, name } => {
            w.u8(7);
            w.usize_u32(*index)?;
            w.str(name)
        }
        ir::ExprKind::Binary(op, l, r) => {
            w.u8(8);
            w.u8(binary_op_code(*op));
            encode_expr(w, ctx, l)?;
            encode_expr(w, ctx, r)
        }
        ir::ExprKind::Unary(op, inner) => {
            w.u8(9);
            w.u8(unary_op_code(*op));
            encode_expr(w, ctx, inner)
        }
        ir::ExprKind::If(c, y, n) => {
            w.u8(10);
            encode_expr(w, ctx, c)?;
            encode_expr(w, ctx, y)?;
            encode_expr(w, ctx, n)
        }
        ir::ExprKind::Length(inner) => {
            w.u8(11);
            encode_expr(w, ctx, inner)
        }
        ir::ExprKind::Record(fields) => {
            w.u8(12);
            w.slice(fields, |w, (k, v)| {
                w.str(k)?;
                encode_expr(w, ctx, v)
            })
        }
        ir::ExprKind::List(items) => {
            w.u8(13);
            w.slice(items, |w, item| encode_expr(w, ctx, item))
        }
        ir::ExprKind::Field(target, name) => {
            w.u8(14);
            encode_expr(w, ctx, target)?;
            w.str(name)
        }
        ir::ExprKind::Call(name, args) => {
            w.u8(15);
            // Specialize overridden limits and table-refined split results.
            // The same checked IR feeds aggregate, isolated and SSR WIR.
            let limits = &ctx.ir.runtime_limits;
            if matches!(
                name.as_str(),
                "substring" | "split" | "item_at" | "take" | "drop" | "chunk" | "flatten"
            ) {
                let defaults = &crate::limits::DEFAULT;
                let bound = |key: &str, default| limits.get(key).copied().unwrap_or(default);
                let op = if name == "split"
                    && ctx.program.native_profile
                    && let ast::Type::Record(ty) = &args[0].ty
                    && matches!(ty.as_str(), "Zone" | "CurrencyCode")
                {
                    if ty == "Zone" {
                        "split_zone"
                    } else {
                        "split_currency"
                    }
                } else {
                    name.as_str()
                };
                let call = match op {
                    "item_at" => op.to_owned(),
                    "substring" => format!(
                        "$bounds:substring:{}:{}",
                        bound("named_text_bytes", defaults.named_text_bytes),
                        bound("text_bytes", defaults.text_bytes)
                    ),
                    _ => format!("$bounds:{op}:{}", bound("list_items", defaults.list_items)),
                };
                // Share the existing WIR type table. Present options consume an
                // extra node and union tags are metadata, not payload strings.
                let ty = w.intern_type_spec(&expr.ty, ctx)?;
                w.str(&format!(
                    "$result:{}:{}:{}:{}:{ty}:{call}",
                    bound("value_nodes", defaults.value_nodes),
                    bound("value_bytes", defaults.value_bytes),
                    bound("value_depth", defaults.value_depth),
                    bound("complete_value_depth", defaults.complete_value_depth)
                ))?;
            } else if matches!(
                name.as_str(),
                "checked_add" | "checked_sub" | "checked_scale"
            ) {
                let ast::Type::Record(alias) = &args[0].ty else {
                    unreachable!("typed arithmetic")
                };
                w.str(&format!("$exact:{name}:{alias}"))?;
            } else if matches!(name.as_str(), "replace" | "trim_start" | "trim_end")
                || (matches!(name.as_str(), "trim" | "lower_ascii" | "upper_ascii")
                    && ctx.program.native_profile
                    && matches!(&expr.ty, ast::Type::Record(n) if nominal_formatting_type(n)))
            {
                let (key, default, alias) = match &expr.ty {
                    ast::Type::Record(n) => (
                        "named_text_bytes",
                        crate::limits::DEFAULT.named_text_bytes,
                        n.as_str(),
                    ),
                    _ => ("text_bytes", crate::limits::DEFAULT.text_bytes, ""),
                };
                let max = limits.get(key).copied().unwrap_or(default);
                let bytes = limits
                    .get("value_bytes")
                    .copied()
                    .unwrap_or(crate::limits::DEFAULT.value_bytes);
                w.str(&format!("$text:{name}:{}:{alias}", max.min(bytes)))?;
            } else if name == "$decode_json" {
                let inner_ty = match &expr.ty {
                    ast::Type::Option(inner) => inner.as_ref(),
                    other => other,
                };
                let idx = w.intern_type_spec(inner_ty, ctx)?;
                w.str(&format!("$decode_json:{idx}"))?;
            } else if let Some(scalar_name) = name.strip_prefix("$encode_json:") {
                let arg_ty = args.first().map(|a| &a.ty).unwrap_or(&ast::Type::Null);
                let idx = w.intern_type_spec(arg_ty, ctx)?;
                w.str(&format!("$encode_json:{idx}:{scalar_name}"))?;
            } else if name == "format_currency" {
                let limit = limits
                    .get("formatting_fraction")
                    .copied()
                    .unwrap_or(crate::limits::DEFAULT.formatting_fraction);
                let bytes = limits
                    .get("text_bytes")
                    .copied()
                    .unwrap_or(crate::limits::DEFAULT.text_bytes);
                w.str(&format!("$currency:{limit}:{bytes}"))?;
            } else {
                if name.starts_with("$date_zone:")
                    || name.starts_with("$instant_zone:")
                    || matches!(
                        name.as_str(),
                        "format_time" | "format_instant" | "format_relative_day"
                    )
                {
                    w.uses_zone_tables = true;
                }
                w.str(name)?;
            }
            w.slice(args, |w, arg| encode_expr(w, ctx, arg))
        }
        ir::ExprKind::UserCall { name, arguments } => {
            w.u8(16);
            w.str(name)?;
            w.slice(arguments, |w, arg| encode_expr(w, ctx, arg))
        }
        ir::ExprKind::Let { bindings, body } => {
            w.u8(17);
            w.slice(bindings, |w, (k, v)| {
                w.str(k)?;
                encode_expr(w, ctx, v)
            })?;
            encode_expr(w, ctx, body)
        }
        ir::ExprKind::Match { value, arms } => {
            w.u8(18);
            w.bool(matches!(value.ty, ast::Type::Option(_)));
            encode_expr(w, ctx, value)?;
            w.slice(arms, |w, arm| {
                encode_arm(w, arm, |w, body| encode_expr(w, ctx, body))
            })
        }
        ir::ExprKind::Transform {
            name,
            items,
            binding,
            body,
        } => {
            w.u8(19);
            if matches!(
                name.as_str(),
                "filter_map" | "flat_map" | "group_by" | "map_option" | "and_then"
            ) {
                let limits = &ctx.ir.runtime_limits;
                let d = &crate::limits::DEFAULT;
                let bound = |n: &str, v| limits.get(n).copied().unwrap_or(v);
                let ty = w.intern_type_spec(&expr.ty, ctx)?;
                w.str(&format!(
                    "$collect:{}:{}:{}:{}:{ty}:{}:{}:{name}",
                    bound("value_nodes", d.value_nodes),
                    bound("value_bytes", d.value_bytes),
                    bound("value_depth", d.value_depth),
                    bound("complete_value_depth", d.complete_value_depth),
                    bound("list_items", d.list_items),
                    bound("text_bytes", d.text_bytes)
                ))?;
            } else {
                w.str(name)?;
            }
            encode_expr(w, ctx, items)?;
            w.str(binding)?;
            encode_expr(w, ctx, body)
        }
        ir::ExprKind::PairTransform {
            name,
            items,
            other,
            first,
            second,
            body,
        } => {
            w.u8(20);
            w.str(name)?;
            encode_expr(w, ctx, items)?;
            w.opt(other.as_deref(), |w, o| encode_expr(w, ctx, o))?;
            w.str(first)?;
            w.str(second)?;
            encode_expr(w, ctx, body)
        }
        ir::ExprKind::Fold {
            items,
            initial,
            accumulator,
            binding,
            body,
        } => {
            w.u8(21);
            encode_expr(w, ctx, items)?;
            encode_expr(w, ctx, initial)?;
            w.str(accumulator)?;
            w.str(binding)?;
            encode_expr(w, ctx, body)
        }
        ir::ExprKind::Reference {
            owner,
            declaration,
            key,
        } => {
            w.u8(22);
            w.opt(owner.as_deref(), |w, o| encode_expr(w, ctx, o))?;
            w.usize_u32(*declaration)?;
            w.opt(key.as_deref(), |w, k| encode_expr(w, ctx, k))
        }
    }
}

fn encode_stmt(
    w: &mut BinWriter,
    ctx: &EncodeCtx<'_>,
    stmt: &ir::Statement,
) -> Result<(), Diagnostic> {
    match stmt {
        ir::Statement::Set {
            scope, path, value, ..
        } => {
            w.u8(0);
            w.opt(scope.as_ref(), |w, s| w.usize_u32(s.0))?;
            w.slice(path, |w, p| w.str(p))?;
            encode_expr(w, ctx, value)
        }
        ir::Statement::Update {
            scope,
            path,
            binding,
            current,
            value,
            ..
        } => {
            w.u8(1);
            w.opt(scope.as_ref(), |w, s| w.usize_u32(s.0))?;
            w.slice(path, |w, p| w.str(p))?;
            w.str(binding)?;
            encode_expr(w, ctx, current)?;
            encode_expr(w, ctx, value)
        }
        ir::Statement::If {
            condition, yes, no, ..
        } => {
            w.u8(2);
            encode_expr(w, ctx, condition)?;
            w.slice(yes, |w, s| encode_stmt(w, ctx, s))?;
            w.slice(no, |w, s| encode_stmt(w, ctx, s))
        }
        ir::Statement::Match { value, arms, .. } => {
            w.u8(3);
            w.bool(matches!(value.ty, ast::Type::Option(_)));
            encode_expr(w, ctx, value)?;
            w.slice(arms, |w, arm| {
                encode_arm(w, arm, |w, body| {
                    w.slice(body, |w, s| encode_stmt(w, ctx, s))
                })
            })
        }
        ir::Statement::For {
            binding,
            items,
            limit,
            body,
            ..
        } => {
            w.u8(4);
            w.str(binding)?;
            encode_expr(w, ctx, items)?;
            w.usize_u32(*limit)?;
            w.slice(body, |w, s| encode_stmt(w, ctx, s))
        }
        ir::Statement::Await {
            settled,
            effect,
            name,
            operation,
            argument,
            ..
        } => {
            w.u8(5);
            w.bool(*settled);
            w.u8(op_kind_code(*effect));
            w.opt(name.as_ref(), |w, n| w.str(n))?;
            w.str(operation)?;
            encode_expr(w, ctx, argument)
        }
        ir::Statement::Refresh(name, _) => {
            w.u8(6);
            w.str(name)
        }
        ir::Statement::Cancel(name, _) => {
            w.u8(7);
            w.str(name)
        }
        ir::Statement::CancelAction(name, _) => {
            w.u8(8);
            w.str(name)
        }
        ir::Statement::ResourceCommand {
            command, name, key, ..
        } => {
            w.u8(9);
            w.str(command)?;
            w.str(name)?;
            w.opt(key.as_ref(), |w, k| encode_expr(w, ctx, k))
        }
        ir::Statement::Invalidate {
            query,
            input,
            result,
            predicate,
            targets,
            ..
        } => {
            w.u8(10);
            w.str(query)?;
            w.str(input)?;
            w.str(result)?;
            encode_expr(w, ctx, predicate)?;
            w.slice(targets, |w, t| w.str(t))
        }
        ir::Statement::Invoke {
            capability,
            argument,
            ..
        } => {
            w.u8(11);
            w.str(&capability.name)?;
            w.str(&capability.store)?;
            w.str(&capability.field)?;
            encode_expr(w, ctx, argument)
        }
        ir::Statement::InvokeUpdate {
            capability,
            binding,
            current,
            value,
            ..
        } => {
            w.u8(12);
            w.str(&capability.name)?;
            w.str(&capability.store)?;
            w.str(&capability.field)?;
            w.str(binding)?;
            encode_expr(w, ctx, current)?;
            encode_expr(w, ctx, value)
        }
        ir::Statement::Emit {
            binding,
            target,
            argument,
            arguments,
            ..
        } => {
            w.u8(13);
            w.str(binding)?;
            w.opt(target.as_ref(), |w, t| w.str(t))?;
            encode_expr(w, ctx, argument)?;
            w.slice(arguments, |w, a| encode_expr(w, ctx, a))
        }
    }
}

fn encode_event(w: &mut BinWriter, ctx: &EncodeCtx<'_>, ev: &ir::Event) -> Result<(), Diagnostic> {
    w.str(&ev.action)?;
    w.slice(&ev.arguments, |w, a| encode_expr(w, ctx, a))?;
    w.opt(ev.policy.as_deref(), |w, [prevent, stop]| {
        encode_expr(w, ctx, prevent)?;
        encode_expr(w, ctx, stop)
    })?;
    w.opt(ev.activation.as_ref(), |w, act| {
        w.str(&act.operation)?;
        encode_expr(w, ctx, &act.argument)
    })
}

fn encode_node(w: &mut BinWriter, ctx: &EncodeCtx<'_>, node: &ir::Node) -> Result<(), Diagnostic> {
    match node {
        ir::Node::Text { value } => {
            w.u8(0);
            encode_expr(w, ctx, value)
        }
        ir::Node::Element {
            tag,
            attributes,
            binding,
            events,
            dynamic,
            children,
            ..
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
                if w.needs_v13 {
                    let scalar = match &b.value.ty {
                        ast::Type::Record(name) if nominal_formatting_type(name) => Some(name),
                        _ => None,
                    };
                    w.opt(scalar, |w, name| w.str(name))?;
                }
                w.slice(&b.path, |w, p| w.str(p))?;
                encode_expr(w, ctx, &b.value)
            })?;
            w.usize_u32(events.len())?;
            for (name, ev) in events {
                w.str(name)?;
                encode_event(w, ctx, ev)?;
            }
            w.usize_u32(dynamic.len())?;
            for (name, expr) in dynamic {
                w.str(name)?;
                encode_expr(w, ctx, expr)?;
            }
            w.slice(children, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::If {
            condition, yes, no, ..
        } => {
            w.u8(2);
            encode_expr(w, ctx, condition)?;
            w.slice(yes, |w, n| encode_node(w, ctx, n))?;
            w.slice(no, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::Each {
            items,
            name,
            key,
            children,
            ..
        } => {
            w.u8(3);
            encode_expr(w, ctx, items)?;
            w.str(name)?;
            encode_expr(w, ctx, key)?;
            w.slice(children, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::Fragment { children, .. } => {
            w.u8(4);
            w.slice(children, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::Scope {
            name,
            instance,
            reference_aliases,
            children,
            ..
        } => {
            w.u8(5);
            w.str(name)?;
            w.usize_u32(instance.0)?;
            w.slice(reference_aliases, |w, alias| {
                encode_expr(w, ctx, &alias.consumer)?;
                encode_expr(w, ctx, &alias.exported)
            })?;
            w.slice(children, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::Slot { name, fallback, .. } => {
            w.u8(6);
            w.str(name)?;
            w.slice(fallback, |w, n| encode_node(w, ctx, n))
        }
        ir::Node::Host {
            operation,
            argument,
            event,
            reference,
            attributes,
            ..
        } => {
            w.u8(7);
            w.str(operation)?;
            encode_expr(w, ctx, argument)?;
            encode_event(w, ctx, event)?;
            w.opt(reference.as_ref(), |w, r| encode_expr(w, ctx, r))?;
            w.usize_u32(attributes.len())?;
            for (k, v) in attributes {
                w.str(k)?;
                w.str(v)?;
            }
            Ok(())
        }
    }
}

fn collect_named_builtin_scalar(
    name: &str,
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
) {
    if ir_program.scalars.contains_key(name) || out.contains_key(name) {
        return;
    }
    if let Some(scalar) = crate::values::scalar(program, &ast::Type::Record(name.to_owned())) {
        out.insert(name.to_owned(), scalar.clone());
    }
}

fn collect_type_builtin_scalars(
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
    visited: &mut BTreeSet<String>,
) {
    match ty {
        ast::Type::List(inner)
        | ast::Type::Option(inner)
        | ast::Type::Patch(inner)
        | ast::Type::Outcome(inner)
        | ast::Type::Snapshot(inner) => {
            collect_type_builtin_scalars(inner, program, ir_program, out, visited);
        }
        ast::Type::Record(name) => {
            if let Some(scalar) = crate::values::scalar(program, ty) {
                if !ir_program.scalars.contains_key(name) {
                    out.insert(name.clone(), scalar.clone());
                }
                return;
            }
            if !visited.insert(name.clone()) {
                return;
            }
            if let Some(variants) = crate::language::builtins::variants(program, ty) {
                for (_, payload) in variants {
                    if let Some(p) = payload {
                        collect_type_builtin_scalars(&p, program, ir_program, out, visited);
                    }
                }
            } else if let Some(rec) = program
                .records
                .iter()
                .find(|r| r.name == *name)
                .cloned()
                .or_else(|| crate::language::builtins::record_for(program, name))
            {
                for f in &rec.fields {
                    collect_type_builtin_scalars(&f.ty, program, ir_program, out, visited);
                }
            }
        }
        _ => {}
    }
}

fn collect_expr_conversion_scalars(
    e: &ir::Expr,
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
    visited: &mut BTreeSet<String>,
) {
    collect_type_builtin_scalars(&e.ty, program, ir_program, out, visited);
    match &e.kind {
        ir::ExprKind::Call(name, args) => {
            if name == "$decode_json" {
                let inner = match &e.ty {
                    ast::Type::Option(t) => t.as_ref(),
                    other => other,
                };
                collect_type_builtin_scalars(inner, program, ir_program, out, visited);
            } else if let Some(scalar_name) = name.strip_prefix("$encode_json:") {
                collect_named_builtin_scalar(scalar_name, program, ir_program, out);
                if let Some(arg) = args.first() {
                    collect_type_builtin_scalars(&arg.ty, program, ir_program, out, visited);
                }
            } else if name.starts_with('$')
                && let Some((_, scalar_name)) = name.split_once(':')
            {
                collect_named_builtin_scalar(scalar_name, program, ir_program, out);
            }
            for a in args {
                collect_expr_conversion_scalars(a, program, ir_program, out, visited);
            }
        }
        ir::ExprKind::UserCall { arguments, .. } | ir::ExprKind::List(arguments) => {
            for a in arguments {
                collect_expr_conversion_scalars(a, program, ir_program, out, visited);
            }
        }
        ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                collect_expr_conversion_scalars(v, program, ir_program, out, visited);
            }
        }
        ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_expr_conversion_scalars(v, program, ir_program, out, visited);
            }
            collect_expr_conversion_scalars(body, program, ir_program, out, visited);
        }
        ir::ExprKind::Binary(_, l, r) => {
            collect_expr_conversion_scalars(l, program, ir_program, out, visited);
            collect_expr_conversion_scalars(r, program, ir_program, out, visited);
        }
        ir::ExprKind::Unary(_, a) | ir::ExprKind::Length(a) | ir::ExprKind::Field(a, _) => {
            collect_expr_conversion_scalars(a, program, ir_program, out, visited);
        }
        ir::ExprKind::If(c, y, n) => {
            collect_expr_conversion_scalars(c, program, ir_program, out, visited);
            collect_expr_conversion_scalars(y, program, ir_program, out, visited);
            collect_expr_conversion_scalars(n, program, ir_program, out, visited);
        }
        ir::ExprKind::Match { value, arms } => {
            collect_expr_conversion_scalars(value, program, ir_program, out, visited);
            for arm in arms {
                collect_expr_conversion_scalars(&arm.body, program, ir_program, out, visited);
            }
        }
        ir::ExprKind::Transform { items, body, .. } => {
            collect_expr_conversion_scalars(items, program, ir_program, out, visited);
            collect_expr_conversion_scalars(body, program, ir_program, out, visited);
        }
        ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            collect_expr_conversion_scalars(items, program, ir_program, out, visited);
            if let Some(o) = other {
                collect_expr_conversion_scalars(o, program, ir_program, out, visited);
            }
            collect_expr_conversion_scalars(body, program, ir_program, out, visited);
        }
        ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            collect_expr_conversion_scalars(items, program, ir_program, out, visited);
            collect_expr_conversion_scalars(initial, program, ir_program, out, visited);
            collect_expr_conversion_scalars(body, program, ir_program, out, visited);
        }
        ir::ExprKind::Reference { owner, key, .. } => {
            if let Some(o) = owner {
                collect_expr_conversion_scalars(o, program, ir_program, out, visited);
            }
            if let Some(k) = key {
                collect_expr_conversion_scalars(k, program, ir_program, out, visited);
            }
        }
        ir::ExprKind::Literal(_) | ir::ExprKind::Source(_) | ir::ExprKind::Derived { .. } => {}
    }
}

fn collect_stmt_conversion_scalars(
    stmts: &[ir::Statement],
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
    visited: &mut BTreeSet<String>,
) {
    for s in stmts {
        match s {
            ir::Statement::Set { value, .. } => {
                collect_expr_conversion_scalars(value, program, ir_program, out, visited);
            }
            ir::Statement::Update { current, value, .. }
            | ir::Statement::InvokeUpdate { current, value, .. } => {
                collect_expr_conversion_scalars(current, program, ir_program, out, visited);
                collect_expr_conversion_scalars(value, program, ir_program, out, visited);
            }
            ir::Statement::If {
                condition, yes, no, ..
            } => {
                collect_expr_conversion_scalars(condition, program, ir_program, out, visited);
                collect_stmt_conversion_scalars(yes, program, ir_program, out, visited);
                collect_stmt_conversion_scalars(no, program, ir_program, out, visited);
            }
            ir::Statement::Match { value, arms, .. } => {
                collect_expr_conversion_scalars(value, program, ir_program, out, visited);
                for arm in arms {
                    collect_stmt_conversion_scalars(&arm.body, program, ir_program, out, visited);
                }
            }
            ir::Statement::For { items, body, .. } => {
                collect_expr_conversion_scalars(items, program, ir_program, out, visited);
                collect_stmt_conversion_scalars(body, program, ir_program, out, visited);
            }
            ir::Statement::Await { argument, .. } | ir::Statement::Invoke { argument, .. } => {
                collect_expr_conversion_scalars(argument, program, ir_program, out, visited);
            }
            ir::Statement::ResourceCommand { key: Some(k), .. } => {
                collect_expr_conversion_scalars(k, program, ir_program, out, visited);
            }
            ir::Statement::Invalidate { predicate, .. } => {
                collect_expr_conversion_scalars(predicate, program, ir_program, out, visited);
            }
            ir::Statement::Emit {
                argument,
                arguments,
                ..
            } => {
                collect_expr_conversion_scalars(argument, program, ir_program, out, visited);
                for a in arguments {
                    collect_expr_conversion_scalars(a, program, ir_program, out, visited);
                }
            }
            ir::Statement::ResourceCommand { key: None, .. }
            | ir::Statement::Refresh(_, _)
            | ir::Statement::Cancel(_, _)
            | ir::Statement::CancelAction(_, _) => {}
        }
    }
}

fn collect_event_conversion_scalars(
    ev: &ir::Event,
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
    visited: &mut BTreeSet<String>,
) {
    for a in &ev.arguments {
        collect_expr_conversion_scalars(a, program, ir_program, out, visited);
    }
    if let Some(p) = &ev.policy {
        for e in p.iter() {
            collect_expr_conversion_scalars(e, program, ir_program, out, visited);
        }
    }
    if let Some(act) = &ev.activation {
        collect_expr_conversion_scalars(&act.argument, program, ir_program, out, visited);
    }
}

fn collect_node_conversion_scalars(
    nodes: &[ir::Node],
    program: &ast::Program,
    ir_program: &ir::Program,
    out: &mut BTreeMap<String, Scalar>,
    visited: &mut BTreeSet<String>,
) {
    for node in nodes {
        match node {
            ir::Node::Text { value } => {
                collect_expr_conversion_scalars(value, program, ir_program, out, visited);
            }
            ir::Node::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if let Some(b) = binding {
                    collect_expr_conversion_scalars(&b.value, program, ir_program, out, visited);
                }
                for ev in events.values() {
                    collect_event_conversion_scalars(ev, program, ir_program, out, visited);
                }
                for e in dynamic.values() {
                    collect_expr_conversion_scalars(e, program, ir_program, out, visited);
                }
                collect_node_conversion_scalars(children, program, ir_program, out, visited);
            }
            ir::Node::If {
                condition, yes, no, ..
            } => {
                collect_expr_conversion_scalars(condition, program, ir_program, out, visited);
                collect_node_conversion_scalars(yes, program, ir_program, out, visited);
                collect_node_conversion_scalars(no, program, ir_program, out, visited);
            }
            ir::Node::Each {
                items,
                key,
                children,
                ..
            } => {
                collect_expr_conversion_scalars(items, program, ir_program, out, visited);
                collect_expr_conversion_scalars(key, program, ir_program, out, visited);
                collect_node_conversion_scalars(children, program, ir_program, out, visited);
            }
            ir::Node::Fragment { children, .. } => {
                collect_node_conversion_scalars(children, program, ir_program, out, visited);
            }
            ir::Node::Scope {
                props,
                reference_aliases,
                children,
                ..
            } => {
                for e in props.values() {
                    collect_expr_conversion_scalars(e, program, ir_program, out, visited);
                }
                for a in reference_aliases {
                    collect_expr_conversion_scalars(&a.consumer, program, ir_program, out, visited);
                    collect_expr_conversion_scalars(&a.exported, program, ir_program, out, visited);
                }
                collect_node_conversion_scalars(children, program, ir_program, out, visited);
            }
            ir::Node::Slot {
                arguments,
                fallback,
                ..
            } => {
                for e in arguments.values() {
                    collect_expr_conversion_scalars(e, program, ir_program, out, visited);
                }
                collect_node_conversion_scalars(fallback, program, ir_program, out, visited);
            }
            ir::Node::Host {
                argument,
                event,
                reference,
                ..
            } => {
                collect_expr_conversion_scalars(argument, program, ir_program, out, visited);
                collect_event_conversion_scalars(event, program, ir_program, out, visited);
                if let Some(r) = reference {
                    collect_expr_conversion_scalars(r, program, ir_program, out, visited);
                }
            }
        }
    }
}

fn collect_conversion_builtin_scalars<'a>(
    ir_program: &ir::Program,
    program: &ast::Program,
    actors: &[ir::Actor],
    operations: &[(&'a str, OperationKind, &'a [Invalidation], &'a ast::Type)],
    data_stores: &[&ast::DataCompartment],
    functions: &[&ir::Function],
) -> BTreeMap<String, Scalar> {
    let mut out = BTreeMap::new();
    let mut visited = BTreeSet::new();
    for (_, _, _, output_ty) in operations {
        collect_type_builtin_scalars(output_ty, program, ir_program, &mut out, &mut visited);
    }
    for store in data_stores {
        for field in &store.fields {
            collect_type_builtin_scalars(&field.ty, program, ir_program, &mut out, &mut visited);
        }
    }
    for f in functions {
        collect_expr_conversion_scalars(&f.body, program, ir_program, &mut out, &mut visited);
    }
    for actor in actors {
        for d in &actor.derived {
            collect_expr_conversion_scalars(&d.value, program, ir_program, &mut out, &mut visited);
        }
        for r in &actor.resources {
            collect_expr_conversion_scalars(
                &r.argument,
                program,
                ir_program,
                &mut out,
                &mut visited,
            );
            if let Some(w) = &r.when {
                collect_expr_conversion_scalars(w, program, ir_program, &mut out, &mut visited);
            }
            if let Some(w) = &r.watch {
                collect_expr_conversion_scalars(w, program, ir_program, &mut out, &mut visited);
            }
        }
        for i in &actor.interactions {
            collect_expr_conversion_scalars(&i.accept, program, ir_program, &mut out, &mut visited);
        }
        for act in &actor.actions {
            collect_stmt_conversion_scalars(&act.body, program, ir_program, &mut out, &mut visited);
        }
        collect_node_conversion_scalars(&actor.view, program, ir_program, &mut out, &mut visited);
        for surface in &actor.surfaces {
            collect_node_conversion_scalars(
                &surface.view,
                program,
                ir_program,
                &mut out,
                &mut visited,
            );
        }
    }
    out
}

fn encode_host_problem_type(w: &mut BinWriter) -> Result<(), Diagnostic> {
    w.u8(9); // Record
    w.usize_u32(2)?;
    w.str("code")?;
    w.u8(5); // Text
    w.str("retry")?;
    w.u8(5); // Text
    Ok(())
}

fn encode_request_receipt_type(w: &mut BinWriter) -> Result<(), Diagnostic> {
    w.u8(9); // Record
    w.usize_u32(1)?;
    w.str("id")?;
    w.u8(5); // Text
    Ok(())
}

/// Encodes a checked Wodget `ast::Type` inline into the legacy `WIR1` v5–v8 `TypeSpec`
/// format (declaration field order, no `TypeSpec::Ref` tags). Returns `Ok(false)` without
/// error if expansion exceeds `INLINE_OP_SPEC_SOFT_LIMIT` so the caller can fall back to
/// shared-reference encoding via `WIR1` v9 `type_table`.
fn encode_type_spec_inline(
    w: &mut BinWriter,
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
    depth: usize,
    visiting: &mut BTreeSet<String>,
    nodes: &mut usize,
) -> Result<bool, Diagnostic> {
    *nodes += 1;
    if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
        return Ok(false);
    }
    if depth >= MAX_TYPE_SPEC_DEPTH {
        w.u8(0); // Any
        return Ok(true);
    }
    match ty {
        ast::Type::Null => {
            w.u8(1);
            Ok(true)
        }
        ast::Type::Bool => {
            w.u8(2);
            Ok(true)
        }
        ast::Type::Number => {
            w.u8(3);
            Ok(true)
        }
        ast::Type::Text | ast::Type::Asset(_) => {
            w.u8(5);
            Ok(true)
        }
        ast::Type::Never => {
            w.u8(13);
            Ok(true)
        }
        ast::Type::List(elem) => {
            w.u8(7);
            encode_type_spec_inline(w, elem, program, ir_program, depth + 1, visiting, nodes)
        }
        ast::Type::Option(inner) => {
            w.u8(8);
            encode_type_spec_inline(w, inner, program, ir_program, depth + 1, visiting, nodes)
        }
        ast::Type::Patch(inner) => {
            if let ast::Type::Record(name) = inner.as_ref()
                && !visiting.contains(name)
                && let Some(rec) = program.records.iter().find(|r| r.name == *name)
            {
                visiting.insert(name.clone());
                w.u8(10); // Patch
                w.usize_u32(rec.fields.len())?;
                for field in &rec.fields {
                    w.str(&field.name)?;
                    if !encode_type_spec_inline(
                        w,
                        &field.ty,
                        program,
                        ir_program,
                        depth + 1,
                        visiting,
                        nodes,
                    )? {
                        visiting.remove(name);
                        return Ok(false);
                    }
                }
                visiting.remove(name);
                return Ok(true);
            }
            w.u8(0); // Any
            Ok(true)
        }
        ast::Type::Record(name) => {
            if ir_program.scalars.contains_key(name)
                || program.scalars.contains_key(name)
                || crate::values::scalar(program, ty).is_some()
            {
                w.u8(6); // Scalar
                w.str(name)?;
                return Ok(true);
            }
            if let Some(variants) = crate::language::builtins::variants(program, ty) {
                if !visiting.insert(name.clone()) {
                    w.u8(0);
                    return Ok(true);
                }
                w.u8(11); // Union
                w.usize_u32(variants.len())?;
                for (vname, payload) in &variants {
                    w.str(vname)?;
                    match payload {
                        None => {
                            *nodes += 1;
                            if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
                                visiting.remove(name);
                                return Ok(false);
                            }
                            w.u8(1); // Null
                        }
                        Some(payload_ty) => {
                            if !encode_type_spec_inline(
                                w,
                                payload_ty,
                                program,
                                ir_program,
                                depth + 1,
                                visiting,
                                nodes,
                            )? {
                                visiting.remove(name);
                                return Ok(false);
                            }
                        }
                    }
                }
                visiting.remove(name);
                return Ok(true);
            }
            if let Some(rec) = program
                .records
                .iter()
                .find(|r| r.name == *name)
                .cloned()
                .or_else(|| crate::language::builtins::record_for(program, name))
            {
                if !visiting.insert(name.clone()) {
                    w.u8(0);
                    return Ok(true);
                }
                w.u8(9); // Record
                w.usize_u32(rec.fields.len())?;
                for field in &rec.fields {
                    w.str(&field.name)?;
                    if !encode_type_spec_inline(
                        w,
                        &field.ty,
                        program,
                        ir_program,
                        depth + 1,
                        visiting,
                        nodes,
                    )? {
                        visiting.remove(name);
                        return Ok(false);
                    }
                }
                visiting.remove(name);
                return Ok(true);
            }
            if name == "HostProblem" {
                *nodes += 2;
                if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
                    return Ok(false);
                }
                encode_host_problem_type(w)?;
                return Ok(true);
            }
            if name == "RequestReceipt" {
                *nodes += 1;
                if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
                    return Ok(false);
                }
                encode_request_receipt_type(w)?;
                return Ok(true);
            }
            w.u8(0); // Any
            Ok(true)
        }
        ast::Type::Outcome(inner) => {
            *nodes += 6;
            if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
                return Ok(false);
            }
            w.u8(11); // Union
            w.usize_u32(4)?;
            w.str("Returned")?;
            if !encode_type_spec_inline(w, inner, program, ir_program, depth + 1, visiting, nodes)?
            {
                return Ok(false);
            }
            w.str("Failed")?;
            encode_host_problem_type(w)?;
            w.str("Unknown")?;
            encode_request_receipt_type(w)?;
            w.str("Cancelled")?;
            w.u8(1); // Null
            Ok(true)
        }
        ast::Type::Snapshot(inner) => {
            *nodes += 5;
            if *nodes > INLINE_OP_SPEC_SOFT_LIMIT {
                return Ok(false);
            }
            w.u8(11); // Union
            w.usize_u32(4)?;
            w.str("Pending")?;
            w.u8(1); // Null
            w.str("Ready")?;
            if !encode_type_spec_inline(w, inner, program, ir_program, depth + 1, visiting, nodes)?
            {
                return Ok(false);
            }
            w.str("Failed")?;
            encode_host_problem_type(w)?;
            w.str("Cancelled")?;
            w.u8(1); // Null
            Ok(true)
        }
        ast::Type::ElementRef(_)
        | ast::Type::Local(_)
        | ast::Type::Anchor
        | ast::Type::Form(_)
        | ast::Type::Submission(_)
        | ast::Type::Issue(_)
        | ast::Type::Flags(_)
        | ast::Type::QueryEntry(_)
        | ast::Type::Application(_)
        | ast::Type::Abstract(_, _) => {
            w.u8(0); // Any
            Ok(true)
        }
    }
}

/// Interns a named `Record`, `Patch<Record>`, or `Union` into `w.type_table` once in O(V + E)
/// time, using sorted `Record`/`Patch` fields for canonical JSON parity and `TypeSpec::Ref`
/// for nested named types so shared DAGs never expand exponentially.
fn try_intern_named_type(
    w: &mut BinWriter,
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
) -> Result<Option<u32>, Diagnostic> {
    match ty {
        ast::Type::Patch(inner) => {
            let ast::Type::Record(name) = inner.as_ref() else {
                return Ok(None);
            };
            let Some(rec) = program.records.iter().find(|r| r.name == *name) else {
                return Ok(None);
            };
            let key = (1u8, name.clone());
            if let Some(&idx) = w.named_type_index.get(&key) {
                return Ok(Some(idx));
            }
            let idx = u32::try_from(w.type_table.len())
                .map_err(|_| wir_err("u32 overflow encoding type table index"))?;
            w.type_table.push(Vec::new());
            w.named_type_index.insert(key, idx);

            let saved = std::mem::take(&mut w.buf);
            let mut fields: Vec<_> = rec.fields.iter().collect();
            fields.sort_by(|a, b| a.name.cmp(&b.name));
            w.u8(10); // Patch
            let res = (|| -> Result<(), Diagnostic> {
                w.usize_u32(fields.len())?;
                for field in fields {
                    w.str(&field.name)?;
                    encode_type_spec_interned(w, &field.ty, program, ir_program, 1)?;
                }
                Ok(())
            })();
            let encoded = std::mem::replace(&mut w.buf, saved);
            res?;
            w.type_table[idx as usize] = encoded;
            Ok(Some(idx))
        }
        ast::Type::Record(name) => {
            if ir_program.scalars.contains_key(name)
                || program.scalars.contains_key(name)
                || crate::values::scalar(program, ty).is_some()
            {
                return Ok(None);
            }
            if let Some(variants) = crate::language::builtins::variants(program, ty) {
                let key = (2u8, name.clone());
                if let Some(&idx) = w.named_type_index.get(&key) {
                    return Ok(Some(idx));
                }
                let idx = u32::try_from(w.type_table.len())
                    .map_err(|_| wir_err("u32 overflow encoding type table index"))?;
                w.type_table.push(Vec::new());
                w.named_type_index.insert(key, idx);

                let saved = std::mem::take(&mut w.buf);
                w.u8(11); // Union
                let res = (|| -> Result<(), Diagnostic> {
                    w.usize_u32(variants.len())?;
                    for (vname, payload) in &variants {
                        w.str(vname)?;
                        match payload {
                            None => w.u8(1), // Null
                            Some(payload_ty) => {
                                encode_type_spec_interned(w, payload_ty, program, ir_program, 1)?;
                            }
                        }
                    }
                    Ok(())
                })();
                let encoded = std::mem::replace(&mut w.buf, saved);
                res?;
                w.type_table[idx as usize] = encoded;
                return Ok(Some(idx));
            }
            if let Some(rec) = program
                .records
                .iter()
                .find(|r| r.name == *name)
                .cloned()
                .or_else(|| crate::language::builtins::record_for(program, name))
            {
                let key = (0u8, name.clone());
                if let Some(&idx) = w.named_type_index.get(&key) {
                    return Ok(Some(idx));
                }
                let idx = u32::try_from(w.type_table.len())
                    .map_err(|_| wir_err("u32 overflow encoding type table index"))?;
                w.type_table.push(Vec::new());
                w.named_type_index.insert(key, idx);

                let saved = std::mem::take(&mut w.buf);
                let mut fields: Vec<_> = rec.fields.iter().collect();
                fields.sort_by(|a, b| a.name.cmp(&b.name));
                w.u8(9); // Record
                let res = (|| -> Result<(), Diagnostic> {
                    w.usize_u32(fields.len())?;
                    for field in fields {
                        w.str(&field.name)?;
                        encode_type_spec_interned(w, &field.ty, program, ir_program, 1)?;
                    }
                    Ok(())
                })();
                let encoded = std::mem::replace(&mut w.buf, saved);
                res?;
                w.type_table[idx as usize] = encoded;
                return Ok(Some(idx));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// Encodes a checked Wodget `ast::Type` in WIR v9 shared-reference form: every named
/// `Record`, `Patch<Record>`, or `Union` is interned once in `w.type_table` and referenced
/// via `TypeSpec::Ref(idx)` (tag 14).
fn encode_type_spec_interned(
    w: &mut BinWriter,
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
    depth: usize,
) -> Result<(), Diagnostic> {
    if depth >= MAX_TYPE_SPEC_DEPTH {
        w.u8(0); // Any
        return Ok(());
    }
    if let Some(idx) = try_intern_named_type(w, ty, program, ir_program)? {
        w.u8(14); // Ref
        w.u32(idx);
        return Ok(());
    }
    match ty {
        ast::Type::Null => {
            w.u8(1);
            Ok(())
        }
        ast::Type::Bool => {
            w.u8(2);
            Ok(())
        }
        ast::Type::Number => {
            w.u8(3);
            Ok(())
        }
        ast::Type::Text | ast::Type::Asset(_) => {
            w.u8(5);
            Ok(())
        }
        ast::Type::Never => {
            w.u8(13);
            Ok(())
        }
        ast::Type::List(elem) => {
            w.u8(7);
            encode_type_spec_interned(w, elem, program, ir_program, depth + 1)
        }
        ast::Type::Option(inner) => {
            w.u8(8);
            encode_type_spec_interned(w, inner, program, ir_program, depth + 1)
        }
        ast::Type::Patch(_) => {
            w.u8(0); // Any
            Ok(())
        }
        ast::Type::Record(name) => {
            if ir_program.scalars.contains_key(name)
                || program.scalars.contains_key(name)
                || crate::values::scalar(program, ty).is_some()
            {
                w.u8(6); // Scalar
                return w.str(name);
            }
            if name == "HostProblem" {
                return encode_host_problem_type(w);
            }
            if name == "RequestReceipt" {
                return encode_request_receipt_type(w);
            }
            w.u8(0); // Any
            Ok(())
        }
        ast::Type::Outcome(inner) => {
            w.u8(11); // Union
            w.usize_u32(4)?;
            w.str("Returned")?;
            encode_type_spec_interned(w, inner, program, ir_program, depth + 1)?;
            w.str("Failed")?;
            encode_host_problem_type(w)?;
            w.str("Unknown")?;
            encode_request_receipt_type(w)?;
            w.str("Cancelled")?;
            w.u8(1); // Null
            Ok(())
        }
        ast::Type::Snapshot(inner) => {
            w.u8(11); // Union
            w.usize_u32(4)?;
            w.str("Pending")?;
            w.u8(1); // Null
            w.str("Ready")?;
            encode_type_spec_interned(w, inner, program, ir_program, depth + 1)?;
            w.str("Failed")?;
            encode_host_problem_type(w)?;
            w.str("Cancelled")?;
            w.u8(1); // Null
            Ok(())
        }
        ast::Type::ElementRef(_)
        | ast::Type::Local(_)
        | ast::Type::Anchor
        | ast::Type::Form(_)
        | ast::Type::Submission(_)
        | ast::Type::Issue(_)
        | ast::Type::Flags(_)
        | ast::Type::QueryEntry(_)
        | ast::Type::Application(_)
        | ast::Type::Abstract(_, _) => {
            w.u8(0); // Any
            Ok(())
        }
    }
}

/// Counts the inline `TypeSpec` nodes that `encode_type_spec_inline` would emit for `ty`,
/// short-circuiting and returning `false` as soon as `*nodes` exceeds `limit`.
fn count_inline_type_spec_nodes(
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
    depth: usize,
    visiting: &mut BTreeSet<String>,
    nodes: &mut usize,
    limit: usize,
) -> bool {
    *nodes += 1;
    if *nodes > limit {
        return false;
    }
    if depth >= MAX_TYPE_SPEC_DEPTH {
        return true;
    }
    match ty {
        ast::Type::Null
        | ast::Type::Bool
        | ast::Type::Number
        | ast::Type::Text
        | ast::Type::Asset(_)
        | ast::Type::Never
        | ast::Type::ElementRef(_)
        | ast::Type::Local(_)
        | ast::Type::Anchor
        | ast::Type::Form(_)
        | ast::Type::Submission(_)
        | ast::Type::Issue(_)
        | ast::Type::Flags(_)
        | ast::Type::QueryEntry(_)
        | ast::Type::Application(_)
        | ast::Type::Abstract(_, _) => true,
        ast::Type::List(elem) => count_inline_type_spec_nodes(
            elem,
            program,
            ir_program,
            depth + 1,
            visiting,
            nodes,
            limit,
        ),
        ast::Type::Option(inner) => count_inline_type_spec_nodes(
            inner,
            program,
            ir_program,
            depth + 1,
            visiting,
            nodes,
            limit,
        ),
        ast::Type::Patch(inner) => {
            if let ast::Type::Record(name) = inner.as_ref()
                && !visiting.contains(name)
                && let Some(rec) = program.records.iter().find(|r| r.name == *name)
            {
                visiting.insert(name.clone());
                for field in &rec.fields {
                    if !count_inline_type_spec_nodes(
                        &field.ty,
                        program,
                        ir_program,
                        depth + 1,
                        visiting,
                        nodes,
                        limit,
                    ) {
                        visiting.remove(name);
                        return false;
                    }
                }
                visiting.remove(name);
            }
            true
        }
        ast::Type::Record(name) => {
            if ir_program.scalars.contains_key(name)
                || program.scalars.contains_key(name)
                || crate::values::scalar(program, ty).is_some()
            {
                return true;
            }
            if let Some(variants) = crate::language::builtins::variants(program, ty) {
                if !visiting.insert(name.clone()) {
                    return true;
                }
                for (_, payload) in &variants {
                    match payload {
                        None => {
                            *nodes += 1;
                            if *nodes > limit {
                                visiting.remove(name);
                                return false;
                            }
                        }
                        Some(payload_ty) => {
                            if !count_inline_type_spec_nodes(
                                payload_ty,
                                program,
                                ir_program,
                                depth + 1,
                                visiting,
                                nodes,
                                limit,
                            ) {
                                visiting.remove(name);
                                return false;
                            }
                        }
                    }
                }
                visiting.remove(name);
                return true;
            }
            if let Some(rec) = program
                .records
                .iter()
                .find(|r| r.name == *name)
                .cloned()
                .or_else(|| crate::language::builtins::record_for(program, name))
            {
                if !visiting.insert(name.clone()) {
                    return true;
                }
                for field in &rec.fields {
                    if !count_inline_type_spec_nodes(
                        &field.ty,
                        program,
                        ir_program,
                        depth + 1,
                        visiting,
                        nodes,
                        limit,
                    ) {
                        visiting.remove(name);
                        return false;
                    }
                }
                visiting.remove(name);
                return true;
            }
            if name == "HostProblem" {
                *nodes += 2;
                return *nodes <= limit;
            }
            if name == "RequestReceipt" {
                *nodes += 1;
                return *nodes <= limit;
            }
            true
        }
        ast::Type::Outcome(inner) => {
            *nodes += 6;
            if *nodes > limit {
                return false;
            }
            count_inline_type_spec_nodes(
                inner,
                program,
                ir_program,
                depth + 1,
                visiting,
                nodes,
                limit,
            )
        }
        ast::Type::Snapshot(inner) => {
            *nodes += 5;
            if *nodes > limit {
                return false;
            }
            count_inline_type_spec_nodes(
                inner,
                program,
                ir_program,
                depth + 1,
                visiting,
                nodes,
                limit,
            )
        }
    }
}

/// Returns `true` when every operation schema fits within `INLINE_OP_SPEC_SOFT_LIMIT`
/// individually and the aggregate across all operations fits within
/// `INLINE_OP_SPEC_AGGREGATE_LIMIT`, preserving byte-identical legacy WIR v5–v8 output.
fn operations_fit_inline(
    operations: &[(&str, OperationKind, &[Invalidation], &ast::Type)],
    program: &ast::Program,
    ir_program: &ir::Program,
) -> bool {
    let mut aggregate_nodes = 0usize;
    let mut visiting = BTreeSet::new();
    for (_, kind, _, output_ty) in operations {
        let remaining = INLINE_OP_SPEC_AGGREGATE_LIMIT.saturating_sub(aggregate_nodes);
        let limit = INLINE_OP_SPEC_SOFT_LIMIT.min(remaining);
        let mut op_nodes = 0usize;
        visiting.clear();
        if !count_inline_type_spec_nodes(
            output_ty,
            program,
            ir_program,
            0,
            &mut visiting,
            &mut op_nodes,
            limit,
        ) {
            return false;
        }
        aggregate_nodes += op_nodes;
        if *kind == OperationKind::Stream {
            aggregate_nodes += op_nodes;
            if aggregate_nodes > INLINE_OP_SPEC_AGGREGATE_LIMIT {
                return false;
            }
        }
    }
    true
}

fn is_compound_operation_type(
    ty: &ast::Type,
    program: &ast::Program,
    ir_program: &ir::Program,
) -> bool {
    match ty {
        ast::Type::List(_)
        | ast::Type::Option(_)
        | ast::Type::Patch(_)
        | ast::Type::Outcome(_)
        | ast::Type::Snapshot(_) => true,
        ast::Type::Record(name) => {
            if ir_program.scalars.contains_key(name)
                || program.scalars.contains_key(name)
                || crate::values::scalar(program, ty).is_some()
            {
                return false;
            }
            crate::language::builtins::variants(program, ty).is_some()
                || program.records.iter().any(|r| r.name == *name)
                || crate::language::builtins::record_for(program, name).is_some()
                || name == "HostProblem"
                || name == "RequestReceipt"
        }
        _ => false,
    }
}

fn encode_operation_type_spec_shared(
    w: &mut BinWriter,
    ty: &ast::Type,
    ctx: &EncodeCtx<'_>,
) -> Result<(), Diagnostic> {
    if is_compound_operation_type(ty, ctx.program, ctx.ir) {
        let idx = w.intern_type_spec(ty, ctx)?;
        w.u8(14); // Ref
        w.u32(idx);
        Ok(())
    } else {
        encode_type_spec_interned(w, ty, ctx.program, ctx.ir, 0)
    }
}

/// Encodes an operation `output_type`/`item_type`, keeping ordinary schemas byte-identical
/// to legacy WIR v5–v8 inline encoding while transparently falling back to WIR v9 shared
/// `TypeSpec::Ref` encoding when per-operation or aggregate schema expansion exceeds budget.
fn encode_operation_type_spec(
    w: &mut BinWriter,
    ty: &ast::Type,
    ctx: &EncodeCtx<'_>,
    use_shared_refs: bool,
) -> Result<(), Diagnostic> {
    if use_shared_refs {
        return encode_operation_type_spec_shared(w, ty, ctx);
    }
    let saved = std::mem::take(&mut w.buf);
    let mut visiting = BTreeSet::new();
    let mut nodes = 0usize;
    let inline_ok =
        encode_type_spec_inline(w, ty, ctx.program, ctx.ir, 0, &mut visiting, &mut nodes);
    let inline_bytes = std::mem::replace(&mut w.buf, saved);
    if inline_ok? {
        w.buf.extend_from_slice(&inline_bytes);
        Ok(())
    } else {
        encode_operation_type_spec_shared(w, ty, ctx)
    }
}

#[derive(Default)]
struct ActorSliceRefs {
    stores: BTreeSet<String>,
    capabilities: BTreeSet<String>,
    operations: BTreeSet<String>,
    functions: BTreeSet<String>,
    scalars: BTreeSet<String>,
}

/// Pre-indexed `BTreeMap` lookup tables built once per program to avoid
/// repeated linear `.iter().find(...)` scans during per-actor WIR slicing.
pub(crate) struct ProgramIndex<'a> {
    isolation_version: u32,
    records: BTreeMap<&'a str, &'a ast::Record>,
    unions: BTreeMap<&'a str, &'a ast::Union>,
    functions: BTreeMap<&'a str, (usize, &'a ir::Function)>,
    data: BTreeMap<&'a str, (usize, &'a ast::DataCompartment)>,
    capabilities: BTreeMap<&'a str, (usize, &'a ast::Capability)>,
    operations: BTreeMap<&'a str, &'a ast::Operation>,
}

impl<'a> ProgramIndex<'a> {
    pub(crate) fn new(checked: &'a Checked<'_>) -> Self {
        let program = &checked.program;
        let ir_program = &checked.ir;
        Self {
            isolation_version: isolation_version(checked),
            records: program
                .records
                .iter()
                .map(|r| (r.name.as_str(), r))
                .collect(),
            unions: program
                .unions
                .iter()
                .map(|u| (u.name.as_str(), u))
                .collect(),
            functions: ir_program
                .functions
                .iter()
                .enumerate()
                .map(|(idx, f)| (f.name.as_str(), (idx, f)))
                .collect(),
            data: program
                .data
                .iter()
                .enumerate()
                .map(|(idx, d)| (d.name.as_str(), (idx, d)))
                .collect(),
            capabilities: program
                .capabilities
                .iter()
                .enumerate()
                .map(|(idx, c)| (c.name.as_str(), (idx, c)))
                .collect(),
            operations: program
                .operations
                .iter()
                .map(|o| (o.name.as_str(), o))
                .collect(),
        }
    }
}

fn collect_ast_type_scalars(
    ty: &ast::Type,
    program: &ast::Program,
    index: &ProgramIndex<'_>,
    scalars: &mut BTreeSet<String>,
    visited_named: &mut BTreeSet<String>,
) {
    match ty {
        ast::Type::List(inner)
        | ast::Type::Option(inner)
        | ast::Type::Patch(inner)
        | ast::Type::Outcome(inner)
        | ast::Type::Form(inner)
        | ast::Type::Submission(inner)
        | ast::Type::Issue(inner)
        | ast::Type::Flags(inner)
        | ast::Type::Snapshot(inner)
        | ast::Type::QueryEntry(inner) => {
            collect_ast_type_scalars(inner, program, index, scalars, visited_named);
        }
        ast::Type::Record(name) => {
            if program.scalars.contains_key(name) {
                scalars.insert(name.clone());
            } else if visited_named.insert(name.clone()) {
                if let Some(&rec) = index.records.get(name.as_str()) {
                    for f in &rec.fields {
                        collect_ast_type_scalars(&f.ty, program, index, scalars, visited_named);
                    }
                } else if let Some(&u) = index.unions.get(name.as_str()) {
                    for (_, payload) in &u.variants {
                        if let Some(payload) = payload {
                            collect_ast_type_scalars(
                                payload,
                                program,
                                index,
                                scalars,
                                visited_named,
                            );
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn collect_expr_slice_refs(
    e: &ir::Expr,
    program: &ast::Program,
    index: &ProgramIndex<'_>,
    refs: &mut ActorSliceRefs,
) {
    let mut visited = BTreeSet::new();
    collect_ast_type_scalars(&e.ty, program, index, &mut refs.scalars, &mut visited);
    match &e.kind {
        ir::ExprKind::Source(ir::SourceRef::Data { store, .. }) => {
            refs.stores.insert(store.clone());
        }
        ir::ExprKind::Binary(_, l, r) => {
            collect_expr_slice_refs(l, program, index, refs);
            collect_expr_slice_refs(r, program, index, refs);
        }
        ir::ExprKind::Unary(_, a) | ir::ExprKind::Length(a) | ir::ExprKind::Field(a, _) => {
            collect_expr_slice_refs(a, program, index, refs);
        }
        ir::ExprKind::If(c, y, n) => {
            collect_expr_slice_refs(c, program, index, refs);
            collect_expr_slice_refs(y, program, index, refs);
            collect_expr_slice_refs(n, program, index, refs);
        }
        ir::ExprKind::Record(fields) => {
            for (_, v) in fields {
                collect_expr_slice_refs(v, program, index, refs);
            }
        }
        ir::ExprKind::List(items) | ir::ExprKind::Call(_, items) => {
            for item in items {
                collect_expr_slice_refs(item, program, index, refs);
            }
        }
        ir::ExprKind::UserCall { name, arguments } => {
            refs.functions.insert(name.clone());
            for arg in arguments {
                collect_expr_slice_refs(arg, program, index, refs);
            }
        }
        ir::ExprKind::Let { bindings, body } => {
            for (_, v) in bindings {
                collect_expr_slice_refs(v, program, index, refs);
            }
            collect_expr_slice_refs(body, program, index, refs);
        }
        ir::ExprKind::Match { value, arms } => {
            collect_expr_slice_refs(value, program, index, refs);
            for arm in arms {
                collect_expr_slice_refs(&arm.body, program, index, refs);
            }
        }
        ir::ExprKind::Transform { items, body, .. } => {
            collect_expr_slice_refs(items, program, index, refs);
            collect_expr_slice_refs(body, program, index, refs);
        }
        ir::ExprKind::PairTransform {
            items, other, body, ..
        } => {
            collect_expr_slice_refs(items, program, index, refs);
            if let Some(o) = other {
                collect_expr_slice_refs(o, program, index, refs);
            }
            collect_expr_slice_refs(body, program, index, refs);
        }
        ir::ExprKind::Fold {
            items,
            initial,
            body,
            ..
        } => {
            collect_expr_slice_refs(items, program, index, refs);
            collect_expr_slice_refs(initial, program, index, refs);
            collect_expr_slice_refs(body, program, index, refs);
        }
        ir::ExprKind::Reference { owner, key, .. } => {
            if let Some(o) = owner {
                collect_expr_slice_refs(o, program, index, refs);
            }
            if let Some(k) = key {
                collect_expr_slice_refs(k, program, index, refs);
            }
        }
        ir::ExprKind::Literal(_) | ir::ExprKind::Source(_) | ir::ExprKind::Derived { .. } => {}
    }
}

fn collect_stmt_slice_refs(
    stmts: &[ir::Statement],
    program: &ast::Program,
    index: &ProgramIndex<'_>,
    refs: &mut ActorSliceRefs,
) {
    for stmt in stmts {
        match stmt {
            ir::Statement::Set { value, .. } => {
                collect_expr_slice_refs(value, program, index, refs)
            }
            ir::Statement::Update { current, value, .. } => {
                collect_expr_slice_refs(current, program, index, refs);
                collect_expr_slice_refs(value, program, index, refs);
            }
            ir::Statement::If {
                condition, yes, no, ..
            } => {
                collect_expr_slice_refs(condition, program, index, refs);
                collect_stmt_slice_refs(yes, program, index, refs);
                collect_stmt_slice_refs(no, program, index, refs);
            }
            ir::Statement::Match { value, arms, .. } => {
                collect_expr_slice_refs(value, program, index, refs);
                for arm in arms {
                    collect_stmt_slice_refs(&arm.body, program, index, refs);
                }
            }
            ir::Statement::For { items, body, .. } => {
                collect_expr_slice_refs(items, program, index, refs);
                collect_stmt_slice_refs(body, program, index, refs);
            }
            ir::Statement::Await {
                operation,
                argument,
                ..
            } => {
                refs.operations.insert(operation.clone());
                collect_expr_slice_refs(argument, program, index, refs);
            }
            ir::Statement::ResourceCommand { key: Some(k), .. } => {
                collect_expr_slice_refs(k, program, index, refs);
            }
            ir::Statement::Invalidate {
                query, predicate, ..
            } => {
                refs.operations.insert(query.clone());
                collect_expr_slice_refs(predicate, program, index, refs);
            }
            ir::Statement::Invoke {
                capability,
                argument,
                ..
            } => {
                // Write-only Invoke must NOT pull sibling store fields into the actor's WIR slice.
                refs.capabilities.insert(capability.name.clone());
                collect_expr_slice_refs(argument, program, index, refs);
            }
            ir::Statement::InvokeUpdate {
                capability,
                current,
                value,
                ..
            } => {
                refs.capabilities.insert(capability.name.clone());
                refs.stores.insert(capability.store.clone());
                collect_expr_slice_refs(current, program, index, refs);
                collect_expr_slice_refs(value, program, index, refs);
            }
            ir::Statement::Emit {
                argument,
                arguments,
                ..
            } => {
                collect_expr_slice_refs(argument, program, index, refs);
                for arg in arguments {
                    collect_expr_slice_refs(arg, program, index, refs);
                }
            }
            ir::Statement::ResourceCommand { key: None, .. }
            | ir::Statement::Refresh(_, _)
            | ir::Statement::Cancel(_, _)
            | ir::Statement::CancelAction(_, _) => {}
        }
    }
}

fn collect_event_slice_refs(
    ev: &ir::Event,
    program: &ast::Program,
    index: &ProgramIndex<'_>,
    refs: &mut ActorSliceRefs,
) {
    for arg in &ev.arguments {
        collect_expr_slice_refs(arg, program, index, refs);
    }
    if let Some(policy) = &ev.policy {
        for expr in policy.iter() {
            collect_expr_slice_refs(expr, program, index, refs);
        }
    }
    if let Some(act) = &ev.activation {
        refs.operations.insert(act.operation.clone());
        collect_expr_slice_refs(&act.argument, program, index, refs);
    }
}

fn collect_node_slice_refs(
    nodes: &[ir::Node],
    program: &ast::Program,
    index: &ProgramIndex<'_>,
    refs: &mut ActorSliceRefs,
) {
    for node in nodes {
        match node {
            ir::Node::Text { value } => collect_expr_slice_refs(value, program, index, refs),
            ir::Node::Element {
                binding,
                events,
                dynamic,
                children,
                ..
            } => {
                if let Some(b) = binding {
                    collect_expr_slice_refs(&b.value, program, index, refs);
                }
                for ev in events.values() {
                    collect_event_slice_refs(ev, program, index, refs);
                }
                for expr in dynamic.values() {
                    collect_expr_slice_refs(expr, program, index, refs);
                }
                collect_node_slice_refs(children, program, index, refs);
            }
            ir::Node::If {
                condition, yes, no, ..
            } => {
                collect_expr_slice_refs(condition, program, index, refs);
                collect_node_slice_refs(yes, program, index, refs);
                collect_node_slice_refs(no, program, index, refs);
            }
            ir::Node::Each {
                items,
                key,
                children,
                ..
            } => {
                collect_expr_slice_refs(items, program, index, refs);
                collect_expr_slice_refs(key, program, index, refs);
                collect_node_slice_refs(children, program, index, refs);
            }
            ir::Node::Fragment { children, .. } => {
                collect_node_slice_refs(children, program, index, refs);
            }
            ir::Node::Scope {
                props,
                reference_aliases,
                children,
                ..
            } => {
                for expr in props.values() {
                    collect_expr_slice_refs(expr, program, index, refs);
                }
                for alias in reference_aliases {
                    collect_expr_slice_refs(&alias.consumer, program, index, refs);
                    collect_expr_slice_refs(&alias.exported, program, index, refs);
                }
                collect_node_slice_refs(children, program, index, refs);
            }
            ir::Node::Slot {
                arguments,
                fallback,
                ..
            } => {
                for expr in arguments.values() {
                    collect_expr_slice_refs(expr, program, index, refs);
                }
                collect_node_slice_refs(fallback, program, index, refs);
            }
            ir::Node::Host {
                operation,
                argument,
                event,
                reference,
                ..
            } => {
                refs.operations.insert(operation.clone());
                collect_expr_slice_refs(argument, program, index, refs);
                collect_event_slice_refs(event, program, index, refs);
                if let Some(r) = reference {
                    collect_expr_slice_refs(r, program, index, refs);
                }
            }
        }
    }
}

fn collect_actor_slice_refs(
    actor: &ir::Actor,
    program: &ast::Program,
    index: &ProgramIndex<'_>,
) -> ActorSliceRefs {
    let mut refs = ActorSliceRefs::default();
    for store in &actor.reads {
        refs.stores.insert(store.clone());
    }
    for used in &actor.uses {
        if let Some(&(_, cap)) = index.capabilities.get(used.as_str()) {
            // Write-only capability grants must NOT include sibling store fields in the slice.
            refs.capabilities.insert(cap.name.clone());
        } else if let Some(&op) = index.operations.get(used.as_str()) {
            refs.operations.insert(op.name.clone());
        } else {
            refs.operations.insert(used.clone());
        }
    }
    for st in &actor.state {
        let mut visited = BTreeSet::new();
        collect_ast_type_scalars(
            &st.field.ty,
            program,
            index,
            &mut refs.scalars,
            &mut visited,
        );
    }
    for fields in actor.scope_fields.values() {
        for st in fields {
            let mut visited = BTreeSet::new();
            collect_ast_type_scalars(
                &st.field.ty,
                program,
                index,
                &mut refs.scalars,
                &mut visited,
            );
        }
    }
    for derived in &actor.derived {
        collect_expr_slice_refs(&derived.value, program, index, &mut refs);
    }
    for res in &actor.resources {
        refs.operations.insert(res.operation.clone());
        if let Some(q) = &res.query {
            refs.operations.insert(q.clone());
        }
        collect_expr_slice_refs(&res.argument, program, index, &mut refs);
        if let Some(w) = &res.when {
            collect_expr_slice_refs(w, program, index, &mut refs);
        }
        if let Some(w) = &res.watch {
            collect_expr_slice_refs(w, program, index, &mut refs);
        }
    }
    for inter in &actor.interactions {
        collect_expr_slice_refs(&inter.accept, program, index, &mut refs);
        for arg in &inter.arguments {
            collect_expr_slice_refs(arg, program, index, &mut refs);
        }
    }
    for act in &actor.actions {
        for p in &act.parameters {
            let mut visited = BTreeSet::new();
            collect_ast_type_scalars(&p.ty, program, index, &mut refs.scalars, &mut visited);
        }
        collect_stmt_slice_refs(&act.body, program, index, &mut refs);
    }
    collect_node_slice_refs(&actor.view, program, index, &mut refs);
    for surface in &actor.surfaces {
        collect_node_slice_refs(&surface.view, program, index, &mut refs);
    }

    // Transitively close reachable user functions via pre-indexed `BTreeMap`.
    let mut fn_queue: Vec<String> = refs.functions.iter().cloned().collect();
    while let Some(fn_name) = fn_queue.pop() {
        if let Some(&(_, func)) = index.functions.get(fn_name.as_str()) {
            let mut inner = ActorSliceRefs::default();
            for p in &func.parameters {
                let mut visited = BTreeSet::new();
                collect_ast_type_scalars(&p.ty, program, index, &mut inner.scalars, &mut visited);
            }
            let mut visited = BTreeSet::new();
            collect_ast_type_scalars(
                &func.result,
                program,
                index,
                &mut inner.scalars,
                &mut visited,
            );
            collect_expr_slice_refs(&func.body, program, index, &mut inner);
            refs.stores.extend(inner.stores);
            refs.scalars.extend(inner.scalars);
            for next_fn in inner.functions {
                if refs.functions.insert(next_fn.clone()) {
                    fn_queue.push(next_fn);
                }
            }
        }
    }

    refs
}

#[allow(clippy::too_many_arguments)]
fn encode_wir_inner<'a>(
    profile: super::ValueProfile,
    ir_program: &ir::Program,
    program: &ast::Program,
    tables: Option<&crate::values::formatting::Tables>,
    operations: impl ExactSizeIterator<
        Item = (&'a str, OperationKind, &'a [Invalidation], &'a ast::Type),
    >,
    actors: &[ir::Actor],
    data_stores: &[&ast::DataCompartment],
    capabilities: &[&ast::Capability],
    functions: &[&ir::Function],
    allowed_scalars: Option<&BTreeSet<String>>,
    force_v11: bool,
    isolation_version: Option<u32>,
) -> Result<Vec<u8>, Diagnostic> {
    let mut w = BinWriter::new();
    let ctx = EncodeCtx {
        program,
        ir: ir_program,
    };
    let operations: Vec<_> = operations.collect();

    // 1. scalars: Vec<(str, ScalarSpec)>
    let base_scalars: Vec<(&String, &Scalar)> = ir_program
        .scalars
        .iter()
        .filter(|(name, _)| allowed_scalars.is_none_or(|set| set.contains(name.as_str())))
        .collect();
    let base_names: BTreeSet<&str> = base_scalars.iter().map(|(n, _)| n.as_str()).collect();
    let extra_scalars: Vec<(String, Scalar)> = collect_conversion_builtin_scalars(
        ir_program,
        program,
        actors,
        &operations,
        data_stores,
        functions,
    )
    .into_iter()
    .filter(|(name, _)| !base_names.contains(name.as_str()))
    .collect();
    w.usize_u32(base_scalars.len() + extra_scalars.len())?;
    // All isolated slices must advertise one version, even when a sibling
    // actor is the only user of formatting types.
    w.needs_v13 = isolation_version == Some(WIR_FORMATTING_VERSION)
        || (program.native_profile
            && (base_scalars
                .iter()
                .any(|(name, _)| nominal_formatting_type(name))
                || extra_scalars
                    .iter()
                    .any(|(name, _)| nominal_formatting_type(name))));
    for (name, spec) in base_scalars
        .into_iter()
        .chain(extra_scalars.iter().map(|(name, spec)| (name, spec)))
    {
        w.str(name)?;
        match name.as_str() {
            "CurrencyCode" if program.native_profile => {
                w.u8(8);
            }
            "Zone" if program.native_profile => {
                w.u8(9);
                // Constructors need the allowlist even without time formatting.
                // Keep transitions out of parse-only programs.
                let zones = tables.into_iter().flat_map(|t| t.zones.keys());
                w.usize_u32(tables.map_or(0, |t| t.zones.len()))?;
                for zone in zones {
                    w.str(zone)?;
                }
            }
            _ => encode_scalar(&mut w, spec)?,
        }
    }

    // 2. operations: Vec<OpSpec> (WIR1 v5 includes checked output_type & item_type)
    let use_shared_op_specs = !operations_fit_inline(&operations, program, ir_program);
    let mut op_kinds: BTreeMap<&str, u8> = BTreeMap::new();
    w.usize_u32(operations.len())?;
    for (name, kind, invalidates, output_ty) in operations {
        let code = op_kind_code(kind);
        op_kinds.insert(name, code);
        w.str(name)?;
        w.u8(code);
        w.slice(invalidates, |w, inv| {
            w.slice(&inv.queries, |w, q| w.str(q))?;
            w.opt(inv.when.as_ref(), |w, when| w.str(when))
        })?;
        // output_type: Option<TypeSpec>
        w.u8(1);
        encode_operation_type_spec(&mut w, output_ty, &ctx, use_shared_op_specs)?;
        // item_type: Option<TypeSpec> (set for OP_STREAM, else None)
        if kind == OperationKind::Stream {
            w.u8(1);
            encode_operation_type_spec(&mut w, output_ty, &ctx, use_shared_op_specs)?;
        } else {
            w.u8(0);
        }
    }

    // 3. data_stores: Vec<(str, Vec<(str, Value)>)>
    w.slice(data_stores, |w, store| {
        w.str(&store.name)?;
        w.slice(&store.fields, |w, field| {
            w.str(&field.name)?;
            encode_value(w, &field.initial)
        })
    })?;

    // 4. functions: Vec<(str, Vec<str>, Expr)>
    w.slice(functions, |w, func| {
        w.str(&func.name)?;
        w.slice(&func.parameters, |w, p| w.str(&p.name))?;
        encode_expr(w, &ctx, &func.body)
    })?;

    // 5. actors: Vec<Actor>
    w.slice(actors, |w, actor| {
        w.str(&actor.name)?;
        w.slice(&actor.reads, |w, r| w.str(r))?;
        w.slice(&actor.uses, |w, u| w.str(u))?;

        // state: Vec<(str, Value)>
        w.slice(&actor.state, |w, st| {
            w.str(&st.field.name)?;
            encode_value(w, &st.field.initial)
        })?;

        // scope_fields: BTreeMap<usize, Vec<ast::State>> (already sorted by numeric UseId)
        w.usize_u32(actor.scope_fields.len())?;
        for (&id, fields) in &actor.scope_fields {
            w.usize_u32(id)?;
            w.slice(fields, |w, st| {
                w.str(&st.field.name)?;
                encode_value(w, &st.field.initial)
            })?;
        }

        // derived: Vec<(str, Expr)>
        w.slice(&actor.derived, |w, d| {
            w.str(&d.name)?;
            encode_expr(w, &ctx, &d.value)
        })?;

        // resources: Vec<Resource>
        w.slice(&actor.resources, |w, res| {
            w.str(&res.name)?;
            w.str(&res.operation)?;
            let kind = op_kinds.get(res.operation.as_str()).copied().unwrap_or(0);
            w.u8(kind);
            w.opt(res.query.as_ref(), |w, q| w.str(q))?;
            encode_expr(w, &ctx, &res.argument)?;
            w.opt(res.when.as_ref(), |w, e| encode_expr(w, &ctx, e))?;
            w.opt(res.watch.as_ref(), |w, e| encode_expr(w, &ctx, e))?;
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
            encode_expr(w, &ctx, &inter.accept)
        })?;

        // actions
        w.slice(&actor.actions, |w, act| {
            w.str(&act.name)?;
            w.opt(act.scope.as_ref(), |w, s| w.usize_u32(s.0))?;
            w.u8(concurrency_code(act.concurrency));
            w.u8(lifetime_code(act.lifetime));
            w.slice(&act.parameters, |w, p| w.str(&p.name))?;
            w.slice(&act.body, |w, s| encode_stmt(w, &ctx, s))
        })?;

        // view: Vec<Node>
        w.slice(&actor.view, |w, n| encode_node(w, &ctx, n))
    })?;

    // 6. style_params: Vec<(str, str, f64, f64)> (WIR v7 per-parameter [min, max] bounds)
    let style_params: BTreeMap<&str, (&str, f64, f64)> = program
        .styles
        .iter()
        .filter_map(|s| s.parameter.as_ref())
        .map(|p| (p.name.as_str(), (p.unit.as_str(), p.min, p.max)))
        .collect();
    w.usize_u32(style_params.len())?;
    for (name, (unit, min, max)) in style_params {
        if !(min.is_finite() && max.is_finite() && min <= max) {
            return Err(wir_err(format!(
                "style parameter {name} has invalid bounds [{min}, {max}]"
            )));
        }
        w.str(name)?;
        w.str(unit)?;
        w.f64(min)?;
        w.f64(max)?;
    }

    let needs_v12 = isolation_version.is_some() || w.needs_v13;
    let needs_v11 = needs_v12
        || force_v11
        || !program.layout_nodes.is_empty()
        || actors.iter().any(|a| a.headless || !a.surfaces.is_empty());
    // Stage section 10 (actor headless flags + named surfaces) and section 11
    // (per-field store TypeSpecs for WIR v12) BEFORE writing sections 7–9 so
    // string interning, `type_table` references, and `uses_zone_tables` inside
    // them are captured in sections 7–8.
    let layout_section_bytes = if needs_v11 {
        let saved = std::mem::take(&mut w.buf);
        let res = (|| -> Result<(), Diagnostic> {
            w.usize_u32(actors.len())?;
            for actor in actors {
                w.bool(actor.headless);
                w.slice(&actor.surfaces, |w, surf| {
                    w.str(&surf.slot)?;
                    w.slice(&surf.view, |w, n| encode_node(w, &ctx, n))
                })?;
            }
            Ok(())
        })();
        let bytes = std::mem::replace(&mut w.buf, saved);
        res?;
        Some(bytes)
    } else {
        None
    };
    let store_schema_section_bytes = if needs_v12 {
        let saved = std::mem::take(&mut w.buf);
        let res = (|| -> Result<(), Diagnostic> {
            w.usize_u32(data_stores.len())?;
            for store in data_stores {
                w.usize_u32(store.fields.len())?;
                for field in &store.fields {
                    encode_operation_type_spec(&mut w, &field.ty, &ctx, use_shared_op_specs)?;
                }
            }
            Ok(())
        })();
        let bytes = std::mem::replace(&mut w.buf, saved);
        res?;
        Some(bytes)
    } else {
        None
    };

    let include_zones = w.uses_zone_tables && tables.is_some_and(|t| !t.zones.is_empty());
    let needs_v10 = needs_v11 || !capabilities.is_empty();
    let needs_v9 = needs_v10 || !w.type_table.is_empty() || include_zones;
    if needs_v9 {
        // 7. type_table: Vec<TypeSpec> (WIR v9 deduplicated conversion schemas)
        let types = std::mem::take(&mut w.type_table);
        w.usize_u32(types.len())?;
        for encoded_ty in types {
            w.buf.extend_from_slice(&encoded_ty);
        }
        // 8. zone_start_utc, zone_end_utc, zone_tables (WIR v9 pinned TZ transition tables)
        if include_zones && let Some(tbl) = tables {
            w.i64(tbl.start);
            w.i64(tbl.end);
            w.usize_u32(tbl.zones.len())?;
            for (name, zt) in &tbl.zones {
                w.str(name)?;
                w.i32(zt.initial_offset);
                w.slice(&zt.transitions, |w, t| {
                    w.i64(t.at);
                    w.i32(t.offset);
                    Ok(())
                })?;
            }
        } else {
            w.i64(0);
            w.i64(0);
            w.u32(0);
        }
    }
    if needs_v10 {
        // 9. capabilities: Vec<(name, store, field)> (WIR v10 capability-to-target bindings)
        w.slice(capabilities, |w, cap| {
            w.str(&cap.name)?;
            w.str(&cap.store)?;
            w.str(&cap.field)
        })?;
    }
    if let Some(layout_bytes) = layout_section_bytes {
        // 10. actor_layouts: Vec<(headless, Vec<(slot_name, Vec<Node>)>)> (WIR v11)
        w.buf.extend_from_slice(&layout_bytes);
    }
    if let Some(store_schema_bytes) = store_schema_section_bytes {
        // 11. store_field_types: Vec<Vec<TypeSpec>> (WIR v12)
        w.buf.extend_from_slice(&store_schema_bytes);
    }

    w.finish(profile, needs_v9, needs_v10, needs_v11, needs_v12)
}

/// Encodes directly from typed `crate::ir::Program`, `crate::ast::Program`, and
/// `crate::check::Policy` using the admitted application value profile.
pub fn encode_wir(
    ir_program: &ir::Program,
    program: &ast::Program,
    policy: &Policy,
) -> Result<Vec<u8>, Diagnostic> {
    let data_stores: Vec<&ast::DataCompartment> = program.data.iter().collect();
    let capabilities: Vec<&ast::Capability> = program.capabilities.iter().collect();
    let functions: Vec<&ir::Function> = ir_program.functions.iter().collect();
    encode_wir_inner(
        super::ValueProfile::Bounded,
        ir_program,
        program,
        program.formatting.as_ref().map(|p| &p.artifact.tables),
        policy.operations.iter().map(|(name, op)| {
            (
                name.as_str(),
                op.kind,
                op.invalidates.as_slice(),
                &op.output,
            )
        }),
        &ir_program.actors,
        &data_stores,
        &capabilities,
        &functions,
        None,
        false,
        None,
    )
}

/// Encodes directly from a checker-issued [`Checked`] program using the admitted application value profile.
pub fn encode_checked(checked: &Checked<'_>) -> Result<Vec<u8>, Diagnostic> {
    encode_with_profile(
        checked,
        checked
            .neutral
            .as_ref()
            .map(|n| n.value_profile)
            .unwrap_or_default(),
    )
}
pub(super) fn encode_with_profile(
    checked: &Checked<'_>,
    profile: super::ValueProfile,
) -> Result<Vec<u8>, Diagnostic> {
    let tables = checked.formatting.as_ref().map(|a| &a.tables).or_else(|| {
        checked
            .program
            .formatting
            .as_ref()
            .map(|p| &p.artifact.tables)
    });
    let data_stores: Vec<&ast::DataCompartment> = checked.program.data.iter().collect();
    let capabilities: Vec<&ast::Capability> = checked.program.capabilities.iter().collect();
    let functions: Vec<&ir::Function> = checked.ir.functions.iter().collect();
    encode_wir_inner(
        profile,
        &checked.ir,
        &checked.program,
        tables,
        checked.authority.operations.iter().map(|(name, op)| {
            (
                name.as_str(),
                op.kind,
                op.invalidates.as_slice(),
                &op.output,
            )
        }),
        &checked.ir.actors,
        &data_stores,
        &capabilities,
        &functions,
        None,
        false,
        None,
    )
}

/// Encodes an isolated `WIR1` binary slice containing ONLY Actor `actor_idx`,
/// ONLY the `data_stores` that Actor `actor_idx` reads (with exact per-field
/// `TypeSpec` schemas for `deliver_store_update`), ONLY the `operations`
/// referenced by Actor `actor_idx` (with peer query names stripped from
/// `invalidates`), ONLY the `capabilities` used/invoked by Actor `actor_idx`,
/// and ONLY transitively reachable `functions` and `scalars`.
///
/// Peer actor names, state values, views, surfaces, actions, peer-only stores,
/// sibling fields of write-only stores, peer-only operations, peer-only
/// capabilities, peer-only functions, and peer-only scalars are excluded from
/// the slice's `StringTable` and binary payload.
pub fn encode_actor_slice(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    value_profile: super::ValueProfile,
    actor_idx: usize,
) -> Result<Vec<u8>, Diagnostic> {
    let index = ProgramIndex::new(checked);
    encode_actor_slice_with_index(checked, policy, value_profile, actor_idx, &index)
}

pub(crate) fn encode_actor_slice_with_index(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    value_profile: super::ValueProfile,
    actor_idx: usize,
    index: &ProgramIndex<'_>,
) -> Result<Vec<u8>, Diagnostic> {
    let _ = policy;
    let Some(actor) = checked.ir.actors.get(actor_idx) else {
        return Err(wir_err(format!(
            "actor_idx {actor_idx} out of range for program with {} actor(s)",
            checked.ir.actors.len()
        )));
    };
    let mut refs = collect_actor_slice_refs(actor, &checked.program, index);
    let local_resource_ops: BTreeSet<&str> = actor
        .resources
        .iter()
        .map(|r| r.operation.as_str())
        .collect();
    let mut filtered_op_invs: Vec<(&str, OperationKind, Vec<Invalidation>, &ast::Type)> =
        Vec::with_capacity(refs.operations.len());
    for op_name in &refs.operations {
        let Some((name, op)) = checked.authority.operations.get_key_value(op_name) else {
            continue;
        };
        let mut visited = BTreeSet::new();
        collect_ast_type_scalars(
            &op.output,
            &checked.program,
            index,
            &mut refs.scalars,
            &mut visited,
        );
        let sliced_invs: Vec<Invalidation> = op
            .invalidates
            .iter()
            .map(|inv| {
                let mut kept: Vec<String> = Vec::new();
                let mut had_remote = false;
                for q in &inv.queries {
                    if local_resource_ops.contains(q.as_str()) {
                        kept.push(q.clone());
                    } else {
                        had_remote = true;
                    }
                }
                if had_remote {
                    kept.push(String::new());
                }
                Invalidation {
                    queries: kept,
                    when: inv.when.clone(),
                }
            })
            .collect();
        filtered_op_invs.push((name.as_str(), op.kind, sliced_invs, &op.output));
    }
    let mut matched_stores: Vec<(usize, &ast::DataCompartment)> = refs
        .stores
        .iter()
        .filter_map(|name| index.data.get(name.as_str()).copied())
        .collect();
    matched_stores.sort_by_key(|(decl_idx, _)| *decl_idx);
    let filtered_stores: Vec<&ast::DataCompartment> =
        matched_stores.into_iter().map(|(_, s)| s).collect();
    for store in &filtered_stores {
        for f in &store.fields {
            let mut visited = BTreeSet::new();
            collect_ast_type_scalars(
                &f.ty,
                &checked.program,
                index,
                &mut refs.scalars,
                &mut visited,
            );
        }
    }
    let mut matched_caps: Vec<(usize, &ast::Capability)> = refs
        .capabilities
        .iter()
        .filter_map(|name| index.capabilities.get(name.as_str()).copied())
        .collect();
    matched_caps.sort_by_key(|(decl_idx, _)| *decl_idx);
    let filtered_caps: Vec<&ast::Capability> = matched_caps.into_iter().map(|(_, c)| c).collect();
    let mut matched_fns: Vec<(usize, &ir::Function)> = refs
        .functions
        .iter()
        .filter_map(|name| index.functions.get(name.as_str()).copied())
        .collect();
    matched_fns.sort_by_key(|(decl_idx, _)| *decl_idx);
    let filtered_fns: Vec<&ir::Function> = matched_fns.into_iter().map(|(_, f)| f).collect();
    let tables = checked.formatting.as_ref().map(|a| &a.tables).or_else(|| {
        checked
            .program
            .formatting
            .as_ref()
            .map(|p| &p.artifact.tables)
    });
    encode_wir_inner(
        value_profile,
        &checked.ir,
        &checked.program,
        tables,
        filtered_op_invs
            .iter()
            .map(|(name, kind, invs, out)| (*name, *kind, invs.as_slice(), *out)),
        std::slice::from_ref(actor),
        &filtered_stores,
        &filtered_caps,
        &filtered_fns,
        Some(&refs.scalars),
        true,
        Some(index.isolation_version),
    )
}

fn nominal_formatting_type(name: &str) -> bool {
    matches!(name, "Zone" | "CurrencyCode")
}

pub(super) fn isolation_version(checked: &Checked<'_>) -> u32 {
    if checked.formatting.is_none() {
        return WIR_STORE_SCHEMA_VERSION;
    }
    // Rounding and the other UIX formatting types alone need no new tags.
    // Scan once per bundle, before pruning unrelated actors from each slice.
    let scalars = collect_conversion_builtin_scalars(
        &checked.ir,
        &checked.program,
        &checked.ir.actors,
        &checked
            .authority
            .operations
            .iter()
            .map(|(name, op)| {
                (
                    name.as_str(),
                    op.kind,
                    op.invalidates.as_slice(),
                    &op.output,
                )
            })
            .collect::<Vec<_>>(),
        &checked.program.data.iter().collect::<Vec<_>>(),
        &checked.ir.functions.iter().collect::<Vec<_>>(),
    );
    if scalars
        .keys()
        .chain(checked.ir.scalars.keys())
        .any(|name| nominal_formatting_type(name))
    {
        WIR_FORMATTING_VERSION
    } else {
        WIR_STORE_SCHEMA_VERSION
    }
}

/// Encodes an isolated `WIR1` binary slice for Actor `actor_idx` using the
/// program's admitted [`ValueProfile`].
pub fn encode_actor_slice_default(
    checked: &Checked<'_>,
    policy: Option<&Policy>,
    actor_idx: usize,
) -> Result<Vec<u8>, Diagnostic> {
    let value_profile = checked
        .neutral
        .as_ref()
        .map(|n| n.value_profile)
        .unwrap_or_default();
    encode_actor_slice(checked, policy, value_profile, actor_idx)
}

/// Encodes a checker-issued [`Checked`] program using the admitted application value profile.
///
/// Canonical single-source-of-truth entry point shared by the first-class WASM
/// backend and showcase/prototype tooling.
pub fn encode_program(checked: &Checked<'_>) -> Result<Vec<u8>, Diagnostic> {
    encode_checked(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn dummy_expr(kind: ir::ExprKind, ty: ast::Type) -> ir::Expr {
        ir::Expr {
            origins: Vec::new(),
            kind,
            ty,
            span: ast::Span::default(),
            dependencies: ir::DepMap::default(),
            computed_fields: ir::NameSet::default(),
            derived_depth: 0,
            evaluation_depth: 0,
        }
    }

    #[test]
    fn collect_node_conversion_scalars_walks_host_event_policy_and_activation() {
        let program = parser::parse(
            r#"
app "HostEventScalars" {
  layout workspace;
  actor main {
    view { <p>{"ok"}</p> }
  }
}
"#,
        )
        .expect("parse stub program");
        let ir_program = ir::Program {
            runtime_limits: BTreeMap::new(),
            provider_bindings: BTreeMap::new(),
            functions: Vec::new(),
            layout_nodes: Vec::new(),
            span: ast::Span::default(),
            sources: BTreeMap::new(),
            scalars: BTreeMap::new(),
            schema_version: ir::SCHEMA_VERSION,
            base_schema_version: ir::SCHEMA_VERSION,
            components: Vec::new(),
            actors: Vec::new(),
        };

        let policy_call = dummy_expr(
            ir::ExprKind::Call("$parse:Rounding".to_owned(), Vec::new()),
            ast::Type::Bool,
        );
        let stop_expr = dummy_expr(
            ir::ExprKind::Literal(ast::Value::Bool(false)),
            ast::Type::Bool,
        );
        let activation_arg = dummy_expr(
            ir::ExprKind::Call("$parse:Rounding".to_owned(), Vec::new()),
            ast::Type::Text,
        );

        let host_policy_only = ir::Node::Host {
            span: ast::Span::default(),
            origins: Vec::new(),
            operation: "host_op".to_owned(),
            argument: dummy_expr(ir::ExprKind::Literal(ast::Value::Null), ast::Type::Null),
            event: Box::new(ir::Event {
                span: ast::Span::default(),
                activation: None,
                policy: Some(Box::new([policy_call, stop_expr])),
                payload: ast::Type::Null,
                action: "on_host".to_owned(),
                arguments: Vec::new(),
            }),
            reference: None,
            attributes: BTreeMap::new(),
        };
        let mut policy_out = BTreeMap::new();
        let mut visited = BTreeSet::new();
        collect_node_conversion_scalars(
            &[host_policy_only],
            &program,
            &ir_program,
            &mut policy_out,
            &mut visited,
        );
        assert!(
            policy_out.contains_key("Rounding"),
            "built-in scalar referenced only in Node::Host event.policy must be collected"
        );

        let host_activation_only = ir::Node::Host {
            span: ast::Span::default(),
            origins: Vec::new(),
            operation: "host_op".to_owned(),
            argument: dummy_expr(ir::ExprKind::Literal(ast::Value::Null), ast::Type::Null),
            event: Box::new(ir::Event {
                span: ast::Span::default(),
                activation: Some(ir::Activation {
                    operation: "act_op".to_owned(),
                    argument: activation_arg,
                    output: ast::Type::Null,
                }),
                policy: None,
                payload: ast::Type::Null,
                action: "on_host".to_owned(),
                arguments: Vec::new(),
            }),
            reference: None,
            attributes: BTreeMap::new(),
        };
        let mut activation_out = BTreeMap::new();
        let mut visited = BTreeSet::new();
        collect_node_conversion_scalars(
            &[host_activation_only],
            &program,
            &ir_program,
            &mut activation_out,
            &mut visited,
        );
        assert!(
            activation_out.contains_key("Rounding"),
            "built-in scalar referenced only in Node::Host event.activation must be collected"
        );
    }

    #[test]
    fn encode_wir_emits_v10_only_when_capabilities_present() {
        let empty_ir = ir::Program {
            runtime_limits: BTreeMap::new(),
            provider_bindings: BTreeMap::new(),
            functions: Vec::new(),
            layout_nodes: Vec::new(),
            span: ast::Span::default(),
            sources: BTreeMap::new(),
            scalars: BTreeMap::new(),
            schema_version: ir::SCHEMA_VERSION,
            base_schema_version: ir::SCHEMA_VERSION,
            components: Vec::new(),
            actors: Vec::new(),
        };
        let empty_policy =
            Policy::from_json(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{}}"#)
                .expect("empty policy");

        let plain_src = r#"
app "Plain" {
  layout workspace;
  actor main {
    view { <p>{"ok"}</p> }
  }
}
"#;
        let plain_ast = parser::parse(plain_src).expect("parse plain");
        assert!(plain_ast.capabilities.is_empty());
        let plain_wir = encode_wir(&empty_ir, &plain_ast, &empty_policy).expect("encode plain");
        assert_eq!(
            u32::from_le_bytes(plain_wir[4..8].try_into().unwrap()),
            WIR_VERSION,
            "program without capabilities must stay byte-identical WIR v7"
        );

        let mut cap_ast = plain_ast;
        cap_ast.capabilities.push(ast::Capability {
            span: ast::Span::default(),
            name: "set_count".to_owned(),
            store: "shared".to_owned(),
            field: "count".to_owned(),
        });
        assert_eq!(cap_ast.capabilities.len(), 1);
        let cap_wir = encode_wir(&empty_ir, &cap_ast, &empty_policy).expect("encode cap");
        assert_eq!(
            u32::from_le_bytes(cap_wir[4..8].try_into().unwrap()),
            WIR_CAP_TABLE_VERSION,
            "program with capabilities must emit WIR v10"
        );
    }

    fn read_wir_string_table(wir: &[u8]) -> (u32, u8, Vec<String>) {
        assert!(wir.len() >= 13, "WIR binary too short");
        assert_eq!(&wir[0..4], WIR_MAGIC);
        let version = u32::from_le_bytes(wir[4..8].try_into().unwrap());
        let profile = wir[8];
        let count = u32::from_le_bytes(wir[9..13].try_into().unwrap()) as usize;
        let mut offset = 13;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let len = u32::from_le_bytes(wir[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            let s = std::str::from_utf8(&wir[offset..offset + len])
                .expect("valid UTF-8 string table entry")
                .to_owned();
            offset += len;
            out.push(s);
        }
        (version, profile, out)
    }

    #[test]
    fn encode_actor_slice_isolates_actors_stores_ops_and_capabilities() {
        let source = r#"
app "PerActorSliceTest" {
  layout workspace;
  style {
    :root { --gap: 8px; }
  }
  type Tag = text { max_utf8_bytes: 64; };
  fn shared_helper(x: text) -> text = x + "!";
  data Shared {
    topic: text = "initial-topic";
  }
  data AlphaOnly {
    vault_secret: text = "ALPHA_VAULT_SECRET";
  }
  data BetaOnly {
    private_note: text = "BETA_PRIVATE_NOTE";
  }
  capability write_shared writes Shared.topic;
  capability write_alpha_vault writes AlphaOnly.vault_secret;
  capability write_beta_note writes BetaOnly.private_note;
  capability save_alpha mutation(text) -> text invalidates load_beta;
  capability load_beta query(text) -> text;
  capability beta_ping mutation(text) -> text;

  actor alpha {
    reads AlphaOnly;
    uses write_shared;
    uses write_alpha_vault;
    uses save_alpha;
    state alpha_secret: text = "ALPHA_ONLY_STATE_TOKEN";
    action alpha_commit() {
      invoke write_shared(shared_helper(alpha_secret));
      invoke write_alpha_vault("vault-next");
      let _r = await save_alpha("go");
    }
    view { <button on:click={alpha_commit()}>{alpha_secret}</button> }
  }

  actor beta {
    reads Shared;
    reads BetaOnly;
    uses write_beta_note;
    uses load_beta;
    uses beta_ping;
    state beta_secret: text = "BETA_ONLY_STATE_TOKEN";
    resource items: text = load_beta(Shared.topic);
    action beta_commit() {
      invoke write_beta_note("note-next");
      let _p = await beta_ping("ping");
    }
    view { <div on:click={beta_commit()}>{beta_secret}</div> }
  }
}
"#;
        let policy = Policy::from_json(
            r#"{
  "schema_version": 3,
  "scalars": { "Tag": { "kind": "text", "max_utf8_bytes": 64 } },
  "data": {
    "Shared": { "fields": { "topic": "text" } },
    "AlphaOnly": { "fields": { "vault_secret": "text" } },
    "BetaOnly": { "fields": { "private_note": "text" } }
  },
  "capabilities": {
    "write_shared": { "store": "Shared", "field": "topic" },
    "write_alpha_vault": { "store": "AlphaOnly", "field": "vault_secret" },
    "write_beta_note": { "store": "BetaOnly", "field": "private_note" }
  },
  "operations": {
    "save_alpha": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api",
      "invalidates": [{ "queries": ["load_beta"] }]
    },
    "load_beta": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "api"
    },
    "beta_ping": {
      "kind": "mutation",
      "input": "text",
      "output": "text",
      "binding": "api"
    }
  },
  "providers": {
    "api": { "transport": "json", "path": "/api/test" }
  },
  "actors": {
    "alpha": { "reads": ["AlphaOnly"], "uses": ["write_shared", "write_alpha_vault", "save_alpha"] },
    "beta": { "reads": ["Shared", "BetaOnly"], "uses": ["write_beta_note", "load_beta", "beta_ping"] }
  }
}"#,
        )
        .expect("parse policy");
        let program = parser::parse(source).expect("parse program");
        let checked = crate::check::check_profile(
            &program,
            &policy,
            crate::backends::web::profile::Profile::Legacy,
        )
        .expect("check program");

        // Out-of-bounds actor index fails cleanly with Diagnostic.
        let oob = encode_actor_slice(
            &checked,
            Some(&policy),
            super::super::ValueProfile::Bounded,
            2,
        );
        assert!(oob.is_err(), "out-of-range actor_idx must fail cleanly");
        assert_eq!(oob.unwrap_err().code, "WASM_IR_ENCODE");

        let slice_0 = encode_actor_slice(
            &checked,
            Some(&policy),
            super::super::ValueProfile::Bounded,
            0,
        )
        .expect("encode actor 0 slice");
        let slice_1 = encode_actor_slice(
            &checked,
            Some(&policy),
            super::super::ValueProfile::Complete,
            1,
        )
        .expect("encode actor 1 slice");

        let (v0, p0, strings_0) = read_wir_string_table(&slice_0);
        let (v1, p1, strings_1) = read_wir_string_table(&slice_1);
        assert_eq!(v0, WIR_STORE_SCHEMA_VERSION);
        assert_eq!(p0, 0);
        assert_eq!(v1, WIR_STORE_SCHEMA_VERSION);
        assert_eq!(p1, 1);

        // Actor 0 retains its own state, read stores, caps, and ops (unused scalars like `Tag`
        // and peer query names like `load_beta` are stripped from the slice).
        for expected in [
            "alpha",
            "ALPHA_ONLY_STATE_TOKEN",
            "Shared",
            "AlphaOnly",
            "ALPHA_VAULT_SECRET",
            "write_shared",
            "write_alpha_vault",
            "save_alpha",
        ] {
            assert!(
                strings_0.iter().any(|s| s == expected),
                "actor 0 slice missing expected string `{expected}`: {strings_0:?}"
            );
        }
        // Only Actor 0 calls `shared_helper`, so Actor 1's slice strips it cleanly.
        if checked
            .ir
            .functions
            .iter()
            .any(|f| f.name == "shared_helper")
        {
            assert!(strings_0.iter().any(|s| s == "shared_helper"));
            assert!(!strings_1.iter().any(|s| s == "shared_helper"));
        }
        // Actor 0 never leaks peer actor 1's name, state, actions, peer-only stores, peer-only ops,
        // or unused scalars.
        for forbidden in [
            "beta",
            "BETA_ONLY_STATE_TOKEN",
            "BetaOnly",
            "BETA_PRIVATE_NOTE",
            "write_beta_note",
            "load_beta",
            "beta_ping",
            "beta_commit",
            "Tag",
        ] {
            assert!(
                !strings_0.iter().any(|s| s == forbidden),
                "actor 0 slice leaked peer string `{forbidden}`: {strings_0:?}"
            );
        }

        // Actor 1 retains its own state, read/written stores, caps, and ops.
        for expected in [
            "beta",
            "BETA_ONLY_STATE_TOKEN",
            "Shared",
            "BetaOnly",
            "BETA_PRIVATE_NOTE",
            "write_beta_note",
            "load_beta",
            "beta_ping",
        ] {
            assert!(
                strings_1.iter().any(|s| s == expected),
                "actor 1 slice missing expected string `{expected}`: {strings_1:?}"
            );
        }
        // Actor 1 never leaks peer actor 0's name, state, actions, peer-only stores, or peer-only ops.
        for forbidden in [
            "alpha",
            "ALPHA_ONLY_STATE_TOKEN",
            "AlphaOnly",
            "ALPHA_VAULT_SECRET",
            "write_shared",
            "write_alpha_vault",
            "save_alpha",
            "alpha_commit",
        ] {
            assert!(
                !strings_1.iter().any(|s| s == forbidden),
                "actor 1 slice leaked peer string `{forbidden}`: {strings_1:?}"
            );
        }
    }
}

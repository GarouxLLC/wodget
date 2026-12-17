//! UIX-13 source schemas, policy selection and pure constant-call checking.
use crate::{
    Diagnostic,
    ast::{Program, Type, Value},
    ir::{Expr, ExprKind},
    values::{Scalar, formatting as f},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

pub const FUNCTIONS: [&str; 11] = [
    "format_integer",
    "format_decimal",
    "format_currency",
    "format_percent",
    "format_bytes",
    "format_date",
    "format_time",
    "format_instant",
    "format_elapsed",
    "format_relative_day",
    "plural",
];
const TYPES: [&str; 11] = [
    "Grouping",
    "Rounding",
    "ByteUnits",
    "DateStyle",
    "TimeStyle",
    "ElapsedStyle",
    "CurrencyCode",
    "Zone",
    "DecimalFormat",
    "CurrencyFormat",
    "FractionRule",
];
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(default = "locale")]
    pub locale: String,
    #[serde(default)]
    pub zones: Vec<String>,
}
fn locale() -> String {
    "en-US".into()
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            locale: locale(),
            zones: vec![],
        }
    }
}
fn error(message: impl Into<String>) -> Diagnostic {
    crate::check::err("UIX_FORMAT", message)
}
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    pub artifact: Arc<f::pinned::Artifact>,
    data: f::Data,
}
impl Prepared {
    fn new(zones: &[String]) -> f::Result<Arc<Self>> {
        let artifact = Arc::new(f::pinned::generate(zones)?);
        let data = artifact.data()?;
        Ok(Arc::new(Self { artifact, data }))
    }
}
pub(crate) fn prepare(program: &mut Program, policy: Option<&Policy>) -> Result<(), Diagnostic> {
    program.formatting = None;
    if !program.native_profile {
        if policy.is_some() {
            return Err(error("formatting policy requires web-uix-1"));
        }
        return Ok(());
    }
    let default = Policy::default();
    let policy = policy.unwrap_or(&default);
    if policy.locale != "en-US" {
        return Err(error("UIX-13.v1 supports only en-US"));
    }
    static DEFAULT: LazyLock<f::Result<Arc<Prepared>>> =
        LazyLock::new(|| crate::limits::CompilerLimits::default().run(|| Prepared::new(&[])));
    program.formatting = Some(
        if policy.zones.is_empty()
            && crate::limits::CompilerLimits::current() == crate::limits::CompilerLimits::default()
        {
            DEFAULT
                .as_ref()
                .map(Arc::clone)
                .map_err(|e| error(e.to_string()))?
        } else {
            Prepared::new(&policy.zones)
                .map_err(|e| error(format!("invalid formatting zone policy: {e}")))?
        },
    );
    Ok(())
}
pub(crate) fn is_formatting_call(program: &Program, name: &str) -> bool {
    FUNCTIONS.contains(&name)
        || (name == "format_number"
            && !program.functions.iter().any(|f| f.name == "format_number")
            && !program.scalars.contains_key("format_number"))
}
pub(crate) fn type_name(name: &str) -> bool {
    TYPES.contains(&name)
}
pub(crate) fn scalars() -> &'static BTreeMap<String, Scalar> {
    static TYPES: LazyLock<BTreeMap<String, Scalar>> = LazyLock::new(|| {
        let mut types = BTreeMap::new();
        for (name, values) in [
            ("Grouping", vec!["grouped", "plain"]),
            ("Rounding", vec!["half_even", "half_up", "down", "exact"]),
            ("ByteUnits", vec!["binary", "decimal"]),
            ("DateStyle", vec!["short", "medium", "long", "iso"]),
            ("TimeStyle", vec!["short", "seconds", "h24"]),
            ("ElapsedStyle", vec!["long", "short"]),
        ] {
            types.insert(
                name.into(),
                Scalar::Enum {
                    values: values.into_iter().map(str::to_owned).collect(),
                },
            );
        }
        for (name, max_utf8_bytes) in [("CurrencyCode", 3), ("Zone", 128)] {
            types.insert(
                name.into(),
                Scalar::Text {
                    max_utf8_bytes,
                    max_utf16_units: None,
                },
            );
        }
        types
    });
    &TYPES
}
pub(crate) fn records() -> BTreeMap<String, BTreeMap<String, Type>> {
    BTreeMap::from([
        (
            "DecimalFormat".into(),
            BTreeMap::from([
                ("min_fraction".into(), Type::Number),
                ("max_fraction".into(), Type::Number),
                ("rounding".into(), Type::Record("Rounding".into())),
                ("grouping".into(), Type::Record("Grouping".into())),
            ]),
        ),
        (
            "CurrencyFormat".into(),
            BTreeMap::from([
                ("fraction".into(), Type::Record("FractionRule".into())),
                ("rounding".into(), Type::Record("Rounding".into())),
            ]),
        ),
    ])
}
pub(crate) fn variants(program: &Program, name: &str) -> Option<Vec<(String, Option<Type>)>> {
    (program.native_profile && name == "FractionRule").then(|| {
        vec![
            ("currency_default".into(), None),
            ("digits".into(), Some(Type::Number)),
        ]
    })
}
pub(crate) fn normalize(program: &Program, name: &str, raw: &str) -> Option<String> {
    let scalar = scalars().get(name)?;
    let value = scalar.normalize(raw)?;
    let tables = &program.formatting.as_ref()?.artifact;
    match name {
        "CurrencyCode" if !tables.tables.currencies.contains_key(&value) => None,
        "Zone" if !tables.zone_valid(&value) => None,
        _ => Some(value),
    }
}
pub(crate) fn infer(program: &Program, name: &str, args: &[Expr]) -> Result<Type, Diagnostic> {
    if !program.native_profile {
        return Err(error("formatting functions require web-uix-1"));
    }
    let is = |index: usize, ty: &str| {
        args.get(index)
            .is_some_and(|arg| arg.ty == Type::Record(ty.into()))
    };
    let scalar = |index: usize| {
        args.get(index)
            .and_then(|arg| crate::values::scalar(program, &arg.ty))
    };
    let integer = |index| matches!(scalar(index), Some(Scalar::Integer { .. }));
    let decimal = |index| matches!(scalar(index), Some(Scalar::Decimal { .. }));
    let instant = |index| matches!(scalar(index), Some(Scalar::Instant));
    let valid = match name {
        "format_integer" => args.len() == 2 && integer(0) && is(1, "Grouping"),
        "format_decimal" | "format_percent" => {
            args.len() == 2 && decimal(0) && is(1, "DecimalFormat")
        }
        "format_number" => args.len() == 2 && args[0].ty == Type::Number && is(1, "DecimalFormat"),
        "format_currency" => {
            args.len() == 3 && decimal(0) && is(1, "CurrencyCode") && is(2, "CurrencyFormat")
        }
        "format_bytes" => args.len() == 2 && integer(0) && is(1, "ByteUnits"),
        "format_date" => {
            args.len() == 2 && matches!(scalar(0), Some(Scalar::Date)) && is(1, "DateStyle")
        }
        "format_time" => args.len() == 3 && instant(0) && is(1, "Zone") && is(2, "TimeStyle"),
        "format_instant" => {
            args.len() == 4
                && instant(0)
                && is(1, "Zone")
                && is(2, "DateStyle")
                && is(3, "TimeStyle")
        }
        "format_elapsed" => args.len() == 3 && instant(0) && instant(1) && is(2, "ElapsedStyle"),
        "format_relative_day" => args.len() == 3 && instant(0) && instant(1) && is(2, "Zone"),
        "plural" => {
            args.len() == 3 && integer(0) && args[1].ty == Type::Text && args[2].ty == Type::Text
        }
        _ => false,
    };
    if !valid {
        return Err(error(format!(
            "invalid typed arguments for {name}; use exact scalar and closed formatting option types"
        )));
    }
    // Check known option subexpressions even when the displayed value is dynamic.
    for arg in args {
        validate_options(arg).map_err(|e| {
            crate::check::err("UIX_FORMAT_INVALID_INPUT", e.to_string()).at_span(arg.span)
        })?;
    }
    if name == "format_currency" {
        // CurrencyCode includes codes without a minor-unit default. State and
        // parameters can later contain any admitted code, not just their initializer.
        let default_available = match constant(&args[1], 0) {
            Some(Value::Text(currency)) => program.formatting.as_ref().is_some_and(|data| {
                matches!(
                    data.artifact.tables.currencies.get(&currency),
                    Some(Some(_))
                )
            }),
            _ => false,
        };
        if !default_available && option_tag(&args[2], "fraction") != Some("digits") {
            return Err(crate::check::err(
                "UIX_FORMAT_INVALID_INPUT",
                "currency_default requires a statically known currency with minor units; use FractionRule::digits explicitly for dynamic or no-default currencies",
            )
            .at_span(args[2].span));
        }
    }
    Ok(Type::Text)
}

fn option_tag<'a>(expr: &'a Expr, field: &str) -> Option<&'a str> {
    fn property<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
        let ExprKind::Record(fields) = &expr.kind else {
            return None;
        };
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
    if let Some(tag) = property(expr, field).and_then(|value| property(value, "tag"))
        && let ExprKind::Literal(Value::Text(tag)) = &tag.kind
    {
        return Some(tag);
    }
    // Constant folding can replace either the options or fraction with a literal.
    let value = match &expr.kind {
        ExprKind::Literal(Value::Object(fields)) => fields.get(field)?,
        _ => match &property(expr, field)?.kind {
            ExprKind::Literal(value) => value,
            _ => return None,
        },
    };
    match value {
        Value::Object(fields) => match fields.get("tag")? {
            Value::Text(tag) => Some(tag),
            _ => None,
        },
        _ => None,
    }
}
fn digits(value: &serde_json::Value) -> f::Result<u8> {
    let number = value.as_f64().ok_or(f::Error::InvalidInput)?;
    if !(0.0..=crate::limits::formatting_fraction() as f64).contains(&number)
        || number.fract() != 0.0
    {
        return Err(f::Error::InvalidInput);
    }
    Ok(number as u8)
}
fn decoded<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> f::Result<T> {
    serde_json::from_value(value.clone()).map_err(|_| f::Error::InvalidInput)
}
fn decimal_options(value: &serde_json::Value) -> f::Result<f::DecimalFormat> {
    let field = |name| value.get(name).ok_or(f::Error::InvalidInput);
    let result = f::DecimalFormat {
        min_fraction: digits(field("min_fraction")?)?,
        max_fraction: digits(field("max_fraction")?)?,
        rounding: decoded(field("rounding")?)?,
        grouping: decoded(field("grouping")?)?,
    };
    if result.min_fraction > result.max_fraction {
        return Err(f::Error::InvalidInput);
    }
    Ok(result)
}
fn validate_options(expr: &Expr) -> f::Result<()> {
    let Type::Record(name) = &expr.ty else {
        return Ok(());
    };
    if !["DecimalFormat", "CurrencyFormat", "FractionRule"].contains(&name.as_str()) {
        return Ok(());
    }
    if let Some(value) = constant(expr, 0) {
        let value = serde_json::to_value(value).map_err(|_| f::Error::InvalidInput)?;
        if name == "DecimalFormat" {
            decimal_options(&value)?;
        } else {
            let fraction = if name == "CurrencyFormat" {
                &value["fraction"]
            } else {
                &value
            };
            if fraction["tag"] == "digits" {
                digits(&fraction["value"])?;
            }
        }
    }
    if let ExprKind::Record(fields) = &expr.kind {
        let (mut min, mut max) = (None, None);
        for (field, value) in fields {
            if name == "DecimalFormat"
                && ["min_fraction", "max_fraction"].contains(&field.as_str())
                && let Some(value) = constant(value, 0)
            {
                let n = digits(&serde_json::to_value(value).map_err(|_| f::Error::InvalidInput)?)?;
                if field == "min_fraction" {
                    min = Some(n);
                } else {
                    max = Some(n);
                }
            }
            validate_options(value)?;
        }
        if min.zip(max).is_some_and(|(min, max)| min > max) {
            return Err(f::Error::InvalidInput);
        }
    }
    Ok(())
}
fn constant(expr: &Expr, depth: usize) -> Option<Value> {
    if depth > crate::limits::formatting_schema_depth() {
        return None;
    }
    match &expr.kind {
        ExprKind::Literal(value) => Some(value.clone()),
        ExprKind::Record(fields) => Some(Value::Object(
            fields
                .iter()
                .map(|(name, value)| Some((name.clone(), constant(value, depth + 1)?)))
                .collect::<Option<_>>()?,
        )),
        ExprKind::List(values) => Some(Value::List(
            values
                .iter()
                .map(|value| constant(value, depth + 1))
                .collect::<Option<_>>()?,
        )),
        _ => None,
    }
}
pub(crate) fn fold(
    program: &Program,
    name: &str,
    args: &[Expr],
) -> Result<Option<Value>, Diagnostic> {
    if name == "format_number" && args.iter().any(|arg| !arg.dependencies.is_empty()) {
        return Ok(None);
    }
    let Some(args) = args
        .iter()
        .map(|arg| constant(arg, 0))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    let args: Vec<serde_json::Value> = args
        .iter()
        .map(|arg| serde_json::to_value(arg).expect("AST value"))
        .collect();
    evaluate(program, name, &args)
        .map(|value| Some(Value::Text(value)))
        .map_err(|error| {
            crate::check::err(
                match error {
                    f::Error::InvalidInput => "UIX_FORMAT_INVALID_INPUT",
                    f::Error::TooLarge => "UIX_FORMAT_TOO_LARGE",
                },
                error.to_string(),
            )
        })
}
fn evaluate(program: &Program, name: &str, args: &[serde_json::Value]) -> f::Result<String> {
    let text = |i: usize| {
        args.get(i)
            .and_then(serde_json::Value::as_str)
            .ok_or(f::Error::InvalidInput)
    };
    fn option<T: serde::de::DeserializeOwned>(
        args: &[serde_json::Value],
        i: usize,
    ) -> f::Result<T> {
        serde_json::from_value(args.get(i).ok_or(f::Error::InvalidInput)?.clone())
            .map_err(|_| f::Error::InvalidInput)
    }
    let data = &program
        .formatting
        .as_ref()
        .ok_or(f::Error::InvalidInput)?
        .data;
    match name {
        "format_integer" => f::integer(text(0)?, option(args, 1)?),
        "format_decimal" => f::decimal(text(0)?, decimal_options(&args[1])?),
        "format_number" => {
            let n = args
                .first()
                .and_then(serde_json::Value::as_f64)
                .ok_or(f::Error::InvalidInput)?;
            crate::values::convert::format_number(n, decimal_options(&args[1])?)
        }
        "format_percent" => f::percent(text(0)?, decimal_options(&args[1])?),
        "format_bytes" => f::bytes(text(0)?, option(args, 1)?),
        "format_date" => f::date(text(0)?, option(args, 1)?),
        "format_time" => data.time(text(0)?, text(1)?, option(args, 2)?),
        "format_instant" => data.instant(text(0)?, text(1)?, option(args, 2)?, option(args, 3)?),
        "format_elapsed" => data.elapsed(text(0)?, text(1)?, option(args, 2)?),
        "format_relative_day" => data.relative_day(text(0)?, text(1)?, text(2)?),
        "plural" => f::plural(text(0)?, text(1)?, text(2)?),
        "format_currency" => {
            let option = args.get(2).ok_or(f::Error::InvalidInput)?;
            let fraction = option.get("fraction").ok_or(f::Error::InvalidInput)?;
            let fraction = match fraction.get("tag").and_then(serde_json::Value::as_str) {
                Some("currency_default") => f::FractionRule::CurrencyDefault,
                Some("digits") => f::FractionRule::Digits(digits(&fraction["value"])?),
                _ => return Err(f::Error::InvalidInput),
            };
            data.currency(
                text(0)?,
                text(1)?,
                f::CurrencyFormat {
                    fraction,
                    rounding: serde_json::from_value(
                        option
                            .get("rounding")
                            .ok_or(f::Error::InvalidInput)?
                            .clone(),
                    )
                    .map_err(|_| f::Error::InvalidInput)?,
                },
            )
        }
        _ => Err(f::Error::InvalidInput),
    }
}
fn type_uses_formatting(ty: &Type) -> bool {
    match ty {
        Type::Record(name) => type_name(name),
        Type::List(inner)
        | Type::Option(inner)
        | Type::Patch(inner)
        | Type::Outcome(inner)
        | Type::Form(inner)
        | Type::Submission(inner)
        | Type::Issue(inner)
        | Type::Flags(inner)
        | Type::Snapshot(inner)
        | Type::QueryEntry(inner) => type_uses_formatting(inner),
        Type::Application(app) => {
            type_name(&app.name) || app.arguments.iter().any(type_uses_formatting)
        }
        Type::Abstract(_, _)
        | Type::Asset(_)
        | Type::ElementRef(_)
        | Type::Anchor
        | Type::Text
        | Type::Document
        | Type::DocumentValue
        | Type::DocText
        | Type::Number
        | Type::Bool
        | Type::Null
        | Type::Never => false,
    }
}
pub(crate) fn used_calls(program: &mut Program) -> bool {
    struct Uses {
        used: bool,
        user_format_number: bool,
    }
    impl super::source_visit::Visitor for Uses {
        fn span(&mut self, _: &mut crate::ast::Span) {}
        fn expression(&mut self, expr: &mut crate::ast::Expr) {
            use crate::ast::ExprKind as A;
            self.used |= expr.type_arguments.iter().any(type_uses_formatting);
            self.used |= match &expr.kind {
                A::Call(name, _) => {
                    FUNCTIONS.contains(&name.as_str())
                        || (!self.user_format_number && name == "format_number")
                        || type_name(name)
                }
                A::Record(name, _) | A::Variant { union: name, .. } => type_name(name),
                A::AssociatedCall { target, method, .. } => {
                    type_name(target) || matches!(method.as_str(), "from_instant" | "from_date")
                }
                _ => false,
            };
        }
    }
    let mut uses = Uses {
        used: false,
        user_format_number: program.functions.iter().any(|f| f.name == "format_number")
            || program.scalars.contains_key("format_number"),
    };
    super::source_visit::program(program, &mut uses);
    uses.used
}

//! Closed language-owned schemas, independent of IO and application authority.
use crate::ast::{Parameter, Program, Record, Type};
use std::{collections::BTreeMap, sync::LazyLock};

pub fn scalars() -> &'static BTreeMap<String, crate::values::Scalar> {
    static SCALARS: LazyLock<BTreeMap<String, crate::values::Scalar>> = LazyLock::new(|| {
        BTreeMap::from([
            (
                "HostFailureCode".into(),
                crate::values::Scalar::Enum {
                    values: [
                        "unavailable",
                        "session_expired",
                        "auth_required",
                        "forbidden",
                        "not_found",
                        "conflict",
                        "protocol",
                        "budget",
                        "denied",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                },
            ),
            (
                "RetryDisposition".into(),
                crate::values::Scalar::Enum {
                    values: ["never", "safe", "explicit"].map(str::to_owned).to_vec(),
                },
            ),
        ])
    });
    &SCALARS
}
pub fn records() -> BTreeMap<String, BTreeMap<String, Type>> {
    let mut records = super::events::schemas();
    records.insert(
        "HostProblem".into(),
        BTreeMap::from([
            ("code".into(), Type::Record("HostFailureCode".into())),
            ("retry".into(), Type::Record("RetryDisposition".into())),
        ]),
    );
    records.insert(
        "RequestReceipt".into(),
        BTreeMap::from([("id".into(), Type::Text)]),
    );
    records
}
pub(crate) fn scalars_for(program: &Program) -> &'static BTreeMap<String, crate::values::Scalar> {
    static NATIVE: LazyLock<BTreeMap<String, crate::values::Scalar>> = LazyLock::new(|| {
        let mut result = scalars().clone();
        result.extend(super::formatting::scalars().clone());
        result
    });
    if program.native_profile {
        &NATIVE
    } else {
        scalars()
    }
}
pub(crate) fn records_for(program: &Program) -> BTreeMap<String, BTreeMap<String, Type>> {
    let mut result = records();
    if program.native_profile {
        result.extend(super::events::native_schemas());
        result.extend(super::formatting::records());
    }
    result
}
pub(crate) fn user_declares_type(program: &Program, name: &str) -> bool {
    program.records.iter().any(|r| r.name == name)
        || program.unions.iter().any(|u| u.name == name)
        || program.scalars.contains_key(name)
}
pub(crate) fn fallback_rounding() -> &'static crate::values::Scalar {
    static ROUNDING: LazyLock<crate::values::Scalar> =
        LazyLock::new(|| crate::values::Scalar::Enum {
            values: ["half_even", "half_up", "down", "exact"]
                .map(str::to_owned)
                .to_vec(),
        });
    &ROUNDING
}
pub(crate) fn fallback_date_parts() -> BTreeMap<String, Type> {
    BTreeMap::from([
        ("year".into(), Type::Number),
        ("month".into(), Type::Number),
        ("day".into(), Type::Number),
        ("weekday".into(), Type::Number),
    ])
}
/// Non-breaking `web-legacy` fallback for `Rounding` when not declared by the author.
pub(crate) fn fallback_scalar(
    program: &Program,
    name: &str,
) -> Option<&'static crate::values::Scalar> {
    (!program.native_profile && name == "Rounding" && !user_declares_type(program, "Rounding"))
        .then(fallback_rounding)
}
/// Non-breaking fallback for `DateParts` when not declared by the author.
pub(crate) fn fallback_record(program: &Program, name: &str) -> Option<BTreeMap<String, Type>> {
    (name == "DateParts" && !user_declares_type(program, "DateParts")).then(fallback_date_parts)
}
pub(crate) fn record_for(program: &Program, name: &str) -> Option<Record> {
    records_for(program)
        .remove(name)
        .or_else(|| fallback_record(program, name))
        .map(|fields| Record {
            type_parameters: vec![],
            span: Default::default(),
            name: name.into(),
            fields: fields
                .into_iter()
                .map(|(name, ty)| Parameter {
                    span: Default::default(),
                    name,
                    ty,
                })
                .collect(),
        })
}
pub(crate) fn reserved_for(program: &Program, name: &str) -> bool {
    records_for(program).contains_key(name)
        || scalars_for(program).contains_key(name)
        || (program.native_profile && super::formatting::type_name(name))
}
pub fn reserved(name: &str) -> bool {
    records().contains_key(name) || scalars().contains_key(name)
}
pub fn variants(p: &Program, ty: &Type) -> Option<Vec<(String, Option<Type>)>> {
    match ty {
        Type::Snapshot(t) => Some(vec![
            ("Pending".into(), None),
            ("Ready".into(), Some((**t).clone())),
            ("Failed".into(), Some(Type::Record("HostProblem".into()))),
            ("Cancelled".into(), None),
        ]),
        Type::Outcome(t) => Some(vec![
            ("Returned".into(), Some((**t).clone())),
            ("Failed".into(), Some(Type::Record("HostProblem".into()))),
            (
                "Unknown".into(),
                Some(Type::Record("RequestReceipt".into())),
            ),
            ("Cancelled".into(), None),
        ]),
        Type::Record(n) if super::formatting::variants(p, n).is_some() => {
            super::formatting::variants(p, n)
        }
        Type::Record(n) => p
            .unions
            .iter()
            .find(|u| &u.name == n)
            .map(|u| u.variants.clone()),
        _ => None,
    }
}

/// Pattern cases do not change the null-or-value representation of option<T>.
/// Keep this separate from tagged-union schema/constructor admission.
pub(crate) fn match_variants(p: &Program, ty: &Type) -> Option<Vec<(String, Option<Type>)>> {
    if let Type::Option(inner) = ty {
        Some(vec![
            ("Some".into(), Some((**inner).clone())),
            ("None".into(), None),
        ])
    } else {
        variants(p, ty)
    }
}

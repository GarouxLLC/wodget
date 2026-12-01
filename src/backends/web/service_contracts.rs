//! Pure, shared UIX service envelope admission. No browser effects or transport.
use crate::{ast::*, values::Scalar};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const ERROR_CODES: &[&str] = &[
    "denied",
    "unsupported",
    "invalid_input",
    "stale_owner",
    "stale_handle",
    "limit_exceeded",
    "busy",
    "io_failure",
    "activation_required",
    "unknown_completion",
];
pub(super) const RETRIES: &[&str] = &["never", "explicit", "reconcile"];

pub(super) fn fields(p: &Program, ty: &Type) -> Option<BTreeMap<String, Type>> {
    let Type::Record(name) = ty else { return None };
    let record = p.records.iter().find(|r| &r.name == name)?;
    let fields: BTreeMap<_, _> = record
        .fields
        .iter()
        .map(|f| (f.name.clone(), f.ty.clone()))
        .collect();
    (fields.len() == record.fields.len()).then_some(fields)
}

pub(super) fn enumeration(p: &Program, ty: &Type, expected: &[&str]) -> bool {
    let Type::Record(name) = ty else { return false };
    matches!(p.scalars.get(name), Some(Scalar::Enum { values })
        if values.len() == expected.len()
        && values.iter().map(String::as_str).collect::<BTreeSet<_>>() == expected.iter().copied().collect())
}

/// Accept nominal names chosen by a library, but require the exact monomorphic
/// Ok/ Error envelope, closed error enums and the ABI's bounded message domain.
pub(super) fn result(p: &Program, ty: &Type, success: impl Fn(&Type) -> bool) -> bool {
    let Type::Record(name) = ty else { return false };
    let Some(union) = p.unions.iter().find(|u| &u.name == name) else {
        return false;
    };
    if union.variants.len() != 2 {
        return false;
    }
    let variants: BTreeMap<_, _> = union
        .variants
        .iter()
        .map(|(n, t)| (n.as_str(), t))
        .collect();
    let (Some(Some(ok)), Some(Some(error))) = (variants.get("Ok"), variants.get("Error")) else {
        return false;
    };
    let Some(error) = fields(p, error) else {
        return false;
    };
    let (Some(code), Some(retry), Some(Type::Record(message))) =
        (error.get("code"), error.get("retry"), error.get("message"))
    else {
        return false;
    };
    error.len() == 3
        && success(ok)
        && (enumeration(p, code, ERROR_CODES)
            || enumeration(p, code, &[ERROR_CODES, &["auth_required"]].concat()))
        && enumeration(p, retry, RETRIES)
        && matches!(p.scalars.get(message), Some(Scalar::Text { max_utf8_bytes: 512, max_utf16_units })
            if max_utf16_units.is_none_or(|limit| limit >= 512))
}

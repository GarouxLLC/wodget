//! Shared, deterministic match coverage and payload admission (C1).
use crate::{
    Diagnostic,
    ast::{Span, Type},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(crate) enum Form {
    Expression,
    Statement,
}

pub(crate) struct Plan {
    pub payloads: Vec<Option<Type>>,
    pub warning: Option<Diagnostic>,
}

fn error(code: &str, message: &str, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span.line, span.column).at_span(span)
}

/// Return one binding type per source arm, never one arm per covered variant.
/// Legacy named-arm diagnostics remain unchanged on each syntax path.
pub(crate) fn check<'a>(
    variants: &[(String, Option<Type>)],
    arms: impl Iterator<Item = (&'a str, bool, Span)>,
    span: Span,
    form: Form,
) -> Result<Plan, Diagnostic> {
    let arms: Vec<_> = arms.collect();
    let defaults: Vec<_> = arms
        .iter()
        .enumerate()
        .filter(|(_, a)| a.0 == "_")
        .collect();
    if defaults.len() > 1 {
        return Err(error(
            "MATCH",
            "at most one default match arm is allowed",
            defaults[1].1.2,
        ));
    }
    if let Some((index, arm)) = defaults.first() {
        if *index + 1 != arms.len() {
            return Err(error("MATCH", "default match arm must be last", arm.2));
        }
        if arms.len() == 1 {
            return Err(error(
                "MATCH",
                "match requires at least one named arm",
                arm.2,
            ));
        }
    }
    let variants: BTreeMap<_, _> = variants
        .iter()
        .map(|(name, ty)| (name.as_str(), ty))
        .collect();
    let mut seen = BTreeSet::new();
    let mut payloads = Vec::with_capacity(arms.len());
    let mut warning = None;
    for (name, binds, at) in &arms {
        if *name == "_" {
            let mut remaining = variants.iter().filter(|(name, _)| !seen.contains(**name));
            let first = remaining.next();
            if first.is_none() {
                warning = Some(Diagnostic::warning(
                    "MATCH_UNREACHABLE",
                    "default match arm is unreachable",
                    *at,
                ));
            }
            let payload = if *binds {
                let Some((_, Some(ty))) = first else {
                    return Err(error(
                        "MATCH",
                        "default binding requires covered variants with one identical payload type (and at least one covered variant)",
                        *at,
                    ));
                };
                if remaining.any(|(_, other)| other.as_ref() != Some(ty)) {
                    return Err(error(
                        "MATCH",
                        "default binding requires covered variants with one identical payload type",
                        *at,
                    ));
                }
                Some(ty.clone())
            } else {
                None
            };
            payloads.push(payload);
            continue;
        }
        let duplicate = !seen.insert(*name);
        if duplicate && matches!(form, Form::Expression) {
            return Err(error("MATCH", "duplicate match arm", *at));
        }
        let payload = variants.get(name).ok_or_else(|| match form {
            Form::Expression => error("MATCH", "unknown match arm", *at),
            Form::Statement => error("TYPE", "unknown match variant", *at),
        })?;
        if duplicate || payload.is_some() != *binds {
            return Err(match form {
                Form::Expression => error("MATCH", "match payload binding must match variant", *at),
                Form::Statement => {
                    error("TYPE", "duplicate variant or incorrect match binding", *at)
                }
            });
        }
        payloads.push((*payload).clone());
    }
    if defaults.is_empty() && (seen.len() != variants.len() || arms.is_empty()) {
        return Err(match form {
            Form::Expression => error("MATCH", "match must cover every variant exactly once", span),
            Form::Statement => error("TYPE", "match must cover every variant", span),
        });
    }
    Ok(Plan { payloads, warning })
}

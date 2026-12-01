//! Provider-independent, independently approved mutation-to-query effects.
use crate::{
    Diagnostic,
    ast::{OperationKind, Program, Type},
    language::{authority::Authority, check::err},
};
use std::collections::BTreeSet;

pub(crate) fn validate(program: &Program, _policy: &Authority<'_>) -> Result<(), Diagnostic> {
    for op in &program.operations {
        if !op.invalidates.is_empty() && op.kind != OperationKind::Mutation {
            return Err(err(
                "INVALIDATION",
                "only mutations declare query invalidation",
            ));
        }
        if op.invalidates.len() > crate::limits::invalidation_rules() {
            return Err(err("INVALIDATION", "too many invalidation rules"));
        }
        let mut edges = BTreeSet::new();
        for rule in &op.invalidates {
            if rule.queries.is_empty() || rule.queries.len() > crate::limits::invalidation_rules() {
                return Err(err(
                    "INVALIDATION",
                    "invalidation requires 1..32 query targets",
                ));
            }
            if let Some(tag) = &rule.when {
                let Type::Record(name) = &op.output else {
                    return Err(err(
                        "INVALIDATION",
                        "conditional invalidation requires a tagged union result",
                    ));
                };
                if !program
                    .unions
                    .iter()
                    .any(|u| &u.name == name && u.variants.iter().any(|v| &v.0 == tag))
                {
                    return Err(err("INVALIDATION", "unknown invalidation result variant"));
                }
            }
            for query in &rule.queries {
                if !edges.insert((query, &rule.when)) {
                    return Err(err("INVALIDATION", "duplicate query invalidation rule"));
                }
                if !program
                    .operations
                    .iter()
                    .any(|q| &q.name == query && q.kind == OperationKind::Query)
                {
                    return Err(err(
                        "INVALIDATION",
                        "invalidation targets declared query capabilities only",
                    ));
                }
            }
        }
    }
    Ok(())
}

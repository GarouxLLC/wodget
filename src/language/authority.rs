//! Language authority has no URLs, framing or transport configuration.
use super::check::{ActorPolicy, CapPolicy, DataPolicy, Policy};
use crate::ast::{OperationKind, Type};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::BTreeMap;
#[derive(Serialize)]
pub struct Operation {
    pub invalidates: Vec<crate::ast::Invalidation>,
    pub kind: OperationKind,
    pub input: Type,
    pub output: Type,
}
#[derive(Serialize)]
pub struct Authority<'a> {
    pub scalars: Cow<'a, BTreeMap<String, crate::values::Scalar>>,
    pub schema_version: u32,
    pub data: Cow<'a, BTreeMap<String, DataPolicy>>,
    pub records: Cow<'a, BTreeMap<String, BTreeMap<String, Type>>>,
    pub unions: Cow<'a, BTreeMap<String, BTreeMap<String, Option<Type>>>>,
    pub actors: &'a BTreeMap<String, ActorPolicy>,
    pub capabilities: &'a BTreeMap<String, CapPolicy>,
    pub operations: BTreeMap<String, Operation>,
}
impl<'a> From<&'a Policy> for Authority<'a> {
    fn from(p: &'a Policy) -> Self {
        Self {
            scalars: Cow::Borrowed(&p.scalars),
            schema_version: p.schema_version,
            data: Cow::Borrowed(&p.data),
            records: Cow::Borrowed(&p.records),
            unions: Cow::Borrowed(&p.unions),
            actors: &p.actors,
            capabilities: &p.capabilities,
            operations: p
                .operations
                .iter()
                .map(|(name, op)| {
                    (
                        name.clone(),
                        Operation {
                            invalidates: op.invalidates.clone(),
                            kind: op.kind,
                            input: op.input.clone(),
                            output: op.output.clone(),
                        },
                    )
                })
                .collect(),
        }
    }
}

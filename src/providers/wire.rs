//! Closed local wire plans: v1 GET; v2 presence-preserving PATCH and explicit
//! domain/status receipts.
use crate::{
    Diagnostic,
    ast::{Operation, OperationKind, Program, Type},
    providers::Binding,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema_version: u32,
    pub operation_id: String,
    pub method: String,
    pub parameters: Vec<Parameter>,
    pub request_bytes: usize,
    pub response_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<Response>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    pub nonempty: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub status: u16,
    pub variant: String,
    pub body: ResponseBody,
    pub effect: Effect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Vec<String>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseBody {
    Json,
    Empty,
    Discard,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Applied,
    NotApplied,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub field: String,
    pub location: Location,
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Location {
    Path,
    Query,
}
pub(crate) fn admit(p: &Program, op: &Operation, b: &Binding) -> Result<(), Diagnostic> {
    let fail = || Diagnostic::new("WIRE_BINDING", "invalid closed fixture wire plan", 1, 1);
    let plan: Plan =
        serde_json::from_value(b.configuration.clone().ok_or_else(fail)?).map_err(|_| fail())?;
    let read = plan.schema_version == 1
        && plan.method == "GET"
        && op.kind == OperationKind::Query
        && plan.body.is_none()
        && plan.responses.is_empty();
    let patch = plan.schema_version == 2
        && plan.method == "PATCH"
        && plan.body.is_some()
        && op.kind == OperationKind::Mutation
        && !plan.responses.is_empty();
    if !(read || patch)
        || plan.operation_id.is_empty()
        || plan.operation_id.len() > crate::limits::wire_operation_bytes()
        || !plan
            .operation_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || plan.request_bytes == 0
        || plan.request_bytes
            > if read {
                8192
            } else {
                crate::values::documents::frame_limit(p, &op.input).map_err(|_| fail())?
            }
        || plan.response_bytes == 0
        || plan.response_bytes
            > crate::values::documents::frame_limit(p, &op.output).map_err(|_| fail())?
        || b.adapter.is_some()
    {
        return Err(fail());
    }
    let Type::Record(n) = &op.input else {
        return Err(fail());
    };
    let record = p.records.iter().find(|r| &r.name == n).ok_or_else(fail)?;
    let root_body = plan.body.as_ref().is_some_and(|b| b.root);
    if (!root_body
        && record.fields.len() != plan.parameters.len() + usize::from(plan.body.is_some()))
        || root_body
        || plan.parameters.len() > crate::limits::wire_parameters()
        || plan.responses.len() > crate::limits::wire_parameters()
        || !b.path.starts_with("/api/")
    {
        return Err(fail());
    }
    let mut fields = BTreeSet::new();
    let mut locations = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for parameter in &plan.parameters {
        if parameter.name.is_empty()
            || !parameter
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !fields.insert(&parameter.field)
            || !locations.insert((parameter.location.clone(), &parameter.name))
        {
            return Err(fail());
        }
        let f = record
            .fields
            .iter()
            .find(|f| f.name == parameter.field)
            .ok_or_else(fail)?;
        let t = if let Type::Option(t) = &f.ty {
            if parameter.location == Location::Path {
                return Err(fail());
            }
            t.as_ref()
        } else {
            &f.ty
        };
        let scalar = |t: &Type| {
            matches!(t, Type::Text | Type::Number | Type::Bool)
                || crate::values::scalar(p, t).is_some()
        };
        if !scalar(t) {
            return Err(fail());
        }
        if parameter.location == Location::Path {
            paths.insert(parameter.name.as_str());
        }
    }
    if let Some(body) = &plan.body {
        if body.root {
            if body.field.is_some()
                || height(p, &op.input, &mut BTreeMap::new(), &mut 20_000).is_none()
            {
                return Err(fail());
            }
        } else {
            let field = body.field.as_ref().ok_or_else(fail)?;
            if !fields.insert(field) {
                return Err(fail());
            }
            let ty = &record
                .fields
                .iter()
                .find(|f| &f.name == field)
                .ok_or_else(fail)?
                .ty;
            let Type::Patch(inner) = ty else {
                return Err(fail());
            };
            let Type::Record(name) = inner.as_ref() else {
                return Err(fail());
            };
            if !p.records.iter().any(|r| &r.name == name) {
                return Err(fail());
            }
            if height(p, inner, &mut BTreeMap::new(), &mut 20_000).is_none() {
                return Err(fail());
            }
        }
    }
    let mut placeholders = BTreeSet::new();
    for segment in b.path[1..].split('/') {
        if let Some(name) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if name.is_empty() || !placeholders.insert(name) {
                return Err(fail());
            }
        } else if segment.is_empty()
            || !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(fail());
        }
    }
    if placeholders != paths {
        return Err(fail());
    }
    // Special content leaves use their own schema-directed bounded codec.
    fn height(
        p: &Program,
        t: &Type,
        cache: &mut BTreeMap<String, Option<usize>>,
        work: &mut usize,
    ) -> Option<usize> {
        *work = work.checked_sub(1)?;
        match t {
            Type::Text | Type::Number | Type::Bool | Type::Document | Type::DocText => Some(0),
            Type::Option(t) | Type::List(t) => height(p, t, cache, work)?
                .checked_add(1)
                .filter(|h| *h <= crate::limits::wire_schema_depth()),
            Type::Record(n) => {
                if p.scalars.contains_key(n) {
                    return Some(0);
                }
                if let Some(result) = cache.get(n) {
                    return *result;
                }
                // A pending entry rejects cycles; successful entries retain height,
                // so using the same record beneath another wrapper remains bounded.
                cache.insert(n.clone(), None);
                let record = p.records.iter().find(|r| &r.name == n)?;
                let mut max = 0;
                for field in &record.fields {
                    max = max.max(height(p, &field.ty, cache, work)? + 1);
                }
                let result = (max <= crate::limits::wire_schema_depth()).then_some(max);
                cache.insert(n.clone(), result);
                result
            }
            _ => None,
        }
    }
    if patch {
        let Type::Record(name) = &op.output else {
            return Err(fail());
        };
        let union = p.unions.iter().find(|u| &u.name == name).ok_or_else(fail)?;
        let mut statuses = BTreeSet::new();
        let mut variants = BTreeSet::new();
        let mut applied = false;
        let mut cache = BTreeMap::new();
        let mut work = 20_000;
        for response in &plan.responses {
            if !statuses.insert(response.status) {
                return Err(fail());
            }
            let (_, payload) = union
                .variants
                .iter()
                .find(|(v, _)| v == &response.variant)
                .ok_or_else(fail)?;
            variants.insert(&response.variant);
            match (&response.body, payload) {
                (ResponseBody::Json, Some(t)) if height(p, t, &mut cache, &mut work).is_some() => {}
                (ResponseBody::Empty, None) => (),
                _ => return Err(fail()),
            }
            if response.project.is_some() {
                return Err(fail());
            }
            match response.effect {
                Effect::Applied if (200..300).contains(&response.status) => {
                    applied = true;
                }
                Effect::NotApplied
                    if [400, 401, 403, 404, 409, 412, 413, 415, 422, 429]
                        .contains(&response.status) => {}
                _ => return Err(fail()),
            }
        }
        if !applied || variants.len() != union.variants.len() {
            return Err(fail());
        }
    } else if height(p, &op.output, &mut BTreeMap::new(), &mut 20_000).is_none() {
        return Err(fail());
    }
    Ok(())
}

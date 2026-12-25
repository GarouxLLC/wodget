//! Pure browser-route admission and URL decoding; effects live in navigation runtime.
use crate::{
    Diagnostic,
    ast::{Operation, OperationKind, Program, Type},
    check::Checked,
    providers::Binding,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    routes: BTreeMap<String, RouteSpec>,
    #[serde(default)]
    fallback: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteSpec {
    path: String,
    #[serde(default)]
    query: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Scalar {
    Text,
    Number,
    Bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Segment {
    literal: Option<String>,
    field: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct QueryField {
    field: String,
    kind: Scalar,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Route {
    tag: String,
    payload: bool,
    segments: Vec<Segment>,
    query: BTreeMap<String, QueryField>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "is_false")]
    asset_paths: bool,
    route_type: String,
    routes: Vec<Route>,
    #[serde(default)]
    fallback: Option<String>,
}
fn is_false(value: &bool) -> bool {
    !value
}
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("ROUTE_SCHEMA", message, 1, 1)
}
pub(crate) fn admit_link(
    p: &Program,
    op: &Operation,
    binding: &Binding,
    kind: &str,
) -> Result<(), Diagnostic> {
    super::host_adapters::removed_configuration(op, binding)?;
    if binding.transport == crate::providers::Transport::Host
        && kind == "external"
        && binding.adapter.as_deref() == Some("external_open")
    {
        return super::services::admit(p, op, binding).map(|_| ());
    }
    if binding.transport != crate::providers::Transport::Host
        || kind != "route"
        || !matches!(
            binding.adapter.as_deref(),
            Some("history_push" | "history_replace")
        )
    {
        return Err(error("route links require an admitted history mutation"));
    }
    admit(p, op, binding).map(|_| ())
}
pub(crate) fn admit_links(p: &Program, policy: &crate::check::Policy) -> Result<(), Diagnostic> {
    fn visit(
        nodes: &[crate::ast::Node],
        p: &Program,
        policy: &crate::check::Policy,
    ) -> Result<(), Diagnostic> {
        use crate::ast::{Attribute, Node};
        for n in nodes {
            match n {
                Node::If { yes, no, .. } => {
                    visit(yes, p, policy)?;
                    visit(no, p, policy)?;
                }
                Node::Each { children, .. } | Node::Outlet { children, .. } => {
                    visit(children, p, policy)?
                }
                Node::Element {
                    attributes,
                    children,
                    ..
                } => {
                    for a in attributes {
                        if let Attribute::Dynamic { name, .. } = a
                            && let Some((kind, name)) = name.split_once(':')
                            && ["route", "external"].contains(&kind)
                        {
                            let op = p
                                .operations
                                .iter()
                                .find(|o| o.name == name)
                                .ok_or_else(|| error("unknown link operation"))?;
                            let authority = policy
                                .operations
                                .get(name)
                                .ok_or_else(|| error("unknown link grant"))?;
                            let binding = policy
                                .providers
                                .get(&authority.binding)
                                .ok_or_else(|| error("unknown link provider"))?;
                            admit_link(p, op, binding, kind)?;
                        }
                    }
                    visit(children, p, policy)?;
                }
                Node::Text { .. } => (),
            }
        }
        Ok(())
    }
    for a in &p.actors {
        for view in a.all_views() {
            visit(view, p, policy)?;
        }
    }
    Ok(())
}
fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn reserved(s: &str) -> bool {
    [
        "demo-api",
        "index.html",
        "app.js",
        "app.css",
        "ses.js",
        "browser-test.js",
        "ast.json",
        "ir.json",
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
        super::FLOW_EVIDENCE_FILE,
        "routes.json",
    ]
    .contains(&s)
}
fn asset_reserved(s: &str) -> bool {
    [
        "assets",
        "licenses",
        "assets.json",
        "application.json",
        "features.json",
        "bundle.json",
    ]
    .contains(&s)
}
fn fields(program: &Program, ty: &Type) -> Option<BTreeMap<String, Type>> {
    let Type::Record(name) = ty else {
        return None;
    };
    program.records.iter().find(|r| &r.name == name).map(|r| {
        r.fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.clone()))
            .collect()
    })
}
pub(crate) fn admit(
    program: &Program,
    op: &Operation,
    binding: &Binding,
) -> Result<Binding, Diagnostic> {
    let watch = binding.adapter.as_deref() == Some("history_watch");
    if (watch
        && (op.kind != OperationKind::Stream
            || fields(program, &op.input).is_none_or(|f| !f.is_empty())))
        || (!watch && op.kind != OperationKind::Mutation)
    {
        return Err(error(
            "history_watch requires stream(empty record); history writes require mutation",
        ));
    }
    let output = fields(program, &op.output)
        .ok_or_else(|| error("history result must be a record with route: option<Route>"))?;
    let Some(Type::Option(route_type)) = output.get("route") else {
        return Err(error("history result requires route: option<Route>"));
    };
    if output.len() != 1 || (!watch && op.input != **route_type) {
        return Err(error("history write input must be the result's route type"));
    }
    let Type::Record(route_name) = route_type.as_ref() else {
        return Err(error("route type must be a tagged union"));
    };
    let union = program
        .unions
        .iter()
        .find(|u| &u.name == route_name)
        .ok_or_else(|| error("route type must be a tagged union"))?;
    let settings: Settings = serde_json::from_value(
        binding
            .configuration
            .clone()
            .ok_or_else(|| error("history requires route configuration"))?,
    )
    .map_err(|_| error("invalid route configuration"))?;
    if settings.fallback.as_ref().is_some_and(|tag| {
        !union
            .variants
            .iter()
            .any(|(name, payload)| name == tag && payload.is_none())
    }) {
        return Err(error(
            "route fallback must name a payload-free route variant",
        ));
    }
    if settings.routes.is_empty()
        || settings.routes.len() > crate::limits::route_count()
        || settings.routes.len() != union.variants.len()
    {
        return Err(error("expected 1..64 routes covering the entire union"));
    }
    let mut routes = vec![];
    for (tag, ty) in &union.variants {
        let spec = settings
            .routes
            .get(tag)
            .ok_or_else(|| error("every route variant needs a pattern"))?;
        if !spec.path.starts_with('/')
            || spec.path.starts_with("//")
            || spec.path.len() > crate::limits::route_path_bytes()
            || spec.query.len() > crate::limits::route_query_fields()
        {
            return Err(error("invalid route pattern or query bound"));
        }
        let record = match ty {
            None => BTreeMap::new(),
            Some(t) => fields(program, t).ok_or_else(|| error("route payload must be a record"))?,
        };
        let parts = if spec.path == "/" {
            vec![]
        } else {
            spec.path[1..].split('/').collect::<Vec<_>>()
        };
        if parts.len() > crate::limits::route_segments() {
            return Err(error("route exceeds 16 path segments"));
        }
        let mut used = BTreeSet::new();
        let mut segments = vec![];
        for (i, part) in parts.iter().enumerate() {
            if let Some(field) = part.strip_prefix(':') {
                if record.get(field) != Some(&Type::Text) || !used.insert(field.to_string()) {
                    return Err(error(
                        "path parameters must bind distinct required text fields",
                    ));
                }
                segments.push(Segment {
                    literal: None,
                    field: Some(field.into()),
                });
            } else {
                if !token(part)
                    || (i == 0
                        && (reserved(part) || (!program.assets.is_empty() && asset_reserved(part))))
                {
                    return Err(error("invalid/reserved literal route segment"));
                }
                segments.push(Segment {
                    literal: Some((*part).into()),
                    field: None,
                });
            }
        }
        let mut query = BTreeMap::new();
        for (key, field) in &spec.query {
            if !token(key)
                || ["__proto__", "constructor", "prototype"].contains(&key.as_str())
                || !used.insert(field.clone())
            {
                return Err(error(
                    "query keys must be simple and fields bound exactly once",
                ));
            }
            let kind = match record.get(field) {
                Some(Type::Option(t)) => match t.as_ref() {
                    Type::Text => Scalar::Text,
                    Type::Number => Scalar::Number,
                    Type::Bool => Scalar::Bool,
                    _ => return Err(error("query fields require optional scalars")),
                },
                _ => return Err(error("query fields require optional scalars")),
            };
            query.insert(
                key.clone(),
                QueryField {
                    field: field.clone(),
                    kind,
                },
            );
        }
        if used.len() != record.len() {
            return Err(error(
                "every route payload field must have exactly one path/query binding",
            ));
        }
        routes.push(Route {
            tag: tag.clone(),
            payload: ty.is_some(),
            segments,
            query,
        });
    }
    // Static segments take precedence. Equal-specificity overlap is ambiguous,
    // independent of declaration order or query values.
    for (i, a) in routes.iter().enumerate() {
        for b in &routes[..i] {
            let rank = |r: &Route| r.segments.iter().filter(|s| s.literal.is_some()).count();
            if a.segments.len() == b.segments.len()
                && rank(a) == rank(b)
                && a.segments.iter().zip(&b.segments).all(|(a, b)| {
                    a.literal.is_none() || b.literal.is_none() || a.literal == b.literal
                })
            {
                return Err(error("ambiguous route patterns"));
            }
        }
    }
    routes.sort_by_key(|r| {
        std::cmp::Reverse(r.segments.iter().filter(|s| s.literal.is_some()).count())
    });
    let mut out = binding.clone();
    out.configuration = Some(
        serde_json::to_value(Plan {
            asset_paths: !program.assets.is_empty(),
            fallback: settings.fallback,
            route_type: route_name.clone(),
            routes,
        })
        .expect("route plan serialization"),
    );
    Ok(out)
}
fn decode(text: &str, plus: bool) -> Option<String> {
    let mut out = vec![];
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let h = (*bytes.get(i + 1)? as char).to_digit(16)?;
                let l = (*bytes.get(i + 2)? as char).to_digit(16)?;
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    let value = String::from_utf8(out).ok()?;
    (value.len() <= crate::limits::route_component_bytes() && !value.chars().any(char::is_control))
        .then_some(value)
}
fn path_parts(path: &str) -> Option<Vec<String>> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > crate::limits::route_url_bytes()
        || path.contains(['?', '#', '\\'])
    {
        return None;
    }
    let parts = if path == "/" {
        vec![]
    } else {
        path[1..]
            .split('/')
            .map(|p| decode(p, false))
            .collect::<Option<Vec<_>>>()?
    };
    if parts.len() > crate::limits::route_segments()
        || parts.iter().any(|p| p.is_empty() || p == "." || p == "..")
        || parts.first().is_some_and(|s| reserved(s))
    {
        return None;
    }
    Some(parts)
}
impl Plan {
    pub(crate) fn validate_module_entry(&self) -> Result<(), Diagnostic> {
        if self.routes.iter().any(|route| {
            route
                .segments
                .first()
                .is_some_and(|segment| segment.literal.as_deref() == Some("app.mjs"))
        }) {
            return Err(error("app.mjs is reserved by the mounted module target"));
        }
        Ok(())
    }
    /// The dev server uses only admitted path shapes for HTML fallback, never paths
    /// as filesystem names. The browser additionally decodes the closed query.
    pub fn matches_path(&self, path: &str) -> bool {
        let Some(parts) = path_parts(path) else {
            return false;
        };
        if self.asset_paths && parts.first().is_some_and(|part| asset_reserved(part)) {
            return false;
        }
        self.find(&parts).is_some() || (self.fallback.is_some() && parts.iter().all(|p| token(p)))
    }
    fn find(&self, parts: &[String]) -> Option<&Route> {
        self.routes.iter().find(|r| {
            r.segments.len() == parts.len()
                && r.segments
                    .iter()
                    .zip(parts)
                    .all(|(s, p)| s.literal.as_ref().is_none_or(|v| v == p))
        })
    }
    pub fn parse(&self, url: &str) -> Option<Value> {
        if url.len() > crate::limits::route_url_bytes() || url.contains('#') {
            return None;
        }
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        let parts = path_parts(path)?;
        if self.asset_paths && parts.first().is_some_and(|part| asset_reserved(part)) {
            return None;
        }
        let route = self.find(&parts)?;
        let mut payload = serde_json::Map::new();
        for (segment, part) in route.segments.iter().zip(parts) {
            if let Some(field) = &segment.field {
                payload.insert(field.clone(), Value::String(part));
            }
        }
        for field in route.query.values() {
            payload.insert(field.field.clone(), Value::Null);
        }
        let mut seen = BTreeSet::new();
        if !query.is_empty() {
            for item in query.split('&') {
                let (key, value) = item.split_once('=').unwrap_or((item, ""));
                let key = decode(key, true)?;
                let value = decode(value, true)?;
                if !seen.insert(key.clone()) {
                    return None;
                }
                let field = route.query.get(&key)?;
                let value = match field.kind {
                    Scalar::Text => Value::String(value),
                    Scalar::Number => {
                        let number: Value = serde_json::from_str(&value).ok()?;
                        if !number.as_f64().is_some_and(f64::is_finite) {
                            return None;
                        }
                        number
                    }
                    Scalar::Bool => match value.as_str() {
                        "true" => Value::Bool(true),
                        "false" => Value::Bool(false),
                        _ => return None,
                    },
                };
                payload.insert(field.field.clone(), value);
            }
        }
        Some(
            json!({"tag":route.tag,"value":if route.payload {Value::Object(payload)} else {Value::Null}}),
        )
    }
}
pub(crate) fn plans(checked: &Checked<'_>) -> Vec<Plan> {
    let mut plans = vec![];
    for binding in checked.deployment.operations.values() {
        if binding
            .adapter
            .as_deref()
            .is_some_and(|s| s.starts_with("history_"))
        {
            let plan: Plan =
                serde_json::from_value(binding.configuration.clone().expect("checked route plan"))
                    .expect("checked route plan");
            if !plans.contains(&plan) {
                plans.push(plan);
            }
        }
    }
    plans
}

//! Strict structural parser for contract v1. The first fault in a fixed
//! traversal order is reported: the wire-level checks (byte budget,
//! well-formed JSON, duplicate keys, structural budgets), the root being an
//! object, `schema_version`, the root members, nodes in array order, then
//! edges in array order. The input is a `&str`: decoding bytes as UTF-8 is
//! the caller's step, and a caller must reject invalid UTF-8, not replace it.
use super::contract::{
    ALLOW_ONLY, AllowList, Contract, ContractError, Edge, Endpoint, FORBID, Node, NodeKind,
    Restriction, RestrictionAllow, RestrictionFrom, ResultPort, SCHEMA_VERSION, SCHEMA_VERSION_V2,
    Segment, valid_id, valid_input_id, valid_name,
};
use super::vocabulary::{
    Code, HostEffect, InvalidReason as R, label_character_admitted, names_effect_port,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Parsed<T> = Result<T, ContractError>;

const EFFECT_PORT_MESSAGE: &str = "provider effect ports are not selectable in contract v1; select the operation's request fields or a lifecycle port";

fn invalid(reason: R, pointer: &str, message: &'static str) -> ContractError {
    ContractError {
        code: Code::Invalid,
        reason: Some(reason),
        pointer: pointer.into(),
        message,
    }
}
fn coded(code: Code, pointer: &str, message: &'static str) -> ContractError {
    ContractError {
        code,
        reason: None,
        pointer: pointer.into(),
        message,
    }
}
/// Explicit `null` is its own reason so it can never be read as "omitted".
fn wrong(value: &Value, pointer: &str, message: &'static str) -> ContractError {
    let reason = if value.is_null() { R::Null } else { R::Shape };
    invalid(reason, pointer, message)
}
/// RFC 6901 member escaping.
fn member(pointer: &str, key: &str) -> String {
    format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1"))
}
fn object<'a>(
    value: &'a Value,
    pointer: &str,
    required: &[&str],
    optional: &[&str],
) -> Parsed<&'a Map<String, Value>> {
    let Value::Object(fields) = value else {
        return Err(wrong(value, pointer, "expected an object"));
    };
    // The bytewise least unknown key, so the report does not depend on the
    // order in which the JSON map happens to hold its keys.
    if let Some(key) = fields
        .keys()
        .filter(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
        .min()
    {
        // The key is submitted text. It is echoed only when it is short and
        // printable; otherwise the pointer stops at the containing object.
        let printable = key.len() <= crate::limits::flow_contract_id_bytes()
            && key.bytes().all(|b| b.is_ascii_graphic());
        let at = if printable {
            member(pointer, key)
        } else {
            pointer.to_owned()
        };
        return Err(invalid(R::UnknownField, &at, "unknown member"));
    }
    if let Some(key) = required.iter().find(|key| !fields.contains_key(**key)) {
        return Err(invalid(
            R::MissingField,
            &member(pointer, key),
            "required member is missing",
        ));
    }
    Ok(fields)
}
fn text<'a>(fields: &'a Map<String, Value>, pointer: &str, key: &str) -> Parsed<&'a str> {
    let value = &fields[key];
    value
        .as_str()
        .ok_or_else(|| wrong(value, &member(pointer, key), "expected a string"))
}
fn list<'a>(value: &'a Value, pointer: &str, max: usize) -> Parsed<&'a Vec<Value>> {
    let Value::Array(items) = value else {
        return Err(wrong(value, pointer, "expected an array"));
    };
    if items.len() > max {
        return Err(invalid(R::Budget, pointer, "too many entries"));
    }
    Ok(items)
}

pub fn parse(raw: &str) -> Parsed<Contract> {
    if raw.len() > crate::limits::flow_contract_bytes() {
        return Err(invalid(R::Budget, "", "contract exceeds the byte budget"));
    }
    // One byte admits at most one JSON value, so the node budget cannot fire
    // below the byte budget. The item budget is one above the largest array so
    // an oversized array is reported at its own pointer below.
    let root = crate::values::wire::parse_tagged(
        raw,
        crate::limits::flow_contract_bytes(),
        crate::limits::flow_contract_edges()
            .max(crate::limits::flow_contract_nodes())
            .max(crate::limits::flow_contract_path())
            + 1,
    )
    .map_err(|message| match message.as_str() {
        "duplicate JSON key" => invalid(R::DuplicateKey, "", "duplicate object key"),
        "wire work budget" | "wire list budget" => {
            invalid(R::Budget, "", "contract exceeds a structural budget")
        }
        _ => invalid(R::NotJson, "", "contract is not well-formed JSON"),
    })?;
    let Value::Object(fields) = &root else {
        return Err(wrong(&root, "", "contract must be an object"));
    };
    // The version is examined before any other member so that a document of a
    // later version is reported as a version mismatch, not by its new members.
    let schema_version = match fields.get("schema_version") {
        Some(Value::Number(version)) if version.to_string() == "1" => SCHEMA_VERSION,
        Some(Value::Number(version)) if version.to_string() == "2" => SCHEMA_VERSION_V2,
        Some(Value::Number(_)) => {
            return Err(coded(
                Code::Version,
                "/schema_version",
                "unsupported contract schema version; this compiler supports 1 or 2",
            ));
        }
        Some(other) => {
            return Err(wrong(
                other,
                "/schema_version",
                "expected the integer 1 or 2",
            ));
        }
        None => SCHEMA_VERSION,
    };
    let (required_root, optional_root): (&[&str], &[&str]) = if schema_version == SCHEMA_VERSION_V2
    {
        (
            &["schema_version", "nodes", "edges", "restrictions"],
            &["allow_lists"],
        )
    } else {
        (&["schema_version", "nodes", "edges"], &[])
    };
    let fields = object(&root, "", required_root, optional_root)?;

    let mut nodes = BTreeMap::new();
    let mut v2_all_ids = BTreeSet::new();
    for (at, value) in list(
        &fields["nodes"],
        "/nodes",
        crate::limits::flow_contract_nodes(),
    )?
    .iter()
    .enumerate()
    {
        let pointer = format!("/nodes/{at}");
        let node = node(value, &pointer)?;
        if nodes.contains_key(&node.id) {
            return Err(invalid(
                R::DuplicateId,
                &member(&pointer, "id"),
                "duplicate node ID",
            ));
        }
        if schema_version == SCHEMA_VERSION_V2 {
            v2_all_ids.insert(node.id.clone());
        }
        nodes.insert(node.id.clone(), node);
    }

    let parse_sink_allow_list = |raw_allow: &Value, allow_pointer: &str| -> Parsed<Vec<String>> {
        let allow_values = list(
            raw_allow,
            allow_pointer,
            crate::limits::flow_contract_nodes(),
        )?;
        let mut allow_set = BTreeSet::new();
        for (allow_at, item) in allow_values.iter().enumerate() {
            let item_pointer = format!("{allow_pointer}/{allow_at}");
            let sink_id = item
                .as_str()
                .ok_or_else(|| wrong(item, &item_pointer, "expected a string"))?;
            if !valid_id(sink_id) {
                return Err(invalid(
                    R::Identifier,
                    &item_pointer,
                    "identifier does not match the contract ID pattern",
                ));
            }
            match nodes.get(sink_id) {
                None => {
                    return Err(invalid(
                        R::UnknownNode,
                        &item_pointer,
                        "restriction names no declared node",
                    ));
                }
                Some(node) if node.kind != NodeKind::Sink => {
                    return Err(invalid(
                        R::Direction,
                        &item_pointer,
                        "a restriction runs from a source node to allowed sink nodes",
                    ));
                }
                Some(_) => {}
            }
            if !allow_set.insert(sink_id.to_owned()) {
                return Err(invalid(
                    R::DuplicateId,
                    &item_pointer,
                    "duplicate allowed sink node ID",
                ));
            }
        }
        Ok(allow_set.into_iter().collect())
    };

    let mut allow_lists = BTreeMap::new();
    if schema_version == SCHEMA_VERSION_V2
        && let Some(raw_lists) = fields.get("allow_lists")
    {
        for (at, value) in list(
            raw_lists,
            "/allow_lists",
            crate::limits::flow_contract_nodes(),
        )?
        .iter()
        .enumerate()
        {
            let pointer = format!("/allow_lists/{at}");
            let lfields = object(value, &pointer, &["id", "allow"], &[])?;
            let id = identifier(lfields, &pointer, "id")?;
            if !v2_all_ids.insert(id.clone()) {
                return Err(invalid(
                    R::DuplicateId,
                    &member(&pointer, "id"),
                    "duplicate contract ID",
                ));
            }
            let allow = parse_sink_allow_list(&lfields["allow"], &member(&pointer, "allow"))?;
            allow_lists.insert(id.clone(), AllowList { id, allow });
        }
    }

    let mut ids = BTreeSet::new();
    let mut edges = vec![];
    for (at, value) in list(
        &fields["edges"],
        "/edges",
        crate::limits::flow_contract_edges(),
    )?
    .iter()
    .enumerate()
    {
        let pointer = format!("/edges/{at}");
        let fields = object(value, &pointer, &["id", "from", "to", "label"], &[])?;
        let id = identifier(fields, &pointer, "id")?;
        let from = identifier(fields, &pointer, "from")?;
        let to = identifier(fields, &pointer, "to")?;
        if text(fields, &pointer, "label")? != FORBID {
            return Err(invalid(
                R::EdgeLabel,
                &member(&pointer, "label"),
                "the only admitted edge label is forbid",
            ));
        }
        for (key, end, kind) in [
            ("from", &from, NodeKind::Source),
            ("to", &to, NodeKind::Sink),
        ] {
            let at = member(&pointer, key);
            match nodes.get(end) {
                None => return Err(invalid(R::UnknownNode, &at, "edge names no declared node")),
                Some(node) if node.kind != kind => {
                    return Err(invalid(
                        R::Direction,
                        &at,
                        "an edge runs from a source node to a sink node",
                    ));
                }
                Some(_) => {}
            }
        }
        if !ids.insert(id.clone())
            || (schema_version == SCHEMA_VERSION_V2 && !v2_all_ids.insert(id.clone()))
        {
            return Err(invalid(
                R::DuplicateId,
                &member(&pointer, "id"),
                "duplicate edge ID",
            ));
        }
        edges.push(Edge { id, from, to });
    }
    let mut restrictions = vec![];
    if schema_version == SCHEMA_VERSION_V2 {
        let raw_restrictions = list(
            &fields["restrictions"],
            "/restrictions",
            crate::limits::flow_contract_edges(),
        )?;
        let mut effective_rules = edges.len();
        for (at, value) in raw_restrictions.iter().enumerate() {
            let pointer = format!("/restrictions/{at}");
            let rfields = object(
                value,
                &pointer,
                &["id", "from", "label"],
                &["allow", "allow_ref"],
            )?;
            let id = identifier(rfields, &pointer, "id")?;
            if text(rfields, &pointer, "label")? != ALLOW_ONLY {
                return Err(invalid(
                    R::EdgeLabel,
                    &member(&pointer, "label"),
                    "the only admitted restriction label is allow_only",
                ));
            }
            let from_at = member(&pointer, "from");
            let from = match &rfields["from"] {
                Value::String(from_str) => {
                    if !valid_id(from_str) {
                        return Err(invalid(
                            R::Identifier,
                            &from_at,
                            "identifier does not match the contract ID pattern",
                        ));
                    }
                    match nodes.get(from_str) {
                        None => {
                            return Err(invalid(
                                R::UnknownNode,
                                &from_at,
                                "restriction names no declared node",
                            ));
                        }
                        Some(node) if node.kind != NodeKind::Source => {
                            return Err(invalid(
                                R::Direction,
                                &from_at,
                                "a restriction runs from a source node to allowed sink nodes",
                            ));
                        }
                        Some(_) => {}
                    }
                    RestrictionFrom::Single(from_str.clone())
                }
                Value::Array(_) => {
                    let from_values = list(
                        &rfields["from"],
                        &from_at,
                        crate::limits::flow_contract_nodes(),
                    )?;
                    if from_values.is_empty() {
                        return Err(invalid(
                            R::Shape,
                            &from_at,
                            "grouped restriction from must be a non-empty array of source node IDs",
                        ));
                    }
                    let mut source_set = BTreeSet::new();
                    for (src_at, item) in from_values.iter().enumerate() {
                        let item_pointer = format!("{from_at}/{src_at}");
                        let src_id = item
                            .as_str()
                            .ok_or_else(|| wrong(item, &item_pointer, "expected a string"))?;
                        if !valid_id(src_id) {
                            return Err(invalid(
                                R::Identifier,
                                &item_pointer,
                                "identifier does not match the contract ID pattern",
                            ));
                        }
                        match nodes.get(src_id) {
                            None => {
                                return Err(invalid(
                                    R::UnknownNode,
                                    &item_pointer,
                                    "restriction names no declared node",
                                ));
                            }
                            Some(node) if node.kind != NodeKind::Source => {
                                return Err(invalid(
                                    R::Direction,
                                    &item_pointer,
                                    "a restriction runs from a source node to allowed sink nodes",
                                ));
                            }
                            Some(_) => {}
                        }
                        if !source_set.insert(src_id.to_owned()) {
                            return Err(invalid(
                                R::DuplicateId,
                                &item_pointer,
                                "duplicate source node ID in restriction",
                            ));
                        }
                    }
                    RestrictionFrom::Group(source_set.into_iter().collect())
                }
                other => {
                    return Err(wrong(
                        other,
                        &from_at,
                        "expected a source node ID string or non-empty array of source node IDs",
                    ));
                }
            };
            effective_rules = effective_rules.saturating_add(from.sources().len());
            if effective_rules > crate::limits::flow_contract_edges() {
                return Err(invalid(
                    R::Budget,
                    "/restrictions",
                    "combined edges and restrictions exceed the rule budget",
                ));
            }
            let allow = match (rfields.get("allow"), rfields.get("allow_ref")) {
                (Some(raw_allow), None) => RestrictionAllow::Inline(parse_sink_allow_list(
                    raw_allow,
                    &member(&pointer, "allow"),
                )?),
                (None, Some(_)) => {
                    let ref_id = identifier(rfields, &pointer, "allow_ref")?;
                    if !allow_lists.contains_key(&ref_id) {
                        return Err(invalid(
                            R::UnknownNode,
                            &member(&pointer, "allow_ref"),
                            "restriction names no declared allow list",
                        ));
                    }
                    RestrictionAllow::Ref(ref_id)
                }
                (Some(_), Some(_)) => {
                    return Err(invalid(
                        R::Shape,
                        &pointer,
                        "restriction must specify either allow or allow_ref, not both",
                    ));
                }
                (None, None) => {
                    return Err(invalid(
                        R::MissingField,
                        &member(&pointer, "allow"),
                        "required member is missing",
                    ));
                }
            };
            if !ids.insert(id.clone()) || !v2_all_ids.insert(id.clone()) {
                return Err(invalid(
                    R::DuplicateId,
                    &member(&pointer, "id"),
                    "duplicate rule ID",
                ));
            }
            restrictions.push(Restriction { id, from, allow });
        }
    }
    edges.sort_by(|a, b| a.id.cmp(&b.id));
    restrictions.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Contract::from_sorted(
        schema_version,
        nodes.into_values().collect(),
        allow_lists.into_values().collect(),
        edges,
        restrictions,
    ))
}

fn identifier(fields: &Map<String, Value>, pointer: &str, key: &str) -> Parsed<String> {
    let value = text(fields, pointer, key)?;
    if !valid_id(value) {
        return Err(invalid(
            R::Identifier,
            &member(pointer, key),
            "identifier does not match the contract ID pattern",
        ));
    }
    Ok(value.into())
}

fn node(value: &Value, pointer: &str) -> Parsed<Node> {
    let fields = object(value, pointer, &["id", "kind", "endpoint"], &["label"])?;
    let id = identifier(fields, pointer, "id")?;
    let kind = NodeKind::parse(text(fields, pointer, "kind")?).ok_or_else(|| {
        invalid(
            R::UnknownKind,
            &member(pointer, "kind"),
            "node kind is source or sink",
        )
    })?;
    let label = match fields.get("label") {
        None => None,
        Some(_) => {
            let label = text(fields, pointer, "label")?;
            if label.is_empty()
                || label.len() > crate::limits::flow_contract_label_bytes()
                || !label.chars().all(label_character_admitted)
            {
                return Err(invalid(
                    R::LabelText,
                    &member(pointer, "label"),
                    "label is 1 to 512 bytes of text without control, line-separator, bidirectional-formatting or invisible characters",
                ));
            }
            Some(label.to_owned())
        }
    };
    let at = member(pointer, "endpoint");
    let endpoint = endpoint(&fields["endpoint"], &at)?;
    if endpoint.direction() != kind {
        return Err(invalid(
            R::Direction,
            &member(&at, "kind"),
            "endpoint kind does not match the node kind",
        ));
    }
    Ok(Node {
        id,
        kind,
        label,
        endpoint,
    })
}

fn endpoint(value: &Value, pointer: &str) -> Parsed<Endpoint> {
    let Value::Object(raw) = value else {
        return Err(wrong(value, pointer, "expected an endpoint object"));
    };
    // An effect-port name gets its own code wherever a `port` member appears.
    if raw
        .get("port")
        .and_then(Value::as_str)
        .is_some_and(names_effect_port)
    {
        return Err(coded(
            Code::EffectPort,
            &member(pointer, "port"),
            EFFECT_PORT_MESSAGE,
        ));
    }
    let kind = match raw.get("kind") {
        None => {
            return Err(invalid(
                R::MissingField,
                &member(pointer, "kind"),
                "required member is missing",
            ));
        }
        Some(kind) => kind
            .as_str()
            .ok_or_else(|| wrong(kind, &member(pointer, "kind"), "expected a string"))?,
    };
    let unknown = || {
        invalid(
            R::UnknownKind,
            &member(pointer, "kind"),
            "endpoint kind is user_input, capability_result, capability_argument, capability_occurrence or host_effect",
        )
    };
    let capability = |fields: &Map<String, Value>| -> Parsed<String> {
        let name = text(fields, pointer, "capability")?;
        if !valid_name(name) {
            return Err(invalid(
                R::Identifier,
                &member(pointer, "capability"),
                "capability is a source capability name",
            ));
        }
        Ok(name.to_owned())
    };
    match kind {
        "user_input" => {
            let fields = object(value, pointer, &["kind", "input", "field_path"], &[])?;
            let input = text(fields, pointer, "input")?;
            if !valid_input_id(input) {
                return Err(invalid(
                    R::Identifier,
                    &member(pointer, "input"),
                    "input is actor:NAME/name or component:IDENTITY/name for a source input site",
                ));
            }
            whole_value(&fields["field_path"], &member(pointer, "field_path"))?;
            Ok(Endpoint::UserInput {
                input: input.into(),
            })
        }
        "capability_result" => {
            let required = ["kind", "capability", "field_path"];
            let fields = object(value, pointer, &required, &["port"])?;
            let capability = capability(fields)?;
            let port = match fields.get("port") {
                None => None,
                Some(_) => {
                    let at = member(pointer, "port");
                    let name = text(fields, pointer, "port")?;
                    match (ResultPort::parse(name), name) {
                        (Some(port), _) => Some(port),
                        (None, "result") => {
                            return Err(invalid(
                                R::PortNotSelectable,
                                &at,
                                "omit port to select the result",
                            ));
                        }
                        (None, "request" | "cleanup") => {
                            return Err(invalid(
                                R::PortNotSelectable,
                                &at,
                                "this lifecycle port is not selectable as a source",
                            ));
                        }
                        (None, _) => {
                            return Err(invalid(
                                R::UnknownPort,
                                &at,
                                "port is error, item or terminal; provider effect ports are not selectable",
                            ));
                        }
                    }
                }
            };
            let at = member(pointer, "field_path");
            let field_path = if matches!(port, Some(ResultPort::Error | ResultPort::Terminal)) {
                whole_value(&fields["field_path"], &at)?;
                vec![]
            } else {
                path(&fields["field_path"], &at)?
            };
            Ok(Endpoint::CapabilityResult {
                capability,
                port,
                field_path,
            })
        }
        "capability_argument" => {
            let fields = object(value, pointer, &["kind", "capability", "field_path"], &[])?;
            Ok(Endpoint::CapabilityArgument {
                capability: capability(fields)?,
                field_path: path(&fields["field_path"], &member(pointer, "field_path"))?,
            })
        }
        "capability_occurrence" => {
            let fields = object(value, pointer, &["kind", "capability"], &["field_path"])?;
            if let Some(fp) = fields.get("field_path") {
                whole_value(fp, &member(pointer, "field_path"))?;
            }
            Ok(Endpoint::CapabilityOccurrence {
                capability: capability(fields)?,
            })
        }
        "host_effect" => {
            let fields = object(value, pointer, &["kind", "effect", "field_path"], &[])?;
            let name = text(fields, pointer, "effect")?;
            // An effect-port name written as a host effect gets the same code.
            if names_effect_port(name) {
                return Err(coded(
                    Code::EffectPort,
                    &member(pointer, "effect"),
                    EFFECT_PORT_MESSAGE,
                ));
            }
            let effect = HostEffect::parse(name).ok_or_else(|| {
                invalid(
                    R::UnknownEffect,
                    &member(pointer, "effect"),
                    "effect is not in the compiler-owned host effect set",
                )
            })?;
            whole_value(&fields["field_path"], &member(pointer, "field_path"))?;
            Ok(Endpoint::HostEffect { effect })
        }
        _ => Err(unknown()),
    }
}

/// Endpoints with no application schema admit only the empty path.
fn whole_value(value: &Value, pointer: &str) -> Parsed<()> {
    if list(value, pointer, crate::limits::flow_contract_path())?.is_empty() {
        return Ok(());
    }
    Err(invalid(
        R::FieldPath,
        pointer,
        "this endpoint admits only the empty field path",
    ))
}

fn path(value: &Value, pointer: &str) -> Parsed<Vec<Segment>> {
    let bad = |at: usize| {
        invalid(
            R::FieldPath,
            &format!("{pointer}/{at}"),
            "segment is a field name, {\"each\":true} or {\"variant\":NAME}",
        )
    };
    list(value, pointer, crate::limits::flow_contract_path())?
        .iter()
        .enumerate()
        .map(|(at, segment)| match segment {
            Value::String(name) if valid_name(name) => Ok(Segment::Field(name.clone())),
            Value::Object(fields) if fields.len() == 1 => {
                match (fields.get("each"), fields.get("variant")) {
                    (Some(Value::Bool(true)), _) => Ok(Segment::Each),
                    (_, Some(Value::String(name))) if valid_name(name) => {
                        Ok(Segment::Variant(name.clone()))
                    }
                    _ => Err(bad(at)),
                }
            }
            _ => Err(bad(at)),
        })
        .collect()
}

//! Schema-directed PN value encoding. This transports data, never authority.
use super::{
    Error, Result,
    contract::{CheckedContract, Definition, Limits, Type},
};
use crate::ast::Value;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

pub fn encode(
    contract: &CheckedContract,
    ty: &Type,
    value: &Value,
    limits: Limits,
) -> Result<String> {
    let limits = limits.effective(contract.contract().schema_version)?;
    let mut walk = Walk {
        contract,
        limits,
        nodes: 0,
        bytes: 0,
    };
    let encoded = walk.encode(ty, value, 0)?;
    let raw = serde_json::to_string(&encoded).map_err(|_| Error::Encoding)?;
    if raw.len() > limits.bytes {
        return Err(Error::Budget);
    }
    Ok(raw)
}

pub fn decode(contract: &CheckedContract, ty: &Type, raw: &str, limits: Limits) -> Result<Value> {
    let limits = limits.effective(contract.contract().schema_version)?;
    if raw.len() > limits.bytes {
        return Err(Error::Budget);
    }
    let json = super::parse_tree(raw, limits.nodes.saturating_mul(8), limits.items.max(2))?;
    decode_node(contract, ty, &json, limits)
}

/// The envelope reader already bounded and duplicate-checked this detached tree.
pub(crate) fn decode_node(
    contract: &CheckedContract,
    ty: &Type,
    node: &Json,
    limits: Limits,
) -> Result<Value> {
    Walk {
        contract,
        limits,
        nodes: 0,
        bytes: 0,
    }
    .decode(ty, node, 0)
}

struct Walk<'a> {
    contract: &'a CheckedContract,
    limits: Limits,
    nodes: usize,
    bytes: usize,
}
impl Walk<'_> {
    fn visit(&mut self, depth: usize) -> Result<()> {
        self.nodes += 1;
        if depth > self.limits.depth || self.nodes > self.limits.nodes {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    fn text(&mut self, text: &str) -> Result<()> {
        self.bytes = self.bytes.saturating_add(text.len());
        if self.bytes > self.limits.bytes {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    fn count(&self, count: usize) -> Result<()> {
        if count > self.limits.items {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    fn definition(&self, name: &str) -> Result<&Definition> {
        self.contract
            .contract()
            .schemas
            .get(name)
            .ok_or(Error::Schema)
    }
    fn encode(&mut self, ty: &Type, value: &Value, depth: usize) -> Result<Json> {
        self.visit(depth)?;
        Ok(match (ty, value) {
            (Type::Text, Value::Text(value))
                if self.contract.contract().schema_version == 2
                    || value.len() <= crate::limits::text_bytes() =>
            {
                self.text(value)?;
                json!({"tag":"text","value":value})
            }
            (Type::Number, Value::Number(value)) if value.is_finite() => {
                json!({"tag":"number","value":if *value == 0.0 {0.0} else {*value}})
            }
            (Type::Bool, Value::Bool(value)) => json!({"tag":"bool","value":value}),
            (Type::Option { item }, _) if !matches!(item.as_ref(), Type::Option { .. }) => {
                let value = if matches!(value, Value::Null) {
                    Json::Null
                } else {
                    self.encode(item, value, depth + 1)?
                };
                json!({"tag":"option","value":value})
            }
            (Type::List { item }, Value::List(values)) => {
                self.count(values.len())?;
                let items = values
                    .iter()
                    .map(|v| self.encode(item, v, depth + 1))
                    .collect::<Result<Vec<_>>>()?;
                json!({"tag":"list","items":items})
            }
            (Type::Named { name }, _) => {
                self.text(name)?;
                match self.definition(name)? {
                    Definition::Scalar { scalar } => {
                        let Value::Text(value) = value else {
                            return Err(Error::Value);
                        };
                        if scalar.normalize(value).as_ref() != Some(value) {
                            return Err(Error::Value);
                        }
                        self.text(value)?;
                        json!({"tag":"scalar","type":name,"value":value})
                    }
                    Definition::Record { .. } => self.record(name, value, false, depth)?,
                    Definition::Union { variants } => {
                        let Value::Object(fields) = value else {
                            return Err(Error::Value);
                        };
                        let Some(Value::Text(variant)) = fields.get("tag") else {
                            return Err(Error::Value);
                        };
                        if fields.len() != 2 {
                            return Err(Error::Value);
                        }
                        let payload = fields.get("value").ok_or(Error::Value)?;
                        let payload_ty = variants.get(variant).ok_or(Error::Value)?.clone();
                        self.text(variant)?;
                        let payload = match payload_ty {
                            Some(ty) => self.encode(&ty, payload, depth + 1)?,
                            None if matches!(payload, Value::Null) => Json::Null,
                            None => return Err(Error::Value),
                        };
                        json!({"tag":"union","type":name,"variant":variant,"payload":payload})
                    }
                }
            }
            (Type::Patch { record }, _) => {
                self.text(record)?;
                self.record(record, value, true, depth)?
            }
            _ => return Err(Error::Value),
        })
    }
    fn record(&mut self, name: &str, value: &Value, patch: bool, depth: usize) -> Result<Json> {
        let Value::Object(values) = value else {
            return Err(Error::Value);
        };
        self.count(values.len())?;
        let Definition::Record { fields } = self.definition(name)? else {
            return Err(Error::Schema);
        };
        if !patch && fields.len() != values.len() {
            return Err(Error::Value);
        }
        // Borrow the immutable schema independently from the mutable work budget.
        let Definition::Record { fields } = &self.contract.contract().schemas[name] else {
            unreachable!()
        };
        let mut output = Vec::with_capacity(values.len());
        for (field, value) in values {
            let ty = fields.get(field).ok_or(Error::Value)?;
            self.text(field)?;
            output.push(json!([field, self.encode(ty, value, depth + 1)?]));
        }
        Ok(json!({"tag":if patch {"patch"} else {"record"},"type":name,"fields":output}))
    }
    fn decode(&mut self, ty: &Type, node: &Json, depth: usize) -> Result<Value> {
        self.visit(depth)?;
        Ok(match ty {
            Type::Text => {
                shape(node, "text", &["tag", "value"])?;
                let value = node["value"].as_str().ok_or(Error::Value)?;
                if self.contract.contract().schema_version == 1
                    && value.len() > crate::limits::text_bytes()
                {
                    return Err(Error::Value);
                }
                self.text(value)?;
                Value::Text(value.into())
            }
            Type::Number => {
                shape(node, "number", &["tag", "value"])?;
                let value = node["value"]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or(Error::Value)?;
                Value::Number(if value == 0.0 { 0.0 } else { value })
            }
            Type::Bool => {
                shape(node, "bool", &["tag", "value"])?;
                Value::Bool(node["value"].as_bool().ok_or(Error::Value)?)
            }
            Type::Option { item } if !matches!(item.as_ref(), Type::Option { .. }) => {
                shape(node, "option", &["tag", "value"])?;
                if node["value"].is_null() {
                    Value::Null
                } else {
                    self.decode(item, &node["value"], depth + 1)?
                }
            }
            Type::Option { .. } => return Err(Error::Schema),
            Type::List { item } => {
                shape(node, "list", &["tag", "items"])?;
                let values = node["items"].as_array().ok_or(Error::Value)?;
                self.count(values.len())?;
                Value::List(
                    values
                        .iter()
                        .map(|v| self.decode(item, v, depth + 1))
                        .collect::<Result<_>>()?,
                )
            }
            Type::Named { name } => {
                if node["type"].as_str() != Some(name) {
                    return Err(Error::Value);
                }
                self.text(name)?;
                match self.definition(name)? {
                    Definition::Scalar { scalar } => {
                        shape(node, "scalar", &["tag", "type", "value"])?;
                        let value = node["value"].as_str().ok_or(Error::Value)?;
                        if scalar.normalize(value).as_deref() != Some(value) {
                            return Err(Error::Value);
                        }
                        self.text(value)?;
                        Value::Text(value.into())
                    }
                    Definition::Record { .. } => self.decode_record(name, node, false, depth)?,
                    Definition::Union { variants } => {
                        shape(node, "union", &["tag", "type", "variant", "payload"])?;
                        let variant = node["variant"].as_str().ok_or(Error::Value)?;
                        let payload_ty = variants.get(variant).ok_or(Error::Value)?.clone();
                        self.text(variant)?;
                        let payload = match payload_ty {
                            Some(ty) => self.decode(&ty, &node["payload"], depth + 1)?,
                            None if node["payload"].is_null() => Value::Null,
                            None => return Err(Error::Value),
                        };
                        Value::Object(BTreeMap::from([
                            ("tag".into(), Value::Text(variant.into())),
                            ("value".into(), payload),
                        ]))
                    }
                }
            }
            Type::Patch { record } => {
                self.text(record)?;
                self.decode_record(record, node, true, depth)?
            }
        })
    }
    fn decode_record(
        &mut self,
        name: &str,
        node: &Json,
        patch: bool,
        depth: usize,
    ) -> Result<Value> {
        shape(
            node,
            if patch { "patch" } else { "record" },
            &["tag", "type", "fields"],
        )?;
        if node["type"].as_str() != Some(name) {
            return Err(Error::Value);
        }
        let pairs = node["fields"].as_array().ok_or(Error::Value)?;
        self.count(pairs.len())?;
        let Some(Definition::Record { fields }) = self.contract.contract().schemas.get(name) else {
            return Err(Error::Schema);
        };
        if !patch && pairs.len() != fields.len() {
            return Err(Error::Value);
        }
        let mut out = BTreeMap::new();
        let mut previous: Option<&str> = None;
        for pair in pairs {
            let pair = pair
                .as_array()
                .filter(|p| p.len() == 2)
                .ok_or(Error::Value)?;
            let field = pair[0].as_str().ok_or(Error::Value)?;
            if previous.is_some_and(|p| p >= field) {
                return Err(Error::Value);
            }
            previous = Some(field);
            self.text(field)?;
            let value = self.decode(fields.get(field).ok_or(Error::Value)?, &pair[1], depth + 1)?;
            out.insert(field.into(), value);
        }
        Ok(Value::Object(out))
    }
}
fn shape(value: &Json, tag: &str, keys: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or(Error::Value)?;
    if object.len() != keys.len()
        || object.get("tag").and_then(Json::as_str) != Some(tag)
        || keys.iter().any(|key| !object.contains_key(*key))
    {
        return Err(Error::Value);
    }
    Ok(())
}

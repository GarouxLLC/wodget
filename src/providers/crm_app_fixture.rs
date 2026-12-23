//! Local synthetic fixture for individual operations in the pinned CRM catalog.
//! Composition, batch policy, labels, forms and navigation live in Wodget.
use crate::values::Scalar;
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
static MODEL: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../examples/crm-app/model.json")).unwrap()
});
fn id(entity: usize, index: usize) -> String {
    format!("00000000-0000-4000-8000-{:012}", entity * 100 + index)
}
fn scalar(field: &Value) -> Option<Scalar> {
    Some(match field["type"].as_str()? {
        "uuid" => Scalar::Uuid,
        "int" => Scalar::Integer {
            bits: 32,
            signed: true,
        },
        "@money" => Scalar::Decimal {
            precision: 18,
            scale: 2,
        },
        "date" => Scalar::Date,
        "timestamptz" => Scalar::Instant,
        "@opportunity_stage" => Scalar::Enum {
            values: [
                "new",
                "screening",
                "meeting",
                "proposal",
                "customer",
                "lost",
            ]
            .map(str::to_owned)
            .to_vec(),
        },
        "@task_status" => Scalar::Enum {
            values: ["todo", "in_progress", "done"].map(str::to_owned).to_vec(),
        },
        "text" => Scalar::Text {
            max_utf8_bytes: 400000,
            max_utf16_units: Some(if field["name"] == "body" {
                100000
            } else {
                2000
            }),
        },
        _ => return None,
    })
}
fn valid(field: &Value, value: &Value) -> bool {
    if value.is_null() {
        return field["nullable"] == true;
    }
    if field["type"] == "bool" {
        return value.is_boolean();
    }
    value
        .as_str()
        .is_some_and(|s| scalar(field).and_then(|t| t.normalize(s)).as_deref() == Some(s))
}
fn compare(field: &Value, a: &Value, b: &Value) -> Ordering {
    match (a.as_str(), b.as_str()) {
        (Some(a), Some(b)) => scalar(field)
            .and_then(|t| t.compare(a, b))
            .unwrap_or_else(|| a.cmp(b)),
        _ => a
            .is_null()
            .cmp(&b.is_null())
            .then_with(|| a.as_bool().cmp(&b.as_bool())),
    }
}
fn validate_edit(model: &Value, input: &Value, partial: bool) -> bool {
    let Some(object) = input.as_object() else {
        return false;
    };
    let fields = model["editable"].as_array().unwrap();
    !object.is_empty()
        && object.iter().all(|(k, v)| {
            fields
                .iter()
                .find(|f| f["name"] == *k)
                .is_some_and(|f| valid(f, v))
        })
        && (partial
            || fields
                .iter()
                .all(|f| object.contains_key(f["name"].as_str().unwrap())))
}
pub struct Store {
    rows: BTreeMap<String, Vec<Value>>,
    deleted: BTreeSet<String>,
    next: usize,
}
impl Default for Store {
    fn default() -> Self {
        let mut store = Self {
            rows: BTreeMap::new(),
            deleted: BTreeSet::new(),
            next: 0,
        };
        store.initialize();
        store
    }
}
impl Store {
    fn initialize(&mut self) {
        if !self.rows.is_empty() {
            return;
        }
        self.next = 1000;
        for (index, m) in MODEL.iter().enumerate() {
            let name = m["name"].as_str().unwrap();
            let mut rows = vec![];
            for n in 1..=3 {
                let mut row = json!({});
                for field in m["fields"].as_array().unwrap() {
                    let key = field["name"].as_str().unwrap();
                    let ty = field["type"].as_str().unwrap();
                    row[key] = if key == "id" {
                        json!(id(index, n))
                    } else if key == "created_at" {
                        json!(format!("2026-10-{:02}T12:00:00.000Z", n + 20))
                    } else if key == "created_by" {
                        json!("user:local:synthetic-user")
                    } else if key == "principal" {
                        json!(if n == 1 {
                            "user:local:synthetic-user".into()
                        } else {
                            format!("user:local:member-{n}")
                        })
                    } else if ty == "uuid" {
                        if name == "favorite" && ["person_id", "opportunity_id"].contains(&key) {
                            Value::Null
                        } else {
                            let entity = match key {
                                "account_owner_id" | "assignee_id" | "workspace_member_id" => 0,
                                "person_id" => 2,
                                "opportunity_id" => 3,
                                _ => 1,
                            };
                            json!(id(entity, if key == "assignee_id" { n } else { 1 }))
                        }
                    } else if ty == "int" {
                        json!(n.to_string())
                    } else if ty == "bool" {
                        json!(true)
                    } else if ty == "@money" {
                        json!("9999999999999999.99")
                    } else if ty == "@opportunity_stage" {
                        json!("new")
                    } else if ty == "@task_status" {
                        json!("todo")
                    } else if ty == "date" {
                        json!("2026-11-10")
                    } else if field["nullable"] == true {
                        Value::Null
                    } else {
                        json!(format!(
                            "{} {n}",
                            if key == m["title"] { "Aster" } else { key }
                        ))
                    };
                }
                rows.push(row);
            }
            self.rows.insert(name.into(), rows);
        }
    }
    fn normalize_id_in(mut input: Value) -> Result<Value, u16> {
        if input["id_in"].is_array() {
            let values = input["id_in"].as_array().unwrap();
            if values.is_empty()
                || values.len() > 100
                || values.iter().any(|v| {
                    !v.as_str()
                        .is_some_and(|s| Scalar::Uuid.normalize(s).as_deref() == Some(s))
                })
            {
                return Err(400);
            }
            let joined = values
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(",");
            input["id_in"] = json!(joined);
        }
        Ok(input)
    }
    fn query_pipeline_summary(&self, input: &Value) -> Result<Value, u16> {
        if input.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !["owner_id", "cursor", "page_size"].contains(&k.as_str()))
        }) || !input["cursor"].is_null()
            || input["page_size"] != 6
        {
            return Err(400);
        }
        if !input["owner_id"].is_null()
            && !input["owner_id"]
                .as_str()
                .is_some_and(|s| Scalar::Uuid.normalize(s).as_deref() == Some(s))
        {
            return Err(400);
        }
        let mut groups: BTreeMap<String, (usize, Option<i128>)> = BTreeMap::new();
        for row in &self.rows["opportunity"] {
            if self.deleted.contains(row["id"].as_str().unwrap())
                || (!input["owner_id"].is_null() && row["owner_id"] != input["owner_id"])
            {
                continue;
            }
            let group = groups
                .entry(row["stage"].as_str().unwrap().to_owned())
                .or_default();
            group.0 += 1;
            if let Some(amount) = row["amount"].as_str() {
                let cents: i128 = amount.replace('.', "").parse().map_err(|_| 500u16)?;
                group.1 = Some(group.1.unwrap_or(0).checked_add(cents).ok_or(500u16)?);
            }
        }
        let mut items = vec![];
        for (stage, (count, amount)) in groups {
            let amount = amount.map(|c| {
                format!(
                    "{}{}.{:02}",
                    if c < 0 { "-" } else { "" },
                    c.abs() / 100,
                    c.abs() % 100
                )
            });
            if amount.as_ref().is_some_and(|v| {
                (Scalar::Decimal {
                    precision: 18,
                    scale: 2,
                })
                .normalize(v)
                .is_none()
            }) {
                return Err(500);
            }
            items.push(json!({"stage":stage,"count":count.to_string(),"amount":amount}));
        }
        Ok(json!({"items":items,"next_cursor":null,"has_more":false}))
    }
    fn query_list(&self, model: &Value, rows: &[Value], input: &Value) -> Result<Value, u16> {
        let object = input.as_object().ok_or(400u16)?;
        let filters = model["filters"].as_array().unwrap();
        if object.keys().any(|k| {
            !["cursor", "page_size", "sort"].contains(&k.as_str())
                && !filters.iter().any(|f| f["name"] == *k)
        }) {
            return Err(400);
        }
        for f in filters {
            let value = &input[f["name"].as_str().unwrap()];
            if value.is_null() {
                continue;
            }
            if f["op"] == "in" {
                if !value.as_str().is_some_and(|s| {
                    s.split(',').count() <= 100
                        && s.split(',')
                            .all(|v| Scalar::Uuid.normalize(v).as_deref() == Some(v))
                }) {
                    return Err(400);
                }
            } else {
                let mut f = f.clone();
                f["nullable"] = json!(false);
                if !valid(&f, value) {
                    return Err(400);
                }
            }
        }
        let size = input["page_size"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= 100)
            .ok_or(400u16)? as usize;
        let sort = model["sorts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == input["sort"])
            .ok_or(400u16)?;
        let mut result: Vec<_> = rows
            .iter()
            .filter(|r| !self.deleted.contains(r["id"].as_str().unwrap()))
            .filter(|r| {
                filters.iter().all(|f| {
                    let v = &input[f["name"].as_str().unwrap()];
                    if v.is_null() {
                        return true;
                    }
                    let col = f["column"]
                        .as_str()
                        .unwrap()
                        .split('.')
                        .next_back()
                        .unwrap();
                    let a = &r[col];
                    match f["op"].as_str().unwrap() {
                        "prefix" => a
                            .as_str()
                            .is_some_and(|a| a.starts_with(v.as_str().unwrap())),
                        "eq" => a == v,
                        "in" => v
                            .as_str()
                            .unwrap()
                            .split(',')
                            .any(|v| a.as_str() == Some(v)),
                        "gte" => !a.is_null() && compare(f, a, v) != Ordering::Less,
                        "lte" => !a.is_null() && compare(f, a, v) != Ordering::Greater,
                        _ => false,
                    }
                })
            })
            .cloned()
            .collect();
        result.sort_by(|a, b| {
            for c in sort["columns"].as_array().unwrap() {
                let col = c["column"]
                    .as_str()
                    .unwrap()
                    .split('.')
                    .next_back()
                    .unwrap();
                let f = model["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|f| f["name"] == col)
                    .unwrap();
                let mut order = compare(f, &a[col], &b[col]);
                if c["direction"] == "desc" {
                    order = order.reverse();
                }
                if !order.is_eq() {
                    return order;
                }
            }
            Ordering::Equal
        });
        let start = match input.get("cursor") {
            None | Some(Value::Null) => 0,
            Some(Value::String(c)) => c
                .strip_prefix("offset:")
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or(400u16)?,
            _ => return Err(400),
        };
        if start > result.len() {
            return Err(400);
        }
        let end = (start + size).min(result.len());
        Ok(
            json!({"items":result[start..end],"next_cursor":if end<result.len(){Some(format!("offset:{end}"))}else{None},"has_more":end<result.len()}),
        )
    }
    pub fn query_readonly(&self, path: &str, input: Value) -> Result<Value, u16> {
        if path.starts_with("/demo-api/p9_delete_") || path == "/demo-api/p9_update_member" {
            return Err(405);
        }
        let input = Self::normalize_id_in(input)?;
        if path == "/demo-api/p7_pipeline_summary" {
            return self.query_pipeline_summary(&input);
        }
        let operation = path.strip_prefix("/demo-api/p7_").ok_or(404u16)?;
        let (model, op) = MODEL
            .iter()
            .find_map(|m| {
                m["operations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|o| o["name"] == operation)
                    .map(|o| (m, o))
            })
            .ok_or(404u16)?;
        let entity = model["name"].as_str().unwrap();
        let kind = op["kind"].as_str().unwrap();
        let rows = self.rows.get(entity).ok_or(404u16)?;
        if kind == "list" {
            return self.query_list(model, rows, &input);
        }
        if kind == "read_one" {
            let object = input.as_object().ok_or(400u16)?;
            if object.keys().any(|k| k != "id") {
                return Err(400);
            }
            let key = input["id"]
                .as_str()
                .filter(|v| Scalar::Uuid.normalize(v).as_deref() == Some(v))
                .ok_or(400u16)?;
            let Some(row) = rows.iter().find(|r| r["id"] == key) else {
                return Err(404);
            };
            return if self.deleted.contains(key) {
                Err(404)
            } else {
                Ok(row.clone())
            };
        }
        match kind {
            "create" | "update_one" | "delete_one" | "restore_one" => Err(405),
            _ => Err(404),
        }
    }
    pub fn call(&mut self, path: &str, input: Value) -> Result<Value, u16> {
        if let Some(operation) = path.strip_prefix("/demo-api/p9_delete_") {
            let result = self.call(&format!("/demo-api/p7_delete_{operation}"), input)?;
            return Ok(if result["tag"] == "Saved" {
                json!({"tag":"Deleted","value":null})
            } else {
                result
            });
        }
        // P7 retains its original text fixture contract; P9 uses the generated
        // The typed array contract. Both reach the same synthetic records.
        let input = Self::normalize_id_in(input)?;
        self.initialize();
        if path == "/demo-api/p9_update_member" {
            let object = input.as_object().ok_or(400u16)?;
            if object.len() != 2 || !object.contains_key("id") || !object.contains_key("changes") {
                return Err(400);
            }
            let changes = input["changes"].as_object().ok_or(400u16)?;
            if changes.is_empty() || changes.keys().any(|key| key != "name" && key != "email") {
                return Err(400);
            }
            if changes.get("name").is_some_and(|v| {
                v.as_str()
                    .is_none_or(|s| s.trim().is_empty() || s.encode_utf16().count() > 200)
            }) || changes
                .get("email")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.encode_utf16().count() > 320))
            {
                return Err(400);
            }
            let key = input["id"]
                .as_str()
                .filter(|s| Scalar::Uuid.normalize(s).as_deref() == Some(s))
                .ok_or(400u16)?;
            let row = self
                .rows
                .get_mut("workspace_member")
                .unwrap()
                .iter_mut()
                .find(|row| row["id"] == key);
            let Some(row) = row else {
                return Ok(json!({"tag":"Missing","value":null}));
            };
            if row["principal"] != "user:local:synthetic-user" {
                return Ok(json!({"tag":"Denied","value":null}));
            }
            for (field, value) in changes {
                row[field] = value.clone();
            }
            return Ok(json!({"tag":"Saved","value":{"id":key}}));
        }
        if path == "/demo-api/p7_pipeline_summary" {
            return self.query_pipeline_summary(&input);
        }
        let operation = path.strip_prefix("/demo-api/p7_").ok_or(404u16)?;
        let (model, op) = MODEL
            .iter()
            .find_map(|m| {
                m["operations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|o| o["name"] == operation)
                    .map(|o| (m, o))
            })
            .ok_or(404u16)?;
        let entity = model["name"].as_str().unwrap();
        let kind = op["kind"].as_str().unwrap();
        if kind == "list" {
            let rows = self.rows.get(entity).unwrap();
            return self.query_list(model, rows, &input);
        }
        let rows = self.rows.get_mut(entity).unwrap();
        if kind == "create" {
            if !validate_edit(model, &input, false) {
                return Err(400);
            }
            if rows.len() >= 1000 {
                return Err(413);
            }
            if entity == "workspace_member" {
                if input["name"]
                    .as_str()
                    .is_none_or(|v| v.trim().is_empty() || v.encode_utf16().count() > 200)
                    || input["email"]
                        .as_str()
                        .is_none_or(|v| v.encode_utf16().count() > 320)
                {
                    return Err(400);
                }
                if rows
                    .iter()
                    .any(|r| r["principal"] == "user:local:synthetic-user")
                {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
            }
            let mut row = input;
            self.next += 1;
            let key = id(90, self.next);
            row["id"] = json!(key);
            row["created_at"] = json!("2026-10-28T12:00:00.000Z");
            for f in model["fields"].as_array().unwrap() {
                if f["name"] == "principal" || f["name"] == "created_by" {
                    row[f["name"].as_str().unwrap()] = json!("user:local:synthetic-user");
                }
            }
            rows.push(row);
            return Ok(json!({"tag":"Saved","value":{"id":key}}));
        }
        let object = input.as_object().ok_or(400u16)?;
        if object
            .keys()
            .any(|k| k != "id" && (kind != "update_one" || k != "changes"))
        {
            return Err(400);
        }
        let key = input["id"]
            .as_str()
            .filter(|v| Scalar::Uuid.normalize(v).as_deref() == Some(v))
            .ok_or(400u16)?;
        if kind == "update_one" && !validate_edit(model, &input["changes"], true) {
            return Err(400);
        }
        let Some(row) = rows.iter_mut().find(|r| r["id"] == key) else {
            return if kind == "read_one" {
                Err(404)
            } else {
                Ok(json!({"tag":"Missing","value":null}))
            };
        };
        if kind == "read_one" {
            return if self.deleted.contains(key) {
                Err(404)
            } else {
                Ok(row.clone())
            };
        }
        if kind == "restore_one" {
            self.deleted.remove(key);
        } else {
            if self.deleted.contains(key) {
                return Ok(json!({"tag":"Missing","value":null}));
            }
            match kind {
                "delete_one" => {
                    self.deleted.insert(key.into());
                }
                "update_one" => {
                    for (k, v) in input["changes"].as_object().unwrap() {
                        row[k] = v.clone();
                    }
                }
                _ => return Err(404),
            }
        }
        Ok(json!({"tag":"Saved","value":{"id":key}}))
    }
}

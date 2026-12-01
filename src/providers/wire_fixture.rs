//! Synthetic P1 read slice with typed wire shapes, independent of legacy
//! domain-composite CRM fixture. No authentication or datastore claims.
use serde_json::{Value, json};
pub struct Store {
    company: Value,
    deleted: bool,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            deleted: false,
            company: serde_json::from_str(
                &respond("/api/companies/00000000-0000-4000-8000-000000000001", "").unwrap(),
            )
            .unwrap(),
        }
    }
}
impl Store {
    pub fn get(&self, path: &str, query: &str) -> Result<String, u16> {
        let raw = respond(path, query)?;
        if path == "/api/companies" {
            let mut page: Value = serde_json::from_str(&raw).map_err(|_| 500u16)?;
            page["items"] = if self.deleted {
                json!([])
            } else {
                json!([self.company])
            };
            return Ok(page.to_string());
        }
        if path == "/api/companies/00000000-0000-4000-8000-000000000001" {
            if self.deleted {
                return Err(404);
            }
            return Ok(self.company.to_string());
        }
        Ok(raw)
    }
    pub fn patch(&mut self, path: &str, raw: &[u8]) -> Result<String, u16> {
        if self.deleted || path != "/api/companies/00000000-0000-4000-8000-000000000001" {
            return Err(404);
        }
        static SCHEMA: std::sync::LazyLock<crate::ast::Program> = std::sync::LazyLock::new(|| {
            crate::parser::parse(r#"app "Wire patch fixture" {type Money=decimal {precision:18;scale:2;};record Edit {name:text;domain_name:option<text>;annual_recurring_revenue:option<Money>;}actor main {view {<p>Fixture</p>}}}"#).unwrap()
        });
        let patch = crate::values::wire::decode(
            &SCHEMA,
            &crate::ast::Type::Patch(Box::new(crate::ast::Type::Record("Edit".into()))),
            std::str::from_utf8(raw).map_err(|_| 400u16)?,
        )
        .map_err(|_| 400u16)?;
        let crate::ast::Value::Object(fields) = patch else {
            return Err(400);
        };
        if fields.is_empty() {
            return Err(400);
        }
        for (k, v) in fields {
            self.company[k] = serde_json::to_value(v).map_err(|_| 500u16)?;
        }
        Ok(json!({"id":self.company["id"]}).to_string())
    }
    /// P3 synthetic wire cases, deliberately separate from the legacy CRM host.
    pub fn invoke(&mut self, method: &str, target: &str, body: &[u8]) -> Result<String, u16> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match method {
            "GET" => self.get(path, query),
            "PATCH" if query.is_empty() => self.patch(path, body),
            "DELETE"
                if path == "/api/companies/00000000-0000-4000-8000-000000000001"
                    && query.is_empty()
                    && !self.deleted =>
            {
                self.deleted = true;
                Ok(String::new())
            }
            "POST"
                if path == "/api/companies/00000000-0000-4000-8000-000000000001/restore"
                    && query.is_empty()
                    && self.deleted =>
            {
                self.deleted = false;
                Ok(json!({"id":self.company["id"]}).to_string())
            }
            _ => Err(404),
        }
    }
}
pub fn respond(path: &str, query: &str) -> Result<String, u16> {
    let mut parameters = std::collections::BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=').ok_or(400u16)?;
        if parameters.insert(name, value).is_some() {
            return Err(400);
        }
    }
    let company = || json!({"id":"00000000-0000-4000-8000-000000000001","name":"Synthetic Company","domain_name":null,"employees":84,"annual_recurring_revenue":"9999999999999999.99","address":null,"linkedin_url":null,"ideal_customer_profile":true,"account_owner_id":null,"created_by":"synthetic-principal","created_at":"2026-01-02T03:04:05Z"});
    let out=match path {
        "/api/companies"=>{
            if parameters.keys().any(|k|*k!="page_size"){return Err(400);}
            let page_size=parameters.get("page_size").copied().unwrap_or("50").parse::<u32>().map_err(|_|400u16)?;
            if !(1..=200).contains(&page_size){return Err(400);}
            json!({"items":[company()],"has_more":false,"next_cursor":null})
        },
        "/api/companies/00000000-0000-4000-8000-000000000001" if parameters.is_empty()=>company(),
        "/api/companies/00000000-0000-4000-8000-000000000002" if parameters.is_empty()=>Value::Null,
        "/api/opportunities-pipeline" if parameters.is_empty()=>return Ok("{\"items\":[{\"stage\":\"new\",\"count\":9007199254740993,\"amount\":\"9999999999999999.99\"}],\"has_more\":false,\"next_cursor\":null}".into()),
        _=>return Err(404),
    };
    serde_json::to_string(&out).map_err(|_| 500)
}

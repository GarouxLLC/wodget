//! Synthetic in-memory CRM fixture. This is not a production backend implementation.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Company {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub employees: u32,
    pub city: String,
    pub owner: Option<String>,
    pub icp: bool,
    pub version: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    search: String,
    sort: String,
    offset: u32,
    icp: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewCompany {
    name: String,
    domain: String,
    employees: u32,
    city: String,
    icp: bool,
}
pub struct Fixture {
    p8: super::board_fixture::Store,
    p7: super::crm_app_fixture::Store,
    pub(crate) wire: super::wire_fixture::Store,
    opportunities: super::opportunity_fixture::Opportunities,
    people: super::people_fixture::People,
    companies: Vec<Company>,
    timelines: std::collections::BTreeMap<String, Value>,
    next_company: u64,
    deleted: std::collections::BTreeSet<String>,
}
impl Default for Fixture {
    fn default() -> Self {
        let rows = [
            (
                "Aster Labs",
                "aster.example",
                84,
                "Boston",
                Some("Maya Chen"),
                true,
            ),
            (
                "Beacon Works",
                "beacon.example",
                240,
                "Denver",
                Some("Theo Grant"),
                true,
            ),
            ("Cedar & Co", "cedar.example", 32, "Portland", None, false),
            (
                "Delta Systems",
                "delta.example",
                510,
                "Austin",
                Some("Maya Chen"),
                true,
            ),
            (
                "Ember Studio",
                "ember.example",
                18,
                "Chicago",
                Some("Alex Rivera"),
                false,
            ),
            (
                "Fable Health",
                "fable.example",
                128,
                "Seattle",
                Some("Theo Grant"),
                true,
            ),
            ("Grove Energy", "grove.example", 76, "Atlanta", None, false),
            (
                "Harbor Robotics",
                "harbor.example",
                196,
                "Pittsburgh",
                Some("Alex Rivera"),
                true,
            ),
            (
                "Indigo Cloud",
                "indigo.example",
                67,
                "Raleigh",
                Some("Maya Chen"),
                true,
            ),
            (
                "Juniper Foods",
                "juniper.example",
                340,
                "Minneapolis",
                None,
                false,
            ),
            (
                "Kite Analytics",
                "kite.example",
                42,
                "New York",
                Some("Theo Grant"),
                false,
            ),
            (
                "Lumen Design",
                "lumen.example",
                24,
                "Los Angeles",
                Some("Alex Rivera"),
                true,
            ),
        ];
        let companies: Vec<Company> = rows
            .into_iter()
            .enumerate()
            .map(|(i, (name, domain, employees, city, owner, icp))| Company {
                id: format!("company-{:02}", i + 1),
                name: name.into(),
                domain: domain.into(),
                employees,
                city: city.into(),
                owner: owner.map(str::to_string),
                icp,
                version: 1,
            })
            .collect();
        // Related fixture records remain stable across company renames.
        let timelines = companies.iter().map(|company| {
            let id = &company.id;
            (id.clone(), json!({"partial":false,"events":[
                {"id":format!("{id}-task"),"at":"2026-10-27 11:00","event":{"tag":"Task","value":{"id":format!("{id}-task"),"title":format!("Follow up with {}",company.name)}}},
                {"id":format!("{id}-note"),"at":"2026-10-26 14:30","event":{"tag":"Note","value":{"id":format!("{id}-note"),"title":"Discovery call","body":format!("Discussed the next steps with {}. Synthetic local note.",company.name)}}},
                {"id":format!("{id}-created"),"at":"2026-10-25 09:00","event":{"tag":"Created","value":null}}
            ]}))
        }).collect();
        Self {
            p7: Default::default(),
            p8: Default::default(),
            wire: super::wire_fixture::Store::default(),
            opportunities: Default::default(),
            people: Default::default(),
            deleted: Default::default(),
            next_company: companies.len() as u64 + 1,
            companies,
            timelines,
        }
    }
}
impl Fixture {
    /// Executes strictly read-only `/demo-api/*` fixture operations through an
    /// immutable borrow so SSR cannot mutate shared fixture state even if a
    /// query declaration binds to a mutating endpoint path.
    pub fn query_readonly(&self, path: &str, body: &[u8]) -> Result<Value, u16> {
        if path == "/demo-api/document_load" {
            return super::document_fixture::call(body);
        }
        if path == "/demo-api/document" {
            if let Ok(val) = serde_json::from_slice::<Value>(body)
                && val.get("revision").is_some()
            {
                return super::document_fixture::interaction_document(body);
            }
            return super::document_fixture::call(body);
        }
        if path == "/demo-api/review_version" {
            return super::document_fixture::review_version(body);
        }
        if path.starts_with("/demo-api/p8_") {
            return self
                .p8
                .query_readonly(path, serde_json::from_slice(body).map_err(|_| 400u16)?);
        }
        if path.starts_with("/demo-api/p7_")
            || path.starts_with("/demo-api/p9_delete_")
            || path == "/demo-api/p9_update_member"
        {
            return self
                .p7
                .query_readonly(path, serde_json::from_slice(body).map_err(|_| 400u16)?);
        }
        if path.starts_with("/demo-api/p5_") {
            return super::query_fixture::call(path, body);
        }
        match path {
            "/demo-api/list_opportunities"
            | "/demo-api/opportunity_board"
            | "/demo-api/get_opportunity"
            | "/demo-api/opportunity_timeline"
            | "/demo-api/create_opportunity"
            | "/demo-api/update_opportunity"
            | "/demo-api/move_opportunity"
            | "/demo-api/delete_opportunity"
            | "/demo-api/restore_opportunity" => self.opportunities.query_readonly(path, body),
            "/demo-api/person_choices" | "/demo-api/person_labels" => {
                super::references::query(body, self.people.choices(), path.ends_with("labels"))
            }
            "/demo-api/member_choices" | "/demo-api/member_labels" => super::references::query(
                body,
                super::references::members(),
                path.ends_with("labels"),
            ),
            "/demo-api/list_people"
            | "/demo-api/delete_person"
            | "/demo-api/restore_person"
            | "/demo-api/get_person"
            | "/demo-api/create_person"
            | "/demo-api/update_person"
            | "/demo-api/person_timeline" => self.people.query_readonly(path, body),
            "/demo-api/company_choices" | "/demo-api/company_labels" => super::references::query(
                body,
                self.companies
                    .iter()
                    .filter(|c| !self.deleted.contains(&c.id))
                    .map(|c| super::references::Choice {
                        id: c.id.clone(),
                        name: c.name.clone(),
                    })
                    .collect(),
                path.ends_with("labels"),
            ),
            "/demo-api/list_companies" => {
                let q: Query = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if q.search == "__error__" {
                    return Err(503);
                }
                if q.search == "__invalid__" {
                    return Ok(json!({"items":"bad","next":null,"total":1}));
                }
                let mut rows: Vec<_> = self
                    .companies
                    .iter()
                    .filter(|c| !self.deleted.contains(&c.id))
                    .filter(|c| {
                        (q.search.starts_with("__")
                            || c.name.to_lowercase().contains(&q.search.to_lowercase())
                            || c.domain.contains(&q.search.to_lowercase()))
                            && (!q.icp || c.icp)
                    })
                    .cloned()
                    .collect();
                match q.sort.as_str() {
                    "name" => rows.sort_by(|a, b| a.name.cmp(&b.name)),
                    "employees" => rows.sort_by_key(|c| std::cmp::Reverse(c.employees)),
                    _ => return Err(400),
                }
                let total = rows.len();
                let start = q.offset as usize;
                let mut items: Vec<_> = rows.into_iter().skip(start).take(5).collect();
                if q.search == "__duplicate__" && items.len() > 1 {
                    items[1].id = items[0].id.clone();
                }
                Ok(
                    json!({"items":items,"total":total,"next":if start+5<total{Some(start+5)}else{None}}),
                )
            }
            "/demo-api/get_company" => {
                let q: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                self.companies
                    .iter()
                    .find(|c| c.id == q.id && !self.deleted.contains(&c.id))
                    .map(|c| json!(c))
                    .ok_or(404)
            }
            "/demo-api/company_timeline" => {
                let q: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if self.deleted.contains(&q.id) {
                    return Err(404);
                }
                self.timelines.get(&q.id).cloned().ok_or(404)
            }
            "/demo-api/delete_company"
            | "/demo-api/restore_company"
            | "/demo-api/create_company"
            | "/demo-api/update_company" => Err(405),
            _ => Err(404),
        }
    }

    pub fn call(&mut self, path: &str, body: &[u8]) -> Result<Value, u16> {
        if matches!(
            path,
            "/demo-api/document_load"
                | "/demo-api/document"
                | "/demo-api/review_version"
                | "/demo-api/person_choices"
                | "/demo-api/person_labels"
                | "/demo-api/member_choices"
                | "/demo-api/member_labels"
                | "/demo-api/company_choices"
                | "/demo-api/company_labels"
                | "/demo-api/list_companies"
                | "/demo-api/get_company"
                | "/demo-api/company_timeline"
        ) || path.starts_with("/demo-api/p5_")
        {
            return self.query_readonly(path, body);
        }
        if path.starts_with("/demo-api/p8_") {
            return self
                .p8
                .call(path, serde_json::from_slice(body).map_err(|_| 400u16)?);
        }
        if path.starts_with("/demo-api/p7_")
            || path.starts_with("/demo-api/p9_delete_")
            || path == "/demo-api/p9_update_member"
        {
            return self
                .p7
                .call(path, serde_json::from_slice(body).map_err(|_| 400u16)?);
        }
        match path {
            "/demo-api/list_opportunities"
            | "/demo-api/opportunity_board"
            | "/demo-api/get_opportunity"
            | "/demo-api/opportunity_timeline"
            | "/demo-api/create_opportunity"
            | "/demo-api/update_opportunity"
            | "/demo-api/move_opportunity"
            | "/demo-api/delete_opportunity"
            | "/demo-api/restore_opportunity" => {
                self.opportunities
                    .call(path, body, &self.companies, &self.people)
            }
            "/demo-api/list_people"
            | "/demo-api/delete_person"
            | "/demo-api/restore_person"
            | "/demo-api/get_person"
            | "/demo-api/create_person"
            | "/demo-api/update_person"
            | "/demo-api/person_timeline" => self.people.call(path, body, &self.companies),
            "/demo-api/delete_company" | "/demo-api/restore_company" => {
                let q: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let Some(row) = self.companies.iter_mut().find(|c| c.id == q.id) else {
                    return Ok(json!({"tag":"Missing","value":null}));
                };
                let deleting = path == "/demo-api/delete_company";
                if deleting == self.deleted.contains(&q.id) {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
                let version = row.version.checked_add(1).ok_or(409u16)?;
                if deleting {
                    self.deleted.insert(q.id.clone());
                } else {
                    self.deleted.remove(&q.id);
                }
                row.version = version;
                Ok(json!({"tag":"Applied","value":{"id": q.id}}))
            }
            "/demo-api/create_company" => {
                let input: NewCompany = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if input.name.trim().is_empty()
                    || input.name.len() > 120
                    || input.domain.len() > 200
                    || input.city.len() > 120
                    || input.employees > 1_000_000
                {
                    return Err(422);
                }
                let company = Company {
                    id: format!("company-{:02}", self.next_company),
                    name: input.name,
                    domain: input.domain,
                    employees: input.employees,
                    city: input.city,
                    owner: None,
                    icp: input.icp,
                    version: 1,
                };
                self.next_company = self.next_company.checked_add(1).ok_or(409u16)?;
                self.timelines.insert(company.id.clone(), json!({"partial": false, "events": [
                    {"id":format!("{}-created",company.id),"at":"2026-10-28 09:00","event":{"tag":"Created","value":null}}
                ]}));
                self.companies.push(company.clone());
                Ok(json!(company))
            }
            "/demo-api/update_company" => {
                let mut value: Company = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if self.deleted.contains(&value.id) {
                    return Err(404);
                }
                if value.name.trim().is_empty()
                    || value.name.len() > 120
                    || value.domain.len() > 200
                    || value.city.len() > 120
                    || value.employees > 1_000_000
                {
                    return Err(422);
                }
                let row = self
                    .companies
                    .iter_mut()
                    .find(|c| c.id == value.id)
                    .ok_or(404u16)?;
                if row.version != value.version {
                    return Err(409);
                }
                value.version += 1;
                *row = value.clone();
                Ok(json!(value))
            }
            _ => Err(404),
        }
    }
}

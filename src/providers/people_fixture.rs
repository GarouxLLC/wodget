//! Synthetic People data and bounded company-label projections, not server authorization.
use super::fixture::Company;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonInput {
    first_name: String,
    last_name: String,
    email: Option<String>,
    phone: Option<String>,
    job_title: Option<String>,
    city: Option<String>,
    linkedin_url: Option<String>,
    company_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Person {
    id: String,
    #[serde(flatten)]
    fields: PersonInput,
    created_at: String,
    version: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    search: String,
    sort: String,
    offset: u32,
    city: String,
    company_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
pub(super) struct People {
    rows: Vec<Person>,
    deleted: BTreeSet<String>,
    next: u64,
    timelines: BTreeMap<String, Value>,
}
impl Default for People {
    fn default() -> Self {
        let rows: Vec<_> = [
            ("Avery", "Stone"),
            ("Blair", "Chen"),
            ("Casey", "Morgan"),
            ("Devon", "Reed"),
            ("Ellis", "Park"),
            ("Finley", "Brooks"),
            ("Harper", "Lane"),
            ("Jordan", "Vale"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (first, last))| Person {
            id: format!("person-{:02}", i + 1),
            created_at: "2026-10-25T09:00:00Z".into(),
            version: 1,
            fields: PersonInput {
                first_name: first.into(),
                last_name: last.into(),
                email: Some(format!(
                    "{}.{}@example.test",
                    first.to_lowercase(),
                    last.to_lowercase()
                )),
                phone: None,
                job_title: Some(
                    if i % 2 == 0 {
                        "Director"
                    } else {
                        "Operations lead"
                    }
                    .into(),
                ),
                city: Some(if i % 2 == 0 { "Boston" } else { "Denver" }.into()),
                linkedin_url: None,
                company_id: if i == 7 {
                    None
                } else {
                    Some(format!("company-{:02}", i % 3 + 1))
                },
            },
        })
        .collect();
        let timelines = rows
            .iter()
            .map(|p| (p.id.clone(), timeline(&p.id, &p.created_at)))
            .collect();
        Self {
            deleted: BTreeSet::new(),
            next: rows.len() as u64 + 1,
            rows,
            timelines,
        }
    }
}
fn timeline(id: &str, at: &str) -> Value {
    json!({"partial":false,"events":[{"id":format!("{id}-created"),"at":at,"event":{"tag":"Created","value":null}}]})
}
fn validate(input: &PersonInput, companies: &[Company]) -> Result<(), u16> {
    if [&input.first_name, &input.last_name]
        .iter()
        .any(|s| s.trim().is_empty() || s.len() > 200)
        || [
            &input.email,
            &input.phone,
            &input.job_title,
            &input.city,
            &input.linkedin_url,
        ]
        .into_iter()
        .flatten()
        .any(|s| s.len() > 4096)
        || input
            .email
            .as_ref()
            .is_some_and(|s| !s.contains('@') || s.chars().any(char::is_whitespace))
    {
        return Err(422);
    }
    if input
        .company_id
        .as_ref()
        .is_some_and(|id| !companies.iter().any(|c| &c.id == id))
    {
        return Err(422);
    }
    Ok(())
}
impl People {
    pub(super) fn exists(&self, id: &str) -> bool {
        self.rows.iter().any(|p| p.id == id)
    }
    pub(super) fn choices(&self) -> Vec<super::references::Choice> {
        self.rows
            .iter()
            .filter(|p| !self.deleted.contains(&p.id))
            .map(|p| super::references::Choice {
                id: p.id.clone(),
                name: format!("{} {}", p.fields.first_name, p.fields.last_name),
            })
            .collect()
    }
    pub(super) fn query_readonly(&self, path: &str, body: &[u8]) -> Result<Value, u16> {
        match path {
            "/demo-api/list_people" => {
                let q: Query = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if q.search.len() > 4096 || q.city.len() > 4096 {
                    return Err(422);
                }
                let search = q.search.to_lowercase();
                let mut rows: Vec<_> = self
                    .rows
                    .iter()
                    .filter(|p| !self.deleted.contains(&p.id))
                    .filter(|p| {
                        let f = &p.fields;
                        (format!(
                            "{} {} {}",
                            f.first_name,
                            f.last_name,
                            f.email.as_deref().unwrap_or("")
                        )
                        .to_lowercase()
                        .contains(&search))
                            && (q.city.is_empty()
                                || f.city
                                    .as_ref()
                                    .is_some_and(|c| c.eq_ignore_ascii_case(&q.city)))
                            && (q.company_id.is_none() || q.company_id == f.company_id)
                    })
                    .collect();
                match q.sort.as_str() {
                    "first_name" => rows.sort_by(|a, b| {
                        (&a.fields.first_name, &a.id).cmp(&(&b.fields.first_name, &b.id))
                    }),
                    "last_name" => rows.sort_by(|a, b| {
                        (&a.fields.last_name, &a.id).cmp(&(&b.fields.last_name, &b.id))
                    }),
                    _ => return Err(400),
                }
                let total = rows.len();
                let start = q.offset as usize;
                Ok(
                    json!({"items":rows.into_iter().skip(start).take(5).collect::<Vec<_>>(),"total":total,"next":if start+5<total{Some(start+5)}else{None}}),
                )
            }
            "/demo-api/get_person" | "/demo-api/person_timeline" => {
                let input: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                if self.deleted.contains(&input.id) {
                    return Err(404);
                }
                if path == "/demo-api/person_timeline" {
                    self.timelines.get(&input.id).cloned().ok_or(404)
                } else {
                    self.rows
                        .iter()
                        .find(|p| p.id == input.id)
                        .map(|p| json!(p))
                        .ok_or(404)
                }
            }
            "/demo-api/delete_person"
            | "/demo-api/restore_person"
            | "/demo-api/create_person"
            | "/demo-api/update_person" => Err(405),
            _ => Err(404),
        }
    }
    pub(super) fn call(
        &mut self,
        path: &str,
        body: &[u8],
        companies: &[Company],
    ) -> Result<Value, u16> {
        match path {
            "/demo-api/list_people" | "/demo-api/get_person" | "/demo-api/person_timeline" => {
                self.query_readonly(path, body)
            }
            "/demo-api/delete_person" | "/demo-api/restore_person" => {
                let input: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let Some(row) = self.rows.iter_mut().find(|p| p.id == input.id) else {
                    return Ok(json!({"tag":"Missing","value":null}));
                };
                let deleting = path == "/demo-api/delete_person";
                if deleting == self.deleted.contains(&input.id) {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
                let version = row.version.checked_add(1).ok_or(409u16)?;
                if deleting {
                    self.deleted.insert(input.id.clone());
                } else {
                    self.deleted.remove(&input.id);
                }
                row.version = version;
                Ok(json!({"tag":"Applied","value":{"id":input.id}}))
            }
            "/demo-api/create_person" => {
                let fields: PersonInput = serde_json::from_slice(body).map_err(|_| 400u16)?;
                validate(&fields, companies)?;
                let person = Person {
                    id: format!("person-{:02}", self.next),
                    fields,
                    created_at: "2026-10-28T09:00:00Z".into(),
                    version: 1,
                };
                self.next = self.next.checked_add(1).ok_or(409u16)?;
                self.timelines
                    .insert(person.id.clone(), timeline(&person.id, &person.created_at));
                self.rows.push(person.clone());
                Ok(json!(person))
            }
            "/demo-api/update_person" => {
                // Flattened input is checked explicitly: serde flatten cannot combine
                // deny_unknown_fields on both the envelope and nested structure.
                let value: Value = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let keys = [
                    "id",
                    "first_name",
                    "last_name",
                    "email",
                    "phone",
                    "job_title",
                    "city",
                    "linkedin_url",
                    "company_id",
                    "created_at",
                    "version",
                ];
                let object = value.as_object().ok_or(400u16)?;
                if object.len() != keys.len() || object.keys().any(|k| !keys.contains(&k.as_str()))
                {
                    return Err(400);
                }
                let mut value: Person = serde_json::from_value(value).map_err(|_| 400u16)?;
                if self.deleted.contains(&value.id) {
                    return Err(404);
                }
                validate(&value.fields, companies)?;
                let row = self
                    .rows
                    .iter_mut()
                    .find(|p| p.id == value.id)
                    .ok_or(404u16)?;
                if row.version != value.version {
                    return Err(409);
                }
                if row.created_at != value.created_at {
                    return Err(422);
                }
                value.version = value.version.checked_add(1).ok_or(409u16)?;
                *row = value.clone();
                Ok(json!(value))
            }
            _ => Err(404),
        }
    }
}

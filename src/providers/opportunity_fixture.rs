//! Synthetic opportunities. Exact decimal arithmetic stays in the Rust provider.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum StageName {
    New,
    Screening,
    Meeting,
    Proposal,
    Customer,
    Lost,
}
const STAGES: [StageName; 6] = [
    StageName::New,
    StageName::Screening,
    StageName::Meeting,
    StageName::Proposal,
    StageName::Customer,
    StageName::Lost,
];
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    tag: StageName,
    value: (),
}
impl From<StageName> for Stage {
    fn from(tag: StageName) -> Self {
        Self { tag, value: () }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    amount: Option<String>,
    close_date: Option<String>,
    stage: Stage,
    company_id: Option<String>,
    point_of_contact_id: Option<String>,
    owner_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Row {
    id: String,
    #[serde(flatten)]
    fields: Input,
    created_at: String,
    version: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    search: String,
    company_id: Option<String>,
    point_of_contact_id: Option<String>,
    owner_id: Option<String>,
    amount_min: Option<String>,
    amount_max: Option<String>,
    date_min: Option<String>,
    date_max: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    filter: Filter,
    stage: Option<Stage>,
    sort: String,
    offset: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    new: u32,
    screening: u32,
    meeting: u32,
    proposal: u32,
    customer: u32,
    lost: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardQuery {
    filter: Filter,
    limits: Limits,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    id: String,
    expected: Stage,
    to: Stage,
    before: Option<String>,
    order_revision: u32,
}
pub(super) struct Opportunities {
    rows: Vec<Row>,
    deleted: BTreeSet<String>,
    next: u64,
    revision: u32,
}
impl Default for Opportunities {
    fn default() -> Self {
        let rows = (0..40)
            .map(|i| Row {
                id: format!("opportunity-{:02}", i + 1),
                created_at: "2026-10-28T09:00:00Z".into(),
                version: 1,
                fields: Input {
                    name: if i == 0 {
                        "Aster expansion".into()
                    } else {
                        format!("Pipeline project {:02}", i + 1)
                    },
                    amount: if i == 29 {
                        Some("9007199254740991.99".into())
                    } else if i % 7 == 1 {
                        None
                    } else {
                        Some(format!("{}.01", (i + 1) * 1250))
                    },
                    close_date: Some(format!("2026-11-{:02}", i % 28 + 1)),
                    stage: STAGES[if i < 30 { 0 } else { (i - 30) / 2 + 1 }].into(),
                    company_id: Some(format!("company-{:02}", i % 3 + 1)),
                    point_of_contact_id: Some(format!("person-{:02}", i % 8 + 1)),
                    owner_id: Some(format!("member-{:02}", i % 3 + 1)),
                },
            })
            .collect();
        Self {
            rows,
            deleted: BTreeSet::new(),
            next: 41,
            revision: 1,
        }
    }
}
fn money(value: &str) -> Result<i128, u16> {
    let (negative, value) = value
        .strip_prefix('-')
        .map_or((false, value), |s| (true, s));
    let (whole, fraction) = value.split_once('.').ok_or(422u16)?;
    if whole.is_empty()
        || whole.len() > 16
        || (whole.len() > 1 && whole.starts_with('0'))
        || fraction.len() != 2
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(422);
    }
    let cents = whole.parse::<i128>().map_err(|_| 422u16)? * 100
        + fraction.parse::<i128>().map_err(|_| 422u16)?;
    Ok(if negative { -cents } else { cents })
}
fn decimal(cents: i128) -> String {
    format!(
        "{}{}.{:02}",
        if cents < 0 { "-" } else { "" },
        cents.abs() / 100,
        cents.abs() % 100
    )
}
fn date(value: &str) -> Result<(), u16> {
    let b = value.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || b.iter()
            .enumerate()
            .any(|(i, c)| i != 4 && i != 7 && !c.is_ascii_digit())
    {
        return Err(422);
    }
    let year = value[..4].parse::<u32>().map_err(|_| 422u16)?;
    let month = value[5..7].parse::<usize>().map_err(|_| 422u16)?;
    let day = value[8..].parse::<u32>().map_err(|_| 422u16)?;
    let days = [
        31,
        if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) {
            29
        } else {
            28
        },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year == 0 || !(1..=12).contains(&month) || day == 0 || day > days[month - 1] {
        return Err(422);
    }
    Ok(())
}
fn validate(
    fields: &Input,
    companies: &[super::fixture::Company],
    people: &super::people_fixture::People,
) -> Result<(), u16> {
    if fields.name.trim().is_empty() || fields.name.len() > 2000 {
        return Err(422);
    }
    if let Some(value) = &fields.amount {
        money(value)?;
    }
    if let Some(value) = &fields.close_date {
        date(value)?;
    }
    if fields
        .company_id
        .as_ref()
        .is_some_and(|id| !companies.iter().any(|c| &c.id == id))
        || fields
            .point_of_contact_id
            .as_ref()
            .is_some_and(|id| !people.exists(id))
        || fields
            .owner_id
            .as_ref()
            .is_some_and(|id| !super::references::members().iter().any(|m| &m.id == id))
    {
        return Err(422);
    }
    Ok(())
}
impl Opportunities {
    fn filtered(&self, f: &Filter) -> Result<Vec<&Row>, u16> {
        if f.search.len() > 4096
            || [&f.company_id, &f.point_of_contact_id, &f.owner_id]
                .into_iter()
                .flatten()
                .any(|s| s.len() > 4096)
        {
            return Err(422);
        }
        let min = f.amount_min.as_deref().map(money).transpose()?;
        let max = f.amount_max.as_deref().map(money).transpose()?;
        for d in [&f.date_min, &f.date_max].into_iter().flatten() {
            date(d)?;
        }
        if min.zip(max).is_some_and(|(a, b)| a > b)
            || f.date_min
                .as_ref()
                .zip(f.date_max.as_ref())
                .is_some_and(|(a, b)| a > b)
        {
            return Err(422);
        }
        let search = f.search.to_lowercase();
        Ok(self
            .rows
            .iter()
            .filter(|r| {
                let v = &r.fields;
                let amount = v
                    .amount
                    .as_deref()
                    .map(|v| money(v).expect("validated fixture amount"));
                !self.deleted.contains(&r.id)
                    && v.name.to_lowercase().contains(&search)
                    && f.company_id
                        .as_ref()
                        .is_none_or(|id| Some(id) == v.company_id.as_ref())
                    && f.point_of_contact_id
                        .as_ref()
                        .is_none_or(|id| Some(id) == v.point_of_contact_id.as_ref())
                    && f.owner_id
                        .as_ref()
                        .is_none_or(|id| Some(id) == v.owner_id.as_ref())
                    && min.is_none_or(|min| amount.is_some_and(|a| a >= min))
                    && max.is_none_or(|max| amount.is_some_and(|a| a <= max))
                    && f.date_min
                        .as_ref()
                        .is_none_or(|d| v.close_date.as_ref().is_some_and(|v| v >= d))
                    && f.date_max
                        .as_ref()
                        .is_none_or(|d| v.close_date.as_ref().is_some_and(|v| v <= d))
            })
            .collect())
    }
    pub(super) fn query_readonly(&self, path: &str, body: &[u8]) -> Result<Value, u16> {
        match path {
            "/demo-api/list_opportunities" => {
                let q: Query = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let mut rows = self.filtered(&q.filter)?;
                rows.retain(|r| q.stage.is_none_or(|s| s == r.fields.stage));
                match q.sort.as_str() {
                    "name" => {
                        rows.sort_by(|a, b| (&a.fields.name, &a.id).cmp(&(&b.fields.name, &b.id)))
                    }
                    "stage" => rows.sort_by_key(|r| {
                        (STAGES.iter().position(|s| *s == r.fields.stage.tag), &r.id)
                    }),
                    _ => return Err(422),
                }
                let total = rows.len();
                let start = q.offset as usize;
                Ok(
                    json!({"items":rows.into_iter().skip(start).take(25).collect::<Vec<_>>(),"total":total,"next":if start+25<total{Some(start+25)}else{None}}),
                )
            }
            "/demo-api/opportunity_board" => {
                let q: BoardQuery = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let limits = [
                    q.limits.new,
                    q.limits.screening,
                    q.limits.meeting,
                    q.limits.proposal,
                    q.limits.customer,
                    q.limits.lost,
                ];
                if limits.iter().any(|n| !(1..=150).contains(n)) {
                    return Err(422);
                }
                let rows = self.filtered(&q.filter)?;
                let columns=STAGES.iter().zip(limits).map(|(stage,limit)|{
                    let cards:Vec<_>=rows.iter().copied().filter(|r|r.fields.stage.tag==*stage).collect();
                    let total=cards.len();let amount:i128=cards.iter().filter_map(|r|r.fields.amount.as_deref()).map(|m|money(m).unwrap()).sum();
                    json!({"stage":Stage::from(*stage),"total":total,"amount":decimal(amount),"more":total>limit as usize,"items":cards.into_iter().take(limit as usize).collect::<Vec<_>>()})
                }).collect::<Vec<_>>();
                Ok(json!({"revision":self.revision,"columns":columns}))
            }
            "/demo-api/get_opportunity" | "/demo-api/opportunity_timeline" => {
                let q: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let row = self
                    .rows
                    .iter()
                    .find(|r| r.id == q.id && !self.deleted.contains(&q.id))
                    .ok_or(404u16)?;
                if path.ends_with("timeline") {
                    Ok(
                        json!({"partial":false,"events":[{"id":format!("{}-created",row.id),"at":row.created_at,"event":{"tag":"Created","value":null}}]}),
                    )
                } else {
                    Ok(json!(row))
                }
            }
            "/demo-api/create_opportunity"
            | "/demo-api/update_opportunity"
            | "/demo-api/move_opportunity"
            | "/demo-api/delete_opportunity"
            | "/demo-api/restore_opportunity" => Err(405),
            _ => Err(404),
        }
    }
    pub(super) fn call(
        &mut self,
        path: &str,
        body: &[u8],
        companies: &[super::fixture::Company],
        people: &super::people_fixture::People,
    ) -> Result<Value, u16> {
        match path {
            "/demo-api/list_opportunities"
            | "/demo-api/opportunity_board"
            | "/demo-api/get_opportunity"
            | "/demo-api/opportunity_timeline" => self.query_readonly(path, body),
            "/demo-api/create_opportunity" => {
                let fields: Input = serde_json::from_slice(body).map_err(|_| 400u16)?;
                validate(&fields, companies, people)?;
                let row = Row {
                    id: format!("opportunity-{:02}", self.next),
                    fields,
                    created_at: "2026-10-28T09:00:00Z".into(),
                    version: 1,
                };
                self.next = self.next.checked_add(1).ok_or(409u16)?;
                self.revision = self.revision.checked_add(1).ok_or(409u16)?;
                self.rows.push(row.clone());
                Ok(json!(row))
            }
            "/demo-api/update_opportunity" => {
                let value: Value = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let keys = [
                    "id",
                    "name",
                    "amount",
                    "close_date",
                    "stage",
                    "company_id",
                    "point_of_contact_id",
                    "owner_id",
                    "created_at",
                    "version",
                ];
                let object = value.as_object().ok_or(400u16)?;
                if object.len() != keys.len() || object.keys().any(|k| !keys.contains(&k.as_str()))
                {
                    return Err(400);
                }
                let mut value: Row = serde_json::from_value(value).map_err(|_| 400u16)?;
                validate(&value.fields, companies, people)?;
                let row = self
                    .rows
                    .iter_mut()
                    .find(|r| r.id == value.id && !self.deleted.contains(&r.id))
                    .ok_or(404u16)?;
                if row.version != value.version {
                    return Err(409);
                }
                if row.created_at != value.created_at {
                    return Err(422);
                }
                value.version = value.version.checked_add(1).ok_or(409u16)?;
                self.revision = self.revision.checked_add(1).ok_or(409u16)?;
                *row = value.clone();
                Ok(json!(value))
            }
            "/demo-api/move_opportunity" => {
                let q: Move = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let Some(index) = self
                    .rows
                    .iter()
                    .position(|r| r.id == q.id && !self.deleted.contains(&r.id))
                else {
                    return Ok(json!({"tag":"Missing","value":null}));
                };
                if self.rows[index].fields.stage != q.expected || self.revision != q.order_revision
                {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
                if let Some(before) = &q.before
                    && (before == &q.id
                        || !self.rows.iter().any(|r| {
                            &r.id == before
                                && r.fields.stage == q.to
                                && !self.deleted.contains(&r.id)
                        }))
                {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
                let version = self.rows[index].version.checked_add(1).ok_or(409u16)?;
                let revision = self.revision.checked_add(1).ok_or(409u16)?;
                let mut row = self.rows.remove(index);
                row.version = version;
                row.fields.stage = q.to;
                let position = q
                    .before
                    .as_ref()
                    .and_then(|id| self.rows.iter().position(|r| &r.id == id))
                    .unwrap_or(self.rows.len());
                self.rows.insert(position, row.clone());
                self.revision = revision;
                Ok(json!({"tag":"Applied","value":{"row":row,"revision":revision}}))
            }
            "/demo-api/delete_opportunity" | "/demo-api/restore_opportunity" => {
                let q: Id = serde_json::from_slice(body).map_err(|_| 400u16)?;
                let Some(row) = self.rows.iter_mut().find(|r| r.id == q.id) else {
                    return Ok(json!({"tag":"Missing","value":null}));
                };
                let deleting = path == "/demo-api/delete_opportunity";
                if deleting == self.deleted.contains(&q.id) {
                    return Ok(json!({"tag":"Conflict","value":null}));
                }
                let version = row.version.checked_add(1).ok_or(409u16)?;
                self.revision = self.revision.checked_add(1).ok_or(409u16)?;
                if deleting {
                    self.deleted.insert(q.id.clone());
                } else {
                    self.deleted.remove(&q.id);
                }
                row.version = version;
                Ok(json!({"tag":"Applied","value":{"id":q.id}}))
            }
            _ => Err(404),
        }
    }
}

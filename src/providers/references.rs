//! Bounded ID/name projections for synthetic reference pickers.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[derive(Clone, Serialize)]
pub(super) struct Choice {
    pub id: String,
    pub name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    search: String,
    selected: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ids {
    ids: Vec<String>,
}
pub(super) fn query(body: &[u8], mut rows: Vec<Choice>, labels: bool) -> Result<Value, u16> {
    rows.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    if labels {
        let input: Ids = serde_json::from_slice(body).map_err(|_| 400u16)?;
        if input.ids.len() > 1000 || input.ids.iter().any(|id| id.len() > 4096) {
            return Err(422);
        }
        let ids: std::collections::BTreeSet<_> = input.ids.into_iter().collect();
        rows.retain(|r| ids.contains(&r.id));
        return Ok(json!({"items":rows,"more":false}));
    }
    let input: Search = serde_json::from_slice(body).map_err(|_| 400u16)?;
    if input.search.len() > 4096 || input.selected.as_ref().is_some_and(|id| id.len() > 4096) {
        return Err(422);
    }
    let selected = rows
        .iter()
        .find(|r| Some(&r.id) == input.selected.as_ref())
        .cloned();
    let search = input.search.to_lowercase();
    rows.retain(|r| r.name.to_lowercase().contains(&search));
    let more = rows.len() > 20;
    rows.truncate(20);
    if let Some(selected) = selected
        && !rows.iter().any(|r| r.id == selected.id)
    {
        rows.push(selected)
    }
    Ok(json!({"items":rows,"more":more}))
}
pub(super) fn members() -> Vec<Choice> {
    ["Alex Morgan", "Maya Chen", "Theo Grant"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Choice {
            id: format!("member-{:02}", i + 1),
            name: name.into(),
        })
        .collect()
}

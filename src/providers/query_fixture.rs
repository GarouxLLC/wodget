//! Primitive, synthetic cursor reads for P5. Cursors are issued and interpreted
//! only here, never by the language runtime. No external backend claims or composite reads.
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    search: String,
    stage: String,
    sort: String,
    cursor: Option<String>,
    limit: usize,
}
pub fn call(path: &str, body: &[u8]) -> Result<Value, u16> {
    let companies = [
        "Aster Labs",
        "Beacon Works",
        "Cedar & Co",
        "Delta Systems",
        "Ember Studio",
        "Fern Analytics",
        "Grove Partners",
        "Harbor Data",
    ];
    if path == "/demo-api/p5_company" || path == "/demo-api/p5_person" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Key {
            id: String,
        }
        let key: Key = serde_json::from_slice(body).map_err(|_| 400u16)?;
        if path == "/demo-api/p5_person" {
            return ["Maya Chen", "Theo Grant", "Alex Rivera", "Sam Reed"]
                .iter()
                .enumerate()
                .find(|(i, _)| format!("p{}", i + 1) == key.id)
                .map(|(i, n)| json!({"id":format!("p{}",i+1),"label":n,"stage":""}))
                .ok_or(404);
        }
        return companies
            .iter()
            .enumerate()
            .find(|(i, _)| format!("c{}", i + 1) == key.id)
            .map(|(i, n)| json!({"id":format!("c{}",i+1),"label":n,"stage":""}))
            .ok_or(404);
    }
    let q: Query = serde_json::from_slice(body).map_err(|_| 400u16)?;
    if q.limit == 0 || q.limit > 20 || !["asc", "desc"].contains(&q.sort.as_str()) {
        return Err(400);
    }
    let mut rows: Vec<Value> = match path {
        "/demo-api/p5_companies" => companies
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"id":format!("c{}",i+1),"label":n,"stage":""}))
            .collect(),
        "/demo-api/p5_people" => ["Maya Chen", "Theo Grant", "Alex Rivera", "Sam Reed"]
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"id":format!("p{}",i+1),"label":n,"stage":""}))
            .collect(),
        "/demo-api/p5_stages" => {
            if !["new", "qualified", "proposal", "negotiation", "won", "lost"]
                .contains(&q.stage.as_str())
            {
                return Err(400);
            }
            (1..=4).map(|i|json!({"id":format!("{}-{i}",q.stage),"label":format!("{} opportunity {i}",q.stage),"stage":q.stage})).collect()
        }
        "/demo-api/p5_notes" => vec![
            json!({"id":format!("{}-note",q.search),"label":"Discovery call completed","stage":""}),
        ],
        "/demo-api/p5_tasks" => {
            if q.search == "c1" {
                return Err(503);
            }
            vec![json!({"id":format!("{}-task",q.search),"label":"Prepare proposal","stage":""})]
        }
        _ => return Err(404),
    };
    if path == "/demo-api/p5_companies" || path == "/demo-api/p5_people" {
        rows.retain(|r| {
            r["label"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(&q.search.to_lowercase())
        });
    }
    rows.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
    if q.sort == "desc" {
        rows.reverse();
    }
    let offset = match q.cursor.as_deref() {
        None => 0,
        Some("cursor-one") => 2,
        Some("cursor-two") => 4,
        Some("cursor-three") => 6,
        _ => return Err(400),
    };
    if q.limit != 2 {
        return Err(400);
    }
    let items: Vec<_> = rows.iter().skip(offset).take(q.limit).cloned().collect();
    let more = offset + q.limit < rows.len();
    let next = if more {
        Some(match offset {
            0 => "cursor-one",
            2 => "cursor-two",
            4 => "cursor-three",
            _ => return Err(400),
        })
    } else {
        None
    };
    Ok(json!({"items":items,"next":next,"more":more}))
}

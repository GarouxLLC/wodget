//! Deterministic owned form values. No browser, transport, clock or authority.
pub(crate) mod javascript;
pub(crate) mod language;
use serde_json::{Value, json};

pub fn initial(draft: Value, owner: u64) -> Value {
    let fields = draft.as_object().expect("checked record draft");
    let flags: serde_json::Map<String, Value> =
        fields.keys().map(|k| (k.clone(), json!(false))).collect();
    let versions: serde_json::Map<String, Value> =
        fields.keys().map(|k| (k.clone(), json!(0))).collect();
    json!({"draft":draft,"baseline":draft,"dirty":false,"dirty_fields":flags,"touched":flags,
        "submitted":false,"generation":0,"baseline_generation":0,"owner":owner,"epoch":0,
        "versions":versions,"accepted":-1,"server_issues":[]})
}
fn recompute(f: &mut Value) {
    let keys: Vec<_> = f["draft"].as_object().unwrap().keys().cloned().collect();
    let mut dirty = false;
    for k in keys {
        let changed = f["draft"][&k] != f["baseline"][&k];
        f["dirty_fields"][&k] = json!(changed);
        dirty |= changed;
    }
    f["dirty"] = json!(dirty);
}
pub fn edit(f: &Value, field: &str, value: Value) -> Value {
    assert!(f["draft"].get(field).is_some());
    let mut out = f.clone();
    out["generation"] = json!(f["generation"].as_u64().unwrap() + 1);
    out["versions"][field] = out["generation"].clone();
    out["draft"][field] = value;
    out["server_issues"] = json!([]);
    recompute(&mut out);
    out
}
pub fn capture(f: &Value) -> Value {
    json!({"draft":f["draft"],"baseline":f["baseline"],"owner":f["owner"],"epoch":f["epoch"],"generation":f["generation"],"versions":f["versions"]})
}
pub fn reset(f: &Value, draft: Value) -> Value {
    let mut out = initial(draft, f["owner"].as_u64().unwrap());
    out["epoch"] = json!(f["epoch"].as_u64().unwrap() + 1);
    out
}
pub fn accept(f: &Value, ticket: &Value, canonical: Value) -> Value {
    if f["owner"] != ticket["owner"]
        || f["epoch"] != ticket["epoch"]
        || ticket["generation"].as_i64().unwrap() <= f["accepted"].as_i64().unwrap()
    {
        return f.clone();
    }
    let mut out = f.clone();
    for k in canonical.as_object().unwrap().keys() {
        if f["versions"][k] == ticket["versions"][k] {
            out["draft"][k] = canonical[k].clone();
        }
    }
    out["baseline"] = canonical;
    out["baseline_generation"] = json!(f["baseline_generation"].as_u64().unwrap() + 1);
    out["accepted"] = ticket["generation"].clone();
    out["submitted"] = json!(false);
    out["server_issues"] = json!([]);
    recompute(&mut out);
    out
}

use wodget::check::Policy;
pub fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
pub fn source() -> String {
    let half = (0..500)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"app "Flatten" {{layout workspace;actor main {{
state rows:list<list<number>>=[[],[2,1],[2]];
state batches:list<list<number>>=[[{half}],[{half}]];
state values:list<number>=[];
action apply(){{set values=flatten(rows);}}
action boundary(){{set values=flatten(batches);}}
action overflow(){{set values=flatten([values,[9]]);}}
view{{<button class="apply" on:click={{apply()}}>Apply</button><button class="boundary" on:click={{boundary()}}>Boundary</button><button class="overflow" on:click={{overflow()}}>Overflow</button><p>{{length(values)}}</p>}}
}}}}"#
    )
}

use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};
pub const SOURCE: &str = include_str!("../../examples/ui-combobox/app.wodget");
pub fn refused_query_source() -> String {
    SOURCE
        .replace("state other_query:", "state observed:text=\"\";action external_query(){set other_query=\"Parent\";}state other_query:")
        .replace("set other_query = value;", "set observed = value;")
        .replace("<h1>", "<button class=\"external-query\" on:click={external_query()}>Parent query</button><p class=\"observed\">{observed}</p><h1>")
}
pub const SEARCH_SOURCE: &str = r#"app "Async combobox"{
 import {Combobox,Search,SearchDeadline} from "../../libraries/ui/combobox.wodget";
 import {SelectionItem} from "../../libraries/ui/selection.wodget";
 layout workspace;
 record Row{id:text;name:text;}record Tick{}
 capability search query(text)->list<Row>;capability alarm view(SearchDeadline)->Tick;
 actor main{uses search,alarm;
  use picker=Search<list<Row>>(2,150) lifetime actor{bind fetch=search;output query=query;output data=data;output pending=pending;output failure=error;output timer=deadline;output timer_enabled=timing;output generation=generation;action edit=edit;action settle=settle;action close=close;}
  state selected:option<text>=null;action choose(key:text){set selected=key;}
  view{<section class="paper"><Combobox types={text} items={map(value_or(data,[]),row=>SelectionItem<text>{key:row.id,label:row.name,disabled:false})} selected={selected} query={query} loading={pending} error={error} label="Search fruit" on:query_changed={edit(event)} on:chosen={choose(event)} on:closed={close()}></Combobox></section>
  {#if timing}<host capability="alarm" value={deadline} on:event={settle(generation)}></host>{/if}
  <p class="pending">{pending}</p><p class="generation">{generation}</p><button class="outside">Outside</button>}
 }
}"#;
pub fn search_policy() -> Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},
 "records":{"Row":{"id":"text","name":"text"},"Tick":{},"M$libraries/ui/combobox.wodget::SearchDeadline":{"milliseconds":"number","token":"text"}},
 "actors":{"main":{"reads":[],"uses":["search","alarm"]}},
 "operations":{"search":{"kind":"query","input":"text","output":{"list":{"record":"Row"}},"binding":"search"},"alarm":{"kind":"view","input":{"record":"M$libraries/ui/combobox.wodget::SearchDeadline"},"output":{"record":"Tick"},"binding":"alarm"}},
 "providers":{"search":{"transport":"json","path":"/demo-api/search"},"alarm":{"transport":"host","adapter":"timer_once"}}
 })).unwrap()
}
pub fn slow_policy() -> Policy {
    let mut value = serde_json::to_value(search_policy()).unwrap();
    value["operations"]["slow"] = serde_json::json!({"kind":"mutation","input":"text","output":{"list":{"record":"Row"}},"binding":"slow"});
    value["providers"]["slow"] = serde_json::json!({"transport":"json","path":"/demo-api/slow"});
    value["actors"]["main"]["uses"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("slow"));
    serde_json::from_value(value).unwrap()
}
pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/ui-combobox/policy.json")).unwrap();
    compile_policy(source, static_mode, &policy)
}
pub fn compile_policy(
    source: &str,
    static_mode: bool,
    policy: &Policy,
) -> Result<Artifacts, Diagnostic> {
    let sources = BTreeMap::from([
        ("examples/ui-combobox/app.wodget".into(), source.into()),
        (
            "libraries/ui/combobox.wodget".into(),
            include_str!("../../libraries/ui/combobox.wodget").into(),
        ),
        (
            "libraries/ui/selection.wodget".into(),
            include_str!("../../libraries/ui/selection.wodget").into(),
        ),
    ]);
    let linked = modules::link("examples/ui-combobox/app.wodget", &sources)?;
    let checked = linked.check_profile(policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}

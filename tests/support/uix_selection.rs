use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};

pub const SOURCE: &str = r#"app "Selection controller" {
 import {Selection, SelectionItem, SelectionMode, Retention, next_key, previous_key, selection_range, key_is} from "./selection.ifc";
 layout workspace;
 actor main {
  state rows:list<SelectionItem<text>>=[{key:"a",label:"Alpha",disabled:false},{key:"b",label:"Beta",disabled:true},{key:"c",label:"Charlie",disabled:false},{key:"d",label:"Delta",disabled:false}];
  use primary=Selection<text>() lifetime actor {
   output keys=selected; output count=count; output hidden_count=hidden; output options=options;
   output revision=revision; output range_anchor=anchor; output result=status;
   action configure=configure; action replace=replace; action toggle=toggle;
   action select_only=only; action clear=clear; action select_all=select_all; action range_select=range_select; action range_from=range_from;
  }
  use secondary=Selection<number>() lifetime actor {output count=other_count;action replace=other_replace;action toggle=other_toggle;}
  view {
   <button class="load" on:click={replace(rows)}>Load options</button>
   <button class="multiple" on:click={configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),3)}>Multiple retained</button>
   <button class="single" on:click={configure(SelectionMode::literal("single"),Retention::literal("visible_only"),1)}>Single visible</button>
   <button class="visible" on:click={configure(SelectionMode::literal("multiple"),Retention::literal("visible_only"),3)}>Multiple visible</button>
   <button class="limit" on:click={configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),2)}>Limit two</button>
   <button class="invalid-config" on:click={configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),0)}>Reject invalid maximum</button>
   <button class="a" on:click={toggle("a")}>Toggle A</button>
   <button class="b" on:click={toggle("b")}>Disabled B</button>
   <button class="c" on:click={toggle("c")}>Toggle C</button>
   <button class="d" on:click={toggle("d")}>Toggle D</button>
   <button class="missing" on:click={toggle("missing")}>Missing key</button>
   <button class="only" on:click={only("c")}>Only C</button>
   <button class="all" on:click={select_all()}>Select all loaded enabled</button>
   <button class="clear" on:click={clear()}>Clear</button>
   <button class="range" on:click={range_select("d",revision)}>Extend to D</button>
   <button class="range-from" on:click={range_from("a","d",revision)}>Range from active A</button>
   <button class="range-disabled" on:click={range_from("b","d",revision)}>Disabled anchor</button>
   <button class="back" on:click={range_select("a",revision)}>Extend to A</button>
   <button class="stale" on:click={range_select("d",0)}>Stale range</button>
   <button class="filter" on:click={replace(filter(rows,row=>row.key=="c"))}>Filter</button>
   <button class="reverse" on:click={replace(reverse(rows))}>Reorder</button>
   <button class="duplicate" on:click={replace([SelectionItem<text>{key:"a",label:"One",disabled:false},SelectionItem<text>{key:"a",label:"Two",disabled:false}])}>Reject duplicates</button>
   <button class="other-load" on:click={other_replace([SelectionItem<number>{key:7,label:"Seven",disabled:false}])}>Other load</button>
   <button class="other-toggle" on:click={other_toggle(7)}>Other toggle</button>
   <p class="keys">{#each selected as key key key}<span>{key}</span>{/each}</p>
   <p class="count">{count}</p><p class="hidden">{hidden}</p><p class="other-count">{other_count}</p>
   <p class="status">{text(status)}</p><p class="revision">{revision}</p><p class="anchor">{value_or(anchor, "none")}</p>
   <p class="navigation">{value_or(next_key::<text>(["a","c","d"],"a",false),"none")}|{value_or(next_key::<text>(["a","c","d"],"d",false),"none")}|{value_or(next_key::<text>(["a","c","d"],"d",true),"none")}|{value_or(previous_key::<text>(["a","c","d"],"a",true),"none")}|{value_or(next_key::<text>([],null,true),"none")}</p>
  }
 }
}"#;

pub fn compile(source: &str, static_mode: bool) -> Result<Artifacts, Diagnostic> {
    let sources = BTreeMap::from([
        ("app.ifc".into(), source.into()),
        (
            "selection.ifc".into(),
            include_str!("../../libraries/ui/selection.wodget").into(),
        ),
    ]);
    let linked = modules::link("app.ifc", &sources)?;
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let checked = linked.check_profile(&policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}

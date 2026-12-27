//! Synthetic, local-only workloads using the ordinary four control modules.
use std::collections::BTreeMap;
use wodget::{Diagnostic, artifacts::Artifacts, check::Policy, language::modules, web};

/// Every actor owns `types_per_actor` sets of all four controls. Types rotate
/// through text, number and five independent nominal enums across actors.
pub fn workload(actors: usize, types_per_actor: usize) -> (BTreeMap<String, String>, Policy) {
    let mut source = String::from(
        r#"app "Synthetic control workload" {
 import {Listbox} from "../../libraries/ui/listbox.wodget";
 import {Combobox} from "../../libraries/ui/combobox.wodget";
 import {Tabs} from "../../libraries/ui/tabs.wodget";
 import {MenuButton,MenuItem} from "../../libraries/ui/menu-button.wodget";
 import {SelectionItem} from "../../libraries/ui/selection.wodget";
 import {FocusInput,FocusReply} from "../../libraries/ui/focus.wodget";
 layout workspace;capability focus_input mutation(FocusInput)->FocusReply;
"#,
    );
    for index in 0..5 {
        source.push_str(&format!("type Key{index}=enum{{values:[\"a\",\"b\"];}};"));
    }
    let mut raw: serde_json::Value =
        serde_json::from_str(include_str!("../../examples/ui-tabs/policy.json")).unwrap();
    raw["actors"] = serde_json::json!({});
    for actor in 0..actors {
        raw["actors"][format!("actor{actor}")] =
            serde_json::json!({"reads":[],"uses":["focus_input"]});
        source.push_str(&format!("actor actor{actor}{{uses focus_input;action ignore(){{}}action focus(target:element_ref<focusable>){{let result=await focus_input(FocusInput{{target:target,prevent_scroll:true}});}}"));
        let mut view = String::new();
        for slot in 0..types_per_actor {
            let key_type = (actor + slot) % 7;
            let (ty, first, second): (String, String, String) = match key_type {
                0 => ("text".into(), "\"a\"".into(), "\"b\"".into()),
                1 => ("number".into(), "1".into(), "2".into()),
                n => (format!("Key{}", n - 2), "\"a\"".into(), "\"b\"".into()),
            };
            source.push_str(&format!(r#"
 state rows{slot}:list<SelectionItem<{ty}>>=[{{key:{first},label:"Alpha",disabled:false}},{{key:{second},label:"Beta",disabled:false}}];
 state selected{slot}:option<{ty}>={first};state keys{slot}:list<{ty}>=[{first}];state query{slot}:text="";state open{slot}:bool=false;
 action choose{slot}(key:{ty}){{set selected{slot}=key;set keys{slot}=[key];}}
 action tab{slot}(key:option<{ty}>){{set selected{slot}=key;}}
 action edit{slot}(value:text){{set query{slot}=value;}}
 action opened{slot}(value:bool){{set open{slot}=value;}}
"#));
            view.push_str(&format!(r#"<section class="controls">
 <Listbox types={{{ty}}} items={{rows{slot}}} selected={{keys{slot}}} range_anchor={{null}} label="List" on:chosen={{choose{slot}(event)}} on:toggled={{choose{slot}(event)}} on:extended={{ignore()}} on:all_requested={{ignore()}}></Listbox>
 <Combobox types={{{ty}}} items={{rows{slot}}} selected={{selected{slot}}} query={{query{slot}}} label="Combo" on:chosen={{choose{slot}(event)}} on:query_changed={{edit{slot}(event)}}></Combobox>
 <Tabs types={{{ty}}} items={{rows{slot}}} selected={{selected{slot}}} label="Tabs" on:changed={{tab{slot}(event)}} on:focus_requested={{focus(event)}}></Tabs>
 <MenuButton types={{{ty}}} items={{map(rows{slot},item=>MenuItem<{ty}>{{key:item.key,label:item.label,disabled:item.disabled,checked:null}})}} open={{open{slot}}} label="Menu" on:changed={{opened{slot}(event)}} on:chosen={{choose{slot}(event)}} on:focus_requested={{focus(event)}}></MenuButton>
 </section>"#));
        }
        source.push_str(&format!("view{{{view}}}}}"));
    }
    source.push('}');
    let mut sources = BTreeMap::from([("examples/scaling/app.ifc".into(), source)]);
    for (name, content) in [
        (
            "selection",
            include_str!("../../libraries/ui/selection.wodget"),
        ),
        ("listbox", include_str!("../../libraries/ui/listbox.wodget")),
        (
            "combobox",
            include_str!("../../libraries/ui/combobox.wodget"),
        ),
        ("tabs", include_str!("../../libraries/ui/tabs.wodget")),
        (
            "menu-button",
            include_str!("../../libraries/ui/menu-button.wodget"),
        ),
        ("focus", include_str!("../../libraries/ui/focus.wodget")),
    ] {
        sources.insert(format!("libraries/ui/{name}.wodget"), content.into());
    }
    (sources, serde_json::from_value(raw).unwrap())
}

pub fn compile(
    actors: usize,
    types_per_actor: usize,
    static_mode: bool,
) -> Result<Artifacts, Diagnostic> {
    let (sources, policy) = workload(actors, types_per_actor);
    let linked = modules::link("examples/scaling/app.ifc", &sources)?;
    let checked = linked.check_profile(&policy, web::profile::Profile::Uix1)?;
    if static_mode {
        web::static_execution::emit(&checked, None)
    } else {
        Ok(web::emit(&checked))
    }
}

pub fn observer_workload(bindings: usize, strings: usize, width: usize) -> (String, Policy) {
    let payload = serde_json::to_string(&vec!["x".repeat(width); strings]).unwrap();
    let mut source = format!(
        r#"app "Synthetic observation capacity"{{layout workspace;capability wait mutation(number)->number;actor main{{uses wait;
 state payload:list<text>={payload};state version:number=0;state mounted:bool=false;state history:text="";
 action start(){{set mounted=true;}}action advance(){{set version=version+1;}}action hide(){{set mounted=false;}}
 action seen(id:number,data:list<text>,stamp:number) lifetime actor{{if (id==0 && stamp==0){{let result=await wait(0);}}set history=history+text(id)+":"+text(stamp)+";";}}
 view{{<button class="start" on:click={{start()}}>Start</button><button class="advance" on:click={{advance()}}>Advance</button><button class="hide" on:click={{hide()}}>Hide</button><p class="history">{{history}}</p>{{#if mounted}}
"#
    );
    for binding in 0..bindings {
        source.push_str(&format!(
            "<p class=\"observer\" on:observe={{seen({binding},payload,version)}}>Observer</p>"
        ));
    }
    source.push_str("{/if}}}}");
    let policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["wait"]}},"operations":{"wait":{"kind":"mutation","input":"number","output":"number","binding":"wait"}},"providers":{"wait":{"transport":"json","path":"/wait"}}})).unwrap();
    (source, policy)
}

pub fn compile_observers(
    bindings: usize,
    strings: usize,
    width: usize,
) -> Result<Artifacts, Diagnostic> {
    let (source, policy) = observer_workload(bindings, strings, width);
    let program = wodget::parser::parse(&source)?;
    let checked = wodget::check::check_profile(&program, &policy, web::profile::Profile::Uix1)?;
    Ok(web::emit(&checked))
}

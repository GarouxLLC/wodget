use wodget::check::Policy;
pub fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
pub const SOURCE: &str = r#"app "Drag" {layout workspace;
style {.surface{display:flex;gap:12px;padding:12px;overflow:auto;width:650px;} .target{width:180px;min-height:150px;flex:0 0 180px;border:1px solid #888;padding:8px;} .preview{background:#fff;border:1px solid #333;padding:8px;} }
actor main {
 state visible:bool=true;state source:text="first";state disabled:bool=false;
 state count:number=0;state last:text="";
 action dropped(value:DropEvent){set count=count+1;set last=value.source+":"+value.target;}
 action hide(){set visible=false;}action show(){set visible=true;set source="first";set disabled=false;}
 action replace(){set source="changed";}action duplicate(){set source="second";}action disable(){set disabled=true;}
 view{
 <button class="hide" on:click={hide()}>Hide</button><button class="show" on:click={show()}>Show</button><button class="replace" on:click={replace()}>Replace ID</button><button class="duplicate" on:click={duplicate()}>Duplicate</button><button class="disable" on:click={disable()}>Disable</button>
 {#if visible}<div class="surface primary" data-drag-scope="true" data-drag-disabled={disabled} on:drop={dropped(event)}>
 <section class="target one" data-drop-target="one"><article class="preview" data-drag-preview="true"><button class="source" data-drag-source={source}>Move first</button><p>Card preview</p></article><button class="second" data-drag-source="second">Move second</button></section>
 <section class="target two" data-drop-target="two"><p>Second target</p></section><section class="target three" data-drop-target="three"><p>Third target</p></section>
 </div>{/if}
 <div class="surface other" data-drag-scope="true" on:drop={dropped(event)}><section class="target foreign" data-drop-target="foreign"><button class="foreign-source" data-drag-source="foreign">Foreign source</button></section></div>
 <p class="count">{count}</p><p class="last">{last}</p>
 }
}}
"#;

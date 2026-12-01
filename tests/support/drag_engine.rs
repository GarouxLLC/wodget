use wodget::check::Policy;
pub fn policy() -> Policy {
    super_policy()
}
fn super_policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}
pub const SOURCE: &str = r#"app "Typed drag" {layout workspace;
style {.surface{display:flex;gap:12px;padding:12px;overflow:auto;width:650px;} .target{width:180px;min-height:150px;flex:0 0 180px;border:1px solid #888;padding:8px;} .preview{background:#fff;border:1px solid #333;padding:8px;} }
actor main {
 state visible:bool=true;state label:text="First card";state payload:text="first";state allow:bool=true;state duplicate:bool=false;
 state count:number=0;state last:text="";
 interaction transfer {source text;target text;placement container;keyboard linear-horizontal;accept(item,destination)=allow && item!=destination;drop dropped;}
 action dropped(item:text,destination:text){set count=count+1;set last=item+":"+destination;}
 action hide(){set visible=false;}action change(){set payload="changed";}action deny(){set allow=false;}action duplicate_keys(){set duplicate=true;}action recover(){set duplicate=false;}
 view{
 <button class="hide" on:click={hide()}>Hide</button><button class="change" on:click={change()}>Change value</button><button class="deny" on:click={deny()}>Deny</button><button class="duplicate" on:click={duplicate_keys()}>Duplicate</button><button class="recover" on:click={recover()}>Recover</button>
 {#if visible}<div class="surface" drag:surface={transfer}>
 <section class="target one" drag:target={transfer} drag:key={"one"} drag:value={"one"} drag:label={"Inbox"}>
 <article class="preview" drag:preview="clone"><button class="source" drag:source={transfer} drag:key={"stable-key"} drag:value={payload} drag:label={label}>Move</button><p>Card preview</p></article>
 </section>
 <section class="target two" drag:target={transfer} drag:key={if duplicate then "one" else "two"} drag:value={"two"} drag:label={"Done"}><button class="after">Next focus</button></section>
 </div>{/if}<p class="count">{count}</p><p class="last">{last}</p>
 }
}}
"#;

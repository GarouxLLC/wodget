use wodget::check::Policy;
pub const SOURCE: &str = r#"app "Query families" {layout workspace;
 union Result {Applied(number);Denied;}
 capability read query(number)->number;
 capability child query(number)->number;
 capability audit query(number)->number;
 capability change mutation(number)->Result invalidates read when Applied;
 actor writer {uses change;
  state visible:bool=true;state done:number=0;
  action write(){let result=await change(1);set done=done+1;}
  action hide(){set visible=false;}
  view{{#if visible}<button class="write" on:click={write()}>Write</button>{/if}<button class="hide" on:click={hide()}>Hide</button>}
 }
 actor first {uses read,child,audit;
  state enabled:bool=false;
  resource base:number=read(0) when enabled;
  resource descendant:number=child(value_or(base.data,0)) when enabled;
  resource independent:number=audit(0) when enabled;
  action toggle(){set enabled=!enabled;}action reload(){refresh base;}
  view{<button class="enable-first" on:click={toggle()}>Toggle first</button><button class="reload-first" on:click={reload()}>Refresh</button><p class="first">{value_or(base.data,-1)}</p><p class="child">{value_or(descendant.data,-1)}</p>}
 }
 actor second {uses read;
  state enabled:bool=false;
  resource base:number=read(1) when enabled;
  action toggle(){set enabled=!enabled;}
  view{<button class="enable-second" on:click={toggle()}>Toggle second</button><p class="second">{value_or(base.data,-1)}</p>}
 }
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
      "schema_version":3,"data":{},"capabilities":{},"unions":{"Result":{"Applied":"number","Denied":null}},
      "actors":{"writer":{"reads":[],"uses":["change"]},"first":{"reads":[],"uses":["read","child","audit"]},"second":{"reads":[],"uses":["read"]}},
      "operations":{
       "read":{"kind":"query","input":"number","output":"number","binding":"read"},
       "child":{"kind":"query","input":"number","output":"number","binding":"child"},
       "audit":{"kind":"query","input":"number","output":"number","binding":"audit"},
       "change":{"kind":"mutation","input":"number","output":{"record":"Result"},"binding":"change","invalidates":[{"queries":["read"],"when":"Applied"}]}},
      "providers":{"read":{"transport":"json","path":"/demo-api/read"},"child":{"transport":"json","path":"/demo-api/child"},"audit":{"transport":"json","path":"/demo-api/audit"},"change":{"transport":"json","path":"/demo-api/change"}}
    })).unwrap()
}

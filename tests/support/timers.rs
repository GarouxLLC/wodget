use wodget::check::Policy;
pub const SOURCE: &str = r#"app "Owned timer" {layout workspace;
 record Deadline {milliseconds:number;token:text;}
 record Tick {}
 capability alarm view(Deadline)->Tick;
 actor main {uses alarm;
  state visible:bool=false;state token:text="first";state delay:number=80;state hits:number=0;state caption:text="initial";
  action show(){set visible=true;}action hide(){set visible=false;}
  action change(){set caption="changed";}action reset(){set token="second";}
  action tick(){set hits=hits+1;}
  view{<button class="show" on:click={show()}>Show</button><button class="hide" on:click={hide()}>Hide</button><button class="change" on:click={change()}>Change</button><button class="reset" on:click={reset()}>Reset</button><p class="hits">{hits}</p><p>{caption}</p>
   {#if visible}<host capability="alarm" value={Deadline {milliseconds:delay,token:token}} on:event={tick()}></host><aside>Mounted</aside>{/if}
  }
 }
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
      "schema_version":3,"data":{},"capabilities":{},
      "records":{"Deadline":{"milliseconds":"number","token":"text"},"Tick":{}},
      "actors":{"main":{"reads":[],"uses":["alarm"]}},
      "operations":{"alarm":{"kind":"view","input":{"record":"Deadline"},"output":{"record":"Tick"},"binding":"alarm"}},
      "providers":{"alarm":{"transport":"host","adapter":"timer_once"}}
    })).unwrap()
}

use wodget::check::Policy;
pub const SOURCE: &str = r#"app "Fresh updates" {layout workspace;
 record Model {count:number;caption:text;}
 capability echo mutation(number)->number;
 component Counter {
  state count:number=0;
  action increment(){update count using latest=>latest+1;}
  view{<button class="counter" on:click={increment()}>{count}</button>}
 }
 actor main {uses echo;
  state model:Model={count:0,caption:"unchanged"};
  state guard:number=0;
  state visible:bool=true;
  action merge(delta:number) concurrency parallel lifetime actor {
   let amount=await echo(delta);update model.count using latest=>latest+amount;
  }
  action twice() lifetime actor {
   update model.count using latest=>latest+1;
   let amount=await echo(5);update model.count using latest=>latest+amount;
  }
  action captured() lifetime actor {
   let amount=await echo(model.count);update model.count using latest=>latest+amount;
  }
  action guarded() lifetime actor {
   if(guard==0){let amount=await echo(2);update model.count using latest=>latest+amount;}
  }
  action replace() lifetime actor {let amount=await echo(99);set model.count=amount;}
  action scope_merge() {let amount=await echo(100);update model.count using latest=>latest+amount;}
  action increment(){update model.count using latest=>latest+1;}
  action change_guard(){set guard=1;}
  action hide(){set visible=false;}
  action invalid(){update model.count using latest=>latest/0;}
  view {
   <p class="count">{model.count}</p><p class="caption">{model.caption}</p>
   <button class="merge2" on:click={merge(2)}>Add two</button><button class="merge3" on:click={merge(3)}>Add three</button>
   <button class="twice" on:click={twice()}>Before and after</button>
   <button class="captured" on:click={captured()}>Captured</button><button class="guarded" on:click={guarded()}>Guarded</button>
   <button class="replace" on:click={replace()}>Replace</button><button class="increment" on:click={increment()}>Increment</button>
   <button class="change_guard" on:click={change_guard()}>Guard</button><button class="hide" on:click={hide()}>Hide</button>
   <button class="invalid" on:click={invalid()}>Invalid</button>
   {#if visible}<button class="scope_merge" on:click={scope_merge()}>Scoped</button>{/if}
   <Counter></Counter><Counter></Counter>
  }
 }
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
      "schema_version":3,"data":{},"capabilities":{},
      "actors":{"main":{"reads":[],"uses":["echo"]}},
      "operations":{"echo":{"kind":"mutation","input":"number","output":"number","binding":"echo"}},
      "providers":{"echo":{"transport":"json","path":"/demo-api/echo"}}
    }))
    .unwrap()
}

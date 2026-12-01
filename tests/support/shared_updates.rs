use wodget::check::Policy;
pub const SOURCE: &str = r#"app "Shared updates" {layout workspace;
 record Queue {count:number;items:list<number>;}
 data shared {queue:Queue={count:0,items:[]};}
 capability publish writes shared.queue;
 capability echo mutation(number)->number;
 actor first {reads shared;uses publish,echo;
  state visible:bool=true;state guard:number=0;
  action append(value:number) concurrency parallel lifetime actor {
   let result=await echo(value);invoke publish using current=>Queue {count:current.count+1,items:append(current.items,result)};
  }
  action captured() lifetime actor {let result=await echo(shared.queue.count);invoke publish using current=>Queue {count:current.count+1,items:append(current.items,result)};}
  action guarded() lifetime actor {if(guard==0){let result=await echo(7);invoke publish using current=>Queue {count:current.count+1,items:append(current.items,result)};}}
  action scoped() {let result=await echo(8);invoke publish using current=>Queue {count:current.count+1,items:append(current.items,result)};}
  action twice() lifetime actor {invoke publish using current=>Queue {count:current.count+1,items:append(current.items,10)};let result=await echo(11);invoke publish using current=>Queue {count:current.count+1,items:append(current.items,result)};}
  action hide(){set visible=false;}action change_guard(){set guard=1;}
  action invalid(){invoke publish using current=>Queue {count:current.count/0,items:current.items};}
  view{<button class="one" on:click={append(1)}>One</button><button class="two" on:click={append(2)}>Two</button><button class="captured" on:click={captured()}>Captured</button><button class="guarded" on:click={guarded()}>Guarded</button><button class="guard" on:click={change_guard()}>Guard</button><button class="twice" on:click={twice()}>Twice</button><button class="hide" on:click={hide()}>Hide</button><button class="invalid" on:click={invalid()}>Invalid</button>{#if visible}<button class="scoped" on:click={scoped()}>Scoped</button>{/if}}
 }
 actor second {reads shared;uses publish;
  action add(){invoke publish using current=>Queue {count:current.count+1,items:append(current.items,3)};}
  view{<button class="add" on:click={add()}>Add</button>}
 }
 actor reader {reads shared;view{<p class="count">{shared.queue.count}</p><p class="size">{length(shared.queue.items)}</p>}}
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
        "schema_version":3,
        "records":{"Queue":{"count":"number","items":{"list":"number"}}},
        "data":{"shared":{"fields":{"queue":{"record":"Queue"}}}},
        "capabilities":{"publish":{"store":"shared","field":"queue"}},
        "actors":{
            "first":{"reads":["shared"],"uses":["publish","echo"]},
            "second":{"reads":["shared"],"uses":["publish"]},
            "reader":{"reads":["shared"],"uses":[]}
        },
        "operations":{"echo":{"kind":"mutation","input":"number","output":"number","binding":"echo"}},
        "providers":{"echo":{"transport":"json","path":"/demo-api/echo"}}
    })).unwrap()
}

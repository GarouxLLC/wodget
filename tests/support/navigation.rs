use wodget::check::Policy;
pub const SOURCE: &str = r#"app "Navigation" { layout workspace;
 record Empty { }
 record Id { id:text; }
 record Search { category:text; q:option<text>; page:option<number>; archived:option<bool>; }
 union Route { Home; Item(Id); New; Search(Search); }
 record Location { route:option<Route>; }
 capability observe stream(Empty) -> Location;
 capability go mutation(Route) -> Location;
 capability replace mutation(Route) -> Location;
 fn title(route:Route)->text = match(route){Home=>"home"; Item(id)=>id.id; New=>"new"; Search(s)=>value_or(s.q,"empty");};
 actor main { uses observe,go,replace;
  resource location:Location=observe(Empty {});
  derive current:Route=value_or(value_or(location.data,Location {route:null}).route,Route::Home());
  action item() lifetime actor {await go(Route::Item(Id {id:"a/b %☃"}));}
  action search() lifetime actor {await go(Route::Search(Search {category:"all",q:"x y&?",page:2,archived:false}));}
  action home() lifetime actor {await replace(Route::Home());}
  action collision() lifetime actor {await go(Route::Item(Id {id:"new"}));}
  view {<button on:click={item()}>Item</button><button on:click={search()}>Search</button><button on:click={home()}>Replace</button><button on:click={collision()}>Collision</button><p class="route">{title(current)}</p>}
 }
}"#;
pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
        "schema_version":3,"data":{},"capabilities":{},
        "records":{"Empty":{},"Id":{"id":"text"},"Search":{"category":"text","q":{"option":"text"},"page":{"option":"number"},"archived":{"option":"bool"}},"Location":{"route":{"option":{"record":"Route"}}}},
        "unions":{"Route":{"Home":null,"Item":{"record":"Id"},"New":null,"Search":{"record":"Search"}}},
        "actors":{"main":{"reads":[],"uses":["observe","go","replace"]}},
        "operations":{
            "observe":{"kind":"stream","input":{"record":"Empty"},"output":{"record":"Location"},"binding":"observe"},
            "go":{"kind":"mutation","input":{"record":"Route"},"output":{"record":"Location"},"binding":"go"},
            "replace":{"kind":"mutation","input":{"record":"Route"},"output":{"record":"Location"},"binding":"replace"}
        },
        "providers":([("observe","history_watch"),("go","history_push"),("replace","history_replace")].into_iter().map(|(name,adapter)| (name,serde_json::json!({"transport":"host","adapter":adapter,"configuration":{"routes":{"Home":{"path":"/"},"Item":{"path":"/items/:id"},"New":{"path":"/items/new"},"Search":{"path":"/search/:category","query":{"q":"q","page":"page","archived":"archived"}}}}}))).collect::<std::collections::BTreeMap<_,_>>())
    })).unwrap()
}

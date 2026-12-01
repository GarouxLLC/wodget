use wodget::check::Policy;

pub fn event_payload(expression: &str) -> (String, Policy) {
    let (source, policy) = fixture("canvas_points");
    let source = source
        .replace("state count:number=0;", "state count:number=0;state result:text=\"\";state prefix:text=\"First:\";action change(){set prefix=\"Next:\";}")
        .replace("action receive(){set count=count+1;}", "action receive(value:text){set result=value;}")
        .replace("on:event={receive()}", &format!("on:event={{receive({expression})}}"))
        .replace("<host capability", "<button class=\"change\" on:click={change()}>Change prefix</button><host capability");
    (source, policy)
}

pub fn fixture(adapter: &str) -> (String, Policy) {
    let (definitions, input, output, value, configuration, records) = match adapter {
        "canvas_points" => (
            "record CanvasPoint {id:text;label:text;x:number;y:number;} record CanvasScene {points:list<CanvasPoint>;selected:text;} record CanvasPick {id:text;}",
            "CanvasScene",
            "CanvasPick",
            "CanvasScene {points:[CanvasPoint {id:\"a\",label:\"A\",x:20,y:20},CanvasPoint {id:\"b\",label:\"B\",x:80,y:80}],selected:\"\"}",
            serde_json::Value::Null,
            serde_json::json!({"CanvasPoint":{"id":"text","label":"text","x":"number","y":"number"},"CanvasScene":{"points":{"list":{"record":"CanvasPoint"}},"selected":"text"},"CanvasPick":{"id":"text"}}),
        ),
        "shortcut" => (
            "record Enabled {enabled:bool;} record Empty {}",
            "Enabled",
            "Empty",
            "Enabled {enabled:true}",
            serde_json::json!({"key":"Tab","shift":true}),
            serde_json::json!({"Enabled":{"enabled":"bool"},"Empty":{}}),
        ),
        "relative_clock" => (
            "record Clock {interval_ms:number;} record Tick {now:number;}",
            "Clock",
            "Tick",
            "Clock {interval_ms:60000}",
            serde_json::Value::Null,
            serde_json::json!({"Clock":{"interval_ms":"number"},"Tick":{"now":"number"}}),
        ),
        "visibility" => (
            "record Sentinel {enabled:bool;threshold:number;} record Visible {visible:bool;}",
            "Sentinel",
            "Visible",
            "Sentinel {enabled:true,threshold:0}",
            serde_json::Value::Null,
            serde_json::json!({"Sentinel":{"enabled":"bool","threshold":"number"},"Visible":{"visible":"bool"}}),
        ),
        _ => panic!("unsupported test adapter"),
    };
    let source = format!(
        r#"app "Host modal controls" {{layout workspace;
        {definitions}
        capability chosen_name view({input})->{output};
        actor main {{uses chosen_name;state count:number=0;
            action receive(){{set count=count+1;}}
            view{{<host capability="chosen_name" value={{{value}}} on:event={{receive()}}></host><p class="count">{{count}}</p>}}
        }}
        actor modal_owner {{state open:bool=false;
            action show(){{set open=true;}}action close(){{set open=false;}}
            view{{<button class="show" on:click={{show()}}>Open</button>
                <dialog aria-label="Other actor" open={{open}} on:cancel={{close()}}><button class="close" on:click={{close()}}>Close</button></dialog>}}
        }}
    }}"#
    );
    let policy = serde_json::from_value(serde_json::json!({
        "schema_version":3,"data":{},"capabilities":{},"records":records,
        "actors":{
            "main":{"reads":[],"uses":["chosen_name"]},
            "modal_owner":{"reads":[],"uses":[]}
        },
        "operations":{"chosen_name":{"kind":"view","input":{"record":input},"output":{"record":output},"binding":"operator_choice"}},
        "providers":{"operator_choice":{"transport":"host","adapter":adapter,"configuration":configuration}}
    })).unwrap();
    (source, policy)
}

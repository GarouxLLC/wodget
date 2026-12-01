//! Shared fixture for host-runtime regressions: a derive over resource
//! lifecycle, a scalar named after an inherited `Object` property, a union in
//! the wire codec and a text control whose UTF-16 limit exceeds its byte bound.
use wodget::check::Policy;

pub const SOURCE: &str = r#"app "Runtime regressions" {layout workspace;
 type valueOf = uuid;
 union Shape {Circle(number);Dot;}
 record Holder {name:text;id:valueOf;shape:Shape;}
 capability read query(number)->number;
 actor main {uses read;
  state enabled:bool=false;state seen:bool=false;state name:text="";
  resource base:number=read(0) when enabled;
  derive pend:bool=base.pending;
  action again(){set enabled=true;if (!pend) {refresh base;set seen=pend;}}
  action stop(){if (pend) {cancel base;set seen=pend;}}
  view{<button class="stop" on:click={stop()}>Stop</button><button class="again" on:click={again()}>Again</button><p class="seen">{if seen then "pending" else "settled"}</p><input class="name" bind:value={name}><p class="echo">{name}</p><p class="status" data-runtime-status="true"></p>}
 }
}"#;

pub fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({
      "schema_version":3,"data":{},"capabilities":{},
      "actors":{"main":{"reads":[],"uses":["read"]}},
      "scalars":{"valueOf":{"kind":"uuid"}},
      "unions":{"Shape":{"Circle":"number","Dot":null}},
      "records":{"Holder":{"name":"text","id":{"record":"valueOf"},"shape":{"record":"Shape"}}},
      "operations":{"read":{"kind":"query","input":"number","output":"number","binding":"read"}},
      "providers":{"read":{"transport":"json","path":"/demo-api/read"}}
    }))
    .unwrap()
}

pub const ID: &str = "123e4567-e89b-42d3-a456-426614174000";

/// `(type name, wire text, canonical wire text)` accepted by both codecs.
pub fn wire_accepted() -> Vec<(&'static str, String, String)> {
    let holder =
        format!(r#"{{"id":"{ID}","name":"synthetic","shape":{{"tag":"Circle","value":2.5}}}}"#);
    vec![
        ("valueOf", format!("\"{ID}\""), format!("\"{ID}\"")),
        ("Holder", holder.clone(), holder),
        (
            "Shape",
            r#"{"tag":"Circle","value":2.5}"#.into(),
            r#"{"tag":"Circle","value":2.5}"#.into(),
        ),
        (
            "Shape",
            r#"{"value":2.5,"tag":"Circle"}"#.into(),
            r#"{"tag":"Circle","value":2.5}"#.into(),
        ),
        (
            "Shape",
            r#"{"tag":"Dot","value":null}"#.into(),
            r#"{"tag":"Dot","value":null}"#.into(),
        ),
    ]
}

/// Wire text both codecs refuse for `Shape`.
pub const SHAPE_REJECTED: &[&str] = &[
    r#"{"tag":"Circle","value":2,"extra":0}"#,
    r#"{"tag":"Circle","tag":"Circle","value":2.5}"#,
    r#"{"tag":"Square","value":2.5}"#,
    r#"{"tag":"constructor","value":null}"#,
    r#"{"tag":"Dot","value":1}"#,
    r#"{"tag":"Circle","value":null}"#,
    r#"{"tag":"Circle","payload":2}"#,
    r#"{"tag":"Circle"}"#,
    r#"{"tag":1,"value":2.5}"#,
    r#"["Circle",2]"#,
    r#""Dot""#,
    "null",
];

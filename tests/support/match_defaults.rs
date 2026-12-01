#![allow(dead_code)]
use serde_json::json;
use wodget::{check::Policy, parser};

pub fn policy(source: &str) -> Policy {
    let p = parser::parse(source).unwrap();
    let records: std::collections::BTreeMap<_, _> = p
        .records
        .iter()
        .map(|r| {
            (
                r.name.clone(),
                r.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect::<std::collections::BTreeMap<_, _>>(),
            )
        })
        .collect();
    let unions: std::collections::BTreeMap<_, _> = p
        .unions
        .iter()
        .map(|u| {
            (
                u.name.clone(),
                u.variants
                    .iter()
                    .cloned()
                    .collect::<std::collections::BTreeMap<_, _>>(),
            )
        })
        .collect();
    let mut result = json!({"schema_version":3,"data":{},"capabilities":{},"records":records,"unions":unions,"actors":{"main":{"reads":[],"uses":[]}}});
    if !p.operations.is_empty() {
        result["actors"]["main"]["uses"] = json!(["read"]);
        result["operations"] = json!({"read":{"kind":"query","input":"text","output":{"record":"Reply"},"binding":"service"}});
        result["providers"] = json!({"service":{"transport":"json","path":"/api/match"}});
    }
    serde_json::from_value(result).unwrap()
}

pub fn program(ty: &str, expression: &str, statement: &str) -> String {
    format!(
        r#"app "Match" {{layout workspace;
    union Choice {{ A(number); B(number); C(number); Empty; }}
    fn reduce(v:{ty})->number={expression};
    actor main {{state answer:number=0; action run(v:{ty}) {{{statement}}} view {{<p>{{answer}}</p>}} }} }}"#
    )
}

pub const RUNTIME: &str = r#"app "Default match runtime" {layout workspace;
record Page { total:number; }
record Problem { status:number; }
union Reply { Status200(Page); Status400(Problem); Status401(Problem); Status599(Problem); }
union Choice { A(number); B(number); C(number); }
capability read query(text)->Reply;
fn choice(v:Choice)->number=match(v){A(a)=>a+100;_(e)=>e;};
fn optional(v:option<number>)->number=match(v){None=>-1;_(e)=>e;};
fn absent(v:option<number>)->number=match(v){Some(n)=>n;_=>-1;};
fn outcome(v:outcome<number>)->number=match(v){Returned(n)=>n;_=>-2;};
fn reply(v:Reply)->number=match(v){Status200(p)=>p.total;_(e)=>e.status;};
actor main { uses read;
 state c:Choice={tag:"A",value:1}; state o:option<number>=null;
 state r:outcome<number>={tag:"Cancelled",value:null};
 state direct:number=0; state expr:number=0;
 action choose(v:Choice){set c=v;set expr=choice(v);match(v){A(a)=>{set direct=a+100;}_(e)=>{set direct=e;}}}
 action option(v:option<number>){set o=v;set expr=optional(v);match(v){None=>{set direct=-1;}_(e)=>{set direct=e;}}}
 action missing(v:option<number>){set expr=absent(v);match(v){Some(n)=>{set direct=n;}_=>{set direct=-1;}}}
 action result(v:outcome<number>){set r=v;set expr=outcome(v);match(v){Returned(n)=>{set direct=n;}_=>{set direct=-2;}}}
 action fetch(){await settled receipt=read("");match(receipt){Returned(v)=>{set expr=reply(v);match(v){Status200(p)=>{set direct=p.total;}_(e)=>{set direct=e.status;}}}_=>{set direct=-99;}}}
 action async_default(v:Choice){match(v){A(a)=>{set direct=a;}_=>{await settled received=read("");match(received){Returned(value)=>{set direct=reply(value);}_=>{set direct=-99;}}}}}
 view{<button class="fetch" on:click={fetch()}>Read</button><p class="expr">{expr}</p><p class="direct">{direct}</p><p class="derive">{choice(c)}:{optional(o)}:{outcome(r)}</p>}
}}
"#;

/// 105 is representative of a real declared HTTP status set; the complete
/// inclusive range 400..599 actually has 200 error statuses (201 total).
pub fn large(variants: usize, named_errors: usize, exhaustive: bool) -> String {
    assert!((2..=201).contains(&variants));
    let statuses: Vec<_> = (400..400 + variants - 1).collect();
    let declarations = statuses
        .iter()
        .map(|n| format!("Status{n}(Problem);"))
        .collect::<String>();
    let arms = statuses
        .iter()
        .take(if exhaustive {
            statuses.len()
        } else {
            named_errors
        })
        .map(|n| format!("Status{n}(e)=>e.status;"))
        .collect::<String>();
    let default = if exhaustive { "" } else { "_(e)=>e.status;" };
    format!(
        r#"app "Large match" {{layout workspace;
record Page {{total:number;}} record Problem {{status:number;}}
union Reply {{Status200(Page);{declarations}}}
fn reduce(v:Reply)->number=match(v){{Status200(p)=>p.total;{arms}{default}}};
actor main {{state v:Reply={{tag:"Status200",value:{{total:5}}}};derive result:number=reduce(v);view{{<p>{{result}}</p>}}}}
}}"#
    )
}

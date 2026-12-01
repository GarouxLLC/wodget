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
    let actors: std::collections::BTreeMap<_, _> = p
        .actors
        .iter()
        .map(|a| (a.name.clone(), json!({"reads":[],"uses":a.uses})))
        .collect();
    serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"records":records,"scalars":p.scalars,"actors":actors})).unwrap()
}
pub fn program(expression: &str, ty: &str) -> String {
    format!(
        r#"app "Fold" {{ layout workspace;
    type NoteBody = text {{max_utf8_bytes:400000;}};
    fn empty()->list<number>=[];
    actor main {{
      state nums:list<number>=[1,2,3]; state words:list<text>=["a","b"];
      state optional:option<number>=0;
      derive answer:{ty}={expression};
      view {{<p>{{text(length([answer]))}}</p>}}
    }}
    }}"#
    )
}
pub fn output(source: &str) -> wodget::artifacts::Artifacts {
    let p = parser::parse(source).unwrap();
    let policy = policy(source);
    let checked =
        wodget::check::check_profile(&p, &policy, wodget::web::profile::Profile::Uix1).unwrap();
    wodget::web::emit(&checked)
}

pub fn runtime() -> String {
    let numbers = (0..1000)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    r#"app "Fold runtime" {layout workspace;
    type NoteBody=text{max_utf8_bytes:400000;};
    fn empty()->list<number>=[];
    fn matrix()->list<list<number>>=[];
    fn notes()->list<NoteBody>=[];
    fn calculate(mode:number,items:list<number>,big:NoteBody)->number=
      if mode==0 then length(fold(items,empty(),(a,x)=>append(a,x)))
      else if mode==1 then length(fold(take(items,12),"x",(a,x)=>a+a))
      else if mode==2 then fold(take(items,100),0,(a,x)=>fold(take(items,999),a,(b,y)=>b+1))
      else if mode==3 then length(fold(items,substring(big,0,3096),(a,x)=>a+"x"))
      else if mode==10 then fold(append(items,0),0,(a,x)=>a+x)
      else if mode==11 then length(join(map(append(items,0),x=>"x"),""))
      else if mode==12 then length(fold(take(items,13),"x",(a,x)=>a+a))
      else if mode==13 then length(fold([1],items,(a,x)=>append(a,x)))
      else if mode==14 then fold(take(items,100),0,(a,x)=>fold(items,a,(b,y)=>b+1))
      else if mode==15 then length(join([fold(take(items,12),"x",(a,x)=>a+a),"x"],""))
      else if mode==16 then length(fold(take(items,20),matrix(),(a,x)=>append(a,items)))
      else if mode==17 then length(fold(take(items,6),notes(),(a,x)=>append(a,big)))
      else 0;
    capability read query(number)->number;
    actor main {uses read;
      state items:list<number>=[NUMBERS];
      state big:NoteBody="";
      state mode:number=0; state show:bool=false;state enabled:bool=false;
      state answer:number=-1;state finished:bool=false;
      state lines:list<text>=["first","😀","last"];
      derive joined:text=join(lines," / ");
      derive ordered:number=fold([1,2,3],0,(a,x)=>a*10+x);
      derive absent:number=fold(empty(),7,(a,x)=>a+x);
      resource result:number=read(calculate(mode,items,big)) when enabled;
      action compute(value:number){set finished=false;set answer=calculate(value,items,big);set finished=true;}
      action render(value:number){set show=true;set mode=value;}
      action request(value:number){set mode=value;set enabled=true;}
      action disable(){set enabled=false;}
      view {<p class="joined">{joined}</p><p class="order">{ordered}</p><p class="empty">{absent}</p>
      <output class="value">{if show then calculate(mode,items,big) else answer}</output>}
    }}"#.replace("NUMBERS",&numbers)
}
pub fn runtime_output() -> wodget::artifacts::Artifacts {
    let source = runtime();
    let mut policy = serde_json::to_value(policy(&source)).unwrap();
    policy["operations"] =
        json!({"read":{"kind":"query","input":"number","output":"number","binding":"read"}});
    policy["providers"] = json!({"read":{"transport":"json","path":"/api/fold"}});
    let policy: Policy = serde_json::from_value(policy).unwrap();
    let p = parser::parse(&source).unwrap();
    let checked =
        wodget::check::check_profile(&p, &policy, wodget::web::profile::Profile::Uix1).unwrap();
    wodget::web::emit(&checked)
}

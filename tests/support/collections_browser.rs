use super::activation_fixture as activation;
use super::fold_join_fixture as fixture;

fn instrument(mut out: wodget::artifacts::Artifacts) -> wodget::artifacts::Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.collectionTest={actors,dispatch};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn collections_runtime_and_refusals() {
    let source = r#"app "Collections"{layout workspace;
      type NoteBody=text{max_utf8_bytes:400000;};type Small=text{max_utf8_bytes:5;};type Utf16=text{max_utf8_bytes:100;max_utf16_units:2;};
      fn calculate(mode:number,items:list<number>,big:NoteBody)->number=
        if mode==0 then fold(map_indexed([1,2,3],(n,i)=>n+i),0,(a,x)=>a+x)
        else if mode==1 then fold(zip_with([1,2,3],[1,2,3],(a,b)=>a+b),0,(a,x)=>a+x)
        else if mode==2 then value_or(item_at([1,2],2),0)
        else if mode==3 then length(drop([1,2,3],2))
        else if mode==4 then length(split(NoteBody::literal("😀"),""))
        else if mode==5 then length(join::<NoteBody>(["abc","def"],"/"))
        else if mode==6 then length(join::<Small>(["ab","cd"],"/"))
        else if mode==7 then length(join::<Small>(["😀","a"],""))
        else if mode==8 then length(join::<NoteBody>([],""))
        else if mode==9 then length(drop(append(items,0),1))
        else if mode==10 then value_or(item_at(items,1000),0)
        else if mode==11 then length(drop(items,0.5))
        else if mode==12 then length(zip_with([1,2],[1],(a,b)=>a+b))
        else if mode==13 then length(split(big,""))
        else if mode==14 then length(join::<Small>(["abc","def"],""))
        else if mode==15 then length(map_indexed(append(items,0),(x,i)=>x+i))
        else if mode==16 then length(zip_with(append(items,0),append(items,0),(x,y)=>x+y))
        else if mode==17 then value_or(item_at(items,-1),0)
        else if mode==18 then length(join::<Small>(["😀","ab"],""))
        else if mode==19 then length(join::<Utf16>(["😀","a"],""))
        else if mode==20 then length(join::<NoteBody>([substring(big,0,4096)+"x"],""))
        else if mode==21 then length(split(Zone::literal("America/New_York"),"/"))
        else if mode==22 then length(split(CurrencyCode::literal("USD"),""))
        else 0;
      capability read query(number)->number;
      actor main{uses read;state mode:number=0;state items:list<number>=[];
        state big:NoteBody="";state answer:number=-1;state finished:bool=false;
        state show:bool=false;state enabled:bool=false;
        resource result:number=read(calculate(mode,items,big)) when enabled;
        action compute(value:number){set finished=false;set answer=calculate(value,items,big);set finished=true;}
        action request(value:number){set mode=value;set enabled=true;}
        action disable(){set enabled=false;}
        action render(value:number){set show=true;set mode=value;}
        view{<p class="value">{if show then calculate(mode,items,big) else answer}</p>}
      }}"#;
    let mut policy = serde_json::to_value(fixture::policy(source)).unwrap();
    policy["formatting"] = serde_json::json!({"locale":"en-US","zones":["America/New_York"]});
    policy["operations"] = serde_json::json!({"read":{"kind":"query","input":"number","output":"number","binding":"read"}});
    policy["providers"] =
        serde_json::json!({"read":{"transport":"json","path":"/api/collections"}});
    let parsed = wodget::parser::parse(source).unwrap();
    let policy = serde_json::from_value(policy).unwrap();
    let checked =
        wodget::check::check_profile(&parsed, &policy, wodget::web::profile::Profile::Uix1)
            .unwrap();
    super::run_browser(
        instrument(wodget::web::emit(&checked)),
        r#"
const a=collectionTest.actors.get('main'),pause=()=>new Promise(r=>setTimeout(r,20));
a.config.state.items.value=Array.from({length:1000},(_,i)=>i);
a.config.state.big.value='x'.repeat(4096);
for(const [mode,want] of [[0,9],[1,12],[2,0],[3,1],[4,1],[5,7],[6,5],[7,2],[8,0],[9,1000]]){
 await collectionTest.dispatch(a,'compute',[mode]);
 expect(a.config.state.answer.value===want&&a.config.state.finished.value,'collection behavior '+mode);
}
for(const mode of [10,11,12,13,14,15,16,17,18,19,20,21,22]){
 const previous=a.config.state.answer.value;
 await collectionTest.dispatch(a,'compute',[mode]);
 expect(a.config.state.answer.value===previous&&!a.config.state.finished.value,'action refusal '+mode);
 expect(a.actions.compute.failure?.code==='VALUE_REJECTED'||a.actions.compute.error==='VALUE_REJECTED','action refusal code '+mode);
}
let requests=0;const original=globalThis.fetch;
globalThis.fetch=async()=>{requests++;return new Response('0',{headers:{'content-type':'application/json'}});};
try{for(const mode of [10,11,12,13,14,15,16,17,18,19,20,21,22]){
 await collectionTest.dispatch(a,'request',[mode]);for(let i=0;i<5;i++)await pause();
 expect(requests===0,'resource refuses before provider '+mode);
 expect(a.resources.result.status==='error'||a.resources.result.error,'resource failure '+mode);
 await collectionTest.dispatch(a,'disable',[]);
}}finally{globalThis.fetch=original;}
await collectionTest.dispatch(a,'render',[21]);for(let i=0;i<5;i++)await pause();
expect(document.querySelector('[data-runtime-error]')?.dataset.runtimeError==='VALUE_REJECTED','refined split render refusal');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; size and timing evidence only"]
fn collections_large_text_and_positional_diff() {
    let source=include_str!("../../fixtures/plan-review/line-diff.ifc")
        .replace("actor comparison {",r#"type SourceText=text{max_utf8_bytes:400000;};actor comparison {
          state source:SourceText="";state words:number=0;state characters:number=0;
          action tokenize(){set words=fold(map(split(source,"\n"),line=>split(line," ")),0,(a,row)=>a+length(row));}
          action export_text(){set characters=length(join::<SourceText>(before,"\n"));}
          action set_lines(previous:list<text>,next:list<text>){set before=previous;set after=next;}
          action compare(){set words=length(changed_lines(before,after));}"#);
    let out = fixture::output(&source);
    println!(
        "COLLECTION_SIZE js={} ir={}",
        out.files["app.js"].len(),
        out.files["ir.json"].len()
    );
    let root = super::run_browser_observed(
        instrument(out),
        r#"
const a=collectionTest.actors.get('comparison'),row=Array(10).fill('x'.repeat(79)).join(' ');
a.config.state.source.value=Array(500).fill(row).join('\n');
expect(a.config.state.source.value.length===399999,'near 400 KB fixture');
a.config.state.before.value=Array.from({length:100},(_,i)=>'line '+i);
a.config.state.after.value=Array.from({length:100},(_,i)=>i%2?'changed '+i:'line '+i);
await collectionTest.dispatch(a,'set_lines',[['same'],['same','new','']]);
await collectionTest.dispatch(a,'compare',[]);expect(a.config.state.words.value===2,'appended and empty appended lines included');expect(document.querySelectorAll('section')[1].textContent.includes('Before: (absent)')&&!document.querySelectorAll('section')[1].textContent.includes('After: (absent)'),'inserted blank retains presence');
await collectionTest.dispatch(a,'set_lines',[['same','old',''],['same']]);
await collectionTest.dispatch(a,'compare',[]);expect(a.config.state.words.value===2,'removed and empty removed lines included');expect(document.querySelectorAll('section')[1].textContent.includes('After: (absent)')&&!document.querySelectorAll('section')[1].textContent.includes('Before: (absent)'),'deleted blank retains presence');
a.config.state.before.value=Array.from({length:100},(_,i)=>'line '+i);
a.config.state.after.value=Array.from({length:100},(_,i)=>i%2?'changed '+i:'line '+i);
const timings=[];
for(const [action,want] of [['tokenize',5000],['compare',50],['export_text',789]]){
 const samples=[];
 for(let i=0;i<5;i++){const start=performance.now();await collectionTest.dispatch(a,action,[]);samples.push(performance.now()-start);expect(a.config.state[action==='export_text'?'characters':'words'].value===want,'large fixture '+action);expect(!a.actions[action].error,'large fixture admitted '+action);}
 timings.push({action,samples});
}
document.body.dataset.collectionTiming=JSON.stringify(timings);
"#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    println!(
        "COLLECTION_TIMING {}",
        html.split("data-collection-timing=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&quot;", "\"")
    );
}

#[test]
#[ignore = "requires real Chromium and trusted activation"]
fn collections_typed_join_clipboard() {
    let source = include_str!("../../fixtures/plan-review/feedback-export.ifc")
        .replace("First", &"a".repeat(4096))
        .replace("😀 last", &"b".repeat(3000));
    let mut out = activation::compile(&source).unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen(marker,&format!(r#"globalThis.collectionCopy=[];
Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(text){{collectionCopy.push(text);return Promise.resolve();}}}}}});
{marker}"#),1);
    super::run_browser(
        out,
        r#"
const pause=()=>new Promise(r=>setTimeout(r,20)),r=document.querySelector('.copy').getBoundingClientRect();
document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);
for(let i=0;i<100&&!collectionCopy.length;i++)await pause();
expect(collectionCopy[0]==='1: '+'a'.repeat(4096)+'\n2: '+'b'.repeat(3000),'large typed join delivered through clipboard capability');expect(document.querySelector('pre').textContent===collectionCopy[0],'large preview preserves the named type');
"#,
    );
}

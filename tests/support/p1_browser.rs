#[path = "p1_values.rs"]
mod fixture;
use wodget::{
    ast::{Type, Value},
    compile,
    values::collections,
};
fn instrument() -> wodget::artifacts::Artifacts {
    let mut out = compile(fixture::SOURCE, &fixture::policy()).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    *js=js.replacen("const apiFor=a=>","globalThis.p1Test={scalarParse,scalarAdd,typed,valueCompare,projectValues,pureValue,wireParse,wireDecode,wireEncode,boundedResponse,operation,actors,request};\nconst apiFor=a=>",1);
    out
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p1_split_empty_separator_uses_unicode_scalars_and_bounds() {
    let cases: Vec<_> = ["", "😀", "a😀z", "e\u{301}", "👩\u{200d}💻"]
        .into_iter()
        .map(|input| serde_json::json!({"input":input,"expected":input.chars().map(|c| c.to_string()).collect::<Vec<_>>()}))
        .collect();
    super::run_browser(
        instrument(),
        &format!(
            r#"
const cases={cases};
for(const c of cases){{
 const actual=p1Test.pureValue('split',[c.input,''],{{list:'text'}});
 expect(JSON.stringify(actual)===JSON.stringify(c.expected),'Rust scalar split '+JSON.stringify(c));
 expect(actual.every(s=>s.isWellFormed()),'well-formed pieces');
}}
expect(JSON.stringify(p1Test.pureValue('split',['😀x😀','😀'],{{list:'text'}}))==='["","x",""]','nonempty separator keeps edge pieces');
expect(p1Test.pureValue('split',['😀'.repeat(1000),''],{{list:'text'}}).length===1000,'scalar list bound inclusive');
let code;try{{p1Test.pureValue('split',['😀'.repeat(1001),''],{{list:'text'}});}}catch(e){{code=e.code;}}
expect(code==='VALUE_REJECTED','scalar list overflow rejects');
"#,
            cases = serde_json::to_string(&cases).unwrap()
        ),
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p1_split_unicode_updates_the_view() {
    let source = r#"app "Unicode split"{layout workspace;actor main{
 state input:text="";
 derive pieces:list<text>=split(input,"");
 action edit(value:text){set input=value;}
 view{<input value={input} on:input={edit(event.value)}><p class="count">{text(length(pieces))}</p>
 {#each pieces as piece key piece}<span class="piece">{piece}</span>{/each}}
}}"#;
    let policy = serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    super::run_browser(
        compile(source, &policy).unwrap(),
        r#"
const input=document.querySelector('input');
for(const [text,pieces]of [['😀',['😀']],['a😀z',['a','😀','z']],['e\u0301',['e','\u0301']],['',[]]]){
 input.value=text;input.dispatchEvent(new Event('input',{bubbles:true}));
 expect(document.querySelector('.count').textContent===String(pieces.length),'reactive scalar count');
 expect(JSON.stringify([...document.querySelectorAll('.piece')].map(n=>n.textContent))===JSON.stringify(pieces),'reactive scalar content');
}
"#,
    );
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p1_rust_and_browser_values_and_codecs_agree() {
    let p = wodget::parser::parse(fixture::SOURCE).unwrap();
    let mut projections = vec![];
    for keys in [
        vec![2., 1., 1., 2.],
        vec![],
        vec![1.],
        (0..1000).map(|i| f64::from((i * 37) % 97)).collect(),
    ] {
        let items: Vec<_> = (0..keys.len()).map(|i| Value::Number(i as f64)).collect();
        let key_values: Vec<_> = keys.iter().copied().map(Value::Number).collect();
        for mode in ["sort_by", "sort_desc_by", "distinct_by"] {
            let expected =
                collections::project(&p, mode, &items, &key_values, &Type::Number).unwrap();
            projections.push(
                serde_json::json!({"mode":mode,"items":items,"keys":keys,"expected":expected}),
            );
        }
    }
    let body = format!(
        "const cases={},projections={};\n{}",
        serde_json::to_string(&fixture::cases()).unwrap(),
        serde_json::to_string(&projections).unwrap(),
        r#"
for(const [i,c]of cases.entries()){program.scalars['case'+i]=c.scalar;expect(p1Test.scalarParse('case'+i,c.input)===c.expected,'scalar case '+i+': '+c.input);}
expect(p1Test.scalarAdd({record:'Money'},'9007199254740993.00','0.01')==='9007199254740993.01','exact addition');
expect(p1Test.scalarAdd({record:'Money'},'9999999999999999.99','0.01')===null,'overflow is absence');
program.scalars.Large={kind:'decimal',precision:38,scale:1};
expect(p1Test.scalarAdd({record:'Large'},'-8507059173023461586584365185794205286.4','-8507059173023461586584365185794205286.4')===null,'minimum signed coefficient overflow rejected');
for(const c of projections)expect(JSON.stringify(p1Test.projectValues(c.mode,c.items,c.keys,'number'))===JSON.stringify(c.expected),'projection '+c.mode+' '+c.items.length);
expect(JSON.stringify(p1Test.projectValues('sort_by',[0,1],['😀','\ue000'],'text'))==='[1,0]','Unicode scalar ordering');
const rejects=f=>{try{f();return false;}catch{return true;}};
expect(rejects(()=>p1Test.projectValues('sort_by',[0,1],['x'.repeat(30000),'x'.repeat(30000)],{record:'NoteBody'})),'comparison budget');
expect(p1Test.pureValue('substring',['a😀z',1,1],'text')==='😀','scalar substring');
expect(p1Test.pureValue('trim',['\u0085 Hello \u3000'],'text')==='Hello','explicit whitespace');
expect(p1Test.pureValue('lower_ascii',['ÉABC'],'text')==='Éabc','ASCII case semantics');
expect(rejects(()=>p1Test.pureValue('chunk',[[1],0],{list:{list:'number'}})),'zero chunk rejected');
const count={record:'Count'},raw='9007199254740993';
expect(p1Test.wireDecode(p1Test.wireParse(raw),count)===raw,'integer token preserved');
expect(p1Test.wireEncode(raw,count)===raw,'integer encoded as token');
expect(p1Test.wireEncode('-0',count)==='0','integer emission canonical');
expect(p1Test.wireEncode('2026-01-02T02:00:00+02:00',{record:'Moment'})==='"2026-01-02T00:00:00.000Z"','instant emission canonical');
expect(JSON.stringify(p1Test.projectValues('sort_by',[0,1,2],['2026-01-02T00:00:00.000001Z','2026-01-02T00:00:00.000Z','2026-01-02T00:00:00.000000001Z'],{record:'Moment'}))==='[1,2,0]','exact submillisecond ordering');
expect(JSON.stringify(p1Test.projectValues('sort_by',[0,1],['2026-01-02T02:00:00+02:00','2026-01-02T01:00:00Z'],{record:'Moment'}))==='[0,1]','canonical instant order');
expect(JSON.stringify(p1Test.projectValues('distinct_by',[0,1],['ABCDEFAB-1234-ABCD-9876-ABCDEFABCDEF','abcdefab-1234-abcd-9876-abcdefabcdef'],{record:'Id'}))==='[0]','canonical UUID equality');
program.scalars.TestBody={kind:'text',max_utf8_bytes:400000};
const notes=Array(3).fill('a'.repeat(400000)),noteType={list:{option:{record:'TestBody'}}};
expect(p1Test.typed(notes,noteType).length===3,'optional text charges bytes once');
expect(p1Test.wireDecode(p1Test.wireParse(p1Test.wireEncode(notes,noteType)),noteType).length===3,'optional text wire budget parity');
expect(rejects(()=>p1Test.projectValues('sort_by',[0],['\u0000'.repeat(400000)],{record:'TestBody'})),'key encoded-frame budget');
for(const raw of ['"9007199254740993"','1e3','1.0','01','9223372036854775808','{}'])expect(rejects(()=>p1Test.wireDecode(p1Test.wireParse(raw),count)),'bad integer wire '+raw);
for(const raw of ['{"page_size":1,"page_size":2}','{"page_size":1,"extra":0}','{}','{"page_size":"1"}'])expect(rejects(()=>p1Test.wireDecode(p1Test.wireParse(raw),{record:'PageInput'})),'bad request shape');
expect(rejects(()=>p1Test.wireParse('"\\ud800"')),'unpaired surrogate');
expect(rejects(()=>p1Test.wireParse('['.repeat(33)+'0'+']'.repeat(33))),'depth limit');
expect(rejects(()=>p1Test.wireParse('['+Array(1001).fill('0').join(',')+']')),'list limit');
expect(rejects(()=>p1Test.wireParse('"'+'a'.repeat(2000000)+'"')),'whole body limit');
let cancelled=false;const stream=new ReadableStream({pull(c){c.enqueue(new Uint8Array(1024));},cancel(){cancelled=true;}});let failed=false;
try{await p1Test.boundedResponse(new Response(stream),100,new AbortController().signal);}catch{failed=true;}
expect(failed&&cancelled,'stream exceeds byte budget and releases reader');
const originalFetch=globalThis.fetch,requests=[];
globalThis.fetch=async(url,options)=>{if(!String(url).endsWith('/records'))return originalFetch(url,options);requests.push(url);return new Response('"ok"',{headers:{'content-type':'application/json'}});};
try{
 const op={output:'text',provider:{transport:'wire',path:'/api/companies/{id}/records',configuration:{parameters:[{field:'id',location:'path',name:'id'}],request_bytes:8192,response_bytes:100}}};
 for(const id of ["$$", "$'", 'a/b', 'a?b'])await p1Test.request(op,{id},new AbortController().signal);
 expect(JSON.stringify(requests)===JSON.stringify(["/api/companies/%24%24/records","/api/companies/%24'/records",'/api/companies/a%2Fb/records','/api/companies/a%3Fb/records']),'path data is literal encoded segment: '+JSON.stringify(requests));
 for(const id of ['', '.', '..']){let denied=false;try{await p1Test.request(op,{id},new AbortController().signal);}catch{denied=true;}expect(denied,'dot/empty path rejected');}
 op.provider.configuration.request_bytes=5;let denied=false;try{await p1Test.request(op,{id:'x'},new AbortController().signal);}catch{denied=true;}expect(denied&&requests.length===4,'request byte admission before fetch');
}finally{globalThis.fetch=originalFetch;}
"#
    );
    super::run_browser(instrument(), &body);
}
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn p1_browser_reads_exact_wire_and_edits_bounded_values() {
    super::run_browser_profile(
        instrument(),
        r#"
const until=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('P1 timeout');};
const root=document.querySelector('[data-compartment=main]');
await until(()=>root.querySelector('.company')&&root.querySelector('.group'));
expect(root.querySelector('.company').textContent.includes('9999999999999999.99'),'company decimal exact');
expect(root.querySelector('.group').textContent.includes('9007199254740993'),'aggregate integer exact');
expect(root.querySelector('.timestamp').textContent==='2026-01-02T03:04:05.000Z','offset normalization');
expect([...root.querySelectorAll('.message')].map(x=>x.textContent).join(',')==='first,second','chat deduplication');
expect([...root.querySelectorAll('.feature')].map(x=>x.textContent).join(',')==='west,east,north','map stable sorting');
root.querySelector('.add').click();expect(root.querySelector('.amount').textContent==='1250.01','compiled checked add');
const input=root.querySelector('input');input.value='1e2';input.dispatchEvent(new Event('input',{bubbles:true}));expect(root.querySelector('.valid').textContent==='Valid: false','invalid decimal parse');
const note=root.querySelector('textarea');note.value='😀'.repeat(50000);note.dispatchEvent(new Event('input',{bubbles:true}));expect(root.querySelector('.note-count').textContent==='50000','long Unicode state and binding');
expect(root.querySelector('.edits').textContent==='1','long note input dispatches zero-payload handler');
note.dispatchEvent(new FocusEvent('blur'));expect(root.querySelector('.saved-count').textContent==='50000','long note blur captures checked NoteBody state');
note.value+='a';note.dispatchEvent(new Event('input',{bubbles:true}));expect(root.querySelector('.note-count').textContent==='50000','UTF16 boundary rejects extra unit');
note.value='Synthetic bounded note';note.dispatchEvent(new Event('input',{bubbles:true}));input.value='1250.00';input.dispatchEvent(new Event('input',{bubbles:true}));note.blur();
const actor=p1Test.actors.get('main');let denied=false;try{p1Test.operation(actor,'undeclared','query');}catch(e){denied=e.code==='CAP_DENIED';}
expect(denied,'wire fixture does not grant arbitrary mutations');
"#,
        true,
        (1280, 1000),
        false,
    );
}

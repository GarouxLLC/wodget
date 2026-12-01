use super::activation_fixture as activation;
use super::fold_join_fixture as fixture;

fn instrument(mut out: wodget::artifacts::Artifacts) -> wodget::artifacts::Artifacts {
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.foldTest={actors,dispatch};\ntry{\n for(const d of Object.values(program.data))",1);
    out
}

#[test]
#[ignore = "requires real Chromium; before/after performance evidence"]
fn fold_join_performance_sweep() {
    let source = r#"app "Performance sweep" {layout workspace;
      fn empty()->list<number>=[];
      actor main {
        state rows:list<number>=[];state lines:list<text>=[];state size:number=0;
        action append_run(){set size=length(fold(rows,empty(),(a,x)=>append(a,x)));}
        action text_run(){set size=length(fold(rows,"SEED",(a,x)=>a+"x"));}
        action join_run(){set size=length(join(lines,","));}
        action numeric_run(){set size=fold(take(rows,100),0,(a,x)=>fold(take(rows,999),a,(b,y)=>b+1));}
        action identity_run(){set size=length(fold(take(rows,100),rows,(a,x)=>fold(take(rows,999),a,(b,y)=>b)));}
        view{<p>{size}</p>}
      }}"#.replace("SEED", &"x".repeat(3096));
    let out = fixture::output(&source);
    println!(
        "FOLD_SWEEP_SIZE js={} ir={}",
        out.files["app.js"].len(),
        out.files["ir.json"].len()
    );
    let root = super::run_browser_observed(
        instrument(out),
        r#"
const a=foldTest.actors.get('main'),timings=[];
for(const n of [0,100,500,1000]){
 a.config.state.rows.value=Array.from({length:n},(_,i)=>i);
 a.config.state.lines.value=Array(n).fill('x');
 for(const [action,want] of [['append_run',n],['text_run',3096+n],['join_run',Math.max(0,n*2-1)],['numeric_run',Math.min(n,100)*Math.min(n,999)],['identity_run',n]]){
  await foldTest.dispatch(a,action,[]); // Warmup, excluded from samples.
  const samples=[];
  for(let i=0;i<5;i++){
   const start=performance.now();await foldTest.dispatch(a,action,[]);samples.push(performance.now()-start);
   expect(a.config.state.size.value===want&&!a.actions[action].error,'sweep '+action+' '+n);
  }
  timings.push({n,action,samples});
 }
}

document.body.dataset.foldTiming=JSON.stringify(timings);
"#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    println!(
        "FOLD_SWEEP {}",
        html.split("data-fold-timing=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .replace("&quot;", "\"")
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn fold_join_runtime_limits_and_timing() {
    let out = fixture::runtime_output();
    println!(
        "FOLD_SIZE app.js={} ir.json={}",
        out.files["app.js"].len(),
        out.files["ir.json"].len()
    );
    let root = super::run_browser_observed(
        instrument(out),
        r#"
const a=foldTest.actors.get('main'),q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
expect(q('.joined').textContent==='first / 😀 / last','join order and scalar text');
expect(q('.order').textContent==='123','left fold');
expect(q('.empty').textContent==='7','empty fold');
const timings=[];
for(const [mode,want] of [[0,1000],[1,4096],[2,99900],[3,4096]]){
 if(mode===3)a.config.state.big.value='x'.repeat(3096);
 const samples=[];
 for(let i=0;i<3;i++){const start=performance.now();await foldTest.dispatch(a,'compute',[mode]);samples.push(performance.now()-start);expect(a.config.state.answer.value===want&&a.config.state.finished.value,'measured success '+mode);}
 timings.push({mode,samples});
}
document.body.dataset.foldTiming=JSON.stringify(timings);
a.config.state.big.value='x'.repeat(400000);
for(const mode of [10,11,12,13,14,15,16,17]){
 const old=a.config.state.answer.value;
 await foldTest.dispatch(a,'compute',[mode]);
 expect(a.config.state.answer.value===old&&!a.config.state.finished.value,'action stops at rejection '+mode);
 expect(a.actions.compute.failure?.code==='VALUE_REJECTED'||a.actions.compute.error==='VALUE_REJECTED','action code '+mode+' '+JSON.stringify(a.actions.compute.failure));
}
// A failed fold must release its counter, including after nested exhaustion.
await foldTest.dispatch(a,'compute',[0]);expect(a.config.state.finished.value,'counter reset');
let requests=0;const original=globalThis.fetch;
globalThis.fetch=async()=>{requests++;return new Response('0',{headers:{'content-type':'application/json'}});};
try{
 for(const mode of [10,11,12,13,14,15,16,17]){
  await foldTest.dispatch(a,'request',[mode]);for(let i=0;i<5;i++)await pause();
  expect(requests===0,'resource rejects before request '+mode);
  expect(a.resources.result.status==='error'||a.resources.result.error,'resource records failure '+mode);
  await foldTest.dispatch(a,'disable',[]);
 }
}finally{globalThis.fetch=original;}
await foldTest.dispatch(a,'render',[14]);for(let i=0;i<5;i++)await pause();
expect(q('[data-runtime-error]')?.dataset.runtimeError==='VALUE_REJECTED','budget render fault');
"#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    let timings = html
        .split("data-fold-timing=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    println!("FOLD_TIMING {}", timings.replace("&quot;", "\""));
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn fold_join_native_clipboard_and_named_text() {
    let source=activation::SOURCE.replace(
        "state content:ClipboardText=\"Synthetic 😀\";",
        "derive content:ClipboardText=join([ClipboardText::literal(\"First\"),ClipboardText::literal(\"😀 last\")],\" / \");"
    ).replace("action change(){set content=ClipboardText::literal(\"Changed\");}","action change(){}");
    let mut out = activation::compile(&source).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    *js=js.replacen(marker,&format!(r#"globalThis.foldCopy=[];
Object.defineProperty(navigator,'clipboard',{{configurable:true,value:{{writeText(text){{foldCopy.push(text);return Promise.resolve();}}}}}});
{marker}"#),1);
    super::run_browser(
        out,
        r#"
const pause=()=>new Promise(r=>setTimeout(r,20)),button=document.querySelector('.copy'),r=button.getBoundingClientRect();
document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);
for(let i=0;i<100&&!foldCopy.length;i++)await pause();
expect(foldCopy[0]==='First / 😀 last','joined named text reaches clipboard capability');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; measures large-accumulator nested fold cost"]
fn fold_join_large_accumulator_budget_timing() {
    let source = r#"app "Large accumulator" {layout workspace;
      fn heavy(items:list<number>)->list<number>=fold(take(items,100),items,(a,x)=>fold(take(items,999),a,(b,y)=>b));
      actor main {state result:number=0;action run(items:list<number>){set result=length(heavy(items));}view{<p>{result}</p>}}
    }"#;
    let root = super::run_browser_observed(
        instrument(fixture::output(source)),
        r#"
const a=foldTest.actors.get('main'),start=performance.now();
await foldTest.dispatch(a,'run',[Array.from({length:1000},(_,i)=>i)]);
expect(a.config.state.result.value===1000,'large accumulator budget accepted');
document.body.dataset.foldTiming=String(performance.now()-start);
"#,
    );
    let html = std::fs::read_to_string(root.join("result.html")).unwrap();
    println!(
        "FOLD_LARGE_ACCUMULATOR_MS {}",
        html.split("data-fold-timing=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn fold_join_optional_text_and_result_paths() {
    let source=r#"app "Result paths" {layout workspace;
    record Boxed {value:text;}
    fn wider(v:text)->option<text>=v+v;
    fn optionalJoin(xs:list<text>)->option<text>=join(xs,"");
    fn emptyNumbers()->list<number>=[];
    actor main {
      state seed:option<text>="";
      derive optional:option<text>=fold(["a","b"],seed,(a,x)=>value_or(a,"")+x);
      derive widened:option<text>=fold([1,2],find(["x"],v=>true),(a,x)=>wider(value_or(a,"")));
      derive joined:option<text>=optionalJoin(["a","b"]);
      derive foldedJoin:option<text>=fold(["a","b"],seed,(a,x)=>optionalJoin([value_or(a,""),x]));
      derive absent:option<number>=fold([1,2],find(emptyNumbers(),v=>true),(a,x)=>x);
      derive nil:option<number>=fold([1],null,(a,x)=>a);
      derive transient:text=fold([1],"SEED",(a,x)=>substring(a+a,0,1));
      state mode:number=0;
      derive bad:text=if mode==1 then fold([1],"SEED",(a,x)=>match(find([a],v=>true)){Some(v)=>v+v;None=>"";})
        else if mode==2 then fold([1],Boxed{value:"SEED"},(a,x)=>Boxed{value:a.value+a.value}).value
        else if mode==3 then fold([1],"SEED",(a,x)=>value_or(null,a+a))
        else if mode==4 then fold([1],"SEED",(a,x)=>join(append(empty(),a+a),""))
        else if mode==5 then fold([1],"SEED",(a,x)=>(if x==1 then Boxed{value:a+a} else Boxed{value:a}).value)
        else if mode==6 then fold([1],"SEED",(a,x)=>join(map([a],v=>v+v),""))
        else if mode==7 then fold([1],"SEED",(a,x)=>value_or(find(emptyBoxes(),v=>true),Boxed{value:a+a}).value)
        else "";
      action run(value:number){set mode=value;}
      view{<p class="optional">{value_or(optional,"")}</p><p class="wide">{value_or(widened,"")}</p><p class="j">{value_or(joined,"")}</p><p class="fj">{value_or(foldedJoin,"")}</p><p class="absent">{value_or(absent,0)}</p><p class="nil">{text(has_value(nil))}</p><p class="transient">{transient}</p><p>{bad}</p>}
    }}"#.replace("SEED",&"x".repeat(4096)).replace("value_or(null,a+a)","value_or(find(empty(),v=>true),a+a)").replace("actor main {","fn emptyBoxes()->list<Boxed>=[]; fn empty()->list<text>=[]; actor main {");
    for mode in [1, 2, 3, 4, 5, 6, 7] {
        super::run_browser(
            instrument(fixture::output(&source)),
            &format!(
                r#"
expect(document.querySelector('.optional').textContent==='ab','optional text');
expect(document.querySelector('.wide').textContent==='xxxx','widened function return');
expect(document.querySelector('.j').textContent==='ab'&&document.querySelector('.fj').textContent==='ab','widened join result');
expect(document.querySelector('.absent').textContent==='2'&&document.querySelector('.nil').textContent==='false','typed absent initial and concrete null');
expect(document.querySelector('.transient').textContent==='x','transient operand semantics');
await foldTest.dispatch(foldTest.actors.get('main'),'run',[{mode}]);
expect(document.querySelector('[data-runtime-error]')?.dataset.runtimeError==='VALUE_REJECTED','returned growth rejected');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn fold_join_render_refusals() {
    for mode in [10, 11, 12, 13, 15, 16, 17] {
        super::run_browser(
            instrument(fixture::runtime_output()),
            &format!(
                r#"
const a=foldTest.actors.get('main');a.config.state.big.value='x'.repeat(400000);
await foldTest.dispatch(a,'render',[{mode}]);
expect(document.querySelector('[data-runtime-error]')?.dataset.runtimeError==='VALUE_REJECTED','render refusal {mode}');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn fold_join_text_boundaries_and_composition() {
    let source = r#"app "Text boundaries" {layout workspace;
      type NoteBody=text{max_utf8_bytes:400000;};
      fn total(xs:list<number>)->number=fold(xs,0,(a,x)=>a+x);
      fn empty()->list<text>=[];
      component Count {prop rows:list<number>;view{<p class="component">{total(rows)}</p>}}
      actor main {
        state rows:list<number>=[1,2,3];state plain:text="";state large:NoteBody="";state suffix:text="";
        state mode:number=0;state zero:number=0;
        derive p:text=join([plain,suffix],"");
        derive n:NoteBody=join([large],suffix);
        derive bad:NoteBody=if mode==1 then join([large,NoteBody::literal("x")],"") else large;
        action run(value:number){set mode=value;}
        action sign(){set zero=fold([1],-0,(a,x)=>0);}
        view{<Count rows={rows}></Count>{#each rows as row key row}<p class="row">{fold(rows,row,(a,x)=>a+x)}</p>{/each}
          <p class="p">{length(p)}</p><p class="n">{length(n)}</p><p class="empty">{length(join(empty()," / "))}</p><p>{length(bad)}</p>
        }
      }
    }"#;
    for mode in [1, 2] {
        super::run_browser(
            instrument(fixture::output(source)),
            &format!(
                r#"
const a=foldTest.actors.get('main');
expect(document.querySelector('.component').textContent==='6','component pure function');
expect([...document.querySelectorAll('.row')].map(e=>e.textContent).join(',')==='7,8,9','each lexical scope');
expect(document.querySelector('.empty').textContent==='0','empty join');
await foldTest.dispatch(a,'sign',[]);expect(Object.is(a.config.state.zero.value,0),'signed zero result');
a.config.state.plain.value='😀'.repeat(1024);a.config.state.large.value='😀'.repeat(100000);
await foldTest.dispatch(a,'run',[0]);
expect(document.querySelector('.p').textContent==='1024','plain exact UTF8 bound');
expect(document.querySelector('.n').textContent==='100000','named exact UTF8 bound');
if({mode}===2)a.config.state.suffix.value='x';
await foldTest.dispatch(a,'run',[{mode}]);
expect(document.querySelector('[data-runtime-error]')?.dataset.runtimeError==='VALUE_REJECTED','one byte beyond bound {mode}');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium; optimized/generic differential cases"]
fn fold_join_optimized_equivalence() {
    let source = r#"app "Fold equivalence" {layout workspace;
      fn empty()->list<number>=[];
      actor main {state rows:list<number>=[];state seed:list<number>=[];
        state result:list<number>=[];state flag:bool=true;state done:bool=false;
        state nested:number=0;state rounds:number=100;
        action fast(){set done=false;set result=fold(rows,seed,(a,x)=>append(a,x));set done=true;}
        action slow(){set done=false;set result=fold(rows,seed,(a,x)=>append(a,if flag then x else x));set done=true;}
        action nested_fast(){set done=false;set result=fold(take(rows,fold(take(rows,rounds),0,(n,x)=>fold(take(rows,999),n,(m,y)=>1))),empty(),(a,x)=>append(a,x));set done=true;}
        action nested_slow(){set done=false;set result=fold(take(rows,fold(take(rows,rounds),0,(n,x)=>fold(take(rows,999),n,(m,y)=>1))),empty(),(a,x)=>append(a,if flag then x else x));set done=true;}
        action lexical(){set nested=fold([1,2,3],0,(a,x)=>a+fold([10,20],x,(b,y)=>b+y)+x);}
        view{<p>{done}</p>}}
    }"#;
    super::run_browser(
        instrument(fixture::output(source)),
        r#"
const a=foldTest.actors.get('main');
for(const [rows,seed,ok] of [[[],[],true],[[1,2],[-0,3],true],[Array(1000).fill(4),[],true],[[1],Array(999).fill(2),true],[[1,2],Array(999).fill(2),false],[Array(1001).fill(0),[],false],[[NaN],[],false],[[1],[Infinity],false]]){
 const results=[],originalRows=rows.slice(),originalSeed=seed.slice();
 for(const action of ['fast','slow']){
  a.config.state.rows.value=rows;a.config.state.seed.value=seed;a.config.state.result.value=[42];
  await foldTest.dispatch(a,action,[]);
  results.push({value:a.config.state.result.value,done:a.config.state.done.value,code:a.actions[action].failure?.code||a.actions[action].error});
 }
 expect(results.every(r=>r.done===ok),'same acceptance');
 expect(results[0].value.length===results[1].value.length&&results[0].value.every((v,i)=>Object.is(v,results[1].value[i])),'same values including signed zero');
 if(!ok)expect(results.every(r=>r.code==='VALUE_REJECTED'&&r.value[0]===42),'same refusal preserves prior value');
 expect(rows.length===originalRows.length&&rows.every((v,i)=>Object.is(v,originalRows[i])),'input unchanged');
 expect(seed.length===originalSeed.length&&seed.every((v,i)=>Object.is(v,originalSeed[i])),'seed unchanged');
}

a.config.state.rows.value=Array(1000).fill(1);
for(const action of ['nested_fast','nested_slow']){
 await foldTest.dispatch(a,action,[]);
 expect(!a.config.state.done.value&&(a.actions[action].failure?.code||a.actions[action].error)==='VALUE_REJECTED','nested step charge '+action);
}
a.config.state.rounds.value=99;
for(const action of ['nested_fast','nested_slow']){
 await foldTest.dispatch(a,action,[]);
 expect(a.config.state.done.value&&a.config.state.result.value.length===1&&a.config.state.result.value[0]===1,'same expression below ceiling reaches append '+action);
}
await foldTest.dispatch(a,'lexical',[]);
expect(a.config.state.nested.value===102,'nested binder frame retains outer values');
a.config.state.rows.value=[5];a.config.state.seed.value=[];
await foldTest.dispatch(a,'fast',[]);expect(a.config.state.done.value&&a.config.state.result.value[0]===5,'counter released after refusal');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; text fast-path constraints"]
fn fold_join_text_fast_path_constraints() {
    let source = r#"app "Text validation" {layout workspace;
      type Tiny=text{max_utf8_bytes:12;max_utf16_units:4;};
      actor main {state parts:list<Tiny>=[];state separator:text="";
        state output:Tiny="";state done:bool=false;state raw:list<text>=[];state raw_output:text="";
        action run(){set done=false;set output=join(parts,separator);set done=true;}
        action folded(){set done=false;set output=fold([1],Tiny::literal(""),(a,x)=>join(parts,separator));set done=true;}
        action raw_run(){set done=false;set raw_output=join(raw,"");set done=true;}
        view{<p>{done}</p>}}
    }"#;
    super::run_browser(
        instrument(fixture::output(source)),
        r#"
const a=foldTest.actors.get('main');
for(const [parts,separator,want] of [[[], 'x'.repeat(4096),''],[['a'],'x'.repeat(4096),'a'],[['😀','😀'],'','😀😀'],[['界','界','界','界'],'','界界界界'],[['a','b'],'界','a界b'],[['a','b'],'xxx',null],[['\ud800'],'',null]]){
 for(const action of ['run','folded']){
  a.config.state.parts.value=parts;a.config.state.separator.value=separator;a.config.state.output.value='old';
  await foldTest.dispatch(a,action,[]);
  if(want===null)expect(!a.config.state.done.value&&a.config.state.output.value==='old'&&(a.actions[action].failure?.code||a.actions[action].error)==='VALUE_REJECTED','text refusal '+action);
  else expect(a.config.state.done.value&&a.config.state.output.value===want,'text success '+action);
 }
}
// Deliberately bypass host admission: fast length checks must not let JS join
// coerce non-text values, including an unused malformed separator.
for(const [parts,separator] of [[[17],''],[[],17],[['a'],17]]){
 for(const action of ['run','folded']){
  a.config.state.parts.value=parts;a.config.state.separator.value=separator;a.config.state.output.value='old';
  await foldTest.dispatch(a,action,[]);
  expect(!a.config.state.done.value&&a.config.state.output.value==='old','malformed host text rejected '+action);
 }
}
a.config.state.raw.value=['界'.repeat(1400),17];
await foldTest.dispatch(a,'raw_run',[]);
expect(!a.config.state.done.value&&(a.actions.raw_run.failure?.code||a.actions.raw_run.error)==='VALUE_REJECTED','earlier byte overflow wins over malformed later item');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium; complete-profile fold limits"]
fn fold_join_complete_profile_seed_compatibility() {
    let source = r#"app "Complete fold" {layout workspace;
      actor main {state rows:list<number>=[];state seed:list<number>=[];
        state output:list<number>=[];state plain:text="";state text_output:text="";state done:bool=false;
        action run(){set done=false;set output=fold(rows,seed,(a,x)=>append(a,x));set done=true;}
        action text_run(){set done=false;set text_output=fold(rows,plain,(a,x)=>a+"x");set done=true;}
        view{<p>{done}</p>}}
    }"#;
    let mut out = instrument(fixture::output(source));
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "const completeValues=program.valueProfile==='complete';";
    assert_eq!(js.matches(marker).count(), 1);
    // Exercise the production validator's complete branch without requiring a
    // provider/host fixture. Production profile admission has its own tests.
    *js = js.replace(marker, &format!("program.valueProfile='complete';{marker}"));
    super::run_browser(
        out,
        r#"
const a=foldTest.actors.get('main');
a.config.state.seed.value=Array(1001).fill(1);a.config.state.plain.value='x'.repeat(4097);
for(const action of ['run','text_run']){
 a.config.state.rows.value=[];await foldTest.dispatch(a,action,[]);
 expect(a.config.state.done.value,'empty fold keeps complete seed '+action);
 expect((action==='run'?a.config.state.output.value.length:a.config.state.text_output.value.length)===(action==='run'?1001:4097),'complete seed unchanged');
 a.config.state.rows.value=[1];await foldTest.dispatch(a,action,[]);
 expect(!a.config.state.done.value&&(a.actions[action].failure?.code||a.actions[action].error)==='VALUE_REJECTED','first growth retains fold bound '+action);
}
"#,
    );
}

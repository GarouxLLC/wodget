#[path = "match_defaults.rs"]
mod fixture;

#[test]
#[ignore = "requires real Chromium and loopback IO; run explicitly"]
fn default_match_runtime_covers_options_unions_outcomes_and_provider_results() {
    let mut out = wodget::compile(fixture::RUNTIME, &fixture::policy(fixture::RUNTIME)).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.matchTest={actors,dispatch};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser(
        out,
        r#"
const a=matchTest.actors.get('main'),root=document.querySelector('[data-compartment=main]');
const check=n=>{expect(root.querySelector('.expr').textContent===String(n),'expression '+n);expect(root.querySelector('.direct').textContent===String(n),'statement '+n);};
for(const [tag,value,want] of [['A',1,101],['B',2,2],['C',3,3]]){await matchTest.dispatch(a,'choose',[{tag,value}]);check(want);}
for(const value of [null,7]){await matchTest.dispatch(a,'option',[value]);check(value===null?-1:value);await matchTest.dispatch(a,'missing',[value]);check(value===null?-1:value);}
for(const [tag,value,want] of [['Returned',8,8],['Failed',{code:'protocol',retry:'never'},-2],['Unknown',{id:'synthetic'},-2],['Cancelled',null,-2]]){await matchTest.dispatch(a,'result',[{tag,value}]);check(want);}
const originalFetch=globalThis.fetch;
try {
 for(const status of [200,400,401,599]){
  const value=status===200?{total:20}:{status};
  globalThis.fetch=async()=>new Response(JSON.stringify({tag:'Status'+status,value}),{status:200,headers:{'content-type':'application/json'}});
  await matchTest.dispatch(a,'fetch');check(status===200?20:status);
 }
 await matchTest.dispatch(a,'async_default',[{tag:'B',value:1}]);
 expect(root.querySelector('.direct').textContent==='599','await inside default is async');
} finally {globalThis.fetch=originalFetch;}
expect(!document.querySelector('[data-runtime-error]'),'no runtime errors');
"#,
    );
}

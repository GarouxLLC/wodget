use wodget::{check, limits::CompilerLimits, parser, web};

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn configurable_runtime_limits_match_compiler_admission() {
    let source = r#"app "Configured limits" {layout workspace;
      actor main {
        state rows:list<number>=[1,2,3]; state answer:number=0;
        action sum(){set answer=fold(rows,0,(a,x)=>a+x);}
        view {<p class="value">{answer}</p><p class="long">{join(["SEED","x"],"")}</p>}
      }}"#
    .replace("SEED", &"a".repeat(4096));
    let mut limits = CompilerLimits::default();
    limits.set("text_bytes", 5000).unwrap();
    limits.set("fold_steps", 2).unwrap();
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let p = limits.run(|| parser::parse(&source)).unwrap();
    let checked = limits.run(|| check::check(&p, &policy)).unwrap();
    let mut out = web::emit(&checked);
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js=js.replacen(marker,"globalThis.limitTest={actors,dispatch};\ntry{\n for(const d of Object.values(program.data))",1);
    super::run_browser_observed(
        out,
        r#"
expect(document.querySelector('.long').textContent.length===4097,'configured text limit admits output above default');
const a=limitTest.actors.get('main');
await limitTest.dispatch(a,'sum',[]);
expect(a.config.state.answer.value===0,'fold rejection does not publish a partial result');
expect(!!a.actions.sum.error,'configured fold budget rejects');
a.config.state.rows.value=[1,2];
await limitTest.dispatch(a,'sum',[]);
expect(a.config.state.answer.value===3&&!a.actions.sum.error,'configured exact fold limit succeeds');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn configurable_text_bounds_above_web_idl_range_mount_safely() {
    let source = r#"app "Large bounds" {layout workspace;actor main {
        state draft:text="hello";view {<input class="draft" bind:value={draft}><p>{draft}</p>}
    }}"#;
    let mut limits = CompilerLimits::default();
    limits.set("text_bytes", 2147483648u64).unwrap();
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let out = limits.run(|| {
        let p = parser::parse(source).unwrap();
        web::emit(&check::check(&p, &policy).unwrap())
    });
    super::run_browser_observed(
        out,
        r#"
const input=document.querySelector('.draft');
expect(!!input&&input.value==='hello','large text limit mounts successfully');
expect(input.maxLength===2147483647,'DOM hint clamps to signed Web IDL long');
input.value='updated';input.dispatchEvent(new Event('input',{bubbles:true}));
await new Promise(resolve=>setTimeout(resolve,100));
expect(document.querySelector('p').textContent==='updated','runtime still accepts typed data');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn configurable_fold_nodes_and_document_work_match_general_validation() {
    for nodes in [2, 3] {
        let source = r#"app "Fold validation" {layout workspace;record Unrelated{n:number;}
          actor main {state seed:list<number>=[0];state rows:list<number>=[1];state flag:bool=true;state answer:number=0;
            action optimized(){set answer=length(fold(rows,seed,(a,x)=>append(a,x)));}
            action general(){set answer=length(fold(rows,seed,(a,x)=>append(a,if flag then x else x)));}
            view {<p>{answer}</p>}
          }}"#;
        let mut limits = CompilerLimits::default();
        limits.set("value_nodes", nodes).unwrap();
        limits.set("document_schema_work", 1).unwrap();
        let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
        let mut out = limits
            .run(|| web::emit(&check::check(&parser::parse(source).unwrap(), &policy).unwrap()));
        let marker = "try{\n for(const d of Object.values(program.data))";
        let js = out.files.get_mut("app.js").unwrap();
        assert!(js.contains(marker));
        *js=js.replacen(marker,"globalThis.limitTest={actors,dispatch,contentPlan};\ntry{\n for(const d of Object.values(program.data))",1);
        let script = format!(
            r#"
const a=limitTest.actors.get('main');
for(const name of ['optimized','general']){{
  await limitTest.dispatch(a,name,[]);
  expect((a.actions[name].error!==null)==={reject},name+' respects aggregate node bound');
  expect(a.config.state.answer.value==={expected},name+' publishes only admitted result');
}}
expect(limitTest.contentPlan('document').bytes===6*1024*1024,'unrelated declarations do not spend traversal work');
let refused=false;try{{limitTest.contentPlan({{list:'document'}});}}catch(e){{refused=true;}}
expect(refused,'nested document schema exceeds one visit');
"#,
            reject = nodes == 2,
            expected = if nodes == 2 { 0 } else { 2 }
        );
        super::run_browser_observed(out, &script);
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn configurable_document_union_work_rejects_two_visits() {
    document_union_work(2);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn configurable_document_union_work_accepts_three_visits() {
    document_union_work(3);
}

fn document_union_work(work: usize) {
    use wodget::{ast::Type, values::documents};
    let source = r#"app "Schema work"{layout workspace;union Choice{A;B(document);}actor main{view{<p>Ready</p>}}}"#;
    let p = parser::parse(source).unwrap();
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    {
        let mut limits = CompilerLimits::default();
        limits.set("document_schema_work", work).unwrap();
        let rust = limits.run(|| documents::frame_limit(&p, &Type::Record("Choice".into())));
        let mut out = limits.run(|| {
            web::emit(&check::check_profile(&p, &policy, web::profile::Profile::Uix1).unwrap())
        });
        let marker = "try{\n for(const d of Object.values(program.data))";
        let js = out.files.get_mut("app.js").unwrap();
        assert!(js.contains(marker));
        *js=js.replacen(marker,"globalThis.limitTest={contentPlan};\ntry{\n for(const d of Object.values(program.data))",1);
        let script = format!(
            r#"
let bytes=null;try{{bytes=limitTest.contentPlan({{record:'Choice'}}).bytes;}}catch(e){{}}
expect(bytes==={expected},'union schema work agrees with Rust including empty variant');
"#,
            expected = rust.as_ref().map_or("null".to_owned(), |n| n.to_string())
        );
        assert_eq!(rust.is_ok(), work == 3);
        super::run_browser_observed(out, &script);
    }
}

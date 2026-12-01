use super::uix_selection_fixture as fixture;

const SETUP: &str = r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,35));
 const click=async s=>{q(s).click();await pause();expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'no rejected candidate');};
 const keys=()=>[...document.querySelectorAll('.keys span')].map(n=>n.textContent).join(','),status=()=>q('.status').textContent;
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_selection_toggle_removes_unloaded_and_disabled_selected_keys() {
    let source = fixture::SOURCE.replace("<button class=\"load\"", "<button class=\"disable-selected\" on:click={replace(map(rows,row=>SelectionItem<text>{key:row.key,label:row.label,disabled:row.key==\"a\" || row.disabled}))}>Disable selected</button><button class=\"load\"");
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(&source, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
await click('.load');await click('.multiple');await click('.a');await click('.c');await click('.filter');expect(keys()==='a,c'&&q('.hidden').textContent==='1','unloaded key retained');
await click('.a');expect(keys()==='c'&&status()==='accepted'&&q('.hidden').textContent==='0'&&q('.anchor').textContent==='none','retained unloaded key can be removed without a stale range anchor');
await click('.a');expect(keys()==='c'&&status()==='disabled_or_missing','missing key cannot be re-added');
await click('.load');await click('.a');await click('.disable-selected');expect(keys()==='c,a','disabled selected key retained');
await click('.a');expect(keys()==='c'&&status()==='accepted'&&q('.anchor').textContent==='none','disabled selected key can be removed');
await click('.a');expect(keys()==='c'&&status()==='disabled_or_missing','disabled key cannot be re-added');
await click('.single');await click('.load');await click('.a');await click('.disable-selected');await click('.a');expect(keys()===''&&status()==='accepted','single selection can also remove a disabled key');
"#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_selection_commands_retention_ranges_and_two_instances() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
 expect(q('.navigation').textContent==='c|d|a|d|none','navigation clamps/wraps/empty without index identity');
 await click('.load');await click('.a');expect(keys()==='a','single selects');
 await click('.c');expect(keys()==='c','single replaces');
 await click('.b');expect(keys()==='c'&&status()==='disabled_or_missing','disabled cannot select');
 await click('.missing');expect(keys()==='c'&&status()==='disabled_or_missing','missing cannot select');
 await click('.multiple');await click('.clear');await click('.range-from');
 expect(keys()==='a,c,d'&&q('.anchor').textContent==='a','explicit active anchor starts range without prior selection');
 await click('.range-disabled');expect(keys()==='a,c,d'&&status()==='disabled_or_missing','explicit disabled anchor refuses without selection change');
 await click('.clear');await click('.a');await click('.range');
 expect(keys()==='a,c,d'&&q('.anchor').textContent==='a','inclusive range excludes disabled and retains anchor');
 await click('.back');expect(keys()==='a','range shrinks around retained anchor');
 await click('.range');await click('.reverse');const revision=q('.revision').textContent;
 await click('.stale');expect(keys()==='a,c,d'&&status()==='stale_range','stale revision cannot reinterpret range');
 await click('.range');expect(keys()==='d,c,a','new revision uses current order');
 await click('.duplicate');expect(q('.revision').textContent===revision&&keys()==='d,c,a'&&status()==='invalid_options','duplicates preserve admitted options and revision');
 await click('.filter');expect(keys()==='d,c,a'&&q('.hidden').textContent==='2','retained unloaded count explicit');
 expect(q('.anchor').textContent==='none','removed anchor cleared');
 await click('.visible');expect(keys()==='c'&&q('.hidden').textContent==='0','explicit visible-only configuration prunes unloaded');
 await click('.load');await click('.multiple');await click('.all');expect(keys()==='a,c,d','all means loaded enabled only');
 await click('.limit');expect(keys()==='a,c','configuration shrinks to explicit bound in selection order');
 await click('.all');expect(keys()==='a,c'&&status()==='limit','select-all refuses truncation');
 await click('.d');expect(keys()==='a,c'&&status()==='limit','toggle refuses overflow');
 await click('.invalid-config');expect(keys()==='a,c'&&status()==='invalid_config','invalid config preserves prior bound');
 await click('.a');expect(keys()==='c','toggle removes');await click('.only');expect(keys()==='c','select-only is idempotent');
 await click('.other-load');await click('.other-toggle');expect(q('.other-count').textContent==='1'&&keys()==='c','generic instances do not share selection');
 await click('.single');await click('.a');expect(keys()==='a','single after reconfiguration');
 await click('.clear');expect(keys()===''&&q('.anchor').textContent==='none'&&q('.other-count').textContent==='1','clear affects only owning instance');
 "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_selection_prefix_operators_stop_before_invalid_tail_and_preserve_order() {
    let source = r#"app "Prefix" {layout workspace; actor main { view {
      <p class="take">{#each take_while([1,2,0,3],n=>n>0) as n key n}<span>{n}</span>{/each}</p>
      <p class="drop">{#each drop_while([1,2,0,3],n=>n>0) as n key n}<span>{n}</span>{/each}</p>
      <p class="empty">{length(take_while([],n=>true))}|{length(drop_while([],n=>true))}</p>
      <p class="all">{length(take_while([1,2],n=>true))}|{length(drop_while([1,2],n=>true))}</p>
      <p class="short">{length(take_while([0,-1],n=>if n==0 then false else length(substring("x",-1,1))>0))}|{length(drop_while([0,-1],n=>if n==0 then false else length(substring("x",-1,1))>0))}</p>
    } } }"#;
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(source, static_mode).unwrap(),
            r#"
          const text=s=>document.querySelector(s).textContent;
          expect(text('.take')==='12'&&text('.drop')==='03','ordered split at first false, no later matching values');
          expect(text('.empty')==='0|0'&&text('.all')==='2|0','empty and all-match boundaries');
          expect(text('.short')==='0|2','invalid tail predicate is never evaluated');
          expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'no hidden evaluation failure');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_selection_accepts_thousand_keys_and_rejects_over_limit_without_losing_state() {
    let rows = (0..1000)
        .map(|i| format!("{{key:{i},label:\"Item\",disabled:false}}"))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!(
        r#"app "Selection bound" {{
      import {{Selection, SelectionItem, SelectionMode, Retention}} from "./selection.ifc";
      layout workspace;
      actor main {{
        state items:list<SelectionItem<number>>=[{rows}];
        use list=Selection<number>() lifetime actor {{output count=count;output hidden_count=hidden;output result=status;action configure=configure;action replace=replace;action select_all=select_all;}}
        view {{
          <button class="load" on:click={{replace(items)}}>Load</button>
          <button class="configure" on:click={{configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),1000)}}>Configure</button>
          <button class="all" on:click={{select_all()}}>All</button>
          <button class="filter" on:click={{replace([])}}>Unload</button>
          <button class="invalid" on:click={{configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),1001)}}>Invalid</button>
          <p class="count">{{count}}</p><p class="hidden">{{hidden}}</p><p class="status">{{text(status)}}</p>
        }}
      }}
    }}"#
    );
    super::run_browser(
        fixture::compile(&source, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
      await click('.load');await click('.configure');await click('.all');
      expect(q('.count').textContent==='1000'&&q('.hidden').textContent==='0','full selection bound');
      await click('.filter');expect(q('.count').textContent==='1000'&&q('.hidden').textContent==='1000','unloaded selection retained at bound');
      await click('.invalid');expect(q('.count').textContent==='1000'&&status()==='invalid_config','over-limit config rejected without truncation');
    "#
        ),
    );
}

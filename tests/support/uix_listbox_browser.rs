use super::uix_listbox_fixture as fixture;
const SETUP: &str = r#"
 const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms??40));
 const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('listbox timeout '+f);};
 const p='.paper .ui-listbox',m='.compact .ui-listbox';
 const active=s=>document.getElementById(q(s).getAttribute('aria-activedescendant'))?.getAttribute('aria-label')??null;
 const selected=s=>[...q(s).querySelectorAll('[aria-selected="true"]')].map(n=>n.getAttribute('aria-label')).join(',');
 const key=async(s,key)=>{q(s).focus();document.documentElement.dataset.testKey=key;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
 const click=async s=>{q(s).click();await pause();};
 const nativeClick=async s=>{const r=q(s).getBoundingClientRect();document.documentElement.dataset.testClick=JSON.stringify([r.x+r.width/2,r.y+r.height/2]);await wait(()=>!document.documentElement.dataset.testClick);await pause();};
 const healthy=()=>expect(!q('[data-runtime-error],[data-ifc-runtime-error]'),'no contained render error');
 await wait(()=>q(p));healthy();
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_active_resolution_has_quadratic_comparison_bound() {
    for static_mode in [false, true] {
        for count in [24, 48] {
            let rows = (0..count)
                .map(|i| format!("{{key: \"loaded-{i}\", label: \"Item {i}\", disabled: false}}"))
                .collect::<Vec<_>>()
                .join(",");
            let selected = (0..count)
                .map(|i| format!("\"unloaded-{i}\""))
                .collect::<Vec<_>>()
                .join(",");
            let source = format!(
                r#"app "Listbox scaling" {{
              import {{Listbox, RangeRequest}} from "../../libraries/ui/listbox.wodget";
              import {{SelectionItem}} from "../../libraries/ui/selection.wodget";
              layout workspace;
              actor main {{
                state rows: list<SelectionItem<text>> = [{rows}];
                state selected: list<text> = [{selected}];
                action ignore_key(value: text) {{}} action ignore_range(value: RangeRequest<text>) {{}} action ignore_all(value: bool) {{}} view {{<Listbox types={{text}} items={{rows}} selected={{selected}} range_anchor={{null}} label="Scaling" on:chosen={{ignore_key(event)}} on:toggled={{ignore_key(event)}} on:extended={{ignore_range(event)}} on:all_requested={{ignore_all(event)}}></Listbox>}}
              }}
            }}"#
            );
            let mut output = fixture::compile(&source, static_mode).unwrap();
            let script = output.files.get_mut("app.js").unwrap();
            let marker = "compareValue:(t,x,y)=>valueCompare(t,typed(x,t),typed(y,t)),";
            assert_eq!(script.matches(marker).count(), 1);
            *script = script.replace(marker, "compareValue:(t,x,y)=>{globalThis.listboxComparisons=(globalThis.listboxComparisons||0)+1;return valueCompare(t,typed(x,t),typed(y,t));},");
            super::run_browser(
                output,
                &format!(
                    r#"
              const root=document.querySelector('.ui-listbox');
              expect(root?.querySelectorAll('[role="option"]').length==={count},'all loaded options rendered');
              expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'healthy render');
              expect(globalThis.listboxComparisons>={count}*{count},'worst-case retained-unloaded selection evaluated');
              expect(globalThis.listboxComparisons<10*{count}*{count},'comparison work bounded quadratically: '+globalThis.listboxComparisons);
              expect(document.getElementById(root.getAttribute('aria-activedescendant'))?.getAttribute('aria-label')==='Item 0','fallback active option preserved');
            "#
                ),
            );
        }
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_candidate_guard_rejects_implicit_focus_and_host_descendants() {
    let mut output = fixture::compile(fixture::SOURCE, false).unwrap();
    let script = output.files.get_mut("app.js").unwrap();
    let marker = "document.documentElement.dataset.ready='true';";
    assert!(script.contains(marker));
    *script = script.replace(
        marker,
        &format!("globalThis.testOptionContent=n=>nativePlan([n],[], 'div', true);{marker}"),
    );
    super::run_browser(
        output,
        r#"
      for(const node of [
        {kind:'host'},
        ...['focus-on-mount','autofocus','tabindex'].flatMap(name=>[
          {kind:'element',tag:'span',attrs:{[name]:'true'},dynamic:{},events:{},children:[]},
          {kind:'element',tag:'span',attrs:{},dynamic:{[name]:0},events:{},children:[]}
        ])
      ]){
        let rejected=false;try{testOptionContent(node);}catch(e){rejected=String(e).includes('UIX_CONTENT');}
        expect(rejected,'candidate guard rejects hidden focus source '+JSON.stringify(node));
      }
      expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'actual listbox remains healthy');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_native_keyboard_selection_and_pointer_focus() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
   expect(active(p)==='Cherry'&&selected(p)==='Cherry','initial controlled selection sets active descendant');
   await key(p,'ArrowDown');expect(active(p)==='Date'&&selected(p)==='Cherry','manual arrows move active without selection');
   await key(p,'Space');expect(selected(p)==='Date','Space commits single selection');
   await key(p,'Home');expect(active(p)==='Apple','Home boundary');await key(p,'ArrowDown');expect(active(p)==='Cherry','disabled option skipped');
   await key(p,'End');expect(active(p)==='Elderberry','End boundary');await key(p,'ArrowDown');expect(active(p)==='Elderberry','boundary clamps');
   await key(p,'Enter');expect(selected(p)==='Elderberry','Enter commits');
   await click('.follow');await key(p,'ArrowUp');expect(selected(p)==='Date','explicit selection-follows-focus');
   await click('.follow');await click('.orient');await key(p,'ArrowDown');expect(active(p)==='Date','off-axis key preserved');
   await key(p,'ArrowLeft');expect(active(p)==='Cherry','horizontal navigation');
   await click('.orient');await key(p,'c');expect(active(p)==='Cherry','native printable key uses timed payload');
   q('.disable').focus();await nativeClick('.paper [aria-label="Apple"]');
   expect(document.activeElement===q(p)&&active(p)==='Apple'&&selected(p)==='Apple','pointer activation keeps focus on listbox root');
   await key(m,'Home');await key(m,'ShiftArrowDown');expect(selected(m)==='Apple,Cherry','range starts at active key and skips disabled');
   await key(m,'ShiftArrowDown');expect(selected(m)==='Apple,Cherry,Date','range extends from retained anchor');
   await key(m,'ShiftArrowUp');expect(selected(m)==='Apple,Cherry','range shrinks');
   await key(m,'CtrlA');expect(selected(m)==='Apple,Cherry,Date,Elderberry','Ctrl+A selects loaded enabled universe');
   await click('.clear');await key(m,'MetaA');expect(selected(m)==='Apple,Cherry,Date,Elderberry','Cmd+A selects loaded enabled universe');
   await key(m,'Space');expect(selected(m)==='Apple,Date,Elderberry','multiple Space toggles active');
   expect(selected(p)==='Apple','second instance does not change first');healthy();
  "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_typeahead_ime_modifiers_and_timing_boundaries() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
  q(p).focus();
  const send=async(k,time,extra={})=>{const e=new KeyboardEvent('keydown',{key:k,bubbles:true,cancelable:true,...extra});Object.defineProperty(e,'timeStamp',{value:time});q(p).dispatchEvent(e);await pause();return e;};
  await send('d',1000);expect(active(p)==='Date','prefix chooses enabled option');
  await send('a',1699);expect(active(p)==='Date','699ms appends to buffer');
  await send('c',2399);expect(active(p)==='Cherry','700ms resets buffer');
  await send('e',100);expect(active(p)==='Elderberry','backwards timestamp resets buffer');
  await send('c',1000,{isComposing:true});expect(active(p)==='Elderberry','IME composition does not navigate');
  const ime=await send('ArrowUp',1100,{isComposing:true});expect(!ime.defaultPrevented&&active(p)==='Elderberry','IME native default preserved');
  const modified=await send('c',1200,{ctrlKey:true});expect(!modified.defaultPrevented&&active(p)==='Elderberry','modified text command untouched');
  const offAxis=await send('ArrowLeft',1300);expect(!offAxis.defaultPrevented,'off-axis native default preserved');
  const typed=await send('c',2000);expect(typed.defaultPrevented&&active(p)==='Cherry','handled typeahead prevents native default');
  q('.disable').focus();await pause();q(p).focus();await send('d',2050);expect(active(p)==='Date','leaving focus clears prefix buffer');
  await send('z',3000);expect(active(p)==='Date','unmatched prefix preserves active');
  expect(selected(p)==='Cherry','typeahead is manual selection by default');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_disabling_reorder_removal_empty_and_slot_lifetimes() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
  await key(p,'Home');const apple=q('.paper [aria-label="Apple"]'),id=apple.id;
  await click('.reorder');expect(q('.paper [aria-label="Apple"]')===apple&&apple.id===id&&active(p)==='Apple','keyed reorder retains nodes, refs and active key');
  await click('.disable');const count=q('.changes').textContent;
  await key(p,'ArrowUp');q('.paper [aria-label="Date"]').click();await pause();
  expect(q('.changes').textContent===count&&active(p)==='Apple'&&q(p).tabIndex===-1,'disabled keyboard/pointer cannot emit changes');
  await click('.disable');expect(q(p).tabIndex===0,'re-enabled tab order');
  await key(p,'c');expect(active(p)==='Cherry','typeahead before removal');await click('.remove');
  expect(active(p)==='Elderberry'&&!q('.paper [aria-label="Cherry"]'),'removed active resolves to admitted enabled option');
  const oldRoot=q(p),oldOption=q('.paper [aria-label="Date"]');await click('.mount');oldOption.click();oldRoot.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true}));await pause();
  const afterRemoval=q('.changes').textContent;expect(afterRemoval===count,'retired instance cannot dispatch');
  await click('.mount');expect(q(p)!==oldRoot,'remount owns new lifetime');
  await click('.empty');expect(active(p)===null&&q(m).textContent.includes('No loaded fruit'),'empty removes active relationship and exposes empty slot');
  await key(p,'Enter');expect(q('.changes').textContent===afterRemoval,'empty cannot select');healthy();
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_duplicate_candidates_and_narrow_themes() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
  expect(getComputedStyle(q('.paper')).backgroundColor!==getComputedStyle(q('.compact')).backgroundColor,'distinct themes');
  q('.gallery').style.maxWidth='320px';document.documentElement.style.zoom='2';
  for(const s of ['.unstyled .ui-listbox',p,m]){await key(s,'Home');expect(document.activeElement===q(s)&&active(s)==='Apple','narrow zoom preserves keyboard root/active');expect(getComputedStyle(q(s)).outlineStyle!=='none','focus visible');}
  const before=q(p).innerHTML;await click('.duplicate');
  expect(q('[data-runtime-error]')&&q(p).innerHTML===before,'duplicate keys reject before replacing accepted view');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_option_match_preserves_false_zero_and_record_payloads() {
    let source = r#"app "Option match" {layout workspace;
 record Tagged{tag:text;value:number;}
 actor main{
 state zero:option<number>=0;state flag:option<bool>=false;state missing:option<number>=null;
 state record:option<Tagged>={tag:"None",value:7};state result:number=-1;
 action choose(){match(record){Some(item)=>{set result=item.value;}None=>{set result=0;}}}
 view{<p class="zero">{match(zero){Some(n)=>n;None=>99;}}</p><p class="flag">{match(flag){Some(b)=>b;None=>true;}}</p><p class="missing">{match(missing){Some(n)=>n;None=>99;}}</p><button on:click={choose()}>Choose</button><p class="result">{result}</p>}
 }}"#;
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(source, static_mode).unwrap(),
            r#"
  expect(document.querySelector('.zero').textContent==='0'&&document.querySelector('.flag').textContent==='false'&&document.querySelector('.missing').textContent==='99','option tests null rather than truthiness');
  document.querySelector('button').click();await new Promise(r=>setTimeout(r,40));expect(document.querySelector('.result').textContent==='7','record tag remains payload, not option discriminator');
 "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_listbox_wires_directly_to_the_shared_selection_controller() {
    let source = r#"app "Controller composition" {
  import {Listbox} from "../../libraries/ui/listbox.wodget";
  import {Selection,SelectionItem,SelectionMode,Retention} from "../../libraries/ui/selection.wodget";
  layout workspace;
  actor main{
   state rows:list<SelectionItem<text>>=[{key:"a",label:"Apple",disabled:false},{key:"b",label:"Banana",disabled:true},{key:"c",label:"Cherry",disabled:false}];
   use choices=Selection<text>() lifetime actor{output keys=selected;output range_anchor=anchor;output options=options;output revision=revision;output selection_mode=mode;action configure=configure;action replace=replace;action select_only=only;action toggle=toggle;action range_from=range_from;action select_all=all;}
   view{<button class="load" on:click={replace(rows)}>Load</button><button class="configure" on:click={configure(SelectionMode::literal("multiple"),Retention::literal("retain_unloaded"),1000)}>Multiple</button>
   <Listbox types={text} items={options} selected={selected} range_anchor={anchor} revision={revision} multiple={compare(mode,SelectionMode::literal("multiple"))==0} label="Controller fruit" on:chosen={only(event)} on:toggled={toggle(event)} on:extended={range_from(event.anchor,event.key,event.revision)} on:all_requested={all()}></Listbox>
   }
  }
 }"#;
    super::run_browser(
        fixture::compile(source, false).unwrap(),
        r#"
  const pause=()=>new Promise(r=>setTimeout(r,40));
  document.querySelector('.load').click();await pause();document.querySelector('.configure').click();await pause();
  const root=document.querySelector('.ui-listbox');root.focus();
  document.documentElement.dataset.testKey='ShiftArrowDown';for(let i=0;i<200&&document.documentElement.dataset.testKey;i++)await pause();await pause();
  expect([...root.querySelectorAll('[aria-selected="true"]')].map(e=>e.getAttribute('aria-label')).join(',')==='Apple,Cherry','first range preserves focus anchor through shared behavior');
  expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'controller composition has no contained failure');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_dynamic_tabindex_rejects_bad_candidates_and_preserves_focusable_references() {
    let source = r#"app "Tab order" {layout workspace;actor main{
 ref root:element_ref<focusable>;state index:number=0;
 action invalid(){set index=2;}action valid(){set index=-1;}
 view{<button class="invalid" on:click={invalid()}>Invalid</button><button class="valid" on:click={valid()}>Valid</button><div class="target" ref={root} tabindex={index}>Target</div>}
 }}"#;
    super::run_browser(
        fixture::compile(source, false).unwrap(),
        r#"
  const pause=()=>new Promise(r=>setTimeout(r,40)),target=document.querySelector('.target');
  expect(target.tabIndex===0,'initial tab stop');
  document.querySelector('.invalid').click();await pause();expect(target.tabIndex===0&&document.querySelector('[data-runtime-error="UIX_TABINDEX"]'),'positive dynamic tab order rejected before commit');
  document.querySelector('.valid').click();await pause();expect(target.tabIndex===-1&&!document.querySelector('[data-runtime-error]'),'valid programmatic-focus tab order recovers');
  target.focus();expect(document.activeElement===target,'negative tab index remains focusable');
 "#,
    );
}

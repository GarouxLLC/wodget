use super::uix_controls_fixture as fixture;

const SETUP: &str = r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,40));
 const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause();}throw Error('control timeout '+f);};
 const key=async(selector,key)=>{q(selector).focus();document.documentElement.dataset.testKey=key;await wait(()=>!document.documentElement.dataset.testKey);await pause();};
 const p='.theme-paper ',c='.theme-compact ',trigger='.ui-disclosure-trigger',input='.ui-field-input';
 await wait(()=>q(p+input));
"#;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_controls_disclosure_native_keys_relationships_and_lifetimes() {
    for static_mode in [false, true] {
        super::run_browser(
            fixture::compile(fixture::SOURCE, static_mode).unwrap(),
            &format!(
                "{SETUP}{}",
                r#"
 const first=q(p+input),second=q(c+input),panel=q(p+'.ui-disclosure-panel');
 expect(first.id!==second.id,'instance refs are distinct');
 expect(q(p+'.ui-field-label').htmlFor===first.id,'native label targets owned input');
 expect(q(p+trigger).getAttribute('aria-controls')===panel.id,'trigger owns panel relationship');
 expect(first.getAttribute('aria-describedby')===q(p+'.ui-field-description').id,'only present help is described');
 expect(!second.hasAttribute('aria-describedby'),'no empty description relationship');
 q('.toggle-invalid').click();await pause();
 expect(first.getAttribute('aria-invalid')==='true','validation presentation follows caller');
 expect(first.getAttribute('aria-describedby').split(' ').length===2,'help and error refs compose');
 await key(p+trigger,'Enter');expect(panel.hidden&&panel.inert,'native Enter closes and inerts panel');
 expect(q(p+trigger).getAttribute('aria-expanded')==='false','controlled echo updates expanded');
 await key(p+trigger,'Space');expect(!panel.hidden&&!panel.inert,'native Space opens panel');
 expect(q(p+input)===first&&first.value==='Alpha','hidden panel preserves DOM value');
 await key(c+trigger,'Enter');expect(!q(c+'.ui-disclosure-panel').hidden,'second instance independently opens');
 expect(!panel.hidden,'second toggle did not close first');
 const removed=q(p+trigger),expanded=q('.unstyled '+trigger).getAttribute('aria-expanded');q('.toggle-mounted').click();await pause();removed.click();await pause();
 expect(q('.unstyled '+trigger).getAttribute('aria-expanded')===expanded,'retired callback cannot change its own controlled state');
 expect(!q(p+trigger)&&!q(c+'.ui-disclosure-panel').hidden,'retired trigger cannot change surviving instance');
 q('.toggle-mounted').click();await pause();expect(q(p+input)!==first&&q(p+input).value==='Alpha','new lifetime reads controlled value');
 expect(q(p+trigger).getAttribute('aria-expanded')===expanded&&!q(p+'.ui-disclosure-panel').hidden,'remount retains unchanged controlled open state');
 expect(q(p+'.caller-slot').textContent==='Caller-owned explanation','caller slot is retained in native wrapper');
 "#
            ),
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_controls_field_edit_gates_controlled_echo_and_optional_outputs() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 const edit=async(value)=>{q(p+input).value=value;q(p+input).dispatchEvent(new Event('input',{bubbles:true}));await pause();};
 await edit('Edited 😀');expect(q('.counts').textContent.includes('Edits: 1'),'one typed edit intent');
 expect(q('.unstyled '+input).value==='Edited 😀','parent echo updates another consumer');
 expect(q(c+input).value==='Beta','other controlled value untouched');
 for(const toggle of ['.toggle-readonly','.toggle-disabled']){
   q(toggle).click();await pause();const counts=q('.counts').textContent;
   await edit('forged');expect(q('.counts').textContent===counts,'readonly/disabled suppress synthetic edit intent');
   const before=q(p+trigger).getAttribute('aria-expanded');q(p+trigger).click();await pause();
   if(toggle==='.toggle-disabled')expect(q(p+trigger).getAttribute('aria-expanded')===before,'disabled suppresses toggle');
   else {q(p+trigger).click();await pause();}
   q(toggle).click();await pause();
 }
 expect(q(p+input).value==='Edited 😀','controlled echo restores rejected edit');
 await key(p+input,'Tab');expect(q('.counts').textContent.includes('touches: 1'),'native blur emits touched after commit');
 q('.unstyled '+input).focus();q('.toggle-invalid').focus();await pause();
 expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'optional touched listener may be absent');
 q('.toggle-invalid').click();await pause();
 expect(q(p+input).getAttribute('aria-invalid')==='true','successful interaction continues after omitted listener blur');
 expect(!document.querySelector('[data-runtime-error],[data-ifc-runtime-error]'),'continued interaction has no contained render failure');
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_controls_themes_unstyled_and_zoom_keep_native_focus_reachable() {
    super::run_browser(
        fixture::compile(fixture::SOURCE, false).unwrap(),
        &format!(
            "{SETUP}{}",
            r#"
 expect(getComputedStyle(q(p+trigger)).backgroundColor!==getComputedStyle(q(c+trigger)).backgroundColor,'two distinct themes');
 expect(getComputedStyle(q('.unstyled '+trigger)).backgroundColor!==getComputedStyle(q(p+trigger)).backgroundColor,'headless native presentation');
 document.querySelector('.gallery').style.maxWidth='320px';document.documentElement.style.zoom='2';
 for(const prefix of ['.unstyled ',p,c]){
   await key(prefix+trigger,'Enter');
   if(q(prefix+'.ui-disclosure-panel').hidden)await key(prefix+trigger,'Enter');
   await key(prefix+trigger,'Tab');expect(document.activeElement===q(prefix+input),'Tab reaches field at narrow width and 200% CSS zoom');
   expect(getComputedStyle(q(prefix+input)).outlineStyle!=='none','keyboard focus remains visible');
 }
 "#
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_controls_pure_transition_matrix() {
    let source = r#"app "Pure control transitions" {
      import {disclosure_next} from "../../libraries/ui/disclosure.wodget";
      import {field_editable} from "../../libraries/ui/form-field.wodget";
      layout workspace;
      actor main { view {
        <p class="toggle">{disclosure_next(false,false)} {disclosure_next(true,false)} {disclosure_next(false,true)} {disclosure_next(true,true)}</p>
        <p class="edit">{field_editable(false,false)} {field_editable(true,false)} {field_editable(false,true)} {field_editable(true,true)}</p>
      } }
    }"#;
    super::run_browser(
        fixture::compile(source, false).unwrap(),
        r#"
      expect(document.querySelector('.toggle').textContent.trim()==='true false false true','disclosure transition truth table');
      expect(document.querySelector('.edit').textContent.trim()==='true false false false','readonly and disabled transition truth table');
    "#,
    );
}

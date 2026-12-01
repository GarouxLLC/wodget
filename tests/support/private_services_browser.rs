//! Local document services through the unmodified neutral mounted module.
//! IFC-FLOW4: there is one compilation path. The reader, editor and scroll
//! adapters admit their ABI for every program (P20, F28-F30), so the journeys
//! that had a strict and a disabled twin (M1-M3, M9, M10) now run with and
//! without the `trusted_document_observers` host contract. The host supplies
//! the presentation profile exactly when the program declares the contract
//! (P18, N17). Browser evidence only, and only when these ignored tests are
//! run.
use std::collections::BTreeMap;
use wodget::{
    providers::neutral::{admission, authoring, build},
    web::profile::Profile,
};

use super::uix_scroll_browser::fixture as scroll_fixture;

const DECLARATION: &str = "browser host contract trusted_document_observers;";

/// What is left of `disabled_private_presentation_default_profile_starts`.
/// That test compiled `browser presentation private` for the default target
/// with enforcement disabled and checked that the page starts and handles a
/// click. The declaration for the default target is now `UIX_PROFILE` (P1,
/// asserted in `tests/browser_presentation.rs`) and there is no enforcement
/// mode (M1-M3), so the declared half is retired. The start and the click are
/// kept for the same program without the declaration. The page is compiled
/// with `wodget::compile`, the legacy demo page: it never
/// reaches `pnAdmit` or the reader, editor or scroll adapters, so it is not
/// evidence for either branch of N17 or for P20. It shows only that a
/// label-free program starts on the default target.
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn a_program_without_the_host_contract_starts_on_the_default_target() {
    let source = r#"app "Default target" {layout workspace;actor main{state label:text="Synthetic";action change(){set label="Changed";}view{<p class="sample">{label}</p><button on:click={change()}>Change</button>}}}"#;
    let program = wodget::parser::parse(source).unwrap();
    let prepared = authoring::derive(&program, &Default::default(), &Default::default()).unwrap();
    let out = wodget::compile(source, &prepared.policy).unwrap();
    super::run_browser(
        out,
        r#"
expect(document.querySelector('.sample')?.textContent==='Synthetic','default-target program starts');
document.querySelector('button').click();
await new Promise(resolve=>setTimeout(resolve,40));
expect(document.querySelector('.sample').textContent==='Changed','default-target event updates');
"#,
    );
}

/// N17, the branch for a program with no host contract, through the neutral
/// mounted module. Such a program is refused a host that supplies a profile,
/// and starts when the host supplies none.
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn a_program_without_the_host_contract_refuses_a_supplied_profile_and_starts_without_one() {
    let source = r#"app "Undeclared host contract" {layout workspace;actor main{state label:text="Synthetic";action change(){set label="Changed";}view{<p class="sample">{label}</p><button class="change" on:click={change()}>Change</button>}}}"#;
    run(
        source,
        r#"
expect(!Object.hasOwn(env,'presentation'),'the harness supplies no profile to an undeclared program');
let code='MOUNTED',surface=null;try{surface=await module.mount(root,{...env,presentation:{profile:'trusted-document-v1'}});}catch(error){code=error?.code??'UNCODED';}if(surface)surface.dispose();
expect(code==='CAP_DENIED'&&!root.childNodes.length,'a host must not supply a profile to a program that requires none: '+code);
const mounted=await module.mount(root,env);await until(()=>q('.sample')?.textContent==='Synthetic','undeclared program starts');
q('.change').click();await until(()=>q('.sample').textContent==='Changed','undeclared program handles its event');
mounted.dispose();expect(!root.childNodes.length,'undeclared program disposed');
"#,
    );
}

fn declared_source(source: &str) -> String {
    source.replace("\r\n", "\n").replace(
        "layout workspace;",
        &format!("{DECLARATION}layout workspace;"),
    )
}

/// The same program without the host contract declaration.
fn undeclared(source: &str) -> String {
    assert_eq!(source.matches(DECLARATION).count(), 1);
    source.replace(DECLARATION, "")
}

fn document_source(source: &str) -> String {
    let source = declared_source(source)
        .replace("  capability load query(LoadInput) -> Loaded;", "")
        .replace("uses load,", "uses")
        .replace("  capability open_link mutation(text) -> Opened;", "")
        .replace("    parse,\n    open_link;", "    parse;");
    let start = source.find("    resource initial:").unwrap();
    let end = source[start..].find("    action loaded(").unwrap() + start;
    let mut source = format!("{}{}", &source[..start], &source[end..]);
    for (operation, adapter) in [
        ("reader", "document_reader"),
        ("editor", "document_editor"),
        ("command", "editor_command"),
        ("editor_state", "editor_state"),
        ("parse", "document_parse"),
        ("export_doc", "document_export"),
    ] {
        let marker = format!("capability {operation} ");
        if let Some(start) = source.find(&marker) {
            let end = source[start..].find(';').unwrap() + start;
            source.insert_str(end, &format!(" host {adapter}"));
        }
    }
    source
}

/// Compiles through the one neutral mounted path and runs the journey. `env`
/// carries the presentation profile exactly when the source declares the host
/// contract.
fn run(source: &str, journey: &str) {
    let declared = source.contains(DECLARATION);
    let linked = super::uix_assets_browser::assets::link(source, "module {}").unwrap();
    let prepared = authoring::derive(&linked.program, &BTreeMap::new(), &BTreeMap::new()).unwrap();
    assert!(prepared.used_bindings.is_empty());
    assert!(prepared.approval.bindings.is_empty());
    let inputs =
        admission::Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    let plan = build::Plan::parse(
        &serde_json::json!({"schema_version":2,"target":"embed_static","materials":{},"asset_delivery":"inline"}).to_string(),
    )
    .unwrap();
    let checked = plan
        .admit(
            &linked.program,
            &prepared.policy,
            Profile::Uix1,
            &inputs,
            &prepared.approval,
        )
        .unwrap();
    let mut out = plan.emit(&checked, &BTreeMap::new()).unwrap();
    out.files.remove("execution.profile.json");
    out.files.insert("index.html".into(), "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"/app.css\"></head><body><script src=\"/ses.js\"></script><script src=\"/app.js\"></script></body></html>".into());
    out.files.insert("app.js".into(), "lockdown();".into());
    let body = format!(
        r#"
const module=await import('/app.mjs'),root=document.createElement('main');document.body.append(root);
const env={{bindings:{{}},plans:{{}},session:null,signal:new AbortController().signal,presentation:{{profile:'trusted-document-v1'}},approved_environment:{{approval_digest:{}}}}};
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const until=async(predicate,message)=>{{for(let i=0;i<400;i++){{if(predicate())return;await pause(10);}}throw Error(message+' / '+root.textContent.slice(-400));}};
const q=s=>root.querySelector(s),storageBefore=[JSON.stringify(Object.entries(localStorage)),JSON.stringify(Object.entries(sessionStorage))];
{}
expect(JSON.stringify(Object.entries(localStorage))===storageBefore[0]&&JSON.stringify(Object.entries(sessionStorage))===storageBefore[1],'local document services do not persist content');
"#,
        serde_json::to_string(checked.approval_digest()).unwrap(),
        journey
    );
    const SUPPLIED: &str = "presentation:{profile:'trusted-document-v1'},";
    assert_eq!(body.matches(SUPPLIED).count(), 1);
    let body = if declared {
        body
    } else {
        body.replace(SUPPLIED, "")
    };
    let evidence = super::run_browser_observed(out, &body);
    let events: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(evidence.join("network.json")).unwrap()).unwrap();
    let base = events
        .iter()
        .find(|event| {
            event["type"] == "Document" && event["url"].as_str().unwrap().starts_with("http:")
        })
        .unwrap()["url"]
        .as_str()
        .unwrap();
    for event in &events {
        let url = event["url"].as_str().unwrap();
        assert!(
            url.starts_with("data:")
                || [
                    "",
                    "app.css",
                    "app.js",
                    "ses.js",
                    "browser-test.js",
                    "app.mjs",
                    "favicon.ico"
                ]
                .iter()
                .any(|path| url == format!("{base}{path}")),
            "unexpected outward request: {event}"
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn reader_complete_document_inline_media_checked_route_and_retirement() {
    reader_journey(true);
}
/// P20, F28 (was `disabled_reader_complete_document_navigation_recovery_and_retirement`).
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn reader_journey_is_the_same_without_the_host_contract() {
    reader_journey(false);
}
fn reader_journey(declared: bool) {
    let source = document_source(include_str!("../../examples/uix-document-reader.wodget"))
        .replace("layout workspace;", r#"layout workspace;asset red:image from "./red.png";
record RouteId {id:text;} union Route {Home;Item(RouteId);}record Location {route:option<Route>;}
capability go mutation(Route)->Location host history_push configuration {routes:{Home:{path:"/"},Item:{path:"/items/:id"}},fallback:"Home"};"#)
        .replace("uses\n", "uses go,\n")
        .replace("images: [],", "images: [DocumentImage {key:\"logo\",image:red}],")
        .replace("set copied = value;", "set copied = value;set current = value;")
        .replace("    state format:", &format!(r#"    state candidate_text:text="{}";state fault:bool=false;
action reject_candidate(){{set fault=true;}}action repair_candidate(){{set fault=false;}}
    state format:"#, "x".repeat(3600)))
        .replace("<p class=\"reader-status\">", r#"<button class="reject-candidate" on:click={reject_candidate()}>Reject candidate</button><button class="repair-candidate" on:click={repair_candidate()}>Repair candidate</button><p class="candidate">{if fault then candidate_text+candidate_text else "Accepted"}</p><p class="reader-status">"#);
    let source = if declared {
        source
    } else {
        undeclared(&source)
    };
    run(
        &source,
        r#"
let mounted=await module.mount(root,{...env,navigation:true});
const parse=async text=>{q('.source').value=text;q('.source').dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();await until(()=>q('.message').textContent==='Parsed','private source parsed');};
const full='# Synthetic private report\n\n![Local emblem](logo)\n\n[Open synthetic record](/items/synthetic-private-record)\n\n'+Array.from({length:600},(_,i)=>'Paragraph '+i+' '+('local synthetic content '.repeat(20))).join('\n\n')+'\n\n## Final private section\n\nEnd of complete document';
await parse(full);await until(()=>q('.doc-root img')?.naturalWidth===1&&q('.reader-status').textContent==='Document ready','inline private media ready');
expect(q('.doc-root').textContent.includes('Paragraph 599')&&q('.doc-root').textContent.endsWith('End of complete document'),'complete long private document rendered through its final section');
expect(q('.source').value===full&&q('.characters').textContent===String(full.length),'full private doc_text retained beyond ordinary text limits');
expect(q('.doc-root img').src.startsWith('data:image/png;base64,'),'reader media stays inline');
const anchor=q('.doc-root a');expect(anchor.getAttribute('href')==='/items/synthetic-private-record','real approved reader href retained');
let modifiedNative=false;anchor.addEventListener('click',event=>{modifiedNative=!event.defaultPrevented;event.preventDefault();},{once:true});anchor.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,ctrlKey:true}));expect(modifiedNative,'modified approved link retains native navigation semantics');
const acceptedReader=q('.doc-root'),actor=q('[data-compartment=main]');q('.reject-candidate').click();await until(()=>actor.dataset.runtimeError==='VALUE_REJECTED','private candidate text bound rejects');expect(q('.doc-root')===acceptedReader&&acceptedReader.textContent.endsWith('End of complete document')&&q('.candidate').textContent==='Accepted'&&q('.source').value===full,'rejected private candidate preserves complete accepted reader and source');
const beforeRejectedLink=location.href;anchor.click();await pause(50);expect(location.href===beforeRejectedLink,'degraded private reader cannot publish hidden navigation');q('.repair-candidate').click();await until(()=>!actor.hasAttribute('data-runtime-error')&&!q('[data-ifc-runtime-error]'),'owned action repairs private candidate');expect(q('.doc-root')===acceptedReader&&q('.source').value===full,'repair retains accepted private document');
anchor.click();await until(()=>location.pathname==='/items/synthetic-private-record','reader performs checked actual route navigation');
q('.capture').click();await until(()=>q('.same').textContent==='true','private component retains owned document');
await parse('# Replacement private report');await until(()=>q('.doc-root h1')?.textContent==='Replacement private report','replacement document');
q('.forward').click();await until(()=>q('.doc-root h2')?.textContent==='Final private section','retained full document restores');
q('.export').click();await until(()=>q('.message').textContent==='Exported','local export completes');expect(q('.exported').value.includes('Paragraph 599')&&q('.exported').value.includes('End of complete document'),'local export retains complete private content');
const accepted=q('.doc-root');q('.source').value='x'.repeat(400001);q('.source').dispatchEvent(new Event('input',{bubbles:true}));q('.parse').click();await until(()=>q('.message').textContent==='Document limit exceeded.','private parse preserves document bound');expect(q('.doc-root')===accepted&&accepted.textContent.endsWith('End of complete document')&&!q('[data-runtime-error]'),'failed local conversion retains complete accepted private document');
const originalDecode=HTMLImageElement.prototype.decode,pending=[];HTMLImageElement.prototype.decode=function(){return new Promise((resolve,reject)=>pending.push({image:this,resolve,reject}));};
await parse('![Retiring image](logo)');await until(()=>pending.length===1,'deferred local media decode');const stale=pending[0];
await parse('# Current private report');await until(()=>q('.doc-root h1')?.textContent==='Current private report'&&q('.reader-status').textContent==='Document ready','replacement settles');
stale.reject(Error('synthetic decode failure'));await pause(40);expect(!stale.image.hasAttribute('src')&&q('.reader-status').textContent==='Document ready','stale private media failure cannot alter current reader');
await parse('![Disposing image](logo)');await until(()=>pending.length===2,'pending decode before disposal');const retiredParse=q('.parse'),late=pending[1];mounted.dispose();expect(!root.childNodes.length,'reader mount disposed');
HTMLImageElement.prototype.decode=originalDecode;mounted=await module.mount(root,{...env,navigation:true});await parse('# Fresh private mount');await until(()=>q('.reader-status').textContent==='Document ready','fresh reader ready');
const fresh=q('.doc-root');let mutations=0;const observer=new MutationObserver(records=>mutations+=records.length);observer.observe(root,{subtree:true,childList:true,characterData:true,attributes:true});
late.resolve();retiredParse.click();await pause(60);observer.disconnect();expect(q('.doc-root')===fresh&&fresh.textContent==='Fresh private mount'&&mutations===0,'late media and retired control cannot mutate replacement');mounted.dispose();
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn editor_native_edit_commands_state_export_failures_and_disposal() {
    editor_journey(true);
}
/// P20, F29 (was `disabled_editor_native_edit_export_and_disposal`).
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn editor_journey_is_the_same_without_the_host_contract() {
    editor_journey(false);
}
fn editor_journey(declared: bool) {
    let source = document_source(include_str!("../../examples/uix-document-editor.wodget"))
        .replace("    ref edit:", r#"    state draft_source:option<doc_text>=null;
action bootstrap(){match(draft_source){Some(value)=>{await settled result=parse(ParseInput{source:value,format:Format::literal("markdown")});match(result){Returned(reply)=>{match(reply){Ok(v)=>{set current=document_value(v.document);set message="Ready to edit";}Error(e)=>{set message=text(e.message);}}}Failed(e)=>{set message="Parse failed";}Cancelled=>{}Unknown(e)=>{set message="Parse uncertain";}}}None=>{}}}
    ref edit:"#)
        .replace("<h1>Project notebook</h1>", r#"<h1>Project notebook</h1><textarea class="source" bind:value={draft_source}></textarea><button class="bootstrap" on:click={bootstrap()}>Open private draft</button><p class="revision">{text(revision)}</p><textarea class="saved" readonly="true" bind:value={saved}></textarea>"#);
    let source = if declared {
        source
    } else {
        undeclared(&source)
    };
    run(
        &source,
        r#"
let mounted=await module.mount(root,env);
const open=async()=>{q('.source').value='# Private synthetic notebook\n\nPrivate editable paragraph\n\nFinal private paragraph';q('.source').dispatchEvent(new Event('input',{bubbles:true}));q('.bootstrap').click();await until(()=>q('.editor-surface p')&&q('.status').textContent==='Ready to edit','private editor ready');};await open();
let editor=q('.editor-surface');expect(editor.contentEditable==='true','native private editing surface');
const end=element=>{const walker=document.createTreeWalker(element,NodeFilter.SHOW_TEXT);let text,last;while(text=walker.nextNode())last=text;editor.focus();document.getSelection().setBaseAndExtent(last,last.length,last,last.length);};
end(editor.querySelector('p'));document.documentElement.dataset.testType=' private native edit';await until(()=>!document.documentElement.dataset.testType&&q('.status').textContent==='Draft updated','native edit delivered to private actor');
let text=editor.querySelector('p').firstChild;editor.focus();document.getSelection().setBaseAndExtent(text,0,text,7);await pause(30);const beforeFormat=Number(q('.revision').textContent);q('.bold').click();await until(()=>editor.querySelector('strong')?.textContent==='Private'&&q('.bold').getAttribute('aria-pressed')==='true'&&Number(q('.revision').textContent)>beforeFormat,'private state query and command formatting acknowledged by actor');
q('.save').click();await until(()=>q('.saved').value.includes('private native edit')&&q('.saved').value.includes('**Private**'),'private snapshot exported locally');const saved=editor.textContent;
end([...editor.querySelectorAll('p')].at(-1));document.documentElement.dataset.testType=' UNSAVED';await until(()=>!document.documentElement.dataset.testType&&editor.textContent.includes('UNSAVED'),'private unsaved edit');
q('.reload').click();await until(()=>editor.textContent===saved,'parse and reload retain saved private edit');expect(editor.textContent.includes('private native edit')&&editor.querySelector('strong')?.textContent==='Private','private content and formatting survive export parse');
const beforePaste=editor.textContent,rich=new DataTransfer();rich.setData('text/plain','Rejected');rich.setData('text/html','<a href="https://example.test/private">Rejected</a>');editor.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:rich}));await until(()=>q('.status').textContent==='paste_rejected','unsupported private rich paste rejected');expect(editor.textContent===beforePaste,'failure retains accepted private document');
const retiredBold=q('.bold'),retiredSave=q('.save');retiredSave.click();mounted.dispose();expect(!root.childNodes.length,'editor disposed with queued local work');
mounted=await module.mount(root,env);await open();editor=q('.editor-surface');await pause(40);const fresh=editor.textContent,status=q('.status').textContent;retiredBold.click();retiredSave.click();await pause(60);expect(editor.textContent===fresh&&q('.status').textContent===status&&!editor.textContent.includes('private native edit'),'retired editor commands and completion cannot alter new session');mounted.dispose();expect(!root.childNodes.length,'replacement editor disposed');
"#,
    );
}

fn scroll_source() -> String {
    declared_source(scroll_fixture::SOURCE).replace(
        "capability scroll mutation(ScrollInput)->ScrollReply;",
        "capability scroll mutation(ScrollInput)->ScrollReply host scroll_to;",
    )
}

fn scroll_journey(settle_previous_scroll: bool, stale_completion: bool) {
    run(
        &scroll_source(),
        &r#"
let mounted=await module.mount(root,env);await until(()=>q('.scroller'),'private scroller');
const scroller=q('.scroller'),outer=q('.outer'),page=window.scrollY;
for(const [button,expected]of [['start',300],['center',260],['end',220],['nearest',220]]){scroller.scrollTop=0;q('.'+button).click();await until(()=>q('.status').textContent==='applied','private '+button+' scroll');expect(Math.abs(scroller.scrollTop-expected)<1,'private '+button+' alignment');expect(outer.scrollTop===0&&window.scrollY===page,'owned scroll preserves outer geometry');}
for(const [button,status]of [['absent','not_mounted'],['outside','invalid_input']]){q('.'+button).click();await until(()=>q('.status').textContent===status,'private reference refusal');expect(scroller.scrollTop===220,'refused private scroll has no effect');}
scroller.style.transform='scale(0.8)';q('.start').click();await until(()=>q('.status').textContent==='unsupported','unsupported geometry refused');scroller.style.transform='none';
scroller.scrollTop=0;/* settle previous scroll */const calls=[],original=scroller.scrollTo;scroller.scrollTo=function(options){calls.push(options.behavior);const result=original.call(this,options);/* stale completion */return result;};
q('.smooth').click();await until(()=>q('.status').textContent==='applied','private smooth scroll started');const retired=q('.smooth');expect(calls.includes('smooth'),'private scroll dispatches native smooth motion');mounted.dispose();expect(calls.at(-1)==='instant'&&!root.childNodes.length,'disposal stops owned private motion: '+JSON.stringify(calls)+' / '+root.childNodes.length);
mounted=await module.mount(root,env);await until(()=>q('.scroller'),'fresh scroll owner');retired.click();await pause(80);expect(q('.scroller')!==scroller&&q('.scroller').scrollTop===0&&q('.status').textContent==='Ready','retired scroll callback cannot move fresh owner');mounted.dispose();
"#.replace("/* settle previous scroll */", if settle_previous_scroll { "await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));" } else { "" })
        .replace("/* stale completion */", if stale_completion { "if(options.behavior==='smooth'){expect(this.scrollTop<options.top,'new motion has not reached its destination');this.dispatchEvent(new Event('scrollend'));}" } else { "" }),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn scroll_owned_geometry_refusals_and_motion_retirement() {
    scroll_journey(true, false);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn scroll_rapid_repeat_retires_new_motion_after_prior_scrollend() {
    scroll_journey(false, false);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn scroll_stale_scrollend_cannot_release_new_motion() {
    // Deliver a prior completion at the new native smooth dispatch boundary.
    // This makes the ordering independent of Chromium's scroll-event timing;
    // the adjacent rapid-repeat case also exercises ordinary native delivery.
    scroll_journey(true, true);
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn scroll_fractional_destination_releases_completed_motion() {
    run(
        &scroll_source(),
        r#"
const mounted=await module.mount(root,env);await until(()=>q('.scroller'),'private fractional scroller');
const scroller=q('.scroller');q('.before').style.height='300.25px';await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
let completions=0;scroller.addEventListener('scrollend',()=>completions++);const calls=[],original=scroller.scrollTo;scroller.scrollTo=function(options){calls.push(options.behavior);return original.call(this,options);};
q('.smooth').click();await until(()=>q('.status').textContent==='applied'&&completions>0,'native fractional scroll completes');expect(Math.abs(scroller.scrollTop-300.25)<1,'native destination retains fractional geometry within pixel precision');
mounted.dispose();expect(JSON.stringify(calls)==='["smooth"]'&&!root.childNodes.length,'completed fractional motion releases ownership before disposal');
"#,
    );
}

/// P20, F30 (new): the scroll adapter admits its ABI without the host contract.
#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn scroll_alignment_is_the_same_without_the_host_contract() {
    run(
        &undeclared(&scroll_source()),
        r#"
const mounted=await module.mount(root,env);await until(()=>q('.scroller'),'undeclared scroller');
const scroller=q('.scroller'),outer=q('.outer'),page=window.scrollY;
q('.start').click();await until(()=>q('.status').textContent==='applied','undeclared start scroll');
expect(Math.abs(scroller.scrollTop-300)<1&&outer.scrollTop===0&&window.scrollY===page,'owned scroll applies without the host contract');
mounted.dispose();expect(!root.childNodes.length,'undeclared scroll owner disposed');
"#,
    );
}

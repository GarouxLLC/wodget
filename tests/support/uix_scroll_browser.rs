#[path = "uix_scroll.rs"]
pub(super) mod fixture;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scroll_static_backend_matches_pure_alignment_model() {
    use wodget::{
        check, parser,
        render::scroll::{Block, position},
        web::{profile::Profile, static_execution},
    };
    let p = parser::parse(fixture::SOURCE).unwrap();
    let policy = fixture::policy(&p);
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let mut out = static_execution::emit(&checked, None).unwrap();
    let js = out.files.get_mut("app.js").unwrap();
    let marker = "try{\n for(const d of Object.values(program.data))";
    assert!(js.contains(marker));
    *js = js.replacen(
        marker,
        &format!("globalThis.scrollTestPosition=scrollPosition;\n{marker}"),
        1,
    );
    let mut cases = vec![];
    for current in [0., 50., 100., 300.] {
        for start in [-40., 0., 60., 150., 300., 600.] {
            for height in [0., 20., 100., 200.] {
                for (block, name) in [
                    (Block::Start, "start"),
                    (Block::Center, "center"),
                    (Block::End, "end"),
                    (Block::Nearest, "nearest"),
                ] {
                    cases.push(serde_json::json!([
                        current,
                        start,
                        height,
                        100,
                        500,
                        name,
                        position(current, start, height, 100., 500., block).unwrap()
                    ]));
                }
            }
        }
    }
    super::run_browser(
        out,
        &format!(
            r#"
 for(const [current,start,height,viewport,extent,block,expected] of {})expect(scrollTestPosition(current,start,height,viewport,extent,block)===expected,'Rust/emitted alignment agrees');
 const q=s=>document.querySelector(s);q('.center').click();
 for(let i=0;i<100&&q('.status').textContent!=='applied';i++)await new Promise(r=>setTimeout(r,10));
 expect(q('.status').textContent==='applied'&&q('.scroller').scrollTop===260,'static backend uses same registered scroll adapter');
 "#,
            serde_json::to_string(&cases).unwrap()
        ),
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scroll_active_modal_contains_target_and_scroller() {
    let source=fixture::SOURCE.replace("<div class=\"outer\">",r#"<dialog open={true} aria-label="Scroll test"><button class="modal-outside" on:click={move(outside,ScrollBlock::literal("start"),ScrollBehavior::literal("instant"))}>Outside modal</button><button class="modal-inside" on:click={move(target,ScrollBlock::literal("start"),ScrollBehavior::literal("instant"))}>Inside modal</button><div class="outer">"#).replace("</div></div>","</div></div></dialog>");
    super::run_browser(
        fixture::compile(&source),
        r#"
 const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
 const wait=async f=>{for(let i=0;i<100;i++){if(f())return;await pause(15);}throw Error('modal scroll timeout '+q('.status').textContent);};
 await wait(()=>document.documentElement.dataset.ready==='true');expect(q('dialog').matches(':modal'),'native modal active');
 q('.modal-outside').click();await wait(()=>q('.status').textContent==='denied');expect(q('.scroller').scrollTop===0,'outside modal target refused');
 q('.modal-inside').click();await wait(()=>q('.status').textContent==='applied');expect(q('.scroller').scrollTop===300,'owned modal scroller works');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scroll_registered_alignment_and_refusals() {
    super::run_browser(
        fixture::compile(fixture::SOURCE),
        r#"
 const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
 const wait=async f=>{for(let i=0;i<100;i++){if(f())return;await pause(15);}throw Error('scroll timeout '+q('.status').textContent);};
 await wait(()=>document.documentElement.dataset.ready==='true');
 const scroller=q('.scroller'),outer=q('.outer'),page=window.scrollY;
 for(const [button,expected]of [['start',300],['center',260],['end',220],['nearest',220]]){
  scroller.scrollTop=0;q('.'+button).click();await wait(()=>q('.status').textContent==='applied');
  expect(Math.abs(scroller.scrollTop-expected)<1,button+' aligns registered scroller');
  expect(outer.scrollTop===0&&window.scrollY===page,'outer ancestors never scroll');
 }
 q('.nearest').click();await wait(()=>q('.status').textContent==='applied');expect(scroller.scrollTop===220,'visible target retains nearest position');
 for(const [button,status]of [['absent','not_mounted'],['outside','invalid_input']]){q('.'+button).click();await wait(()=>q('.status').textContent===status);expect(scroller.scrollTop===220,'refusal has no scroll effect');}
 scroller.style.transform='scale(0.8)';q('.start').click();await wait(()=>q('.status').textContent==='unsupported');scroller.style.transform='none';
 scroller.style.display='flex';scroller.style.flexDirection='column-reverse';q('.start').click();await wait(()=>q('.status').textContent==='unsupported');scroller.style.display='block';scroller.style.flexDirection='row';
 const target=q('.target');
 for(const position of ['sticky','fixed','absolute']){target.style.position=position;target.style.top='0';scroller.scrollTop=350;const before=scroller.scrollTop;q('.center').click();await wait(()=>q('.status').textContent==='unsupported');expect(scroller.scrollTop===before,'non-scroll-relative '+position+' refused before dispatch');}
 target.style.position='static';target.style.display='contents';q('.start').click();await wait(()=>q('.status').textContent==='unsupported');target.style.display='block';
 q('.toggle').click();await wait(()=>!q('.target'));q('.start').click();await wait(()=>q('.status').textContent==='not_mounted');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scroll_requires_declared_scroll_container_registration() {
    let source = fixture::SOURCE.replace(
        "ref scroller:element_ref<scroll_container>",
        "ref scroller:element_ref<element>",
    );
    super::run_browser(
        fixture::compile(&source),
        r#"
 document.querySelector('.start').click();
 for(let i=0;i<100&&document.querySelector('.status').textContent==='Pending';i++)await new Promise(r=>setTimeout(r,10));
 expect(document.querySelector('.status').textContent==='invalid_input','generic element registration does not grant scroller authority');
 expect(document.querySelector('.scroller').scrollTop===0,'unregistered scroller untouched');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_scroll_smooth_motion_retires_with_target_and_respects_reduced_motion() {
    super::run_browser(
        fixture::compile(fixture::SOURCE),
        r#"
 const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
 const wait=async f=>{for(let i=0;i<100;i++){if(f())return;await pause(10);}throw Error('scroll timeout');};
 await wait(()=>document.documentElement.dataset.ready==='true');const scroller=q('.scroller');
 q('.smooth').click();await wait(()=>q('.status').textContent==='applied');q('.toggle').click();await wait(()=>!q('.target'));
 await pause(50);const stopped=scroller.scrollTop;await pause(200);expect(scroller.scrollTop===stopped,'retiring target stops owned smooth motion');
 q('.toggle').click();await wait(()=>q('.target'));scroller.scrollTop=0;
 const original=window.matchMedia;window.matchMedia=query=>query==='(prefers-reduced-motion:reduce)'?{matches:true}:original.call(window,query);
 q('.smooth').click();await wait(()=>q('.status').textContent==='applied');expect(scroller.scrollTop===300,'reduced motion chooses instant behavior');
 window.matchMedia=original;
 "#,
    );
}

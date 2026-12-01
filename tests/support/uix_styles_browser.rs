use super::uix_assets_browser::assets;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn reusable_presentation_paint_animation_selection_and_generated_content() {
    use wodget::{check, parser, web};
    let program = parser::parse(r#"app "Reusable presentation" {layout workspace;
      style{
        @keyframes accent{from{color:red;opacity:0.2;transform:translateX(0px);}to{color:blue;opacity:1;transform:translateX(100px);}}
        .sample{animation:accent 1s linear infinite alternate;}
        .focus:focus-within{animation:accent 1s linear infinite alternate;}
        .sample::before{content:"→ ";color:red;}
        .sample::after{content:" ✓";color:green;}
        .sample::selection{color:white;background-color:blue;}
        @media (prefers-reduced-motion:reduce){.sample{animation:none;}}
      }
      actor main{view{<p class="sample"><s>Old</s><del>Removed</del><ins>Added</ins><kbd>Enter</kbd></p><section class="focus"><button class="trigger">Focus</button></section>}}
    }"#).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
const sample=document.querySelector('.sample');
const focus=document.querySelector('.focus');
expect(getComputedStyle(focus).animationName==='none','focus animation initially absent');
document.querySelector('.trigger').focus();
expect(getComputedStyle(focus).animationName==='ifc-animation-accent','focus-within can select a motion animation');
for(const tag of ['s','del','ins','kbd'])expect(sample.querySelector(tag)?.textContent.length>0,'native semantic '+tag);
expect(getComputedStyle(sample,'::before').content==='"→ "','literal before text');
expect(getComputedStyle(sample,'::after').content==='" ✓"','literal after text');
expect(getComputedStyle(sample,'::selection').backgroundColor==='rgb(0, 0, 255)','selection paint');
expect(getComputedStyle(sample).animationName==='ifc-animation-accent','scoped animation');
const animation=sample.getAnimations()[0];expect(!!animation,'real browser animation exists');animation.pause();animation.currentTime=500;
expect(Math.abs(parseFloat(getComputedStyle(sample).opacity)-0.6)<0.01,'opacity interpolates');expect(Math.abs(new DOMMatrix(getComputedStyle(sample).transform).m41-50)<0.01,'transform interpolates');
const color=getComputedStyle(sample).color;expect(color!=='rgb(255, 0, 0)'&&color!=='rgb(0, 0, 255)','browser interpolates admitted paint');
const until=async p=>{for(let i=0;i<150&&!p();i++)await new Promise(r=>setTimeout(r,20));expect(p(),'media update');};
document.documentElement.dataset.testMotion='reduce';await until(()=>!document.documentElement.hasAttribute('data-test-motion')&&matchMedia('(prefers-reduced-motion:reduce)').matches);
expect(getComputedStyle(sample).animationName==='none'&&sample.getAnimations().length===0,'reduced motion disables animation');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_demo_chrome_never_supplies_an_author_anchor() {
    use wodget::{check, demo, parser, web};
    let program = parser::parse(
        r#"app "Chrome"{layout workspace;
      style{.masthead ~ main > div:focus-within ~ div button{pointer-events:none;}
      [class=masthead] ~ main > div:focus-within ~ div button{display:none;}}
      actor main{view{<button class="first">First</button>}}
      actor other{view{<button class="second">Second</button>}}
    }"#,
    )
    .unwrap();
    let mut policy = super::uix_fixture::policy();
    policy.actors.insert(
        "other".into(),
        super::uix_fixture::policy().actors.remove("main").unwrap(),
    );
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    super::run_browser(
        demo::emit(&checked),
        r#"
expect(document.querySelector('.lab-masthead')&&!document.querySelector('.masthead'),'reserved demo header');
expect(document.querySelector('.lab-footer')&&!document.querySelector('.footer'),'reserved demo footer');
const first=document.querySelector('.first'),second=document.querySelector('.second');first.focus();
expect(document.activeElement===first,'real focus');
expect(getComputedStyle(second).pointerEvents==='auto'&&getComputedStyle(second).display!=='none','demo host is not an author traversal anchor');
second.focus();expect(document.activeElement===second,'other actor stays focusable');
"#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_actor_render_failure_cannot_select_other_actor_controls() {
    use wodget::{check, parser, web};
    let source = r#"app "Failing rendering" {layout workspace;
      type Amount=decimal {precision:18;scale:2;};
      capability digits stream(text)->number;
      capability save mutation(text)->text;
      style{.error ~ div button{pointer-events:none;}.panel:focus-within ~ div button{display:none;}}
      actor failing{uses digits;resource limit:number=digits("local");
        view{<p class="value">{format_decimal(Amount::literal("12.00"),DecimalFormat{min_fraction:0,max_fraction:value_or(limit.data,2),rounding:Rounding::literal("half_even"),grouping:Grouping::literal("plain")})}</p>}}
      actor writer{uses save;action write(){let result=await save("written");}
        view{<div class="panel"><button class="write" on:click={write()}>Write</button></div>}}
    }"#;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"failing":{"reads":[],"uses":["digits"]},"writer":{"reads":[],"uses":["save"]}},"operations":{"digits":{"kind":"stream","input":"text","output":"number","binding":"digits"},"save":{"kind":"mutation","input":"text","output":"text","binding":"save"}},"providers":{"digits":{"transport":"ndjson","path":"/demo-api/digits"},"save":{"transport":"json","path":"/demo-api/save"}}}"#).unwrap();
    let program = parser::parse(source).unwrap();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let mut output = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        let script = output.files.get_mut("app.js").unwrap();
        let marker = "try{\n for(const d of Object.values(program.data))";
        assert!(script.contains(marker));
        *script=script.replacen(marker,r#"
const probe={writes:[],emit:null};globalThis.noticeProbe=probe;
request=(op,arg,signal,onChunk)=>op.kind==='stream'?new Promise(()=>{probe.emit=onChunk;}):(probe.writes.push(arg),Promise.resolve(arg));
try{
 for(const d of Object.values(program.data))"#,1);
        super::run_browser(
            output,
            r#"
const until=async f=>{for(let i=0;i<150;i++){if(f())return;await new Promise(r=>setTimeout(r,20));}throw Error('notice timeout');};
await until(()=>noticeProbe.emit&&document.querySelector('.value'));
const button=document.querySelector('.write'),value=document.querySelector('.value');
const click=async n=>{expect(getComputedStyle(button).pointerEvents==='auto'&&getComputedStyle(button).display!=='none','other actor available');button.focus();button.click();await until(()=>noticeProbe.writes.length===n);};
await click(1);noticeProbe.emit(21);await until(()=>document.querySelector('[data-ifc-runtime-error]'));
const notice=document.querySelector('[data-ifc-runtime-error]'),root=document.querySelector('[data-compartment=failing]');
expect(notice.parentNode===root.parentNode&&notice.nextElementSibling===root,'notice belongs to failing actor wrapper');
expect(!notice.hasAttribute('class')&&notice.getAttribute('role')==='alert','accessible notice without author class');
expect(value.isConnected&&value.textContent==='12','previous view retained');await click(2);
noticeProbe.emit(2);await until(()=>!document.querySelector('[data-ifc-runtime-error]'));await click(3);
expect(noticeProbe.writes.every(x=>x==='written'),'one actor render failure does not change another actor command values');
"#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_explicit_longhand_selection_never_transitions_visibility() {
    use wodget::{check, parser, web};
    let program = parser::parse(
        r#"app "Closed transitions"{layout workspace;
      style{
        .box{opacity:1;visibility:visible;transition-property:opacity;transition-duration:.2s;}
        .box.off{opacity:.2;visibility:hidden;}
        @media screen{.delayed{transition-property:opacity;transition-delay:.15s;}}
        @media print{.box{transition-property:none;transition-delay:0s;transition-duration:0s;}}
      }
      actor main{state off:bool=false;action toggle(){set off=!off;}
        view{<button class="toggle" on:click={toggle()}>Toggle</button>
          <div class={if off then "box off" else "box"}>Immediate</div>
          <div class={if off then "box delayed off" else "box delayed"}>Delayed opacity</div>}}
    }"#,
    )
    .unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let output = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            output,
            r#"
          const boxes=[...document.querySelectorAll('.box')],toggle=document.querySelector('.toggle');
          for(const box of boxes)expect(getComputedStyle(box).transitionProperty==='opacity','closed selected property');
          toggle.click();const transitions=boxes.flatMap(box=>box.getAnimations());
          expect(transitions.length===2&&transitions.every(a=>a.transitionProperty==='opacity'),'no availability transition');
          expect(boxes.every(box=>getComputedStyle(box).visibility==='hidden'),'visibility changes immediately despite duration and delay');
          expect(transitions.some(a=>a.effect.getTiming().delay===150),'explicit media-scoped delay applies only to opacity');
          await Promise.all(transitions.map(a=>a.finished));
          document.documentElement.dataset.testMedia='print';
          for(let i=0;i<200&&(document.documentElement.hasAttribute('data-test-media')||!matchMedia('print').matches);i++)await new Promise(r=>setTimeout(r,20));
          expect(matchMedia('print').matches,'print media active');toggle.click();
          expect(boxes.every(box=>getComputedStyle(box).transitionProperty==='none'&&getComputedStyle(box).visibility==='visible'&&box.getAnimations().length===0),'print longhands cannot restore native all');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_audited_colors_clamping_and_spacing_transitions_in_both_modes() {
    use wodget::{check, parser, web};
    let program = parser::parse(r#"app "Audited styles" {layout workspace;
      style{
        :root{--ink:#ff0000;--thumb:#123456;}
        .unused{--missing:blue;}
        .theme{--ink:#ff0000;}.theme.dark{--ink:#0000ff;}
        .mix{background:color-mix(in srgb,var(--ink) 25%,transparent);}
        .fallback{background:color-mix(in srgb,var(--missing,#ff0000) 14%,transparent);}
        .half{background:color-mix(in srgb,red,blue);}
        .under{background:color-mix(in srgb,red 20%,blue 30%);}
        .over{background:color-mix(in srgb,red 80%,blue 80%);}
        .nested{background:color-mix(in srgb,color-mix(in srgb,red,blue),white);}
        .alpha{background:color-mix(in srgb,rgb(255 0 0 / .5) 50%,transparent);}
        .scroll{height:40px;width:180px;overflow:auto;scrollbar-color:var(--thumb) transparent;scrollbar-width:thin;}
        .tall{height:160px;}.auto{scrollbar-color:auto;}
        .excerpt{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;font:16px/20px monospace;width:160px;margin:0;}
        .one{-webkit-line-clamp:1;}.expanded{-webkit-line-clamp:unset;}
        .motion{box-sizing:border-box;width:100px;margin-left:0;padding:0;border:1px solid red;background:red;transition:background .2s linear,border-color .2s linear,width .2s linear,margin-left .2s linear,padding .2s linear;}
        .motion.wide{width:180px;margin-left:40px;padding:20px;border-color:blue;background:blue;}
        @media (prefers-reduced-motion:reduce){.motion{transition:none;}}
      }
      actor main{state dark:bool=false;state expanded:bool=false;state wide:bool=false;
        action theme(){set dark=!dark;}action expand(){set expanded=!expanded;}action move(){set wide=!wide;}
        view{<section class={if dark then "theme dark" else "theme"}>
          <button class="toggle-theme" on:click={theme()}>Theme</button>
          <button class="expand" on:click={expand()}>Expand</button>
          <button class="move" on:click={move()}>Move</button>
          <div class="mix">Blend</div><div class="fallback">Fallback</div><div class="half">Half</div>
          <div class="under">Under</div><div class="over">Over</div><div class="nested">Nested</div><div class="alpha">Alpha</div>
          <div class="scroll"><div class="tall">Scrollable</div></div><div class="auto">Auto scrollbar</div>
          <p class="excerpt one">First<br>Second<br>Third<br>Fourth<br>Fifth</p>
          <p class={if expanded then "excerpt expanding expanded" else "excerpt expanding"}>First<br>Second<br>Third<br>Fourth<br>Fifth</p>
          <div class={if wide then "motion wide" else "motion"}><button class="moving-target">Target</button></div>
        </section>}}
    }"#).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let output = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            output,
            r#"
          const q=s=>document.querySelector(s),style=s=>getComputedStyle(q(s)),near=(a,b)=>Math.abs(parseFloat(a)-b)<.1;
          const pause=ms=>new Promise(r=>setTimeout(r,ms)),until=async(f)=>{for(let i=0;i<200;i++){if(f())return;await pause(20);}throw Error('condition timeout');};
          const canvas=document.createElement('canvas');canvas.width=canvas.height=1;const ctx=canvas.getContext('2d');
          const pixel=(selector,expected)=>{ctx.clearRect(0,0,1,1);ctx.fillStyle=getComputedStyle(q(selector)).backgroundColor;ctx.fillRect(0,0,1,1);const actual=ctx.getImageData(0,0,1,1).data;expect(expected.every((n,i)=>Math.abs(n-actual[i])<=2),'sRGB pixel '+selector+' '+actual);};
          for(const [selector,expected] of [['.mix',[255,0,0,64]],['.fallback',[255,0,0,36]],['.half',[128,0,128,255]],['.under',[102,0,153,128]],['.over',[128,0,128,255]],['.nested',[191,128,191,255]],['.alpha',[255,0,0,64]]])pixel(selector,expected);
          q('.toggle-theme').click();pixel('.mix',[0,0,255,64]);pixel('.fallback',[255,0,0,36]);
          expect(style('.scroll').scrollbarColor==='rgb(18, 52, 86) rgba(0, 0, 0, 0)'&&style('.scroll').scrollbarWidth==='thin','standard track/thumb colors');
          expect(style('.auto').scrollbarColor==='auto','native auto scrollbar');q('.scroll').scrollTop=40;expect(q('.scroll').scrollTop===40,'scroll behavior retained');
          expect(q('.one').getBoundingClientRect().height===20&&q('.expanding').getBoundingClientRect().height===40,'one and two visible lines');
          expect(q('.expanding').scrollHeight===100,'clamped content retained');const text=q('.expanding').textContent;
          q('.expand').click();expect(q('.expanding').getBoundingClientRect().height===100&&q('.expanding').textContent===text,'unset restores five lines without data loss');
          q('.expand').click();expect(q('.expanding').getBoundingClientRect().height===40,'clamp restored');
          const motion=q('.motion');getComputedStyle(motion).width;q('.move').click();const animations=motion.getAnimations();
          expect(animations.length>=8&&animations.every(a=>a.effect.getTiming().duration===200),'native bounded color and spacing transitions');
          for(const animation of animations){animation.pause();animation.currentTime=100;}
          const mid=style('.motion');expect(near(mid.width,140)&&near(mid.marginLeft,20)&&near(mid.paddingLeft,10)&&near(mid.paddingTop,10),'halfway dimensions');
          pixel('.motion',[128,0,128,255]);const box=motion.getBoundingClientRect(),button=q('.moving-target'),target=button.getBoundingClientRect();
          expect(near(target.left-box.left,11),'padding updates native child geometry');
          expect(document.elementFromPoint(target.left+target.width/2,target.top+target.height/2)===button,'hit testing follows moving child');
          button.focus();expect(document.activeElement===button,'focus retained through motion');
          for(const animation of animations)animation.play();await Promise.all(animations.map(a=>a.finished));
          expect(style('.motion').width==='180px'&&style('.motion').marginLeft==='40px'&&style('.motion').paddingLeft==='20px','spacing settles');pixel('.motion',[0,0,255,255]);
          document.documentElement.dataset.testMotion='reduce';await until(()=>!document.documentElement.hasAttribute('data-test-motion')&&matchMedia('(prefers-reduced-motion:reduce)').matches);
          q('.move').click();expect(motion.getAnimations().length===0&&style('.motion').width==='100px'&&style('.motion').marginLeft==='0px'&&style('.motion').paddingLeft==='0px','reduced motion skips interpolation');
        "#,
        );
    }
}

const SOURCE: &str = r#"app "Presentation"{layout workspace;
  asset red:image from "./red.png";
  style{
    :root{--accent:#c00;color-scheme:light;}
    @media (prefers-color-scheme:dark){:root{--accent:#0c0;color-scheme:dark;}}
    .local{--accent:#00c;color:#00c;}
    .value{color:var(--accent);}
    .a ~ .b,.a .b{color:white;}
    .value:not(.skip):first-of-type{font-style:italic;}
    .value:nth-child(2n + 1){vertical-align:middle;}
    .sample{visibility:visible;pointer-events:auto;overflow-wrap:anywhere;word-break:keep-all;
      text-decoration:underline wavy #c00 2px;text-underline-offset:3px;}
    .list{list-style:decimal inside;}
    .picture{width:120px;height:80px;aspect-ratio:3/2;object-fit:contain;object-position:left 2px bottom 3px;}
    .grid{display:grid;grid-template-columns:40px 60px;grid-template-areas:"heading heading" "main aside";}
    .heading{grid-area:heading;}.main{grid-area:main;}.aside{grid-area:aside;}
    .animated{opacity:1;transition:opacity .2s linear;}.dim{opacity:.2;}
    .print{display:none;}
    @media (prefers-reduced-motion:reduce){.animated{transition:none;}}
    @media print{.screen{display:none;}.print{display:block;}}
  }
  actor main{state theme:text="base";state dim:bool=false;
    action change_theme(){set theme="local";}action animate(){set dim=!dim;}
    view{<section class={theme}><p class="a value sample">First</p><button class="theme" on:click={change_theme()}>Theme</button>
      <button class="animate" on:click={animate()}>Animate</button><div class={if dim then "animated dim" else "animated"}>Motion</div>
      <ol class="list"><li>One</li></ol><img class="picture" src={red} alt="Red">
      <div class="grid"><p class="heading">Heading</p><p class="main">Main</p><p class="aside">Aside</p></div>
      <p class="screen">Screen</p><p class="print">Print</p></section>}}
  actor other{view{<section><p class="b value">Second</p></section>}}
}"#;

fn artifacts() -> wodget::artifacts::Artifacts {
    assets::compile_with_policy(SOURCE, "module {}", &assets::policy()).unwrap()
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_computed_values_themes_and_actor_structure() {
    for dark in [false, true] {
        let expected = if dark {
            "rgb(0, 204, 0)"
        } else {
            "rgb(204, 0, 0)"
        };
        let script = format!(
            r#"
          const q=s=>document.querySelector(s),style=s=>getComputedStyle(q(s));
          expect(style('.a').color==={expected:?}&&style('.b').color==={expected:?},'page theme reaches both actors');
          expect(style('.a').fontStyle==='italic'&&style('.a').verticalAlign==='middle','not/structural selectors apply');
          expect(style('.sample').visibility==='visible'&&style('.sample').pointerEvents==='auto','availability literals');
          expect(style('.sample').overflowWrap==='anywhere'&&style('.sample').wordBreak==='keep-all','wrapping');
          expect(style('.sample').textDecorationLine==='underline'&&style('.sample').textDecorationStyle==='wavy'&&style('.sample').textDecorationThickness==='2px'&&style('.sample').textUnderlineOffset==='3px','decoration');
          expect(style('.list').listStyleType==='decimal'&&style('.list').listStylePosition==='inside','lists');
          expect(style('.picture').objectFit==='contain'&&style('.picture').aspectRatio==='3 / 2','image sizing');
          expect(style('.picture').objectPosition==='2px calc(100% - 3px)','edge offsets');
          const h=q('.heading').getBoundingClientRect(),m=q('.main').getBoundingClientRect(),a=q('.aside').getBoundingClientRect();
          expect(h.width===100&&m.width===40&&a.width===60&&a.left-m.left===40&&m.top>h.top,'named grid areas place items');
          q('.theme').click();expect(style('.a').color==='rgb(0, 0, 204)'&&style('.b').color==={expected:?},'actor-local theme cannot change another actor');
          expect(document.querySelectorAll('.a ~ .b,.a .b').length===0,'cross-actor sibling and descendant combinations do not match');
          expect(!CSS.supports('object-position','left 2px top'),'three-value background-position syntax is not object-position');
        "#
        );
        super::run_browser_profile(artifacts(), &script, false, (1440, 1600), dark);
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_transitions_reduced_motion_and_print_use_native_media() {
    super::run_browser(
        artifacts(),
        r#"
      const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
      const until=async f=>{for(let i=0;i<250;i++){if(f())return;await pause(20);}throw Error('media timeout');};
      await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
      q('.animate').click();const animation=q('.animated').getAnimations()[0];
      expect(animation&&animation.effect.getTiming().duration===200,'bounded native transition starts');
      await animation.finished;expect(getComputedStyle(q('.animated')).opacity==='0.2','transition settles');
      document.documentElement.dataset.testMotion='reduce';
      await until(()=>!document.documentElement.hasAttribute('data-test-motion')&&matchMedia('(prefers-reduced-motion:reduce)').matches);
      q('.animate').click();expect(getComputedStyle(q('.animated')).transitionDuration==='0s'&&q('.animated').getAnimations().length===0,'reduced motion disables interpolation');
      expect(getComputedStyle(q('.print')).display==='none','print view initially hidden');
      document.documentElement.dataset.testMedia='print';await until(()=>!document.documentElement.hasAttribute('data-test-media')&&matchMedia('print').matches);
      expect(getComputedStyle(q('.print')).display==='block'&&getComputedStyle(q('.screen')).display==='none','native print media applies');
      document.documentElement.dataset.testMedia='screen';await until(()=>!document.documentElement.hasAttribute('data-test-media')&&!matchMedia('print').matches);
      expect(getComputedStyle(q('.print')).display==='none'&&getComputedStyle(q('.screen')).display==='block','screen media restored');
    "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_host_selector_migration_preserves_theme_and_computed_values() {
    use web::profile::Profile;
    use wodget::{check, parser, web};
    for profile in [Profile::Legacy, Profile::Uix1] {
        let style = if profile == Profile::Legacy {
            ":root{--accent:#224466;color-scheme:light;} :root.dark{--accent:#aabbcc;color-scheme:dark;} [data-compartment=main] .target{color:var(--accent);border:1px solid var(--accent);padding:12px;}"
        } else {
            ":root{--accent:#224466;color-scheme:light;} .theme.dark{--accent:#aabbcc;color-scheme:dark;} .theme .target{color:var(--accent);border:1px solid var(--accent);padding:12px;}"
        };
        let program = parser::parse(&format!(r#"app "Theme migration"{{layout workspace;style{{{style}}}
          actor main{{state dark:bool=false;action toggle(){{set dark=!dark;}}
          view{{<section class={{if dark then "theme dark" else "theme"}}><p class="target">Theme</p>
          <button on:click={{toggle()}}>Toggle</button></section>}}}}}}"#)).unwrap();
        let policy = super::uix_fixture::policy();
        let output = web::emit(&check::check_profile(&program, &policy, profile).unwrap());
        super::run_browser(
            output,
            r#"
          const q=s=>document.querySelector(s),values=()=>{const s=getComputedStyle(q('.target'));return [s.color,s.borderTopColor,s.borderTopWidth,s.paddingTop,s.colorScheme];};
          expect(JSON.stringify(values())===JSON.stringify(['rgb(34, 68, 102)','rgb(34, 68, 102)','1px','12px','light']),'light theme exact styles');
          document.documentElement.classList.add('dark');q('button').click();
          expect(JSON.stringify(values())===JSON.stringify(['rgb(170, 187, 204)','rgb(170, 187, 204)','1px','12px','dark']),'dark theme exact styles after host-to-author migration');
          document.documentElement.classList.remove('dark');q('button').click();
          expect(values()[0]==='rgb(34, 68, 102)'&&values()[4]==='light','theme round trip');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_crm_empty_contents_rule_is_redundant_for_grid_placement() {
    use web::profile::Profile;
    use wodget::{check, parser, web};
    for profile in [Profile::Legacy, Profile::Uix1] {
        let obsolete = if profile == Profile::Legacy {
            ".crm-grid > div:empty{display:none;}"
        } else {
            ""
        };
        let program = parser::parse(&format!(r#"app "CRM grid migration"{{layout workspace;
          style{{.crm-grid{{display:grid;grid-template-columns:80px 120px;gap:10px;}}
          .crm-grid > div{{display:contents;}}{obsolete}.cell{{margin:0;height:30px;}}}}
          actor main{{view{{<section class="crm-grid"><div></div><div><p class="cell first">One</p><p class="cell second">Two</p></div></section>}}}}}}"#)).unwrap();
        let policy = super::uix_fixture::policy();
        let output = web::emit(&check::check_profile(&program, &policy, profile).unwrap());
        super::run_browser(
            output,
            r#"
          const q=s=>document.querySelector(s),rect=s=>q(s).getBoundingClientRect();
          const root=rect('.crm-grid'),first=rect('.first'),second=rect('.second');
          expect(first.left===root.left&&first.top===root.top&&first.width===80,'empty contents wrapper does not consume a grid cell');
          expect(second.left-first.left===90&&second.top===first.top&&second.width===120,'filled wrapper children retain grid placement');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_audited_font_shorthand_resets_inherits_and_prints_in_both_modes() {
    use wodget::{check, parser, web};
    let program = parser::parse(r#"app "Typography"{layout workspace;
      style{
        :root{--font:monospace;}
        .parent{font-style:italic;font-weight:900;font-family:serif;line-height:2;}
        .reset{font:13px/1.5 var(--font);}
        .inherited{font:inherit;}
        .styled{font:italic 600 10pt/1.5 Georgia,serif;}
        .sheet{width:200px;height:100px;padding:0;}
        @media print{.sheet{font:10pt/1.5 serif;width:174mm;height:227mm;padding:6pt;}}
        .pt{width:2pt;}.pc{width:2pc;}.inch{width:2in;}
        .cm{width:2cm;}.mm{width:2mm;}.quarter{width:2q;}
      }
      actor main{view{<section class="parent"><p class="reset">Reset <button class="inherited">Inherit</button></p>
        <p class="styled">Styled</p><div class="sheet">Print page</div>
        <div class="pt"></div><div class="pc"></div><div class="inch"></div>
        <div class="cm"></div><div class="mm"></div><div class="quarter"></div>
      </section>}}
    }"#).unwrap();
    let policy = super::uix_fixture::policy();
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap();
    for static_mode in [false, true] {
        let output = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        super::run_browser(
            output,
            r#"
          const q=s=>document.querySelector(s),s=sel=>getComputedStyle(q(sel)),near=(a,b)=>Math.abs(parseFloat(a)-b)<.03;
          for(const selector of ['.reset','.inherited']){
            const style=s(selector);expect(style.fontStyle==='normal'&&style.fontWeight==='400','shorthand resets inherited style and weight');
            expect(style.fontSize==='13px'&&style.lineHeight==='19.5px'&&style.fontFamily==='monospace','size/height/family and font inherit');
          }
          expect(s('.styled').fontStyle==='italic'&&s('.styled').fontWeight==='600'&&near(s('.styled').fontSize,40/3)&&s('.styled').lineHeight==='20px','literal shorthand uses native point conversion');
          for(const [selector,pixels] of [['.pt',8/3],['.pc',32],['.inch',192],['.cm',192/2.54],['.mm',192/25.4],['.quarter',192/101.6]])expect(near(q(selector).getBoundingClientRect().width,pixels),'absolute length '+selector);
          expect(s('.sheet').width==='200px'&&s('.sheet').height==='100px','screen dimensions');
          document.documentElement.dataset.testMedia='print';
          for(let i=0;i<250&&(!matchMedia('print').matches||document.documentElement.hasAttribute('data-test-media'));i++)await new Promise(r=>setTimeout(r,20));
          expect(matchMedia('print').matches,'print emulation installed');
          expect(near(s('.sheet').width,174*96/25.4)&&near(s('.sheet').height,227*96/25.4)&&s('.sheet').paddingTop==='8px','physical print dimensions and padding');
          expect(s('.sheet').fontStyle==='normal'&&s('.sheet').fontWeight==='400'&&near(s('.sheet').fontSize,40/3),'print font shorthand resets inherited styling');
        "#,
        );
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_presentation_example_combines_modules_assets_formatting_themes_and_print() {
    use wodget::{check::Policy, source_files, web};
    let linked = source_files::load(
        std::path::Path::new("examples/uix-presentation/app.wodget"),
        None,
    )
    .unwrap();
    let policy: Policy =
        serde_json::from_str(include_str!("../../examples/uix-presentation/policy.json")).unwrap();
    let checked = linked
        .check_profile(&policy, web::profile::Profile::Uix1)
        .unwrap();
    for (static_mode, width) in [(false, 1280), (true, 430)] {
        let out = if static_mode {
            web::static_execution::emit(&checked, None).unwrap()
        } else {
            web::emit(&checked)
        };
        assert_eq!(out.binary_files.len(), 2);
        let script = format!(
            r#"
          const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)],pause=ms=>new Promise(r=>setTimeout(r,ms));
          const until=async f=>{{for(let i=0;i<250;i++){{if(f())return;await pause(20);}}throw Error('presentation sample timeout');}};
          await document.fonts.ready;await until(()=>all('img').every(image=>image.naturalWidth===16));
          expect(all('.company').length===2&&all('.amount').map(e=>e.textContent).join('|')==='$12,500.00|$8,750.50','typed component amounts');
          expect(q('.date').textContent==='Oct 30, 2026','explicit date formatting');
          const family=getComputedStyle(q('.page')).fontFamily.split(',')[0].replaceAll('"','').trim();
          expect(family.startsWith('ifc-font-')&&[...document.fonts].some(f=>f.family.replaceAll('"','')===family&&f.status==='loaded'),'imported font shorthand loads declared payload');
          expect(new Set(all('img').map(image=>image.src)).size===1,'module-owned illustration is shared by component instances');
          const [a,b]=all('.company').map(e=>e.getBoundingClientRect());
          expect({width} > 640 ? b.left>a.left&&b.top===a.top : b.left===a.left&&b.top>a.top,'responsive card placement');
          q('.update').click();expect(q('.amount').textContent==='$24,000.00'&&q('[role=status]').textContent==='Synthetic amount updated','typed update and retained announcement');
          q('.theme').click();await until(()=>getComputedStyle(q('.page')).backgroundColor==='rgb(20, 20, 20)');
          expect(getComputedStyle(q('.company')).backgroundColor==='rgb(34, 34, 34)','actor-local dark variables');
          document.documentElement.dataset.testMedia='print';
          await until(()=>matchMedia('print').matches&&!document.documentElement.hasAttribute('data-test-media')&&getComputedStyle(q('.page')).backgroundColor==='rgb(255, 255, 255)');
          expect(getComputedStyle(q('.controls')).display==='none'&&getComputedStyle(q('.cards')).display==='block','print layout hides controls');
          expect(getComputedStyle(q('.company')).backgroundColor==='rgb(255, 255, 255)'&&getComputedStyle(q('.page')).color==='rgb(0, 0, 0)','print overrides dark theme without removing actor state');
          expect(all('img').every(image=>image.naturalWidth===16)&&q('.amount').textContent==='$24,000.00','images and exact values survive print presentation');
        "#
        );
        super::run_browser_profile(out, &script, false, (width, 1000), false);
    }
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn uix_styles_audited_logical_layout_media_and_print_properties_compute_natively() {
    use wodget::{check, parser, web};
    let mut cases = vec![
        ("padding-inline", "8px 12px", "8px 12px"),
        ("padding-block", "4px 6px", "4px 6px"),
        ("margin-inline", "-5px 7px", "-5px 7px"),
        ("margin-block", "2px 3px", "2px 3px"),
        ("inset-inline", "10px 14px", "10px 14px"),
        ("inset-block", "6px 8px", "6px 8px"),
        (
            "border-block",
            "1px solid #123",
            "1px solid rgb(17, 34, 51)",
        ),
        (
            "border-inline",
            "1px solid #123",
            "1px solid rgb(17, 34, 51)",
        ),
        ("word-wrap", "break-word", "break-word"),
        ("direction", "rtl", "rtl"),
        ("text-indent", "-10px", "-10px"),
        ("text-wrap", "balance", "balance"),
        ("font-variant-numeric", "tabular-nums", "tabular-nums"),
        ("table-layout", "fixed", "fixed"),
        ("break-before", "page", "page"),
        ("break-after", "avoid", "avoid"),
        ("break-inside", "avoid-page", "avoid-page"),
        ("print-color-adjust", "exact", "exact"),
        ("scrollbar-width", "thin", "thin"),
        ("overscroll-behavior", "contain none", "contain none"),
        ("appearance", "none", "none"),
        ("letter-spacing", "-1.5px", "-1.5px"),
        ("margin", "0 -24px", "0px -24px"),
    ];
    for property in [
        "padding-inline-start",
        "padding-inline-end",
        "padding-block-start",
        "padding-block-end",
        "margin-inline-start",
        "margin-inline-end",
        "margin-block-start",
        "margin-block-end",
        "inset-inline-start",
        "inset-inline-end",
        "inset-block-start",
        "inset-block-end",
    ] {
        cases.push((property, "7px", "7px"));
    }
    for property in [
        "border-left-color",
        "border-right-color",
        "border-top-color",
        "caret-color",
    ] {
        cases.push((property, "#123", "rgb(17, 34, 51)"));
    }
    for property in [
        "border-top-left-radius",
        "border-top-right-radius",
        "border-bottom-left-radius",
        "border-bottom-right-radius",
    ] {
        cases.push((property, "4px 6px", "4px 6px"));
    }
    for value in [
        "table",
        "inline-table",
        "table-row-group",
        "table-header-group",
        "table-footer-group",
        "table-row",
        "table-column-group",
        "table-column",
        "table-cell",
        "table-caption",
    ] {
        cases.push(("display", value, value));
    }
    let mut styles = String::new();
    let mut view = String::new();
    for (index, (property, value, _)) in cases.iter().enumerate() {
        styles.push_str(&format!(".case{index}{{{property}:{value};}}"));
        view.push_str(&format!("<div class=\"case{index}\">Sample</div>"));
    }
    for unit in ["dvw", "dvh", "svw", "svh", "lvw", "lvh"] {
        styles.push_str(&format!(".{unit}{{width:10{unit};height:1px;}}"));
        view.push_str(&format!("<div class=\"{unit}\"></div>"));
    }
    let program = parser::parse(&format!(r#"app "Audited layout"{{layout workspace;
      style{{{styles}
        :root{{font-size:16px;--bar-h:40px;--button-h:28px;}}
        .logical{{direction:rtl;padding-inline:8px 12px;padding-block:4px 6px;}}
        .box{{direction:rtl;position:relative;width:min(540px,100vw - 32px);height:200px;}}
        .position{{position:absolute;inset-inline:10px 14px;inset-block:6px 8px;}}
        .math{{position:relative;top:calc(100% + 8px);font-size:calc(1rem + 1vw);margin-top:calc((var(--bar-h) - var(--button-h)) / 2);}}
        .hover{{color:#123;}}@media(hover:hover){{.hover{{color:#456;}}}}@media(hover:none){{.hover{{color:#789;}}}}
        .screen{{font-style:normal;}}@media only screen and (min-width:1px){{.screen{{font-style:italic;}}}}
        @media print{{.print{{break-inside:avoid;break-after:page;print-color-adjust:exact;}}}}
      }}actor main{{view{{{view}<div class="logical">Logical</div><div class="box"><div class="position">Inset</div></div>
      <div class="math">Math</div><p class="hover">Hover</p><p class="screen">Screen</p><section class="print">Report</section>}}}}}}"#)).unwrap();
    let policy = super::uix_fixture::policy();
    let out =
        web::emit(&check::check_profile(&program, &policy, web::profile::Profile::Uix1).unwrap());
    let expected = serde_json::to_string(&cases).unwrap();
    let script = format!(
        r#"
      const q=s=>document.querySelector(s),style=s=>getComputedStyle(q(s)),near=(a,b)=>Math.abs(parseFloat(a)-b)<.04;
      const cases={expected};cases.forEach(([property,value,expected],i)=>expect(style('.case'+i).getPropertyValue(property)===expected,property+':'+value+' computes '+style('.case'+i).getPropertyValue(property)));
      expect(style('.logical').paddingLeft==='12px'&&style('.logical').paddingRight==='8px'&&style('.logical').paddingTop==='4px'&&style('.logical').paddingBottom==='6px','logical spacing maps through RTL');
      const outer=q('.box').getBoundingClientRect(),inner=q('.position').getBoundingClientRect();
      expect(near(outer.width,Math.min(540,innerWidth-32))&&near(inner.left-outer.left,14)&&near(outer.right-inner.right,10)&&near(inner.top-outer.top,6)&&near(outer.bottom-inner.bottom,8),'logical inset placement and arithmetic min');
      expect(near(style('.math').fontSize,16+innerWidth/100),'fluid font-size calculation');
      expect(style('.math').marginTop==='6px','bounded grouped variable arithmetic');
      for(const unit of ['dvw','dvh','svw','svh','lvw','lvh'])expect(near(q('.'+unit).getBoundingClientRect().width,(unit.endsWith('w')?innerWidth:innerHeight)/10),'viewport unit '+unit);
      expect(style('.hover').color===(matchMedia('(hover:hover)').matches?'rgb(68, 85, 102)':'rgb(119, 136, 153)'),'hover media follows native environment');
      expect(style('.screen').fontStyle==='italic','only screen media applies');
      document.documentElement.dataset.testMedia='print';for(let i=0;i<250&&(!matchMedia('print').matches||document.documentElement.hasAttribute('data-test-media'));i++)await new Promise(r=>setTimeout(r,20));
      expect(matchMedia('print').matches&&style('.screen').fontStyle==='normal','screen-only rule retires in print');
      expect(style('.print').breakInside==='avoid'&&style('.print').breakAfter==='page'&&style('.print').printColorAdjust==='exact','print fragmentation and color requests reach the browser');
    "#
    );
    super::run_browser(out, &script);
}

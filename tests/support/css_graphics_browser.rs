#[path = "css_graphics.rs"]
mod fixture;

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn css_graphics_computed_styles_svg_animation_focus_and_native_touch() {
    let out = super::fold_join_fixture::output(fixture::SOURCE);
    super::run_browser(
        out,
        r#"
 const q=s=>document.querySelector(s),pause=()=>new Promise(r=>setTimeout(r,20));
 async function until(f,m){for(let i=0;i<250;i++){if(f())return;await pause();}throw Error(m);}
 const field=q('.field'),score=getComputedStyle(q('.score')),pivot=getComputedStyle(q('.pivot'));
 expect(getComputedStyle(field).touchAction==='auto','initial native touch policy');
 q('.enable').click();
 await until(()=>getComputedStyle(field).touchAction==='manipulation','state-dependent native touch policy');
 expect(getComputedStyle(field).backgroundImage.startsWith('linear-gradient('),'native gradient');
 expect(score.fill==='rgb(255, 255, 255)'&&score.stroke==='rgb(0, 0, 0)'&&parseFloat(score.strokeWidth)===1,'SVG CSS paint');
 expect(pivot.transformBox==='fill-box'&&pivot.transform==='matrix(-1, 0, 0, 1, 0, 0)','SVG reference box and scaleX');
 expect(pivot.transformOrigin==='15px 10px','center uses the SVG fill box');
 const animation=q('.wing').getAnimations()[0];expect(!!animation,'keyframe animation exists');
 animation.pause();animation.currentTime=0;await pause();
 expect(getComputedStyle(q('.wing')).transform==='matrix(1, 0, 0, 0.5, 0, 0)','scaleY keyframe native matrix');
 animation.currentTime=1000;await pause();
 expect(getComputedStyle(q('.wing')).transform==='matrix(1, 0, 0, 1, 0, 0)','scaleY endpoint');
 q('.focusable').focus();document.documentElement.dataset.testKey='Tab';
 await until(()=>!document.documentElement.dataset.testKey,'keyboard mode');q('.focusable').focus();
 expect(getComputedStyle(q('.focusable')).outlineStyle==='solid','replacement focus indicator');
 let cancels=0,moves=0;
 field.addEventListener('pointercancel',e=>{if(e.isTrusted)cancels++;});
 field.addEventListener('pointermove',e=>{if(e.isTrusted)moves++;});
 async function touch(el,dy){el.scrollIntoView({block:'center'});await pause();const b=el.getBoundingClientRect();document.documentElement.dataset.testTouch=JSON.stringify({x:b.left+b.width/2,y:b.top+Math.min(b.height/2,140),dy});await until(()=>!document.documentElement.dataset.testTouch,'touch delivered');}
 await touch(q('.tap'),0);await until(()=>q('.clicks').textContent==='1','trusted touch click reaches checked handler');
 await touch(field,-90);await until(()=>cancels>0&&field.scrollTop>0,'browser pan cancels pointer stream and scrolls');
 expect(moves>0,'trusted pointer motion before cancellation');
 expect(!q('[data-runtime-error]'),'no runtime fault');
 "#,
    );
}

#[test]
#[ignore = "requires real Chromium and loopback IO"]
fn css_graphics_legacy_profile_negotiates_native_paint() {
    use wodget::{check, parser, web};
    let source = fixture::SOURCE
        .replace("animation:flap 1s infinite alternate;", "")
        .replace(
            "@keyframes flap{from{transform:scaleY(.5);}to{transform:scaleY(1);}}",
            "",
        );
    let program = parser::parse(&source).unwrap();
    let policy = super::fold_join_fixture::policy(&source);
    let checked = check::check_profile(&program, &policy, web::profile::Profile::Legacy).unwrap();
    super::run_browser(
        web::emit(&checked),
        r#"
      const q=s=>document.querySelector(s);
      expect(getComputedStyle(q('.field')).backgroundImage.startsWith('linear-gradient('),'legacy gradient');
      expect(getComputedStyle(q('.score')).fill==='rgb(255, 255, 255)','legacy SVG paint');
      expect(getComputedStyle(q('.pivot')).transform==='matrix(-1, 0, 0, 1, 0, 0)','legacy axis transform');
      expect(!q('[data-runtime-error]'),'legacy runtime loaded');
    "#,
    );
}

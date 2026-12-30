//! Tier 2 Automated Headless Chromium WCAG 2.2 AA, Multi-Actor Style Isolation,
//! Reflow/Zoom, and Accessible Primitives real-browser test suite.
//!
//! Run explicitly with:
//!   cargo test --locked --test css_wcag_browser -- --ignored

#[path = "support/browser_driver.rs"]
mod browser_driver;

use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use wodget::{
    analysis::a11y::Tier2CheckStatus,
    artifacts::Artifacts,
    check::{CheckOptions, Policy},
    compile, server, source_files,
    web::{self, profile::Profile},
};

fn browser() -> PathBuf {
    if let Some(path) = std::env::var_os("BROWSER_BIN") {
        return PathBuf::from(path);
    }
    for path in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
    ] {
        if PathBuf::from(path).is_file() {
            return PathBuf::from(path);
        }
    }
    panic!("Set BROWSER_BIN to a Chromium executable. Missing browser is not a passing test.");
}

fn run_browser_viewport(artifacts: &Artifacts, body: &str, viewport: (u16, u16), dark: bool) {
    let _ = run_browser_viewport_report(artifacts, body, viewport, dark);
}

fn run_browser_viewport_report(
    artifacts: &Artifacts,
    body: &str,
    viewport: (u16, u16),
    dark: bool,
) -> Option<serde_json::Value> {
    let mut artifacts = Artifacts {
        limits: artifacts.limits.clone(),
        files: artifacts.files.clone(),
        binary_files: artifacts.binary_files.clone(),
        warnings: artifacts.warnings.clone(),
    };
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-output")
        .join(format!("css-wcag-browser-{id}"));
    let dist = root.join("dist");
    let script = format!(
        r#"'use strict';
function expect(value,message){{if(!value)throw Error(message);}}
function emitReport(obj){{
  const s=document.createElement('script');
  s.type='application/json';
  s.id='test-report';
  s.textContent=JSON.stringify(obj);
  document.body.append(s);
}}
function parseRgb(str){{
  const m=/rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)/.exec(str||'');
  if(!m)return null;
  const a=m[4]===undefined?1:Number(m[4]);
  return {{r:Number(m[1]),g:Number(m[2]),b:Number(m[3]),a}};
}}
function blendOver(fg,bg){{
  const a=fg.a;
  return {{
    r:fg.r*a+bg.r*(1-a),
    g:fg.g*a+bg.g*(1-a),
    b:fg.b*a+bg.b*(1-a),
    a:1
  }};
}}
function relLum(c){{
  const lin=v=>{{const s=v/255;return s<=0.04045?s/12.92:Math.pow((s+0.055)/1.055,2.4);}};
  return 0.2126*lin(c.r)+0.7152*lin(c.g)+0.0722*lin(c.b);
}}
function contrastRatio(fg,bg){{
  const l1=relLum(fg),l2=relLum(bg);
  return (Math.max(l1,l2)+0.05)/(Math.min(l1,l2)+0.05);
}}
// Honest effective background resolution: composites semi-transparent layers
// over opaque ancestors, flags non-solid background-image (gradients/images)
// and unresolved transparent roots honestly as unresolved instead of assuming white.
function resolveEffectiveBg(el){{
  const layers=[];
  let cur=el;
  while(cur&&cur.nodeType===1){{
    const cs=getComputedStyle(cur);
    if(cs.backgroundImage&&cs.backgroundImage!=='none'){{
      return {{color:null,unresolvedReason:'background-image'}};
    }}
    const c=parseRgb(cs.backgroundColor);
    if(c&&c.a>0){{
      layers.push(c);
      if(c.a>=0.999){{
        let acc={{r:c.r,g:c.g,b:c.b,a:1}};
        for(let i=layers.length-2;i>=0;i--)acc=blendOver(layers[i],acc);
        return {{color:acc,unresolvedReason:null}};
      }}
    }}
    cur=cur.parentElement;
  }}
  return {{color:null,unresolvedReason:'transparent-root'}};
}}
function isLargeText(cs){{
  const px=parseFloat(cs.fontSize)||16;
  const w=parseInt(cs.fontWeight,10)||400;
  return px>=24||(w>=700&&px>=18.66);
}}
function auditVisibleContrast(){{
  const candidates=[...document.querySelectorAll('h1,h2,h3,h4,h5,h6,p,a,button,label,th,td,li,span')];
  let checked=0,failed=[],unresolved=[];
  const seen=new Set();
  for(const el of candidates){{
    if(seen.has(el))continue;
    seen.add(el);
    const r=el.getBoundingClientRect();
    if(el.offsetParent===null||r.width===0||r.height===0)continue;
    const directText=[...el.childNodes].some(n=>n.nodeType===3&&n.textContent.trim().length>0);
    if(!directText)continue;
    const cs=getComputedStyle(el);
    if(cs.visibility==='hidden'||parseFloat(cs.opacity)===0)continue;
    const fg=parseRgb(cs.color);
    const bgRes=resolveEffectiveBg(el);
    if(!fg||fg.a<0.999||!bgRes.color){{
      unresolved.push({{tag:el.tagName,reason:bgRes.unresolvedReason||'semi-transparent-fg'}});
      continue;
    }}
    checked++;
    const minRatio=isLargeText(cs)?3.0:4.5;
    const ratio=contrastRatio(fg,bgRes.color);
    if(ratio+1e-6<minRatio){{
      failed.push({{tag:el.tagName,text:el.textContent.trim().slice(0,24),ratio:Number(ratio.toFixed(2)),minRatio}});
    }}
  }}
  return {{checked,failed,unresolved}};
}}
function auditFullTargetSizes(){{
  const selector='button,a[href],input:not([type="hidden"]),select,textarea,summary,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[role="option"],[role="treeitem"],[role="checkbox"],[role="switch"]';
  const visible=[...document.querySelectorAll(selector)].filter(el=>{{
    const r=el.getBoundingClientRect();
    return el.offsetParent!==null&&r.width>0&&r.height>0&&!el.disabled;
  }});
  const failed=[];
  for(const el of visible){{
    const r=el.getBoundingClientRect();
    if(r.width>=24&&r.height>=24)continue;
    const cx=r.left+r.width/2, cy=r.top+r.height/2;
    let spaced=true;
    for(const other of visible){{
      if(other===el)continue;
      const o=other.getBoundingClientRect();
      const nearX=Math.max(o.left,Math.min(cx,o.right));
      const nearY=Math.max(o.top,Math.min(cy,o.bottom));
      if(Math.hypot(cx-nearX,cy-nearY)<12){{spaced=false;break;}}
      if(o.width<24||o.height<24){{
        const ocx=o.left+o.width/2, ocy=o.top+o.height/2;
        if(Math.hypot(cx-ocx,cy-ocy)<24){{spaced=false;break;}}
      }}
    }}
    if(!spaced){{
      failed.push({{tag:el.tagName,text:(el.textContent||el.getAttribute('aria-label')||'').trim().slice(0,24),w:Number(r.width.toFixed(1)),h:Number(r.height.toFixed(1))}});
    }}
  }}
  return {{checked:visible.length,failed}};
}}
function focusStyleSig(el){{
  const cs=getComputedStyle(el);
  return {{
    outlineStyle:cs.outlineStyle,
    outlineWidth:parseFloat(cs.outlineWidth)||0,
    outlineColor:cs.outlineColor,
    boxShadow:cs.boxShadow,
    borderColor:cs.borderTopColor+'|'+cs.borderBottomColor,
    backgroundColor:cs.backgroundColor,
    textDecorationLine:cs.textDecorationLine
  }};
}}
function hasVisibleFocusIndicator(before,after){{
  if(after.outlineStyle!=='none'&&after.outlineWidth>0)return true;
  if(after.boxShadow&&after.boxShadow!=='none'&&after.boxShadow!==before.boxShadow)return true;
  if(after.borderColor!==before.borderColor)return true;
  if(after.backgroundColor!==before.backgroundColor)return true;
  if(after.textDecorationLine!==before.textDecorationLine)return true;
  return false;
}}
(async()=>{{try{{
  expect(innerWidth==={width}&&innerHeight==={height},'requested viewport applied: '+innerWidth+'x'+innerHeight);
  {body}
  document.documentElement.dataset.testResult='pass';
}}catch(e){{
  document.documentElement.dataset.testResult='fail';
  const pre=document.createElement('pre');
  pre.id='test-failure';
  pre.textContent=e.stack||e.message;
  document.body.append(pre);
}}}})();
"#,
        width = viewport.0,
        height = viewport.1,
    );
    artifacts.files.insert("browser-test.js".into(), script);
    let html = artifacts.files.get_mut("index.html").unwrap();
    *html = html.replacen(
        "</body>",
        "<script src=\"/browser-test.js\"></script></body>",
        1,
    );
    artifacts.write_to(&dist).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let serve_dir = dist.clone();
    let use_crm = artifacts.files["app.js"].contains("/demo-api/")
        || artifacts.files["app.js"].contains("\"transport\":\"wire\"");
    thread::spawn(move || {
        if use_crm {
            let _ = server::serve_fixture_listener(serve_dir, listener);
        } else {
            let _ = server::serve_listener(serve_dir, listener);
        }
    });
    let profile = root.join("profile");
    fs::create_dir_all(&profile).unwrap();
    let mut chrome = Command::new(browser())
        .args([
            &format!("--window-size={},{}", viewport.0, viewport.1),
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--disk-cache-size=1048576",
            "--media-cache-size=1048576",
            "--remote-debugging-port=0",
            &format!("--user-data-dir={}", profile.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/");
    let dom = browser_driver::collect(&root, false, &url, dark, viewport);
    let cleanup_started = std::time::Instant::now();
    loop {
        match chrome.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {
                if dom.is_err() || cleanup_started.elapsed() >= std::time::Duration::from_secs(5) {
                    let _ = chrome.kill();
                    let (send, receive) = std::sync::mpsc::channel();
                    thread::spawn(move || {
                        let _ = send.send(chrome.wait());
                    });
                    let _ = receive.recv_timeout(std::time::Duration::from_secs(10));
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
    let dom = dom.unwrap_or_else(|e| panic!("browser driver failed: {e}"));
    let _ = fs::remove_dir_all(&root);
    if !dom.contains("data-test-result=\"pass\"") {
        let marker = "id=\"test-failure\">";
        let detail = dom
            .split_once(marker)
            .and_then(|(_, rest)| rest.split_once("</pre>"))
            .map(|(msg, _)| msg)
            .unwrap_or(&dom[..dom.len().min(2000)]);
        panic!("Chromium assertion failed:\n{detail}");
    }
    dom.split_once("id=\"test-report\">")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .and_then(|(json_str, _)| serde_json::from_str::<serde_json::Value>(json_str).ok())
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn multi_actor_scoped_style_and_isolated_style_zero_bleed_and_theme_contrast() {
    let source = r#"
app "Isolation & Tokens Browser Test" {
  layout workspace {
    <main class="shell">
      <actor-slot name="left_pane" />
      <actor-slot name="right_pane" />
    </main>
  }
  tokens {
    light {
      --bg: #ffffff;
      --surface: #f4f6f4;
      --text: #1a1f1a;
      --border: #4a554a;
      --accent: #0f5f54;
    }
    dark {
      --bg: #111614;
      --surface: #1b221f;
      --text: #eef3ef;
      --border: #8fa094;
      --accent: #66decc;
    }
  }
  style {
    body { background: var(--bg); color: var(--text); font-family: system-ui, sans-serif; }
    .shell { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; padding: 12px; }
    @media (max-width: 640px) { .shell { grid-template-columns: 1fr; } }
    .badge { color: rgb(26, 31, 26); background: rgb(244, 246, 244); padding: 6px 10px; }
  }
  component ScopedTag {
    prop text_val: text;
    slot inner;
    scoped style {
      .badge { color: rgb(255, 255, 255); background: rgb(15, 95, 84); border-radius: 6px; padding: 6px 10px; }
    }
    view {
      <div class="tag-wrap">
        <span class="badge">{text_val}</span>
        <slot name="inner">
          <span class="badge fallback-badge">Fallback Slot</span>
        </slot>
      </div>
    }
  }
  actor left isolated_style {
    style {
      .badge { color: rgb(255, 255, 255); background: rgb(16, 48, 96); padding: 8px 12px; }
    }
    view in left_pane {
      <section class="card">
        <h1>Left Actor</h1>
        <span class="badge left-own">Left Own</span>
        <ScopedTag text_val="Left Scoped"></ScopedTag>
        <ScopedTag text_val="With Fill">
          <fill name="inner">
            <span class="badge caller-fill-badge">Caller Fill</span>
          </fill>
        </ScopedTag>
      </section>
    }
  }
  actor right {
    style {
      .badge { color: rgb(255, 255, 255); background: rgb(112, 16, 32); padding: 8px 12px; }
    }
    view in right_pane {
      <section class="card">
        <h2>Right Actor</h2>
        <span class="badge right-own">Right Own</span>
      </section>
    }
  }
}
"#;
    let policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "left": { "reads": [], "uses": [] },
            "right": { "reads": [], "uses": [] }
        }
    }))
    .unwrap();
    let artifacts = compile(source, &policy).unwrap();

    // Light mode check
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.right-own');i++)await pause(20);
const leftSlot=document.querySelector('[data-wodget-slot="left_pane"]');
const rightSlot=document.querySelector('[data-wodget-slot="right_pane"]');
expect(leftSlot&&rightSlot,'both actor slots mounted');
const leftContain=getComputedStyle(leftSlot).contain;
const hasLayoutStylePaint=c=>c==='content'||(c.includes('layout')&&c.includes('style')&&c.includes('paint'));
expect(hasLayoutStylePaint(leftContain),'left slot has contain: layout style paint (or canonical shorthand content), got '+leftContain);

const leftOwn=document.querySelector('.left-own');
const rightOwn=document.querySelector('.right-own');
const scopedTag=leftSlot.querySelector('[data-w-s].badge');
const fallbackBadge=leftSlot.querySelector('.fallback-badge');
const callerFillBadge=leftSlot.querySelector('.caller-fill-badge');
expect(scopedTag&&scopedTag.textContent==='Left Scoped','ScopedTag stamped with data-w-s');
expect(rightOwn.hasAttribute('data-w-s'),'non-isolated right actor style stamps data-w-s (P2-1)');
expect(scopedTag.getAttribute('data-w-s')!==rightOwn.getAttribute('data-w-s'),'distinct scope tokens');
expect(fallbackBadge&&fallbackBadge.getAttribute('data-w-s')===scopedTag.getAttribute('data-w-s'),'slot fallback receives component scope token (P2-2)');
expect(callerFillBadge&&callerFillBadge.getAttribute('data-w-s')!==scopedTag.getAttribute('data-w-s'),'caller fill does not receive component scope token (P2-2)');

// Zero cross-actor style bleed & exact slot fallback vs caller fill computed styles!
expect(getComputedStyle(leftOwn).backgroundColor==='rgb(16, 48, 96)','left actor isolated style applied: '+getComputedStyle(leftOwn).backgroundColor);
expect(getComputedStyle(rightOwn).backgroundColor==='rgb(112, 16, 32)','non-isolated right actor style matches rendered element (P2-1): '+getComputedStyle(rightOwn).backgroundColor);
expect(getComputedStyle(scopedTag).backgroundColor==='rgb(15, 95, 84)','ScopedTag scoped style wins without leaking: '+getComputedStyle(scopedTag).backgroundColor);
expect(getComputedStyle(fallbackBadge).backgroundColor==='rgb(15, 95, 84)','slot fallback gets component scoped style (P2-2): '+getComputedStyle(fallbackBadge).backgroundColor);
expect(getComputedStyle(callerFillBadge).backgroundColor==='rgb(16, 48, 96)','caller slot fill gets caller actor style (P2-2): '+getComputedStyle(callerFillBadge).backgroundColor);

// Light theme computed contrast >= 4.5:1 + honest unresolved detection on gradient/transparent elements
const bodyBg=parseRgb(getComputedStyle(document.body).backgroundColor);
const bodyFg=parseRgb(getComputedStyle(document.body).color);
expect(bodyBg.r===255&&bodyBg.g===255&&bodyBg.b===255,'light --bg applied');
expect(contrastRatio(bodyFg,bodyBg)>=4.5,'light theme contrast >= 4.5:1');
// Verify resolveEffectiveBg reports gradient backgrounds honestly as unresolved (never assuming white)
const gradProbe=document.createElement('div');
gradProbe.style.backgroundImage='linear-gradient(90deg, #000, #fff)';
gradProbe.textContent='Gradient';
document.body.append(gradProbe);
const gradRes=resolveEffectiveBg(gradProbe);
expect(gradRes.color===null&&gradRes.unresolvedReason==='background-image','gradient background reported honestly as unresolved');
gradProbe.remove();
"#,
        (1024, 768),
        false,
    );

    // Dark mode check
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.right-own');i++)await pause(20);
const bodyBg=parseRgb(getComputedStyle(document.body).backgroundColor);
const bodyFg=parseRgb(getComputedStyle(document.body).color);
expect(bodyBg.r===17&&bodyBg.g===22&&bodyBg.b===20,'dark --bg applied: '+JSON.stringify(bodyBg));
expect(contrastRatio(bodyFg,bodyBg)>=4.5,'dark theme contrast >= 4.5:1');
"#,
        (1024, 768),
        true,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn tier2_wcag_reflow_zoom_focus_contrast_targets_on_crm() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crm_app = repo_root.join("examples/crm/app.wodget");
    let crm_policy_path = repo_root.join("examples/crm/policy.json");
    let policy = Policy::from_json(&fs::read_to_string(&crm_policy_path).unwrap()).unwrap();
    let linked = source_files::load(&crm_app, None).unwrap();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    let mut ledger = checked.a11y_ledger().clone();
    let artifacts = web::emit(&checked);

    // 1. WCAG 1.4.10 Reflow at 320px CSS width
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const sidebar=document.querySelector('.sidebar');
expect(sidebar,'CRM sidebar mounted');
expect(getComputedStyle(sidebar).position==='static','CRM sidebar collapses from fixed at 320px');
const overflow=document.documentElement.scrollWidth-window.innerWidth;
expect(overflow<=2,'CRM 320px reflow has no horizontal page overflow (overflow='+overflow+'px)');
"#,
        (320, 720),
        false,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_10_REFLOW_320",
        Tier2CheckStatus::Pass,
        Some("initial CRM view at 320x720 CSS px".into()),
        Some("viewport=320x720, light".into()),
        "CRM 320px scrollWidth <= 322px, sidebar static",
    );

    // 2. WCAG 1.4.4 Resize Text: genuine 200% root font scaling (`fontSize = '200%'`)
    //    at desktop viewport, checking text scaling applied + no horizontal overflow or unusable controls.
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const baseFont=parseFloat(getComputedStyle(document.documentElement).fontSize)||16;
document.documentElement.style.fontSize='200%';
await pause(80);
const scaledFont=parseFloat(getComputedStyle(document.documentElement).fontSize)||16;
expect(scaledFont>=baseFont*1.9,'root font-size actually scaled to 200%: '+baseFont+' -> '+scaledFont);
const overflow=document.documentElement.scrollWidth-window.innerWidth;
expect(overflow<=2,'CRM 200% text resize has no horizontal page overflow (overflow='+overflow+'px)');
const btns=[...document.querySelectorAll('button,a')].filter(el=>{const r=el.getBoundingClientRect();return el.offsetParent!==null&&r.width>0&&r.height>0;});
expect(btns.length>0,'CRM interactive controls remain visible and usable at 200% text resize');
"#,
        (1280, 800),
        false,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        Tier2CheckStatus::Pass,
        Some("initial CRM view with html fontSize=200%".into()),
        Some("viewport=1280x800, root font-size 200%".into()),
        "CRM 200% root text resize doubles computed font-size with 0 overflow",
    );

    // 3. Desktop WCAG 1.4.3 Honest Computed Contrast, 2.4.7 Visible Focus Delta,
    //    2.4.11 Focus Not Obscured, 2.5.8 Full-Population Target Size, 4.1.3 Action-Triggered Status
    let crm_report = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('CRM timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(40);};
await wait(()=>document.querySelector('.sidebar button, .sidebar a'));
await pause(150);

// 1.4.3 Honest contrast audit across all visible rendered text nodes
// (records actual failures/unresolved items honestly rather than asserting only a single heading!)
const contrastAudit=auditVisibleContrast();
expect(contrastAudit.checked>0,'CRM contrast audit inspected visible text nodes');

// 2.5.8 Full visible interactive control population target size & spacing
const targetAudit=auditFullTargetSizes();
expect(targetAudit.checked>0,'CRM target size audit inspected full interactive population');
expect(targetAudit.failed.length===0,'CRM WCAG 2.5.8 failures: '+JSON.stringify(targetAudit.failed));

// 2.4.7 (visible focus indicator delta) + 2.4.11 (unobscured focus) via real CDP Tab
const preFocusSigs=new Map();
for(const el of document.querySelectorAll('button,a,input,select,textarea,[tabindex]')){
  preFocusSigs.set(el,focusStyleSig(el));
}
let tabbed=0, focusVisibleOk=0, focusUnobscuredOk=0;
for(let i=0;i<6;i++){
  await key('Tab');
  const ae=document.activeElement;
  if(ae&&ae!==document.body){
    tabbed++;
    const before=preFocusSigs.get(ae)||focusStyleSig(document.body);
    const after=focusStyleSig(ae);
    if(hasVisibleFocusIndicator(before,after))focusVisibleOk++;
    const rect=ae.getBoundingClientRect();
    expect(rect.width>0&&rect.height>0,'focused element has non-zero geometry');
    const centerEl=document.elementFromPoint(rect.left+rect.width/2, rect.top+rect.height/2);
    if(centerEl&&(ae.contains(centerEl)||centerEl.contains(ae)))focusUnobscuredOk++;
  }
}
expect(tabbed>=2,'Tab reached interactive CRM controls');
expect(focusVisibleOk===tabbed,'every Tab-focused CRM control has a visible focus indicator ('+focusVisibleOk+'/'+tabbed+')');
expect(focusUnobscuredOk===tabbed,'every Tab-focused CRM control is unobscured ('+focusUnobscuredOk+'/'+tabbed+')');

// 4.1.3 Status messages: live region exists in DOM (actual AT announcement is Tier 3 human review)
const liveRegion=document.querySelector('[role="status"], [aria-live]');
expect(!!liveRegion,'CRM has aria-live / role=status region');

emitReport({
  contrastChecked: contrastAudit.checked,
  contrastFailed: contrastAudit.failed,
  contrastUnresolved: contrastAudit.unresolved.length,
  targetsChecked: targetAudit.checked,
  tabbed,
  focusVisibleOk,
  focusUnobscuredOk,
  hasLiveRegion: !!liveRegion
});
"#,
        (1280, 800),
        false,
    )
    .expect("CRM browser test must emit JSON report");

    let contrast_failed = crm_report["contrastFailed"].as_array().map_or(0, Vec::len);
    let contrast_unresolved = crm_report["contrastUnresolved"].as_u64().unwrap_or(1);
    let contrast_checked = crm_report["contrastChecked"].as_u64().unwrap_or(0);
    let contrast_status = if contrast_failed > 0 {
        Tier2CheckStatus::Fail
    } else if contrast_unresolved > 0 {
        Tier2CheckStatus::Unresolved
    } else {
        Tier2CheckStatus::Pass
    };
    ledger.tier2_browser.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        contrast_status,
        Some(format!(
            "{contrast_checked} rendered text nodes with solid opaque ancestor backgrounds"
        )),
        Some("1280x800 light".into()),
        format!(
            "checked={contrast_checked}, failed={contrast_failed}, unresolved={contrast_unresolved}"
        ),
    );
    let tabbed = crm_report["tabbed"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        Tier2CheckStatus::Pass,
        Some(format!(
            "{tabbed} Tab-reached CRM controls compared against unfocused computed styles"
        )),
        Some("real CDP Tab key".into()),
        format!("visible focus indicator confirmed on {tabbed}/{tabbed} controls"),
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        Tier2CheckStatus::Pass,
        Some(format!(
            "{tabbed} Tab-reached CRM controls verified via elementFromPoint"
        )),
        Some("1280x800".into()),
        format!("unobscured on {tabbed}/{tabbed} controls"),
    );
    let targets_checked = crm_report["targetsChecked"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_5_8_TARGET_SIZE_24PX",
        Tier2CheckStatus::Pass,
        Some(format!(
            "full visible interactive control population ({targets_checked} controls)"
        )),
        Some("1280x800 light".into()),
        format!("all {targets_checked} visible interactive controls satisfy 24x24px or spacing"),
    );
    // Honest 4.1.3 reporting: DOM live-region presence verified; assistive-technology announcement is Tier 3 human review!
    ledger.tier2_browser.record_status(
        "WCAG_4_1_3_STATUS_MESSAGES",
        Tier2CheckStatus::Partial,
        Some("DOM live-region presence verified; actual AT announcement requires Tier 3 human review".into()),
        Some("1280x800".into()),
        "CRM status region present; AT speech verified in Tier 3",
    );
    // CRM has real pre-existing low-contrast muted text (`--text-3: #999999` on `#f7f7f7` = 2.66:1);
    // the honest Tier 2 audit MUST surface those failures and roll up to `"fail"` (never `"pass"`!).
    assert!(
        contrast_failed > 0,
        "honest full-population CRM contrast audit must detect CRM's low-contrast muted text elements"
    );
    assert_eq!(
        ledger.tier2_browser.status, "fail",
        "Tier 2 aggregate must roll up to fail when real contrast failures exist"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn tier2_wcag_reflow_zoom_focus_contrast_targets_on_document_editor() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = repo_root.join("examples/document-editor/app.wodget");
    let policy_path = repo_root.join("examples/document-editor/policy.json");
    let policy = Policy::from_json(&fs::read_to_string(&policy_path).unwrap()).unwrap();
    let linked = source_files::load(&app, Some(repo_root)).unwrap();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    let mut ledger = checked.a11y_ledger().clone();
    let artifacts = web::emit(&checked);

    // 1. 320px Reflow (1.4.10)
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const overflow=document.documentElement.scrollWidth-window.innerWidth;
expect(overflow<=2,'Document Editor 320px reflow overflow='+overflow+'px');
"#,
        (320, 720),
        false,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_10_REFLOW_320",
        Tier2CheckStatus::Pass,
        Some("Document Editor at 320x720".into()),
        Some("viewport=320x720".into()),
        "scrollWidth <= 322px",
    );

    // 2. Genuine 200% Text Resize (1.4.4)
    run_browser_viewport(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const baseFont=parseFloat(getComputedStyle(document.documentElement).fontSize)||16;
document.documentElement.style.fontSize='200%';
await pause(80);
const scaledFont=parseFloat(getComputedStyle(document.documentElement).fontSize)||16;
expect(scaledFont>=baseFont*1.9,'Editor root font-size scaled 200%');
const overflow=document.documentElement.scrollWidth-window.innerWidth;
expect(overflow<=2,'Document Editor 200% text resize overflow='+overflow+'px');
"#,
        (1280, 800),
        false,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        Tier2CheckStatus::Pass,
        Some("Document Editor with html fontSize=200%".into()),
        Some("viewport=1280x800, root font-size 200%".into()),
        "200% text scaling applied with 0 overflow",
    );

    // 3. Honest Contrast, Full Target Size, Separate Focus Visible vs Unobscured, Action-Triggered Status Mutation
    let editor_report = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('Editor timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(40);};
await wait(()=>document.querySelector('.toolbar .tool'));
await pause(150);

const contrastAudit=auditVisibleContrast();
expect(contrastAudit.checked>0,'Editor contrast audit checked visible text');
expect(contrastAudit.failed.length===0,'Editor contrast failures: '+JSON.stringify(contrastAudit.failed));

const targetAudit=auditFullTargetSizes();
expect(targetAudit.checked>=4,'Editor full interactive population checked');
expect(targetAudit.failed.length===0,'Editor WCAG 2.5.8 target failures: '+JSON.stringify(targetAudit.failed));

const preFocusSigs=new Map();
for(const el of document.querySelectorAll('button,a,input,select,textarea,[tabindex]')){
  preFocusSigs.set(el,focusStyleSig(el));
}
let tabbed=0, focusVisibleOk=0, focusUnobscuredOk=0;
for(let i=0;i<4;i++){
  await key('Tab');
  const ae=document.activeElement;
  if(ae&&ae!==document.body){
    tabbed++;
    const before=preFocusSigs.get(ae)||focusStyleSig(document.body);
    const after=focusStyleSig(ae);
    if(hasVisibleFocusIndicator(before,after))focusVisibleOk++;
    const rect=ae.getBoundingClientRect();
    const hit=document.elementFromPoint(rect.left+rect.width/2, rect.top+rect.height/2);
    if(hit&&(ae.contains(hit)||hit.contains(ae)))focusUnobscuredOk++;
  }
}
expect(tabbed>=2,'Tab focuses editor controls');
expect(focusVisibleOk===tabbed,'Editor focused controls show visible focus indicator ('+focusVisibleOk+'/'+tabbed+')');
expect(focusUnobscuredOk===tabbed,'Editor focused controls are unobscured ('+focusUnobscuredOk+'/'+tabbed+')');

// 4.1.3 Action-triggered status mutation: click Export Markdown (or first action button) and observe `p.status[role="status"]` mutate!
const statusEl=document.querySelector('p.status[role="status"], [role="status"], [aria-live]');
expect(!!statusEl,'Editor has status live region');
const beforeStatus=statusEl.textContent.trim();
const exportBtn=[...document.querySelectorAll('button')].find(b=>/export|markdown/i.test(b.textContent||''))||document.querySelector('.toolbar .tool');
expect(!!exportBtn,'Editor has status-triggering action button');
exportBtn.focus();
exportBtn.click();
await wait(()=>statusEl.textContent.trim()!==beforeStatus);
const afterStatus=statusEl.textContent.trim();
expect(afterStatus.length>0&&afterStatus!==beforeStatus,'Status message mutated after action: '+beforeStatus+' -> '+afterStatus);

emitReport({
  contrastChecked: contrastAudit.checked,
  contrastUnresolved: contrastAudit.unresolved.length,
  targetsChecked: targetAudit.checked,
  tabbed,
  beforeStatus,
  afterStatus
});
"#,
        (1280, 800),
        false,
    )
    .expect("Document Editor browser test must emit JSON report");

    let contrast_unresolved = editor_report["contrastUnresolved"].as_u64().unwrap_or(1);
    let contrast_checked = editor_report["contrastChecked"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        if contrast_unresolved == 0 {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Unresolved
        },
        Some(format!(
            "{contrast_checked} rendered text nodes with solid opaque ancestor backgrounds"
        )),
        Some("1280x800 light".into()),
        format!("checked={contrast_checked}, unresolved={contrast_unresolved}"),
    );
    let tabbed = editor_report["tabbed"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        Tier2CheckStatus::Pass,
        Some(format!("{tabbed} Tab-reached controls")),
        Some("real CDP Tab key".into()),
        "computed focus indicator verified",
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        Tier2CheckStatus::Pass,
        Some(format!("{tabbed} Tab-reached controls")),
        Some("1280x800".into()),
        "unobscured via elementFromPoint",
    );
    let targets_checked = editor_report["targetsChecked"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_5_8_TARGET_SIZE_24PX",
        Tier2CheckStatus::Pass,
        Some(format!("full population ({targets_checked} controls)")),
        Some("1280x800".into()),
        format!("all {targets_checked} controls passed"),
    );
    ledger.tier2_browser.record_status(
        "WCAG_4_1_3_STATUS_MESSAGES",
        Tier2CheckStatus::Partial,
        Some("action-triggered DOM status mutation verified; AT announcement requires Tier 3 human review".into()),
        Some("1280x800".into()),
        format!(
            "mutated {:?} -> {:?}",
            editor_report["beforeStatus"].as_str().unwrap_or(""),
            editor_report["afterStatus"].as_str().unwrap_or("")
        ),
    );
    assert_ne!(ledger.tier2_browser.status, "pass");
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn accessible_primitives_keyboard_navigation_focus_restoration_and_live_announcer() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp_app = repo_root.join(".tmp_a11y_browser_primitives.wodget");
    let source = r#"
app "Accessible Primitives Browser Suite" {
  import {
    Dialog,
    Drawer,
    Tabs,
    Accordion,
    AccordionItem,
    Menu,
    MenuItem,
    Combobox,
    TreeView,
    TreeNode,
    LiveAnnouncer,
    SelectionItem
  } from "./libraries/ui/a11y.wodget";
  import {
    FocusInput,
    FocusReply
  } from "./libraries/ui/focus.wodget";

  layout workspace {
    <main class="shell">
      <actor-slot name="primitives_stage" />
      <actor-slot name="announcer_slot" />
    </main>
  }

  capability focus_input mutation(FocusInput) -> FocusReply;

  data announcements {
    polite: text = "";
    assertive: text = "";
  }
  capability announce_polite writes announcements.polite;
  capability announce_assertive writes announcements.assertive;

  actor announcer isolated_style {
    reads announcements;
    view in announcer_slot {
      <LiveAnnouncer polite={announcements.polite} assertive={announcements.assertive}></LiveAnnouncer>
    }
  }

  actor stage isolated_style {
    uses focus_input, announce_polite, announce_assertive;
    ref open_dialog_btn: element_ref<focusable>;
    ref open_drawer_btn: element_ref<focusable>;
    state dialog_open: bool = false;
    state drawer_open: bool = false;
    state tab_selected: option<text> = "overview";
    state acc_expanded: option<text> = "faq1";
    state menu_open: bool = false;
    state menu_chosen: text = "";
    state combo_query: text = "";
    state combo_selected: option<text> = null;
    state tree_expanded: list<text> = ["src", "components"];
    state tree_selected: option<text> = "src";

    state tab_items: list<SelectionItem<text>> = [
      { key: "overview", label: "Overview", disabled: false },
      { key: "details", label: "Details", disabled: false },
      { key: "audit", label: "Audit", disabled: false }
    ];
    state acc_items: list<AccordionItem<text>> = [
      { key: "faq1", heading: "Keyboard support", disabled: false },
      { key: "faq2", heading: "Focus management", disabled: false }
    ];
    state menu_items: list<MenuItem<text>> = [
      { key: "copy", label: "Copy", disabled: false },
      { key: "duplicate", label: "Duplicate", disabled: false },
      { key: "rename", label: "Rename", disabled: false }
    ];
    state combo_items: list<SelectionItem<text>> = [
      { key: "alpha", label: "Alpha", disabled: false },
      { key: "beta", label: "Beta", disabled: false },
      { key: "gamma", label: "Gamma", disabled: false }
    ];
    state tree_nodes: list<TreeNode<text>> = [
      { key: "src", label: "src", parent: null, level: 1, expandable: true, disabled: false },
      { key: "components", label: "components", parent: "src", level: 2, expandable: true, disabled: false },
      { key: "button", label: "button.wodget", parent: "components", level: 3, expandable: false, disabled: false },
      { key: "docs", label: "docs", parent: null, level: 1, expandable: false, disabled: false },
      { key: "orphan", label: "orphan.wodget", parent: "no_such_parent", level: 2, expandable: false, disabled: false },
      { key: "cyc_a", label: "cycle-a", parent: "cyc_b", level: 2, expandable: true, disabled: false },
      { key: "cyc_b", label: "cycle-b", parent: "cyc_a", level: 2, expandable: true, disabled: false }
    ];

    action focus(target: element_ref<focusable>) concurrency latest lifetime actor {
      let reply = await focus_input(FocusInput { target: target, prevent_scroll: true });
    }
    action open_dialog() { set dialog_open = true; invoke announce_polite("Dialog opened"); }
    action close_dialog(reason: text) { set dialog_open = false; invoke announce_polite("Dialog closed"); }
    action open_drawer() { set drawer_open = true; }
    action close_drawer(reason: text) { set drawer_open = false; }
    action pick_tab(k: option<text>) { set tab_selected = k; }
    action toggle_acc(k: option<text>) { set acc_expanded = k; }
    action set_menu_open(v: bool) { set menu_open = v; }
    action pick_menu(k: text) { set menu_chosen = k; invoke announce_polite("Picked " + k); }
    action set_combo_query(q: text) { set combo_query = q; }
    action pick_combo(k: text) { set combo_selected = k; }
    action pick_tree(k: text) { set tree_selected = k; }
    action toggle_tree(k: text) {
      if (any(tree_expanded, item => item == k)) {
        set tree_expanded = filter(tree_expanded, item => item != k);
      } else {
        set tree_expanded = append(tree_expanded, k);
      }
    }
    action trigger_alert() { invoke announce_assertive("Critical alert"); }

    view in primitives_stage {
      <section>
        <h1>Accessible Primitives</h1>
        <button type="button" ref={open_dialog_btn} class="open-dialog" on:click={open_dialog()}>Open Dialog</button>
        <button type="button" ref={open_drawer_btn} class="open-drawer" on:click={open_drawer()}>Open Drawer</button>
        <button type="button" class="trigger-alert" on:click={trigger_alert()}>Alert</button>

        <Dialog open={dialog_open} title="Confirm Action" return_to={open_dialog_btn} on:dismissed={close_dialog(event)} on:focus_requested={focus(event)}>
          <fill name="body"><p>Dialog content</p></fill>
          <fill name="footer"><button type="button" class="dlg-ok" on:click={close_dialog("confirm")}>Confirm</button></fill>
        </Dialog>

        <Drawer open={drawer_open} title="Inspector" return_to={open_drawer_btn} on:dismissed={close_drawer(event)} on:focus_requested={focus(event)}>
          <fill name="body"><p>Drawer content</p></fill>
        </Drawer>

        <Tabs types={text} items={tab_items} selected={tab_selected} label="Workspace sections" on:changed={pick_tab(event)} on:focus_requested={focus(event)}></Tabs>
        <Accordion types={text} items={acc_items} expanded={acc_expanded} label="Help topics" on:changed={toggle_acc(event)} on:focus_requested={focus(event)}>
          <fill name="panel" let:value="item" let:expanded="is_open"><p>{item.heading} details</p></fill>
        </Accordion>
        <Menu types={text} items={menu_items} open={menu_open} label="Row actions" on:changed={set_menu_open(event)} on:chosen={pick_menu(event)} on:focus_requested={focus(event)}></Menu>
        <Combobox types={text} items={combo_items} selected={combo_selected} query={combo_query} label="Choose option" on:query_changed={set_combo_query(event)} on:chosen={pick_combo(event)}></Combobox>
        <TreeView types={text} nodes={tree_nodes} expanded={tree_expanded} selected={tree_selected} label="Project files" on:selected_changed={pick_tree(event)} on:toggled={toggle_tree(event)} on:focus_requested={focus(event)}></TreeView>
        <p class="menu-chosen">{menu_chosen}</p>
      </section>
    }
  }
}
"#;
    fs::write(&tmp_app, source).unwrap();
    let linked = source_files::load(&tmp_app, Some(repo_root));
    let _ = fs::remove_file(&tmp_app);
    let linked = linked.unwrap();

    let policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": { "announcements": { "fields": { "polite": "text", "assertive": "text" } } },
        "capabilities": {
            "announce_polite": { "store": "announcements", "field": "polite" },
            "announce_assertive": { "store": "announcements", "field": "assertive" }
        },
        "scalars": {
            "M$libraries/ui/focus.wodget::FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "M$libraries/ui/focus.wodget::FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "M$libraries/ui/focus.wodget::FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "M$libraries/ui/focus.wodget::FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
        },
        "records": {
            "M$libraries/ui/focus.wodget::FocusProblem": {
                "code": { "record": "M$libraries/ui/focus.wodget::FocusError" },
                "retry": { "record": "M$libraries/ui/focus.wodget::FocusRetry" },
                "message": { "record": "M$libraries/ui/focus.wodget::FocusMessage" }
            },
            "M$libraries/ui/focus.wodget::FocusInput": {
                "target": { "elementref": "focusable" },
                "prevent_scroll": "bool"
            }
        },
        "unions": {
            "M$libraries/ui/focus.wodget::FocusReply": {
                "Ok": { "record": "M$libraries/ui/focus.wodget::FocusStatus" },
                "Error": { "record": "M$libraries/ui/focus.wodget::FocusProblem" }
            }
        },
        "operations": {
            "focus_input": {
                "kind": "mutation",
                "input": { "record": "M$libraries/ui/focus.wodget::FocusInput" },
                "output": { "record": "M$libraries/ui/focus.wodget::FocusReply" },
                "binding": "focus_host"
            }
        },
        "providers": { "focus_host": { "transport": "host", "adapter": "focus", "path": "" } },
        "actors": {
            "announcer": { "reads": ["announcements"], "uses": [] },
            "stage": { "reads": [], "uses": ["focus_input", "announce_polite", "announce_assertive"] }
        }
    }))
    .unwrap();

    let checked = linked
        .check_profile_with_options(
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: true,
                require_wcag_aa: true,
            },
        )
        .unwrap();
    let artifacts = web::emit(&checked);

    run_browser_viewport(
        &artifacts,
        r#"
const q=s=>document.querySelector(s),all=s=>[...document.querySelectorAll(s)],pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('timeout waiting for condition');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(50);};
await wait(()=>q('.open-dialog')&&q('[role="tree"]'));

// 1. <Dialog>: native modal showModal(), Escape dismissal, return-focus-on-close, + <LiveAnnouncer> polite!
const openBtn=q('.open-dialog');
openBtn.focus();
openBtn.click();
await wait(()=>q('dialog.ui-dialog')?.open===true);
expect(q('dialog.ui-dialog').matches(':modal'),'Dialog opens in native top-layer modal mode');
expect(q('.ui-live-polite').textContent==='Dialog opened','LiveAnnouncer polite updated on open');
await key('Escape');
await wait(()=>q('dialog.ui-dialog')?.open===false);
expect(document.activeElement===openBtn,'Dialog Escape restores focus to opener button');
expect(q('.ui-live-polite').textContent==='Dialog closed','LiveAnnouncer polite updated on close');

// 2. <Drawer>: opens modal, Escape dismisses & restores focus
const drawerBtn=q('.open-drawer');
drawerBtn.focus();
drawerBtn.click();
await wait(()=>q('dialog.ui-drawer')?.open===true);
await key('Escape');
await wait(()=>q('dialog.ui-drawer')?.open===false);
expect(document.activeElement===drawerBtn,'Drawer Escape restores focus to opener button');

// 3. <Tabs>: roving tabindex + ArrowRight + Enter
const tabs=all('[role="tab"]');
tabs[0].focus();
await key('ArrowRight');
expect(document.activeElement===tabs[1],'Tabs ArrowRight moves roving focus');
await key('Enter');
await pause(50);
expect(tabs[1].getAttribute('aria-selected')==='true','Tabs Enter selects Details');

// 4. <Accordion>: ArrowDown moves focus, Enter toggles aria-expanded
const accBtns=all('.ui-accordion-trigger');
accBtns[0].focus();
await key('ArrowDown');
expect(document.activeElement===accBtns[1],'Accordion ArrowDown moves focus to second trigger');
await key('Enter');
await pause(50);
expect(accBtns[1].getAttribute('aria-expanded')==='true','Accordion Enter expands second panel');
expect(accBtns[0].getAttribute('aria-expanded')==='false','Accordion collapses first panel');

// 5. <Menu>: initially hidden (display:none, height===0), opens with ArrowDown (display:grid, height>0), navigates, Escape hides & restores focus
const menuTrigger=q('.ui-menu-trigger');
const menuList=q('.ui-menu-list');
expect(menuTrigger.getAttribute('aria-expanded')==='false','Menu starts collapsed');
expect(menuList.hidden===true,'Menu list has hidden attribute when closed');
expect(getComputedStyle(menuList).display==='none','Closed menu list has computed display: none');
expect(menuList.getBoundingClientRect().height===0,'Closed menu list has 0 rendered height');
menuTrigger.focus();
await key('ArrowDown');
await wait(()=>menuTrigger.getAttribute('aria-expanded')==='true');
expect(menuList.hidden===false,'Open menu list removes hidden attribute');
expect(getComputedStyle(menuList).display==='grid','Open menu list has computed display: grid');
expect(menuList.getBoundingClientRect().height>0,'Open menu list has non-zero geometry');
const menuItems=all('[role="menuitem"]');
expect(document.activeElement===menuItems[0],'Menu ArrowDown focuses first menuitem');
await key('ArrowDown');
expect(document.activeElement===menuItems[1],'Menu ArrowDown moves to Duplicate');
await key('Escape');
await wait(()=>menuTrigger.getAttribute('aria-expanded')==='false');
expect(getComputedStyle(menuList).display==='none','Dismissed menu returns to display: none');
expect(menuList.getBoundingClientRect().height===0,'Dismissed menu returns to 0 height');
expect(document.activeElement===menuTrigger,'Menu Escape restores focus to trigger');

// 6. <Combobox>: ArrowDown opens listbox, sets aria-activedescendant, Enter picks
const combo=q('[role="combobox"]');
combo.focus();
await key('ArrowDown');
await wait(()=>combo.getAttribute('aria-expanded')==='true');
expect(!!combo.getAttribute('aria-activedescendant'),'Combobox sets aria-activedescendant');
await key('Enter');
await wait(()=>combo.getAttribute('aria-expanded')==='false');

// 7. <TreeView>: 3-level hierarchy, ancestor collapse hides grandchildren while preserving expansion,
// leaf omits aria-expanded, and missing-parent/cyclic nodes stay deterministically hidden!
const treeRoot=()=>all('[role="treeitem"]');
expect(treeRoot().length===4,'TreeView renders 3-level src/components/button.wodget + docs (hiding orphan and cyclic nodes), got '+treeRoot().length);
expect(treeRoot()[0].getAttribute('aria-expanded')==='true','Expandable branch src has aria-expanded=true');
expect(treeRoot()[2].textContent==='button.wodget'&&!treeRoot()[2].hasAttribute('aria-expanded'),'Leaf node omits aria-expanded');
treeRoot()[0].focus();
await key('ArrowLeft');
await wait(()=>treeRoot().length===2&&treeRoot()[0].getAttribute('aria-expanded')==='false');
expect(treeRoot().map(n=>n.textContent).join(',')==='src,docs','Collapsing root hides both level-2 and level-3 descendants');
await key('ArrowRight');
await wait(()=>treeRoot().length===4&&treeRoot()[0].getAttribute('aria-expanded')==='true');
expect(treeRoot()[2].textContent==='button.wodget','Re-expanding root restores level-3 descendant visibility');
await key('ArrowDown');
expect(document.activeElement===treeRoot()[1],'TreeView ArrowDown moves to components');
await key('ArrowDown');
expect(document.activeElement===treeRoot()[2],'TreeView ArrowDown moves to level-3 button.wodget');

// 8. <LiveAnnouncer> assertive alert
q('.trigger-alert').click();
await wait(()=>q('.ui-live-assertive').textContent==='Critical alert');
"#,
        (1280, 900),
        false,
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn deep_tree_view_16_levels_collapse_reopen_cycles_and_keyboard_nav_in_chromium() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut node_entries = Vec::new();
    let mut exp_entries = Vec::new();
    for depth in 1..=16usize {
        let key = format!("n{depth}");
        let parent = if depth == 1 {
            "null".to_owned()
        } else {
            format!("\"n{}\"", depth - 1)
        };
        let expandable = depth < 16;
        if expandable {
            exp_entries.push(format!("\"{key}\""));
        }
        node_entries.push(format!(
            r#"{{ key: "{key}", label: "Level {depth}", parent: {parent}, level: {depth}, expandable: {expandable}, disabled: false }}"#
        ));
    }
    // Missing parent, cyclic pair, and child under non-expandable leaf
    node_entries.push(r#"{ key: "orphan", label: "Orphan", parent: "missing", level: 2, expandable: false, disabled: false }"#.into());
    node_entries.push(r#"{ key: "cyc_a", label: "Cycle A", parent: "cyc_b", level: 2, expandable: true, disabled: false }"#.into());
    node_entries.push(r#"{ key: "cyc_b", label: "Cycle B", parent: "cyc_a", level: 2, expandable: true, disabled: false }"#.into());
    node_entries.push(r#"{ key: "under_leaf", label: "Under Leaf", parent: "n16", level: 17, expandable: false, disabled: false }"#.into());
    exp_entries.push("\"cyc_a\"".into());
    exp_entries.push("\"cyc_b\"".into());
    exp_entries.push("\"n16\"".into());

    let source = format!(
        r#"
app "Deep TreeView 16 Levels Browser Test" {{
  import {{ TreeView, TreeNode }} from "./libraries/ui/a11y.wodget";
  import {{ FocusInput, FocusReply }} from "./libraries/ui/focus.wodget";
  layout workspace {{
    <main class="shell">
      <actor-slot name="stage" />
    </main>
  }}
  capability focus_input mutation(FocusInput) -> FocusReply;
  actor stage isolated_style {{
    uses focus_input;
    state expanded: list<text> = [{exp}];
    state selected: option<text> = "n1";
    state nodes: list<TreeNode<text>> = [{nodes}];
    action focus(target: element_ref<focusable>) concurrency latest lifetime actor {{
      let reply = await focus_input(FocusInput {{ target: target, prevent_scroll: true }});
    }}
    action pick(k: text) {{ set selected = k; }}
    action toggle(k: text) {{
      if (any(expanded, item => item == k)) {{
        set expanded = filter(expanded, item => item != k);
      }} else {{
        set expanded = append(expanded, k);
      }}
    }}
    view in stage {{
      <section>
        <h1>16-Level Deep Tree</h1>
        <TreeView
          types={{text}}
          nodes={{nodes}}
          expanded={{expanded}}
          selected={{selected}}
          label="Deep hierarchy"
          on:selected_changed={{pick(event)}}
          on:toggled={{toggle(event)}}
          on:focus_requested={{focus(event)}}
        ></TreeView>
      </section>
    }}
  }}
}}
"#,
        exp = exp_entries.join(", "),
        nodes = node_entries.join(", ")
    );
    let tmp_app = repo_root.join(".tmp_deep_tree16_browser.wodget");
    fs::write(&tmp_app, source).unwrap();
    let linked = source_files::load(&tmp_app, Some(repo_root));
    let _ = fs::remove_file(&tmp_app);
    let linked = linked.unwrap();

    let policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "scalars": {
            "M$libraries/ui/focus.wodget::FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "M$libraries/ui/focus.wodget::FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "M$libraries/ui/focus.wodget::FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "M$libraries/ui/focus.wodget::FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
        },
        "records": {
            "M$libraries/ui/focus.wodget::FocusProblem": {
                "code": { "record": "M$libraries/ui/focus.wodget::FocusError" },
                "retry": { "record": "M$libraries/ui/focus.wodget::FocusRetry" },
                "message": { "record": "M$libraries/ui/focus.wodget::FocusMessage" }
            },
            "M$libraries/ui/focus.wodget::FocusInput": {
                "target": { "elementref": "focusable" },
                "prevent_scroll": "bool"
            }
        },
        "unions": {
            "M$libraries/ui/focus.wodget::FocusReply": {
                "Ok": { "record": "M$libraries/ui/focus.wodget::FocusStatus" },
                "Error": { "record": "M$libraries/ui/focus.wodget::FocusProblem" }
            }
        },
        "operations": {
            "focus_input": {
                "kind": "mutation",
                "input": { "record": "M$libraries/ui/focus.wodget::FocusInput" },
                "output": { "record": "M$libraries/ui/focus.wodget::FocusReply" },
                "binding": "focus_host"
            }
        },
        "providers": { "focus_host": { "transport": "host", "adapter": "focus", "path": "" } },
        "actors": { "stage": { "reads": [], "uses": ["focus_input"] } }
    }))
    .unwrap();

    let checked = linked
        .check_profile_with_options(
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: true,
                require_wcag_aa: true,
            },
        )
        .unwrap();
    let artifacts = web::emit(&checked);

    run_browser_viewport(
        &artifacts,
        r#"
const all=s=>[...document.querySelectorAll(s)],pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('Deep tree timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(40);};
const items=()=>all('[role="treeitem"]');
await wait(()=>items().length===16);

// 1. All 16 levels rendered (beyond old 9-level cap!), while orphan/cycle/under-leaf stay hidden!
expect(items().length===16,'expected 16 visible nodes, got '+items().length);
expect(items()[0].textContent==='Level 1'&&items()[0].getAttribute('aria-level')==='1','root is Level 1');
expect(items()[9].textContent==='Level 10'&&items()[9].getAttribute('aria-level')==='10','Level 10 visible');
expect(items()[15].textContent==='Level 16'&&items()[15].getAttribute('aria-level')==='16','Level 16 visible');
expect(!items()[15].hasAttribute('aria-expanded'),'deep leaf Level 16 omits aria-expanded');
const labels=items().map(el=>el.textContent);
expect(!labels.includes('Orphan')&&!labels.includes('Cycle A')&&!labels.includes('Under Leaf'),'invalid/cyclic/under-leaf nodes hidden');

// 2. Keyboard navigation: End jumps to Level 16, ArrowLeft moves to parent Level 15, Home returns to Level 1!
items()[0].focus();
await key('End');
expect(document.activeElement===items()[15],'End jumps to Level 16');
await key('ArrowLeft');
expect(document.activeElement===items()[14],'ArrowLeft from leaf moves focus to Level 15');
await key('Home');
expect(document.activeElement===items()[0],'Home returns to Level 1');

// 3. Collapsing intermediate ancestor Level 4 hides Levels 5..16, and re-expanding restores all 16!
items()[3].focus();
await key('ArrowLeft');
await wait(()=>items().length===4);
expect(items()[3].getAttribute('aria-expanded')==='false','Level 4 collapsed');
await key('ArrowRight');
await wait(()=>items().length===16);
expect(items()[15].textContent==='Level 16','Re-expanding Level 4 restores Levels 5..16');
"#,
        (1280, 900),
        false,
    );
}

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
    let _ = run_browser_viewport_zoom_report(artifacts, body, viewport, 1.0, dark);
}

fn run_browser_viewport_report(
    artifacts: &Artifacts,
    body: &str,
    viewport: (u16, u16),
    dark: bool,
) -> Option<serde_json::Value> {
    run_browser_viewport_zoom_report(artifacts, body, viewport, 1.0, dark)
}

fn run_browser_viewport_zoom_report(
    artifacts: &Artifacts,
    body: &str,
    viewport: (u16, u16),
    device_scale_factor: f64,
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
  if(!str||str==='transparent')return {{r:0,g:0,b:0,a:0}};
  const m=/rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)/.exec(str||'');
  if(!m)return null;
  const a=m[4]===undefined?1:Number(m[4]);
  return {{r:Number(m[1]),g:Number(m[2]),b:Number(m[3]),a}};
}}
function blendOver(fg,bg){{
  const a=Math.max(0,Math.min(1,fg.a));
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
// Genuine visibility check via rendered geometry and ancestor computed styles
// (NEVER uses offsetParent !== null, which wrongly excludes position: fixed controls!).
function visibilityCheck(el){{
  if(!el||el.nodeType!==1||!el.isConnected)return {{visible:false,reason:'disconnected'}};
  const rect=el.getBoundingClientRect();
  if(rect.width<=0||rect.height<=0)return {{visible:false,reason:'zero-rect'}};
  let cur=el;
  while(cur&&cur.nodeType===1){{
    if(cur.hasAttribute('hidden'))return {{visible:false,reason:'hidden-attr'}};
    const cs=getComputedStyle(cur);
    if(cs.display==='none')return {{visible:false,reason:'display-none'}};
    if(cs.visibility==='hidden'||cs.visibility==='collapse')return {{visible:false,reason:'visibility-hidden'}};
    if(parseFloat(cs.opacity)<=0.001)return {{visible:false,reason:'opacity-zero'}};
    const cr=cur.getBoundingClientRect();
    const clips=(cs.overflowX==='hidden'||cs.overflowX==='clip')&&(cs.overflowY==='hidden'||cs.overflowY==='clip');
    if(clips&&(cr.width<=1&&cr.height<=1))return {{visible:false,reason:'sr-only-clipped'}};
    if(cs.clipPath&&cs.clipPath.includes('inset(50%)')&&cr.width<=2&&cr.height<=2)return {{visible:false,reason:'sr-only-clipped'}};
    cur=cur.parentElement;
  }}
  return {{visible:true,reason:null,rect}};
}}
function isElementRenderedVisible(el){{
  return visibilityCheck(el).visible;
}}
// Layer-by-layer effective foreground & background color resolution.
// Accounts for ancestor opacity compositing and semi-transparent backgrounds;
// flags gradients/images, CSS filters, mix-blend-mode, and transparent roots
// honestly as unresolved rather than assuming white.
function resolveEffectiveBg(el){{
  const res=resolveEffectiveColors(el);
  return {{color:res.bg,unresolvedReason:res.unresolvedReason}};
}}
function resolveEffectiveColors(el){{
  const chain=[];
  let cur=el;
  while(cur&&cur.nodeType===1){{
    chain.push(cur);
    cur=cur.parentElement;
  }}
  chain.reverse(); // outer -> inner
  // Check unsupported visual effects anywhere in ancestor chain
  for(const node of chain){{
    const cs=getComputedStyle(node);
    if(cs.filter&&cs.filter!=='none')return {{fg:null,bg:null,unresolvedReason:'css-filter'}};
    if(cs.mixBlendMode&&cs.mixBlendMode!=='normal')return {{fg:null,bg:null,unresolvedReason:'mix-blend-mode'}};
    if(cs.backdropFilter&&cs.backdropFilter!=='none')return {{fg:null,bg:null,unresolvedReason:'backdrop-filter'}};
  }}
  // Find outermost opaque background layer; reject any background-image at or inside it.
  let bg=null;
  let sawBgImage=false;
  for(const node of chain){{
    const cs=getComputedStyle(node);
    const op=parseFloat(cs.opacity);
    const opacity=Number.isFinite(op)?Math.max(0,Math.min(1,op)):1;
    if(cs.backgroundImage&&cs.backgroundImage!=='none'){{
      sawBgImage=true;
      bg=null;
      continue;
    }}
    const c=parseRgb(cs.backgroundColor);
    if(c&&c.a>0){{
      const effA=c.a*opacity;
      if(effA>=0.999){{
        bg={{r:c.r,g:c.g,b:c.b,a:1}};
        sawBgImage=false;
      }}else if(bg){{
        bg=blendOver({{r:c.r,g:c.g,b:c.b,a:effA}},bg);
      }}else{{
        return {{fg:null,bg:null,unresolvedReason:'semi-transparent-over-transparent-root'}};
      }}
    }}
  }}
  if(sawBgImage)return {{fg:null,bg:null,unresolvedReason:'background-image'}};
  if(!bg)return {{fg:null,bg:null,unresolvedReason:'transparent-root'}};
  // Compute element's effective foreground, compositing fg alpha AND cumulative
  // ancestor opacity from the element's text layer against the effective background.
  const elCs=getComputedStyle(el);
  const rawFg=parseRgb(elCs.color);
  if(!rawFg)return {{fg:null,bg:null,unresolvedReason:'unparsed-fg'}};
  let cumOpacity=1;
  for(const node of chain){{
    const op=parseFloat(getComputedStyle(node).opacity);
    if(Number.isFinite(op))cumOpacity*=Math.max(0,Math.min(1,op));
  }}
  const effFgAlpha=rawFg.a*cumOpacity;
  const effFg=effFgAlpha>=0.999?{{r:rawFg.r,g:rawFg.g,b:rawFg.b,a:1}}:blendOver({{r:rawFg.r,g:rawFg.g,b:rawFg.b,a:effFgAlpha}},bg);
  return {{fg:effFg,bg,unresolvedReason:null,cumOpacity}};
}}
function isLargeText(cs){{
  const px=parseFloat(cs.fontSize)||16;
  const w=parseInt(cs.fontWeight,10)||400;
  return px>=24||(w>=700&&px>=18.66);
}}
// P2-06 Part A: Comprehensive TreeWalker(SHOW_TEXT) + control value contrast audit.
function auditVisibleContrast(){{
  const skipTags=new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','TITLE','HEAD']);
  const seen=new Set();
  const excluded=[];
  const candidates=[];
  const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
  let textNode;
  while((textNode=walker.nextNode())){{
    if(!textNode.textContent||textNode.textContent.trim().length===0)continue;
    const el=textNode.parentElement;
    if(!el||skipTags.has(el.tagName)||seen.has(el))continue;
    seen.add(el);
    const vis=visibilityCheck(el);
    if(!vis.visible){{
      excluded.push({{tag:el.tagName,reason:vis.reason}});
      continue;
    }}
    const range=document.createRange();
    range.selectNodeContents(textNode);
    const tr=range.getBoundingClientRect();
    if(tr.width<=0||tr.height<=0){{
      excluded.push({{tag:el.tagName,reason:'zero-text-range'}});
      continue;
    }}
    candidates.push({{el,sampleText:textNode.textContent.trim().slice(0,28)}});
  }}
  // Also include rendered form control values/labels where measurable
  for(const ctrl of document.querySelectorAll('input:not([type="hidden"]):not([type="checkbox"]):not([type="radio"]),textarea,select')){{
    if(seen.has(ctrl))continue;
    const val=ctrl.tagName==='SELECT'?(ctrl.options[ctrl.selectedIndex]?.textContent||''):(ctrl.value||'');
    if(!val.trim())continue;
    seen.add(ctrl);
    const vis=visibilityCheck(ctrl);
    if(!vis.visible){{
      excluded.push({{tag:ctrl.tagName,reason:vis.reason}});
      continue;
    }}
    candidates.push({{el:ctrl,sampleText:val.trim().slice(0,28)}});
  }}
  let checked=0;
  const failed=[];
  const unresolved=[];
  for(const item of candidates){{
    const cs=getComputedStyle(item.el);
    const resolved=resolveEffectiveColors(item.el);
    if(!resolved.fg||!resolved.bg){{
      unresolved.push({{tag:item.el.tagName,text:item.sampleText,reason:resolved.unresolvedReason||'unresolved'}});
      continue;
    }}
    checked++;
    const minRatio=isLargeText(cs)?3.0:4.5;
    const ratio=contrastRatio(resolved.fg,resolved.bg);
    if(ratio+1e-6<minRatio){{
      failed.push({{tag:item.el.tagName,text:item.sampleText,ratio:Number(ratio.toFixed(2)),minRatio}});
    }}
  }}
  return {{checked,failed,unresolved,excluded}};
}}
// P2-06 Part C: Full visible interactive target size audit (including position: fixed!).
function isInlineTextException(el){{
  if(el.tagName!=='A')return false;
  const cs=getComputedStyle(el);
  if(cs.display!=='inline')return false;
  const parent=el.parentElement;
  if(!parent||!['P','LI','DD','FIGCAPTION','BLOCKQUOTE'].includes(parent.tagName))return false;
  return [...parent.childNodes].some(n=>n.nodeType===3&&n.textContent.trim().length>0);
}}
function collectVisibleInteractiveTargets(){{
  const selector='button,a[href],input:not([type="hidden"]),select,textarea,summary,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[role="menuitemcheckbox"],[role="menuitemradio"],[role="option"],[role="treeitem"],[role="checkbox"],[role="switch"],[role="radio"],[role="combobox"],[role="slider"],[tabindex="0"]';
  const visible=[];
  const excluded=[];
  const seen=new Set();
  let fixedCount=0;
  for(const el of document.querySelectorAll(selector)){{
    if(seen.has(el))continue;
    seen.add(el);
    if(el.disabled||el.getAttribute('aria-disabled')==='true'){{
      excluded.push({{tag:el.tagName,reason:'disabled'}});
      continue;
    }}
    const vis=visibilityCheck(el);
    if(!vis.visible){{
      excluded.push({{tag:el.tagName,reason:vis.reason}});
      continue;
    }}
    if(isInlineTextException(el)){{
      excluded.push({{tag:el.tagName,reason:'inline-link-in-text-block'}});
      continue;
    }}
    const cs=getComputedStyle(el);
    if(cs.position==='fixed')fixedCount++;
    visible.push({{el,rect:vis.rect,position:cs.position}});
  }}
  return {{visible,excluded,fixedCount}};
}}
function auditFullTargetSizes(){{
  const pop=collectVisibleInteractiveTargets();
  const failed=[];
  for(const item of pop.visible){{
    const r=item.rect;
    if(r.width>=24&&r.height>=24)continue;
    const cx=r.left+r.width/2, cy=r.top+r.height/2;
    let spaced=true;
    for(const other of pop.visible){{
      if(other.el===item.el)continue;
      const o=other.rect;
      const nearX=Math.max(o.left,Math.min(cx,o.right));
      const nearY=Math.max(o.top,Math.min(cy,o.bottom));
      if(Math.hypot(cx-nearX,cy-nearY)<12){{spaced=false;break;}}
      if(o.width<24||o.height<24){{
        const ocx=o.left+o.width/2, ocy=o.top+o.height/2;
        if(Math.hypot(cx-ocx,cy-ocy)<24){{spaced=false;break;}}
      }}
    }}
    if(!spaced){{
      failed.push({{tag:item.el.tagName,position:item.position,text:(item.el.textContent||item.el.getAttribute('aria-label')||'').trim().slice(0,24),w:Number(r.width.toFixed(1)),h:Number(r.height.toFixed(1))}});
    }}
  }}
  return {{checked:pop.visible.length,failed,excluded:pop.excluded.length,fixedCount:pop.fixedCount}};
}}
// P2-06 Part B: Genuine unfocused baseline vs focused delta + separate focus obstruction audit.
function focusStyleSig(el){{
  const cs=getComputedStyle(el);
  return {{
    outlineStyle:cs.outlineStyle,
    outlineWidth:parseFloat(cs.outlineWidth)||0,
    outlineColor:cs.outlineColor,
    outlineOffset:cs.outlineOffset,
    boxShadow:cs.boxShadow,
    borderTop:cs.borderTopWidth+'|'+cs.borderTopStyle+'|'+cs.borderTopColor,
    borderBottom:cs.borderBottomWidth+'|'+cs.borderBottomStyle+'|'+cs.borderBottomColor,
    borderLeft:cs.borderLeftWidth+'|'+cs.borderLeftStyle+'|'+cs.borderLeftColor,
    borderRight:cs.borderRightWidth+'|'+cs.borderRightStyle+'|'+cs.borderRightColor,
    backgroundColor:cs.backgroundColor,
    color:cs.color,
    textDecorationLine:cs.textDecorationLine,
    textDecorationColor:cs.textDecorationColor
  }};
}}
function colorIsVisible(colorStr){{
  const c=parseRgb(colorStr);
  return !!c&&c.a>=0.05;
}}
function boxShadowHasVisibleColor(shadow){{
  if(!shadow||shadow==='none')return false;
  const matches=shadow.match(/rgba?\([^)]+\)/g);
  if(!matches)return true;
  return matches.some(m=>colorIsVisible(m));
}}
function hasVisibleFocusIndicator(before,after,el){{
  // 1. Outline must BOTH be visible (non-none, >0px, non-transparent, not matching parent bg)
  //    AND represent a real change from the unfocused baseline!
  const outlineChanged=
    after.outlineStyle!==before.outlineStyle||
    after.outlineWidth!==before.outlineWidth||
    after.outlineColor!==before.outlineColor||
    after.outlineOffset!==before.outlineOffset;
  if(outlineChanged&&after.outlineStyle!=='none'&&after.outlineWidth>0&&colorIsVisible(after.outlineColor)){{
    const oc=parseRgb(after.outlineColor);
    const parentBg=el&&el.parentElement?resolveEffectiveColors(el.parentElement).bg:null;
    const invisibleOnBg=parentBg&&oc&&oc.a>=0.99&&Math.abs(oc.r-parentBg.r)<3&&Math.abs(oc.g-parentBg.g)<3&&Math.abs(oc.b-parentBg.b)<3;
    if(!invisibleOnBg)return true;
  }}
  // 2. Box-shadow change with visible non-transparent shadow color
  if(after.boxShadow!==before.boxShadow&&boxShadowHasVisibleColor(after.boxShadow))return true;
  // 3. Border change with visible color
  if(
    after.borderTop!==before.borderTop||
    after.borderBottom!==before.borderBottom||
    after.borderLeft!==before.borderLeft||
    after.borderRight!==before.borderRight
  ){{
    const changedColors=[after.borderTop,after.borderBottom,after.borderLeft,after.borderRight]
      .map(s=>s.split('|')[2]);
    if(changedColors.some(c=>colorIsVisible(c)))return true;
  }}
  // 4. Background-color or text-decoration change
  if(after.backgroundColor!==before.backgroundColor&&colorIsVisible(after.backgroundColor))return true;
  if(after.textDecorationLine!==before.textDecorationLine&&after.textDecorationLine!=='none'&&colorIsVisible(after.textDecorationColor))return true;
  return false;
}}
function isFocusObscured(ae){{
  const rect=ae.getBoundingClientRect();
  if(rect.width<=0||rect.height<=0)return true;
  const cx=Math.max(0,Math.min(window.innerWidth-1,rect.left+rect.width/2));
  const cy=Math.max(0,Math.min(window.innerHeight-1,rect.top+rect.height/2));
  const hit=document.elementFromPoint(cx,cy);
  if(!hit)return true;
  return !(ae===hit||ae.contains(hit)||hit.contains(ae));
}}
function collectVisibleTabbables(){{
  const selector='a[href],button,input:not([type="hidden"]),select,textarea,summary,[tabindex]';
  const out=[];
  for(const el of document.querySelectorAll(selector)){{
    if(el.disabled||el.tabIndex<0)continue;
    if(!isElementRenderedVisible(el))continue;
    out.push(el);
  }}
  return out;
}}
async function auditKeyboardFocus(keyFn,maxTabs){{
  if(document.activeElement&&document.activeElement!==document.body&&typeof document.activeElement.blur==='function'){{
    document.activeElement.blur();
  }}
  const tabbables=collectVisibleTabbables();
  const baselines=new Map();
  for(const el of tabbables)baselines.set(el,focusStyleSig(el));
  const visited=new Set();
  const visibleFailed=[];
  const obscuredFailed=[];
  const budget=Math.min(maxTabs||48,Math.max(tabbables.length+4,16));
  let firstVisited=null;
  let steps=0;
  for(let i=0;i<budget;i++){{
    await keyFn('Tab');
    steps++;
    const ae=document.activeElement;
    if(!ae||ae===document.body||ae===document.documentElement)continue;
    if(visited.has(ae)){{
      if(ae===firstVisited&&visited.size>=tabbables.length)break;
      continue;
    }}
    if(!firstVisited)firstVisited=ae;
    visited.add(ae);
    const before=baselines.get(ae)||focusStyleSig(document.body);
    const after=focusStyleSig(ae);
    const label=(ae.textContent||ae.getAttribute('aria-label')||ae.tagName).trim().slice(0,24);
    if(!hasVisibleFocusIndicator(before,after,ae)){{
      visibleFailed.push({{tag:ae.tagName,label,outline:after.outlineWidth+'px '+after.outlineStyle+' '+after.outlineColor}});
    }}
    if(isFocusObscured(ae)){{
      obscuredFailed.push({{tag:ae.tagName,label}});
    }}
    if(visited.size>=tabbables.length)break;
  }}
  const coverageRatio=tabbables.length>0?visited.size/tabbables.length:0;
  const visibleStatus=tabbables.length===0?'unresolved':(visibleFailed.length>0?'fail':(visited.size<tabbables.length?'partial':'pass'));
  const obscuredStatus=tabbables.length===0?'unresolved':(obscuredFailed.length>0?'fail':(visited.size<tabbables.length?'partial':'pass'));
  return {{
    totalTabbables:tabbables.length,
    uniqueVisited:visited.size,
    steps,
    coverageRatio:Number(coverageRatio.toFixed(3)),
    visibleFailed,
    obscuredFailed,
    visibleStatus,
    obscuredStatus
  }};
}}
// P1-03: Genuine 200% text-resize baseline capture & post-resize verification.
function captureResizeBaseline(){{
  const skipTags=new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','TITLE','HEAD']);
  const seen=new Set();
  const textEls=[];
  const walker=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
  let tn;
  while((tn=walker.nextNode())){{
    if(!tn.textContent||!tn.textContent.trim())continue;
    const el=tn.parentElement;
    if(!el||skipTags.has(el.tagName)||seen.has(el))continue;
    seen.add(el);
    const vis=visibilityCheck(el);
    if(!vis.visible)continue;
    const cs=getComputedStyle(el);
    textEls.push({{
      el,
      tag:el.tagName,
      text:tn.textContent.trim().slice(0,28),
      baseFontPx:parseFloat(cs.fontSize)||16,
      baseRect:vis.rect
    }});
  }}
  const controls=collectVisibleInteractiveTargets().visible.map(item=>({{
    el:item.el,
    tag:item.el.tagName,
    label:(item.el.textContent||item.el.getAttribute('aria-label')||'').trim().slice(0,24),
    baseRect:item.rect
  }}));
  return {{
    rootBaseFontPx:parseFloat(getComputedStyle(document.documentElement).fontSize)||16,
    textEls,
    controls
  }};
}}
function elementClippedText(el){{
  const cs=getComputedStyle(el);
  const ovX=cs.overflowX==='hidden'||cs.overflowX==='clip';
  const ovY=cs.overflowY==='hidden'||cs.overflowY==='clip';
  if(ovX&&el.scrollWidth>el.clientWidth+2)return 'horizontal-clip';
  if(ovY&&el.scrollHeight>el.clientHeight+2)return 'vertical-clip';
  if(cs.textOverflow==='ellipsis'&&el.scrollWidth>el.clientWidth+2)return 'ellipsis-truncation';
  const r=el.getBoundingClientRect();
  let anc=el.parentElement;
  while(anc&&anc!==document.body&&anc!==document.documentElement){{
    const acs=getComputedStyle(anc);
    const ar=anc.getBoundingClientRect();
    if((acs.overflowX==='hidden'||acs.overflowX==='clip')&&(r.right>ar.right+2||r.left<ar.left-2))return 'ancestor-x-clip';
    if((acs.overflowY==='hidden'||acs.overflowY==='clip')&&(r.bottom>ar.bottom+2||r.top<ar.top-2))return 'ancestor-y-clip';
    anc=anc.parentElement;
  }}
  return null;
}}
function evaluateResizedLayout(baseline,opts){{
  const expectCssFontScale=(opts&&opts.expectCssFontScale)!==false;
  const minScaleRatio=(opts&&opts.minScaleRatio)||1.85;
  let scaledCount=0;
  const unscaledFixedPx=[];
  const clipped=[];
  const lostContent=[];
  for(const item of baseline.textEls){{
    const vis=visibilityCheck(item.el);
    if(!vis.visible){{
      lostContent.push({{tag:item.tag,text:item.text,reason:vis.reason}});
      continue;
    }}
    const scaledFontPx=parseFloat(getComputedStyle(item.el).fontSize)||16;
    const ratio=scaledFontPx/item.baseFontPx;
    if(!expectCssFontScale||ratio>=minScaleRatio){{
      scaledCount++;
    }}else{{
      unscaledFixedPx.push({{tag:item.tag,text:item.text,basePx:Number(item.baseFontPx.toFixed(1)),scaledPx:Number(scaledFontPx.toFixed(1)),ratio:Number(ratio.toFixed(2))}});
    }}
    const clipReason=elementClippedText(item.el);
    if(clipReason){{
      clipped.push({{tag:item.tag,text:item.text,reason:clipReason}});
    }}
  }}
  const overflowPx=Math.max(0,Math.round(document.documentElement.scrollWidth-window.innerWidth));
  const unreachableControls=[];
  const obscuredControls=[];
  const liveCtrlRects=[];
  for(const ctrl of baseline.controls){{
    const vis=visibilityCheck(ctrl.el);
    if(!vis.visible){{
      unreachableControls.push({{tag:ctrl.tag,label:ctrl.label,reason:vis.reason}});
      continue;
    }}
    const r=vis.rect;
    if(r.right>window.innerWidth+2||r.left<-2){{
      unreachableControls.push({{tag:ctrl.tag,label:ctrl.label,reason:'off-viewport-x'}});
    }}
    if(r.top>=0&&r.bottom<=window.innerHeight&&isFocusObscured(ctrl.el)){{
      obscuredControls.push({{tag:ctrl.tag,label:ctrl.label}});
    }}
    liveCtrlRects.push({{el:ctrl.el,label:ctrl.label,rect:r}});
  }}
  const overlappingControls=[];
  for(let i=0;i<liveCtrlRects.length;i++){{
    for(let j=i+1;j<liveCtrlRects.length;j++){{
      const a=liveCtrlRects[i],b=liveCtrlRects[j];
      if(a.el.contains(b.el)||b.el.contains(a.el))continue;
      const ox=Math.min(a.rect.right,b.rect.right)-Math.max(a.rect.left,b.rect.left);
      const oy=Math.min(a.rect.bottom,b.rect.bottom)-Math.max(a.rect.top,b.rect.top);
      if(ox>2&&oy>2){{
        overlappingControls.push({{a:a.label,b:b.label,ox:Math.round(ox),oy:Math.round(oy)}});
      }}
    }}
  }}
  const rootScaledPx=parseFloat(getComputedStyle(document.documentElement).fontSize)||16;
  const hasFail=
    unscaledFixedPx.length>0||
    clipped.length>0||
    lostContent.length>0||
    overflowPx>2||
    unreachableControls.length>0||
    obscuredControls.length>0||
    overlappingControls.length>0;
  const status=baseline.textEls.length===0?'unresolved':(hasFail?'fail':'pass');
  return {{
    status,
    rootBaseFontPx:baseline.rootBaseFontPx,
    rootScaledPx,
    totalTextEls:baseline.textEls.length,
    scaledCount,
    unscaledFixedPx,
    clipped,
    lostContent,
    overflowPx,
    totalControls:baseline.controls.length,
    unreachableControls,
    obscuredControls,
    overlappingControls
  }};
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
    let dom =
        browser_driver::collect_with_zoom(&root, false, &url, dark, viewport, device_scale_factor);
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

    // 2. WCAG 1.4.4 Resize Text: genuine baseline-vs-resized audit at BOTH:
    //    (a) root text-only 200% scaling (`html.fontSize = 200%` at 1280x800) — honestly detects
    //        CRM's fixed-pixel `px` declarations whose text stays unscaled (NEVER claims Pass!), and
    //    (b) 200% Chromium browser page zoom (`640x400 @ deviceScaleFactor=2`), where physical text
    //        size doubles 2x, verifying layout overflow/clipping/control reachability.
    let crm_resize_text = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(100);
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:true,minScaleRatio:1.85});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("CRM text-resize audit report");
    let crm_unscaled = crm_resize_text["unscaledFixedPx"]
        .as_array()
        .map_or(0, Vec::len);
    let crm_total_text = crm_resize_text["totalTextEls"].as_u64().unwrap_or(0);
    assert!(
        crm_total_text > 0 && crm_unscaled > 0,
        "CRM uses fixed-px font declarations so text-only 200% resize MUST detect unscaled text rather than falsely passing: {crm_resize_text}"
    );
    assert_eq!(
        crm_resize_text["status"], "fail",
        "CRM fixed-px text must NOT receive a Pass under text-only 200% resize"
    );

    let crm_page_zoom = run_browser_viewport_zoom_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
expect(window.devicePixelRatio===2,'200% browser zoom deviceScaleFactor=2 active');
const baseline=captureResizeBaseline();
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:false});
emitReport({dpr:window.devicePixelRatio,overflowPx:audit.overflowPx,clipped:audit.clipped.length,totalTextEls:audit.totalTextEls});
"#,
        (640, 400),
        2.0,
        false,
    )
    .expect("CRM 200% page-zoom report");
    assert_eq!(crm_page_zoom["dpr"], 2);

    // Record CRM 1.4.4 honestly as Fail (fixed-pixel text fails text-only 200% resize;
    // 200% browser page-zoom metrics included explicitly in details).
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        Tier2CheckStatus::Fail,
        Some(format!(
            "CRM baseline-vs-resized audit across {crm_total_text} rendered text elements (text-only 200% + 200% page zoom 640x400@2x)"
        )),
        Some("1280x800 root 200% text-only scaling AND 640x400@2x browser page zoom".into()),
        format!(
            "text-only 200% unscaledFixedPx={crm_unscaled}/{crm_total_text} (pre-existing fixed-px CSS); 200% page zoom overflow={}px, clipped={}",
            crm_page_zoom["overflowPx"].as_u64().unwrap_or(0),
            crm_page_zoom["clipped"].as_u64().unwrap_or(0)
        ),
    );

    // 3. Desktop WCAG 1.4.3 Comprehensive TreeWalker Contrast, 2.4.7 Genuine Focus Delta
    //    (full Tab sweep beyond 6 stops), 2.4.11 Separate Focus Obstruction, 2.5.8 Full
    //    Target Size (including position: fixed), 4.1.3 Status Messages
    let crm_report = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('CRM timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(30);};
await wait(()=>document.querySelector('.sidebar button, .sidebar a'));
await pause(150);

const contrastAudit=auditVisibleContrast();
expect(contrastAudit.checked>0,'CRM TreeWalker contrast audit inspected visible text nodes');

const targetAudit=auditFullTargetSizes();
expect(targetAudit.checked>0,'CRM full target size audit inspected visible interactive population');
expect(targetAudit.failed.length===0,'CRM WCAG 2.5.8 failures: '+JSON.stringify(targetAudit.failed));

const focusAudit=await auditKeyboardFocus(key,48);
expect(focusAudit.uniqueVisited>=2,'Tab reached interactive CRM controls');

const liveRegion=document.querySelector('[role="status"], [aria-live]');
expect(!!liveRegion,'CRM has aria-live / role=status region');

emitReport({
  contrastChecked: contrastAudit.checked,
  contrastFailed: contrastAudit.failed,
  contrastUnresolved: contrastAudit.unresolved.length,
  contrastExcluded: contrastAudit.excluded.length,
  targetsChecked: targetAudit.checked,
  targetsFixed: targetAudit.fixedCount,
  focusAudit,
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
            "TreeWalker full text population ({contrast_checked} checked, {} excluded)",
            crm_report["contrastExcluded"].as_u64().unwrap_or(0)
        )),
        Some("1280x800 light".into()),
        format!(
            "checked={contrast_checked}, failed={contrast_failed}, unresolved={contrast_unresolved}"
        ),
    );
    let fa = &crm_report["focusAudit"];
    let map_status = |s: &str| match s {
        "pass" => Tier2CheckStatus::Pass,
        "fail" => Tier2CheckStatus::Fail,
        "partial" => Tier2CheckStatus::Partial,
        _ => Tier2CheckStatus::Unresolved,
    };
    let visited = fa["uniqueVisited"].as_u64().unwrap_or(0);
    let total_tab = fa["totalTabbables"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        map_status(fa["visibleStatus"].as_str().unwrap_or("unresolved")),
        Some(format!(
            "{visited}/{total_tab} visible tabbable controls compared against unfocused baseline"
        )),
        Some("real CDP Tab sweep".into()),
        format!(
            "visibleFailed={}",
            fa["visibleFailed"].as_array().map_or(0, Vec::len)
        ),
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        map_status(fa["obscuredStatus"].as_str().unwrap_or("unresolved")),
        Some(format!(
            "{visited}/{total_tab} visible tabbable controls checked via elementFromPoint"
        )),
        Some("1280x800".into()),
        format!(
            "obscuredFailed={}",
            fa["obscuredFailed"].as_array().map_or(0, Vec::len)
        ),
    );
    let targets_checked = crm_report["targetsChecked"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_5_8_TARGET_SIZE_24PX",
        Tier2CheckStatus::Pass,
        Some(format!(
            "full visible interactive control population ({targets_checked} controls, {} fixed)",
            crm_report["targetsFixed"].as_u64().unwrap_or(0)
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
    // CRM has real pre-existing low-contrast muted text (`--text-3: #999999` on `#f7f7f7` = 2.66:1)
    // AND pre-existing fixed-pixel font declarations; the honest Tier 2 audit MUST surface them!
    assert!(
        contrast_failed > 0,
        "honest full-population CRM contrast audit must detect CRM's low-contrast muted text elements"
    );
    assert_eq!(
        ledger.tier2_browser.status, "fail",
        "Tier 2 aggregate must roll up to fail when real contrast or text-resize failures exist"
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

    // 2. Genuine 200% Text Resize (1.4.4): baseline-vs-resized audit across all rendered text
    //    (honestly reports fixed-px unscaled text rather than falsely awarding Pass!) +
    //    200% browser page zoom (`640x400 @ dpr=2`).
    let ed_resize_text = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(100);
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:true,minScaleRatio:1.85});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("Editor text-resize audit report");
    let ed_unscaled = ed_resize_text["unscaledFixedPx"]
        .as_array()
        .map_or(0, Vec::len);
    let ed_total_text = ed_resize_text["totalTextEls"].as_u64().unwrap_or(0);
    assert!(ed_total_text > 0, "Editor must render visible text");
    let ed_page_zoom = run_browser_viewport_zoom_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
expect(window.devicePixelRatio===2,'200% browser zoom deviceScaleFactor=2 active');
const baseline=captureResizeBaseline();
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:false});
emitReport({dpr:window.devicePixelRatio,overflowPx:audit.overflowPx,clipped:audit.clipped.length});
"#,
        (640, 400),
        2.0,
        false,
    )
    .expect("Editor 200% page-zoom report");
    let ed_resize_status = match ed_resize_text["status"].as_str().unwrap_or("unresolved") {
        "pass" => Tier2CheckStatus::Pass,
        "fail" => Tier2CheckStatus::Fail,
        "partial" => Tier2CheckStatus::Partial,
        _ => Tier2CheckStatus::Unresolved,
    };
    assert!(
        ed_unscaled > 0 && ed_resize_status == Tier2CheckStatus::Fail,
        "Document Editor fixed-px font declarations must be reported honestly as Fail under text-only 200% resize: {ed_resize_text}"
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        ed_resize_status,
        Some(format!(
            "Document Editor baseline-vs-resized audit across {ed_total_text} rendered text elements (text-only 200% + 200% page zoom 640x400@2x)"
        )),
        Some("1280x800 root 200% text-only scaling AND 640x400@2x browser page zoom".into()),
        format!(
            "text-only 200% unscaledFixedPx={ed_unscaled}/{ed_total_text}; 200% page zoom overflow={}px, clipped={}",
            ed_page_zoom["overflowPx"].as_u64().unwrap_or(0),
            ed_page_zoom["clipped"].as_u64().unwrap_or(0)
        ),
    );

    // 3. Honest TreeWalker Contrast, Full Target Size, Full Tab Focus Delta vs Obstruction, Action-Triggered Status Mutation
    let editor_report = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('Editor timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(30);};
await wait(()=>document.querySelector('.toolbar .tool'));
await pause(150);

const contrastAudit=auditVisibleContrast();
expect(contrastAudit.checked>0,'Editor TreeWalker contrast audit checked visible text');

const targetAudit=auditFullTargetSizes();
expect(targetAudit.checked>=4,'Editor full interactive population checked');
expect(targetAudit.failed.length===0,'Editor WCAG 2.5.8 target failures: '+JSON.stringify(targetAudit.failed));

const focusAudit=await auditKeyboardFocus(key,48);
expect(focusAudit.uniqueVisited>=2,'Tab focuses editor controls');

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
  contrastFailed: contrastAudit.failed,
  contrastUnresolved: contrastAudit.unresolved.length,
  targetsChecked: targetAudit.checked,
  focusAudit,
  beforeStatus,
  afterStatus
});
"#,
        (1280, 800),
        false,
    )
    .expect("Document Editor browser test must emit JSON report");

    let contrast_failed = editor_report["contrastFailed"]
        .as_array()
        .map_or(0, Vec::len);
    let contrast_unresolved = editor_report["contrastUnresolved"].as_u64().unwrap_or(1);
    let contrast_checked = editor_report["contrastChecked"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        if contrast_failed > 0 {
            Tier2CheckStatus::Fail
        } else if contrast_unresolved == 0 {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Unresolved
        },
        Some(format!(
            "TreeWalker full text population ({contrast_checked} rendered text nodes)"
        )),
        Some("1280x800 light".into()),
        format!(
            "checked={contrast_checked}, failed={contrast_failed}, unresolved={contrast_unresolved}"
        ),
    );
    let fa = &editor_report["focusAudit"];
    let map_status = |s: &str| match s {
        "pass" => Tier2CheckStatus::Pass,
        "fail" => Tier2CheckStatus::Fail,
        "partial" => Tier2CheckStatus::Partial,
        _ => Tier2CheckStatus::Unresolved,
    };
    let visited = fa["uniqueVisited"].as_u64().unwrap_or(0);
    let total_tab = fa["totalTabbables"].as_u64().unwrap_or(0);
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        map_status(fa["visibleStatus"].as_str().unwrap_or("unresolved")),
        Some(format!("{visited}/{total_tab} Tab-reached controls")),
        Some("real CDP Tab sweep".into()),
        format!(
            "visibleFailed={}",
            fa["visibleFailed"].as_array().map_or(0, Vec::len)
        ),
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        map_status(fa["obscuredStatus"].as_str().unwrap_or("unresolved")),
        Some(format!("{visited}/{total_tab} Tab-reached controls")),
        Some("1280x800".into()),
        format!(
            "obscuredFailed={}",
            fa["obscuredFailed"].as_array().map_or(0, Vec::len)
        ),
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

fn single_actor_policy() -> Policy {
    Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": { "main": { "reads": [], "uses": [] } }
    }))
    .unwrap()
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn p1_03_text_resize_200_fixtures_catch_unscaled_fixed_px_clipping_and_inaccessible_controls() {
    let policy = single_actor_policy();
    let resize_probe = r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('main');i++)await pause(20);
await pause(50);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(80);
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:true,minScaleRatio:1.85});
emitReport(audit);
"#;

    // Fixture 1: Fixed-pixel text that remains unchanged under 200% text resize -> MUST FAIL!
    let fixed_px_src = r#"
app "FixedPxFixture" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; }
    .fixed-body { font-size: 14px; }
    .fixed-btn { font-size: 14px; padding: 8px 12px; }
  }
  actor main {
    state n: number = 0;
    action inc() { set n = n + 1; }
    view {
      <section>
        <p class="fixed-body">Fixed pixel body copy</p>
        <button type="button" class="fixed-btn" on:click={inc()}>Fixed Action</button>
      </section>
    }
  }
}
"#;
    let fixed_rep = run_browser_viewport_report(
        &compile(fixed_px_src, &policy).unwrap(),
        resize_probe,
        (1280, 800),
        false,
    )
    .expect("fixed-px report");
    assert_eq!(
        fixed_rep["status"], "fail",
        "fixed-px fixture whose text stayed unchanged MUST NOT pass 200% resize: {fixed_rep}"
    );
    assert!(
        fixed_rep["unscaledFixedPx"].as_array().map_or(0, Vec::len) >= 2,
        "must report unscaled fixed-px text elements: {fixed_rep}"
    );

    // Fixture 2 & 6: Correctly resizing relative-unit (`rem`) interactive fixture -> MUST PASS + stay functional!
    let relative_src = r#"
app "RelativeUnitFixture" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 1rem; }
    .rel-h1 { font-size: 1.5rem; margin: 0 0 0.75rem 0; }
    .rel-copy { font-size: 1rem; line-height: 1.5; max-width: 45ch; }
    .rel-btn { font-size: 1rem; padding: 0.5rem 1rem; min-height: 2.5rem; background: #0f5f54; color: #ffffff; border: 0; border-radius: 6px; }
  }
  actor main {
    state clicks: number = 0;
    action inc() { set clicks = clicks + 1; }
    view {
      <section>
        <h1 class="rel-h1">Relative Heading</h1>
        <p class="rel-copy">Readable relative text scaling smoothly to 200 percent.</p>
        <button type="button" class="rel-btn" on:click={inc()}>Count: {clicks}</button>
      </section>
    }
  }
}
"#;
    let rel_rep = run_browser_viewport_report(
        &compile(relative_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.rel-btn');i++)await pause(20);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(80);
const audit=evaluateResizedLayout(baseline,{expectCssFontScale:true,minScaleRatio:1.85});
const btn=document.querySelector('.rel-btn');
btn.click();
await pause(50);
emitReport({audit, btnTextAfter: btn.textContent.trim()});
"#,
        (1280, 800),
        false,
    )
    .expect("relative-unit report");
    assert_eq!(
        rel_rep["audit"]["status"], "pass",
        "relative-unit fixture must pass 200% resize: {rel_rep}"
    );
    assert_eq!(
        rel_rep["audit"]["unscaledFixedPx"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        rel_rep["btnTextAfter"], "Count: 1",
        "control must remain functional at 200%"
    );

    // Fixture 3: Mixed fixed (`12px`) and relative (`1rem`) font sizes -> MUST FAIL with partial scale breakdown!
    let mixed_src = r#"
app "MixedFontFixture" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; }
    .rel { font-size: 1rem; }
    .fix { font-size: 12px; }
  }
  actor main {
    view {
      <section>
        <p class="rel">Scales properly</p>
        <p class="fix">Stays stuck at 12px</p>
      </section>
    }
  }
}
"#;
    let mixed_rep = run_browser_viewport_report(
        &compile(mixed_src, &policy).unwrap(),
        resize_probe,
        (1280, 800),
        false,
    )
    .expect("mixed report");
    assert_eq!(
        mixed_rep["status"], "fail",
        "mixed fixed+relative must fail: {mixed_rep}"
    );
    assert!(mixed_rep["scaledCount"].as_u64().unwrap_or(0) >= 1);
    assert!(mixed_rep["unscaledFixedPx"].as_array().map_or(0, Vec::len) >= 1);

    // Fixture 4: Deliberately clipped text at 200% (`max-height: 22px; overflow: hidden`) -> MUST FAIL with clipped!
    let clipped_src = r#"
app "ClippedResizeFixture" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; }
    .tight { font-size: 1rem; line-height: 1.4; max-height: 22px; overflow: hidden; }
  }
  actor main {
    view {
      <section>
        <p class="tight">Essential summary text that gets clipped vertically at 200 percent resize</p>
      </section>
    }
  }
}
"#;
    let clipped_rep = run_browser_viewport_report(
        &compile(clipped_src, &policy).unwrap(),
        resize_probe,
        (1280, 800),
        false,
    )
    .expect("clipped report");
    assert_eq!(
        clipped_rep["status"], "fail",
        "clipped fixture must fail: {clipped_rep}"
    );
    assert!(
        clipped_rep["clipped"].as_array().map_or(0, Vec::len) >= 1,
        "must detect clipped text at 200% resize: {clipped_rep}"
    );

    // Fixture 5: Deliberately inaccessible resized control (two absolute/crowded buttons overlap at 200%) -> MUST FAIL!
    let overlap_src = r#"
app "OverlappingControlsFixture" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; }
    .bar { position: relative; height: 48px; }
    .b1 { position: absolute; left: 0; top: 0; font-size: 1rem; padding: 0.4rem 0.8rem; }
    .b2 { position: absolute; left: 90px; top: 0; font-size: 1rem; padding: 0.4rem 0.8rem; }
  }
  actor main {
    action noop() {}
    view {
      <div class="bar">
        <button type="button" class="b1" on:click={noop()}>Primary Action</button>
        <button type="button" class="b2" on:click={noop()}>Secondary Action</button>
      </div>
    }
  }
}
"#;
    let overlap_rep = run_browser_viewport_report(
        &compile(overlap_src, &policy).unwrap(),
        resize_probe,
        (1280, 800),
        false,
    )
    .expect("overlap report");
    assert_eq!(
        overlap_rep["status"], "fail",
        "overlapping controls at 200% must fail: {overlap_rep}"
    );
    assert!(
        overlap_rep["overlappingControls"]
            .as_array()
            .map_or(0, Vec::len)
            >= 1,
        "must detect overlapping interactive controls at 200%: {overlap_rep}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn p2_06_browser_contrast_focus_delta_and_fixed_target_size_regressions() {
    let policy = single_actor_policy();

    // 1. Contrast suite: direct <div>, <strong>, <em>, ancestor opacity, AND gradient unresolved!
    let contrast_src = r#"
app "ContrastRegressions" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; }
    .low-div { color: #bbbbbb; }
    .low-strong { color: #cccccc; }
    .low-em { color: #bbbbbb; }
    .faded-wrap { opacity: 0.2; }
    .faded-text { color: #111111; }
    .grad-box { background: linear-gradient(90deg, #111111, #eeeeee); color: #111111; padding: 8px; }
  }
  actor main {
    view {
      <section>
        <div class="low-div">Direct div low contrast</div>
        <p><strong class="low-strong">Low strong</strong> <em class="low-em">Low em</em></p>
        <div class="faded-wrap"><p class="faded-text">Faded ancestor opacity text</p></div>
        <div class="grad-box">Gradient background text</div>
      </section>
    }
  }
}
"#;
    let c_rep = run_browser_viewport_report(
        &compile(contrast_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.grad-box');i++)await pause(20);
emitReport(auditVisibleContrast());
"#,
        (1024, 768),
        false,
    )
    .expect("contrast regression report");
    let failed_tags: Vec<&str> = c_rep["failed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["tag"].as_str())
        .collect();
    assert!(
        failed_tags.contains(&"DIV"),
        "TreeWalker must catch low-contrast direct <div> text: {c_rep}"
    );
    assert!(
        failed_tags.contains(&"STRONG") && failed_tags.contains(&"EM"),
        "TreeWalker must catch low-contrast <strong> and <em> text: {c_rep}"
    );
    assert!(
        c_rep["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["text"].as_str().unwrap_or("").contains("Faded")),
        "ancestor opacity reducing contrast below 4.5:1 must fail: {c_rep}"
    );
    assert!(
        c_rep["unresolved"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["reason"] == "background-image"),
        "gradient background must be reported honestly as unresolved: {c_rep}"
    );

    // 2. Focus visibility delta, transparent outline, permanent unchanged outline, obscured focus,
    //    AND controls beyond the first 6 Tab stops (10 buttons, button #9 lacks focus indicator)!
    let focus_src = r#"
app "FocusRegressions" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 24px; }
    .good-btn { padding: 8px 12px; margin: 4px; background: #ffffff; color: #111111; border: 1px solid #333333; }
    .good-btn:focus-visible { outline: 3px solid #0f5f54; outline-offset: 2px; }
    .trans-btn { padding: 8px 12px; margin: 4px; background: #ffffff; color: #111111; border: 1px solid #333333; }
    .trans-btn:focus-visible { outline: 3px solid transparent; }
    .perm-btn { padding: 8px 12px; margin: 4px; background: #ffffff; color: #111111; border: 1px solid #333333; outline: 2px solid #222222; outline-offset: 0px; }
    .perm-btn:focus-visible { outline: 2px solid #222222; outline-offset: 0px; }
    .obscured-wrap { position: relative; display: inline-block; margin: 4px; }
    .obscured-btn { padding: 8px 12px; background: #ffffff; color: #111111; border: 1px solid #333333; }
    .obscured-btn:focus-visible { outline: 3px solid #0f5f54; }
    .cover { position: absolute; inset: 0; background: #0f5f54; color: #ffffff; }
    .late-bad-btn { padding: 8px 12px; margin: 4px; background: #ffffff; color: #111111; border: 1px solid #333333; }
    .late-bad-btn:focus-visible { outline: none; }
  }
  actor main {
    action noop() {}
    view {
      <section>
        <button type="button" class="good-btn" on:click={noop()}>Good 1</button>
        <button type="button" class="trans-btn" on:click={noop()}>Transparent Focus</button>
        <button type="button" class="perm-btn" on:click={noop()}>Permanent Outline</button>
        <div class="obscured-wrap">
          <button type="button" class="obscured-btn" on:click={noop()}>Covered</button>
          <div class="cover">Overlay</div>
        </div>
        <button type="button" class="good-btn" on:click={noop()}>Good 5</button>
        <button type="button" class="good-btn" on:click={noop()}>Good 6</button>
        <button type="button" class="good-btn" on:click={noop()}>Good 7</button>
        <button type="button" class="good-btn" on:click={noop()}>Good 8</button>
        <button type="button" class="late-bad-btn" on:click={noop()}>Stop 9 No Focus</button>
        <button type="button" class="good-btn" on:click={noop()}>Good 10</button>
      </section>
    }
  }
}
"#;
    let f_rep = run_browser_viewport_report(
        &compile(focus_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(20);}throw Error('focus timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(30);};
await wait(()=>document.querySelector('.late-bad-btn'));
emitReport(await auditKeyboardFocus(key,32));
"#,
        (1024, 768),
        false,
    )
    .expect("focus regression report");
    assert_eq!(
        f_rep["totalTabbables"], 10,
        "all 10 controls discovered: {f_rep}"
    );
    assert_eq!(
        f_rep["uniqueVisited"], 10,
        "full Tab sweep must reach beyond 6 stops to all 10: {f_rep}"
    );
    let vis_labels: Vec<&str> = f_rep["visibleFailed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["label"].as_str())
        .collect();
    assert!(
        vis_labels.contains(&"Transparent Focus"),
        "transparent focus outline must fail 2.4.7: {f_rep}"
    );
    assert!(
        vis_labels.contains(&"Permanent Outline"),
        "unchanged permanent outline must fail 2.4.7: {f_rep}"
    );
    assert!(
        vis_labels.contains(&"Stop 9 No Focus"),
        "Tab stop #9 (beyond first 6 stops) missing focus indicator must fail 2.4.7: {f_rep}"
    );
    assert!(
        !vis_labels.iter().any(|l| l.starts_with("Good")),
        "valid changed focus indicators must pass 2.4.7: {f_rep}"
    );
    let obs_labels: Vec<&str> = f_rep["obscuredFailed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["label"].as_str())
        .collect();
    assert!(
        obs_labels.contains(&"Covered"),
        "obscured button must fail 2.4.11 separately from 2.4.7: {f_rep}"
    );

    // 3. Target sizes: fixed-position undersized crowded controls, static undersized crowded controls,
    //    AND adequately spaced small controls + >=24px controls!
    let target_src = r#"
app "TargetSizeRegressions" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 24px; }
    .fixed-bar { position: fixed; right: 12px; bottom: 12px; display: flex; gap: 2px; }
    .fixed-tiny { position: fixed; left: 12px; bottom: 12px; width: 16px; height: 16px; padding: 0; font-size: 10px; }
    .fixed-tiny-2 { position: fixed; left: 30px; bottom: 12px; width: 16px; height: 16px; padding: 0; font-size: 10px; }
    .crowded-wrap { display: flex; gap: 2px; margin-bottom: 32px; }
    .tiny { width: 16px; height: 16px; padding: 0; font-size: 10px; }
    .spaced-wrap { display: flex; gap: 28px; margin-top: 32px; }
    .ok-btn { min-width: 32px; min-height: 32px; padding: 6px 10px; }
  }
  actor main {
    action noop() {}
    view {
      <section>
        <button type="button" class="fixed-tiny" aria-label="Fixed Tiny A" on:click={noop()}>A</button>
        <button type="button" class="fixed-tiny-2" aria-label="Fixed Tiny B" on:click={noop()}>B</button>
        <div class="crowded-wrap">
          <button type="button" class="tiny" aria-label="Crowded 1" on:click={noop()}>1</button>
          <button type="button" class="tiny" aria-label="Crowded 2" on:click={noop()}>2</button>
        </div>
        <div class="spaced-wrap">
          <button type="button" class="tiny" aria-label="Spaced A" on:click={noop()}>S1</button>
          <button type="button" class="tiny" aria-label="Spaced B" on:click={noop()}>S2</button>
          <button type="button" class="ok-btn" on:click={noop()}>Normal Target</button>
        </div>
      </section>
    }
  }
}
"#;
    let t_rep = run_browser_viewport_report(
        &compile(target_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.fixed-tiny');i++)await pause(20);
emitReport(auditFullTargetSizes());
"#,
        (1024, 768),
        false,
    )
    .expect("target size regression report");
    assert!(
        t_rep["fixedCount"].as_u64().unwrap_or(0) >= 2,
        "position: fixed interactive controls MUST be included in target population: {t_rep}"
    );
    let failed_targets: Vec<&str> = t_rep["failed"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["text"].as_str())
        .collect();
    assert!(
        failed_targets.contains(&"A") && failed_targets.contains(&"B"),
        "crowded position: fixed 16x16 controls must fail 2.5.8: {t_rep}"
    );
    assert!(
        failed_targets.contains(&"1") && failed_targets.contains(&"2"),
        "crowded static 16x16 controls must fail 2.5.8: {t_rep}"
    );
    assert!(
        !failed_targets.contains(&"S1")
            && !failed_targets.contains(&"S2")
            && !failed_targets.contains(&"Normal Target"),
        "adequately spaced 16x16 targets and >=24px targets must pass 2.5.8: {t_rep}"
    );
}

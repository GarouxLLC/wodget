//! Tier 2 Automated Headless Chromium WCAG 2.2 AA, Multi-Actor Style Isolation,
//! Reflow/Zoom, and Accessible Primitives real-browser test suite.
//!
//! Run explicitly with:
//!   cargo test --locked --test css_wcag_browser -- --ignored

#[path = "support/browser_driver.rs"]
mod browser_driver;

use std::{
    collections::BTreeSet,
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
function sourceOver(src,dst){{
  const sa=Math.max(0,Math.min(1,src.a));
  const da=Math.max(0,Math.min(1,dst.a));
  const outA=sa+da*(1-sa);
  if(outA<=1e-9)return {{r:0,g:0,b:0,a:0}};
  return {{
    r:(src.r*sa+dst.r*da*(1-sa))/outA,
    g:(src.g*sa+dst.g*da*(1-sa))/outA,
    b:(src.b*sa+dst.b*da*(1-sa))/outA,
    a:outA
  }};
}}
function describeElement(el){{
  if(!el||el.nodeType!==1)return 'unknown';
  let desc=el.tagName.toLowerCase();
  if(el.id)desc+='#'+el.id;
  const cls=[...el.classList].filter(c=>c&&!c.startsWith('data-')).slice(0,3);
  if(cls.length>0)desc+='.'+cls.join('.');
  return desc;
}}
function setMetrics(width,height,deviceScaleFactor){{
  return new Promise((resolve,reject)=>{{
    document.documentElement.dataset.testMetrics=JSON.stringify({{width,height,deviceScaleFactor}});
    let tries=0;
    const tick=()=>{{
      if(!document.documentElement.dataset.testMetrics){{
        requestAnimationFrame(()=>requestAnimationFrame(resolve));
        return;
      }}
      if(++tries>200)return reject(Error('timeout waiting for viewport metrics override'));
      setTimeout(tick,25);
    }};
    tick();
  }});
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
// P2-04: Exact nested stacking-group effective foreground & background color resolution.
// Models background pixels (includeText=false) and foreground text glyph pixels
// (includeText=true) through the EXACT same ancestor opacity group boundaries,
// applying each node's opacity ONCE to its entire offscreen compositing group.
// Unsupported blending, filters, backdrop-filter, and background images return
// honest unresolved reasons rather than guessing.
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
  chain.reverse(); // outer (html) -> inner (el)
  for(const node of chain){{
    const cs=getComputedStyle(node);
    if(cs.filter&&cs.filter!=='none')return {{fg:null,bg:null,unresolvedReason:'css-filter'}};
    if(cs.mixBlendMode&&cs.mixBlendMode!=='normal')return {{fg:null,bg:null,unresolvedReason:'mix-blend-mode'}};
    if(cs.backdropFilter&&cs.backdropFilter!=='none')return {{fg:null,bg:null,unresolvedReason:'backdrop-filter'}};
    if(cs.backgroundBlendMode&&cs.backgroundBlendMode!=='normal')return {{fg:null,bg:null,unresolvedReason:'background-blend-mode'}};
  }}
  const elCs=getComputedStyle(el);
  const rawFg=parseRgb(elCs.color);
  if(!rawFg)return {{fg:null,bg:null,unresolvedReason:'unparsed-fg'}};

  function evalSubtree(idx,includeText){{
    const node=chain[idx];
    const cs=getComputedStyle(node);
    const op=parseFloat(cs.opacity);
    const opacity=Number.isFinite(op)?Math.max(0,Math.min(1,op)):1;
    let group={{r:0,g:0,b:0,a:0}};
    let unresolvedImage=false;
    const bgC=parseRgb(cs.backgroundColor);
    if(bgC&&bgC.a>0){{
      group=sourceOver(bgC,group);
    }}
    if(cs.backgroundImage&&cs.backgroundImage!=='none'){{
      unresolvedImage=true;
    }}
    if(idx+1<chain.length){{
      const inner=evalSubtree(idx+1,includeText);
      if(inner.unresolvedImage){{
        unresolvedImage=true;
      }}else if(inner.layer.a>=0.999){{
        // Opaque inner layer completely occludes this ancestor's background & background-image.
        unresolvedImage=false;
        group=inner.layer;
      }}else if(inner.layer.a>0){{
        group=sourceOver(inner.layer,group);
      }}
    }}else if(includeText){{
      if(rawFg.a>0){{
        group=sourceOver(rawFg,group);
      }}
    }}
    return {{
      layer:{{r:group.r,g:group.g,b:group.b,a:group.a*opacity}},
      unresolvedImage
    }};
  }}

  const bgRes=evalSubtree(0,false);
  const fgRes=evalSubtree(0,true);
  if(bgRes.unresolvedImage||fgRes.unresolvedImage){{
    return {{fg:null,bg:null,unresolvedReason:'background-image'}};
  }}
  if(bgRes.layer.a<0.999){{
    return {{
      fg:null,
      bg:null,
      unresolvedReason:bgRes.layer.a>0.001?'semi-transparent-over-transparent-root':'transparent-root'
    }};
  }}
  if(fgRes.layer.a<0.999){{
    return {{fg:null,bg:null,unresolvedReason:'semi-transparent-over-transparent-root'}};
  }}
  return {{
    fg:{{r:fgRes.layer.r,g:fgRes.layer.g,b:fgRes.layer.b,a:1}},
    bg:{{r:bgRes.layer.r,g:bgRes.layer.g,b:bgRes.layer.b,a:1}},
    unresolvedReason:null
  }};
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
    if(el.closest('button:disabled,input:disabled,select:disabled,textarea:disabled,[aria-disabled="true"]')){{
      excluded.push({{tag:el.tagName,reason:'disabled-control-incidental'}});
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
    const selector=describeElement(item.el);
    if(!resolved.fg||!resolved.bg){{
      unresolved.push({{tag:item.el.tagName,selector,text:item.sampleText,reason:resolved.unresolvedReason||'unresolved'}});
      continue;
    }}
    checked++;
    const minRatio=isLargeText(cs)?3.0:4.5;
    const ratio=contrastRatio(resolved.fg,resolved.bg);
    if(ratio+1e-6<minRatio){{
      failed.push({{tag:item.el.tagName,selector,text:item.sampleText,ratio:Number(ratio.toFixed(2)),minRatio}});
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
    if(el.closest('button:disabled,input:disabled,select:disabled,textarea:disabled,[aria-disabled="true"]')){{
      excluded.push({{tag:el.tagName,reason:'disabled-control-incidental'}});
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
      failed.push({{tag:item.el.tagName,selector:describeElement(item.el),position:item.position,text:(item.el.textContent||item.el.getAttribute('aria-label')||'').trim().slice(0,24),w:Number(r.width.toFixed(1)),h:Number(r.height.toFixed(1))}});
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
    const selector=describeElement(ae);
    if(!hasVisibleFocusIndicator(before,after,ae)){{
      visibleFailed.push({{tag:ae.tagName,selector,label,outline:after.outlineWidth+'px '+after.outlineStyle+' '+after.outlineColor}});
    }}
    if(isFocusObscured(ae)){{
      obscuredFailed.push({{tag:ae.tagName,selector,label}});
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
// P2-05: Independent 100% baseline capture & mode-aware post-change verification.
// Strictly separates root text scaling, viewport/DPR emulation, and 320px reflow;
// never auto-counts elements as scaled when CSS font scaling is inactive.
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
    const range=document.createRange();
    range.selectNodeContents(tn);
    const tr=range.getBoundingClientRect();
    textEls.push({{
      el,
      tag:el.tagName,
      selector:describeElement(el),
      text:tn.textContent.trim().slice(0,28),
      baseFontPx:parseFloat(cs.fontSize)||16,
      baseRect:vis.rect,
      baseTextHeight:tr.height
    }});
  }}
  const controls=collectVisibleInteractiveTargets().visible.map(item=>{{
    const cs=getComputedStyle(item.el);
    return {{
      el:item.el,
      tag:item.el.tagName,
      selector:describeElement(item.el),
      label:(item.el.textContent||item.el.getAttribute('aria-label')||'').trim().slice(0,24),
      baseRect:item.rect,
      baseFontPx:parseFloat(cs.fontSize)||16
    }};
  }});
  return {{
    viewport:{{width:window.innerWidth,height:window.innerHeight,dpr:window.devicePixelRatio}},
    rootBaseFontPx:parseFloat(getComputedStyle(document.documentElement).fontSize)||16,
    textEls,
    controls
  }};
}}
function inScrollableDataTable(el){{
  const tbl=el.closest('table');
  if(!tbl)return false;
  let anc=tbl.parentElement;
  while(anc&&anc!==document.body&&anc!==document.documentElement){{
    const cs=getComputedStyle(anc);
    if((cs.overflowX==='auto'||cs.overflowX==='scroll')&&anc.scrollWidth>anc.clientWidth+2){{
      const ar=anc.getBoundingClientRect();
      if(ar.left>=-2&&ar.right<=window.innerWidth+2)return true;
    }}
    anc=anc.parentElement;
  }}
  return false;
}}
function elementClippedText(el){{
  const cs=getComputedStyle(el);
  const ovX=cs.overflowX==='hidden'||cs.overflowX==='clip';
  const ovY=cs.overflowY==='hidden'||cs.overflowY==='clip';
  if(ovX&&el.scrollWidth>el.clientWidth+2)return 'horizontal-clip';
  if(ovY&&el.scrollHeight>el.clientHeight+2)return 'vertical-clip';
  if(cs.textOverflow==='ellipsis'&&el.scrollWidth>el.clientWidth+2)return 'ellipsis-truncation';
  const r=el.getBoundingClientRect();
  let scrollX=false, scrollY=false;
  let anc=el.parentElement;
  while(anc&&anc!==document.body&&anc!==document.documentElement){{
    const acs=getComputedStyle(anc);
    const ar=anc.getBoundingClientRect();
    if(!scrollX){{
      if(acs.overflowX==='auto'||acs.overflowX==='scroll')scrollX=true;
      else if((acs.overflowX==='hidden'||acs.overflowX==='clip')&&(r.right>ar.right+2||r.left<ar.left-2))return 'ancestor-x-clip';
    }}
    if(!scrollY){{
      if(acs.overflowY==='auto'||acs.overflowY==='scroll')scrollY=true;
      else if((acs.overflowY==='hidden'||acs.overflowY==='clip')&&(r.bottom>ar.bottom+2||r.top<ar.top-2))return 'ancestor-y-clip';
    }}
    anc=anc.parentElement;
  }}
  return null;
}}
function evaluateResizedLayout(baseline,opts){{
  const mode=(opts&&opts.mode)||'root-text-scale';
  const minScaleRatio=(opts&&opts.minScaleRatio)||1.85;
  let scaledCount=0;
  const unscaledFixedPx=[];
  const clipped=[];
  const lostContent=[];
  for(const item of baseline.textEls){{
    const vis=visibilityCheck(item.el);
    if(!vis.visible){{
      lostContent.push({{tag:item.tag,selector:item.selector,text:item.text,reason:vis.reason}});
      continue;
    }}
    const scaledFontPx=parseFloat(getComputedStyle(item.el).fontSize)||16;
    const ratio=scaledFontPx/item.baseFontPx;
    if(ratio>=minScaleRatio){{
      scaledCount++;
    }}else if(mode==='root-text-scale'){{
      unscaledFixedPx.push({{tag:item.tag,selector:item.selector,text:item.text,basePx:Number(item.baseFontPx.toFixed(1)),scaledPx:Number(scaledFontPx.toFixed(1)),ratio:Number(ratio.toFixed(2))}});
    }}
    const clipReason=elementClippedText(item.el);
    if(clipReason){{
      clipped.push({{tag:item.tag,selector:item.selector,text:item.text,reason:clipReason}});
    }}
  }}
  const overflowPx=Math.max(0,Math.round(document.documentElement.scrollWidth-window.innerWidth));
  const unreachableControls=[];
  const obscuredControls=[];
  const unscaledControls=[];
  const liveCtrlRects=[];
  for(const ctrl of baseline.controls){{
    const vis=visibilityCheck(ctrl.el);
    if(!vis.visible){{
      unreachableControls.push({{tag:ctrl.tag,selector:ctrl.selector,label:ctrl.label,reason:vis.reason}});
      continue;
    }}
    const r=vis.rect;
    if((r.right>window.innerWidth+2||r.left<-2)&&!inScrollableDataTable(ctrl.el)){{
      unreachableControls.push({{tag:ctrl.tag,selector:ctrl.selector,label:ctrl.label,reason:'off-viewport-x'}});
    }}
    if(r.top>=0&&r.bottom<=window.innerHeight&&isFocusObscured(ctrl.el)){{
      obscuredControls.push({{tag:ctrl.tag,selector:ctrl.selector,label:ctrl.label}});
    }}
    if(mode==='root-text-scale'){{
      const cFont=parseFloat(getComputedStyle(ctrl.el).fontSize)||16;
      const cRatio=cFont/ctrl.baseFontPx;
      if(cRatio<minScaleRatio){{
        unscaledControls.push({{tag:ctrl.tag,selector:ctrl.selector,label:ctrl.label,basePx:Number(ctrl.baseFontPx.toFixed(1)),scaledPx:Number(cFont.toFixed(1)),ratio:Number(cRatio.toFixed(2))}});
      }}
    }}
    liveCtrlRects.push({{el:ctrl.el,selector:ctrl.selector,label:ctrl.label,rect:r}});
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
  const currentViewport={{width:window.innerWidth,height:window.innerHeight,dpr:window.devicePixelRatio}};
  const layoutFail=
    clipped.length>0||
    lostContent.length>0||
    overflowPx>2||
    unreachableControls.length>0||
    obscuredControls.length>0||
    overlappingControls.length>0;
  let configUnchanged=false;
  let status='unresolved';
  if(baseline.textEls.length>0){{
    if(mode==='root-text-scale'){{
      configUnchanged=(rootScaledPx/baseline.rootBaseFontPx)<1.1;
      const hasFail=configUnchanged||scaledCount===0||unscaledFixedPx.length>0||unscaledControls.length>0||layoutFail;
      status=hasFail?'fail':'pass';
    }}else if(mode==='viewport-dpr-emulation'){{
      const dprChanged=Math.abs(currentViewport.dpr-baseline.viewport.dpr)>=0.5;
      const vpChanged=currentViewport.width!==baseline.viewport.width||currentViewport.height!==baseline.viewport.height;
      configUnchanged=!(dprChanged&&vpChanged);
      // Viewport/DPR emulation does NOT establish real browser page zoom or text growth:
      // even with zero layout defects, zoom coverage remains 'partial' (never 'pass').
      status=(configUnchanged||layoutFail)?'fail':'partial';
    }}else if(mode==='reflow-320'){{
      configUnchanged=currentViewport.width>322;
      status=(configUnchanged||layoutFail)?'fail':'pass';
    }}
  }}
  return {{
    mode,
    status,
    configUnchanged,
    baselineViewport:baseline.viewport,
    currentViewport,
    rootBaseFontPx:baseline.rootBaseFontPx,
    rootScaledPx,
    totalTextEls:baseline.textEls.length,
    scaledCount,
    unscaledFixedPx,
    unscaledControls,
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

/// Result of enforcing an independent per-property accessibility check against a narrowly
/// documented per-element baseline of genuine pre-existing application defects.
#[derive(Debug, Clone)]
struct CheckEnforcementResult {
    measured_count: usize,
    observed_defects: BTreeSet<String>,
    resolved_baseline_defects: Vec<String>,
}

/// Enforces coverage, unresolved-item absence, and exact per-element regression checking.
///
/// - Empty (`0`) or reduced (`< min_expected_coverage`) coverage ALWAYS fails explicitly.
/// - Any unexpected unresolved measurement fails explicitly.
/// - Improvements (a baselined pre-existing defect that no longer fails) ALWAYS pass.
/// - Any newly failing element/condition NOT in `known_baseline` ALWAYS fails — even when
///   total defect count stays unchanged or decreases.
fn enforce_baseline(
    check: &'static str,
    condition: &'static str,
    measured_count: usize,
    min_expected_coverage: usize,
    unresolved_count: usize,
    observed_defects: impl IntoIterator<Item = String>,
    known_baseline: &[&str],
) -> Result<CheckEnforcementResult, String> {
    if measured_count == 0 {
        return Err(format!(
            "empty coverage for {check} ({condition}): 0 elements measured (expected >= {min_expected_coverage})"
        ));
    }
    if measured_count < min_expected_coverage {
        return Err(format!(
            "reduced coverage for {check} ({condition}): measured {measured_count} < minimum expected {min_expected_coverage}"
        ));
    }
    if unresolved_count > 0 {
        return Err(format!(
            "unexpected unresolved measurements for {check} ({condition}): unresolved_count={unresolved_count}"
        ));
    }
    let observed: BTreeSet<String> = observed_defects.into_iter().collect();
    let baseline: BTreeSet<String> = known_baseline.iter().map(|s| (*s).to_owned()).collect();
    let unexpected: Vec<String> = observed.difference(&baseline).cloned().collect();
    let resolved: Vec<String> = baseline.difference(&observed).cloned().collect();
    if !unexpected.is_empty() {
        return Err(format!(
            "regression in {check} ({condition}): {} unexpected failing element(s) not in documented baseline: {unexpected:?} (observed_total={}, baseline_total={})",
            unexpected.len(),
            observed.len(),
            baseline.len(),
        ));
    }
    Ok(CheckEnforcementResult {
        measured_count,
        observed_defects: observed,
        resolved_baseline_defects: resolved,
    })
}

fn extract_element_keys(arr: Option<&Vec<serde_json::Value>>, text_field: &str) -> Vec<String> {
    arr.map(|items| {
        items
            .iter()
            .map(|item| {
                let sel = item["selector"]
                    .as_str()
                    .or_else(|| item["tag"].as_str())
                    .unwrap_or("unknown");
                let text = item[text_field].as_str().unwrap_or("");
                if let Some(reason) = item["reason"].as_str() {
                    format!("{sel}|{text}|{reason}")
                } else {
                    format!("{sel}|{text}")
                }
            })
            .collect()
    })
    .unwrap_or_default()
}

fn extract_layout_defects(audit: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let overflow = audit["overflowPx"].as_u64().unwrap_or(0);
    if overflow > 2 {
        out.push(format!("document|overflow-x|>{overflow}px"));
    }
    for k in extract_element_keys(audit["clipped"].as_array(), "text") {
        out.push(format!("clipped:{k}"));
    }
    for k in extract_element_keys(audit["lostContent"].as_array(), "text") {
        out.push(format!("lost:{k}"));
    }
    for k in extract_element_keys(audit["unreachableControls"].as_array(), "label") {
        out.push(format!("unreachable:{k}"));
    }
    for k in extract_element_keys(audit["obscuredControls"].as_array(), "label") {
        out.push(format!("obscured:{k}"));
    }
    if let Some(overlaps) = audit["overlappingControls"].as_array() {
        for ov in overlaps {
            let a = ov["a"].as_str().unwrap_or("");
            let b = ov["b"].as_str().unwrap_or("");
            out.push(format!("overlap:{a}<>{b}"));
        }
    }
    out
}

#[test]
fn r2_p2_03_baseline_enforcement_unit_checks() {
    let baseline = &["span.muted|Owner", "p.hint|Legacy note"];

    // 1. Exact baseline match passes.
    let ok = enforce_baseline(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "1280x800 light",
        24,
        10,
        0,
        vec![
            "span.muted|Owner".to_owned(),
            "p.hint|Legacy note".to_owned(),
        ],
        baseline,
    )
    .expect("documented baseline defects should pass without hiding new regressions");
    assert_eq!(ok.measured_count, 24);
    assert!(ok.resolved_baseline_defects.is_empty());

    // 2. Fixing one or all baselined defects MUST PASS (suite never requires retaining defects!).
    let improved = enforce_baseline(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "1280x800 light",
        24,
        10,
        0,
        Vec::<String>::new(),
        baseline,
    )
    .expect("fixing all baselined defects must be allowed");
    assert_eq!(improved.resolved_baseline_defects.len(), 2);

    // 3. Same total count (2) but one replaced by a NEW failing element -> MUST FAIL!
    let swapped_err = enforce_baseline(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "1280x800 light",
        24,
        10,
        0,
        vec![
            "span.muted|Owner".to_owned(),
            "button.primary|Save".to_owned(),
        ],
        baseline,
    )
    .expect_err("newly failing element must fail even when total defect count is unchanged");
    assert!(swapped_err.contains("button.primary|Save"), "{swapped_err}");

    // 4. Empty coverage (0) -> MUST FAIL explicitly!
    let empty_err = enforce_baseline(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "1280x800 Tab sweep",
        0,
        5,
        0,
        Vec::<String>::new(),
        &[],
    )
    .expect_err("empty coverage must fail explicitly");
    assert!(empty_err.contains("empty coverage"), "{empty_err}");

    // 5. Reduced coverage (< minimum expected) -> MUST FAIL explicitly!
    let reduced_err = enforce_baseline(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "1280x800 Tab sweep",
        3,
        5,
        0,
        Vec::<String>::new(),
        &[],
    )
    .expect_err("reduced coverage must fail explicitly");
    assert!(reduced_err.contains("reduced coverage"), "{reduced_err}");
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

    // Narrowly documented pre-existing defects in `examples/crm/app.wodget` & `examples/crm/ui/theme.wodget`.
    // Improvements (fixing any listed element) always pass; any newly failing element or condition
    // fails its own check immediately even when total counts remain unchanged.
    let crm_known_contrast_baseline: &[&str] = &[
        // Pre-existing muted `--text-3: #999999` on `#f7f7f7` (2.66:1 < 4.5:1)
        "h2|Favorites",
        "p.workspace-name|Synthetic workspace",
        "span.shortcut|Ctrl K",
    ];
    let crm_known_fixed_px_text_baseline: &[&str] = &[
        // Pre-existing fixed-px font declarations in `examples/crm/ui/theme.wodget`
        "a.active|companies",
        "a|All tasks",
        "a|favorites",
        "a|members",
        "a|notes",
        "a|people",
        "a|tasks",
        "button.bulk-delete|Delete selected",
        "button.inline-annual_recurring_revenue.inline-cell|9,999,999,999,999,999.99",
        "button.inline-employees.inline-cell|1",
        "button.inline-employees.inline-cell|2",
        "button.inline-employees.inline-cell|3",
        "button.inline-name.inline-cell|Aster 1",
        "button.inline-name.inline-cell|Aster 2",
        "button.inline-name.inline-cell|Aster 3",
        "button.more|Load more",
        "button.nav-link|Opportunities",
        "button.nav-link|Pipeline",
        "button.new|New",
        "button.refresh|Refresh",
        "button.saved-link|Aster 1",
        "button.sign-out|Sign out",
        "button.sort-header|Annual Recurring Revenue",
        "button.sort-header|Created",
        "button.sort-header|Domain Name",
        "button.sort-header|Employees",
        "button.sort-header|Name",
        "button.undo|Undo",
        "h1|companies",
        "h2|Favorites",
        "h2|Wodget CRM",
        "label|Ideal Customer Profile",
        "label|Max ARR",
        "label|Max Employees",
        "label|Min ARR",
        "label|Min Employees",
        "label|Name",
        "p.workspace-name|Synthetic workspace",
        "span.avatar|A",
        "span.session-name|Aster 1",
        "span.shortcut|Ctrl K",
        "span.sort-arrow|↓",
        "span|Search",
        "td|2026-10-21",
        "td|2026-10-22",
        "td|2026-10-23",
        "th|Address",
        "th|Ideal Customer Profile",
        "th|LinkedIn URL",
    ];
    let crm_known_fixed_px_ctrl_baseline: &[&str] = &[
        "a.active|companies",
        "a.profile-badge|AAster 1",
        "a|All tasks",
        "a|favorites",
        "a|members",
        "a|notes",
        "a|people",
        "a|tasks",
        "button.inline-annual_recurring_revenue.inline-cell|9,999,999,999,999,999.99",
        "button.inline-employees.inline-cell|1",
        "button.inline-employees.inline-cell|2",
        "button.inline-employees.inline-cell|3",
        "button.inline-name.inline-cell|Aster 1",
        "button.inline-name.inline-cell|Aster 2",
        "button.inline-name.inline-cell|Aster 3",
        "button.nav-link|Opportunities",
        "button.nav-link|Pipeline",
        "button.new|New",
        "button.open-search|SearchCtrl K",
        "button.open|Edit",
        "button.refresh|Refresh",
        "button.saved-link|Aster 1",
        "button.sign-out|Sign out",
        "button.sort-header|Annual Recurring Revenue",
        "button.sort-header|Created↓",
        "button.sort-header|Domain Name",
        "button.sort-header|Employees",
        "button.sort-header|Name",
        "input.filter-arr_gte|",
        "input.filter-arr_lte|",
        "input.filter-employees_gte|",
        "input.filter-employees_lte|",
        "input.filter-name|",
        "input.icp-check|Ideal Customer Profile",
        "input|Select record",
        "select.filter-ideal_customer_profile|AnyYesNo",
    ];
    let crm_known_resize_layout_baseline: &[&str] = &[
        // Pre-existing sidebar footer/scroll obstruction on "All tasks" link at 1280x800
        "obscured:a|All tasks",
    ];
    let crm_known_focus_obscured_baseline: &[&str] = &[
        // Pre-existing CRM sidebar/table scroll obstruction during Tab sweep at 1280x800
        "a|All tasks",
        "button.inline-address.inline-cell|BUTTON",
        "button.inline-domain_name.inline-cell|BUTTON",
        "button.inline-linkedin_url.inline-cell|BUTTON",
    ];
    let crm_known_dpr_layout_baseline: &[&str] = &[];
    let crm_known_reflow_layout_baseline: &[&str] = &[];

    let mut failures: Vec<String> = Vec::new();
    let mut check_ok =
        |res: Result<CheckEnforcementResult, String>, fallback_count: usize| match res {
            Ok(r) => r,
            Err(e) => {
                failures.push(e);
                CheckEnforcementResult {
                    measured_count: fallback_count,
                    observed_defects: BTreeSet::new(),
                    resolved_baseline_defects: Vec::new(),
                }
            }
        };

    // 1. Capture independent 100% baseline at 1280x800@1x, then test:
    //    (a) 320px CSS reflow (`mode: 'reflow-320'`)
    let crm_reflow = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
await setMetrics(320,720,1);
await pause(120);
const sidebar=document.querySelector('.sidebar');
expect(sidebar,'CRM sidebar mounted');
expect(getComputedStyle(sidebar).position==='static','CRM sidebar collapses from fixed at 320px');
const audit=evaluateResizedLayout(baseline,{mode:'reflow-320'});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("CRM 320px reflow report");
    let crm_reflow_total = crm_reflow["totalTextEls"].as_u64().unwrap_or(0) as usize;
    let crm_reflow_defects = extract_layout_defects(&crm_reflow);
    let reflow_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_10_REFLOW_320",
            "CRM 1280x800@1x baseline -> 320x720@1x reflow",
            crm_reflow_total,
            10,
            0,
            crm_reflow_defects.clone(),
            crm_known_reflow_layout_baseline,
        ),
        crm_reflow_total,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_10_REFLOW_320",
        if reflow_res.observed_defects.is_empty() {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "CRM 320x720 reflow compared against independent 1280x800@1x baseline ({crm_reflow_total} text elements, {} controls)",
            crm_reflow["totalControls"].as_u64().unwrap_or(0)
        )),
        Some("1280x800@1x -> 320x720@1x, light".into()),
        format!(
            "overflow={}px, layoutDefects={}",
            crm_reflow["overflowPx"].as_u64().unwrap_or(0),
            reflow_res.observed_defects.len()
        ),
    );

    // 2. WCAG 1.4.4 Resize Text:
    //    (a) Root text scaling (`html.fontSize = 200%` at 1280x800@1x) compared against independent 100% baseline.
    let crm_resize_text = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(100);
const audit=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("CRM root text-scale report");
    let crm_total_text = crm_resize_text["totalTextEls"].as_u64().unwrap_or(0) as usize;
    let crm_total_ctrls = crm_resize_text["totalControls"].as_u64().unwrap_or(0) as usize;
    let crm_unscaled_text =
        extract_element_keys(crm_resize_text["unscaledFixedPx"].as_array(), "text");
    let crm_unscaled_ctrls =
        extract_element_keys(crm_resize_text["unscaledControls"].as_array(), "label");
    let crm_resize_layout_defects = extract_layout_defects(&crm_resize_text);

    let resize_text_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_TEXT_SCALE",
            "CRM 1280x800@1x -> html.fontSize=200%",
            crm_total_text,
            10,
            0,
            crm_unscaled_text.clone(),
            crm_known_fixed_px_text_baseline,
        ),
        crm_total_text,
    );
    let resize_ctrl_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_CTRL_SCALE",
            "CRM 1280x800@1x -> html.fontSize=200%",
            crm_total_ctrls,
            4,
            0,
            crm_unscaled_ctrls.clone(),
            crm_known_fixed_px_ctrl_baseline,
        ),
        crm_total_ctrls,
    );
    let resize_layout_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_LAYOUT",
            "CRM 1280x800@1x -> html.fontSize=200%",
            crm_total_text,
            10,
            0,
            crm_resize_layout_defects.clone(),
            crm_known_resize_layout_baseline,
        ),
        crm_total_text,
    );

    //    (b) Viewport/DPR emulation (`640x400@2x` switched dynamically from independent 1280x800@1x baseline).
    //        Explicitly labeled as viewport/DPR emulation (NOT real browser page zoom); real browser zoom
    //        is not exposed by CDP and remains `partial` even with zero layout defects!
    let crm_dpr_emulation = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.sidebar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
await setMetrics(640,400,2);
await pause(120);
const audit=evaluateResizedLayout(baseline,{mode:'viewport-dpr-emulation'});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("CRM 640x400@2x viewport/DPR emulation report");
    assert_eq!(crm_dpr_emulation["currentViewport"]["dpr"], 2);
    assert_eq!(crm_dpr_emulation["configUnchanged"], false);
    assert_eq!(
        crm_dpr_emulation["scaledCount"], 0,
        "viewport/DPR emulation must never fabricate CSS text scaling: {crm_dpr_emulation}"
    );
    let crm_dpr_layout_defects = extract_layout_defects(&crm_dpr_emulation);
    let dpr_layout_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_VIEWPORT_DPR_EMULATION",
            "CRM 1280x800@1x -> 640x400@2x viewport/DPR emulation",
            crm_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0) as usize,
            10,
            0,
            crm_dpr_layout_defects.clone(),
            crm_known_dpr_layout_baseline,
        ),
        crm_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0) as usize,
    );

    let resize_text_status = if resize_text_res.observed_defects.is_empty()
        && resize_ctrl_res.observed_defects.is_empty()
        && resize_layout_res.observed_defects.is_empty()
    {
        Tier2CheckStatus::Pass
    } else {
        Tier2CheckStatus::Fail
    };
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        resize_text_status,
        Some(format!(
            "CRM root text-only 200% scaling compared against independent 1280x800@1x baseline ({crm_total_text} text, {crm_total_ctrls} controls)"
        )),
        Some("1280x800@1x -> html.fontSize=200%".into()),
        format!(
            "unscaledText={}/{crm_total_text}, unscaledControls={}/{crm_total_ctrls}, layoutDefects={}",
            resize_text_res.observed_defects.len(),
            resize_ctrl_res.observed_defects.len(),
            resize_layout_res.observed_defects.len()
        ),
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_VIEWPORT_DPR_EMULATION",
        if dpr_layout_res.observed_defects.is_empty() {
            Tier2CheckStatus::Partial
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "CRM 640x400@2x viewport/DPR emulation from independent 1280x800@1x baseline ({} text); real browser page zoom is not exposed by CDP and requires Tier 3 manual verification",
            crm_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0)
        )),
        Some("1280x800@1x -> 640x400@2x viewport/DPR emulation (not browser page zoom)".into()),
        format!(
            "cssScaledCount=0, overflow={}px, layoutDefects={}",
            crm_dpr_emulation["overflowPx"].as_u64().unwrap_or(0),
            dpr_layout_res.observed_defects.len()
        ),
    );

    // 3. Desktop WCAG 1.4.3 Comprehensive TreeWalker Contrast, 2.4.7 Genuine Focus Delta,
    //    2.4.11 Separate Focus Obstruction, 2.5.8 Full Target Size, 4.1.3 Status Messages
    let crm_report = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('CRM timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(30);};
await wait(()=>document.querySelector('.sidebar button, .sidebar a'));
await pause(150);

const contrastAudit=auditVisibleContrast();
const targetAudit=auditFullTargetSizes();
const focusAudit=await auditKeyboardFocus(key,64);
const liveRegion=document.querySelector('[role="status"], [aria-live]');
expect(!!liveRegion,'CRM has aria-live / role=status region');

emitReport({
  contrastChecked: contrastAudit.checked,
  contrastFailed: contrastAudit.failed,
  contrastUnresolved: contrastAudit.unresolved.length,
  contrastExcluded: contrastAudit.excluded.length,
  targetsChecked: targetAudit.checked,
  targetsFailed: targetAudit.failed,
  targetsFixed: targetAudit.fixedCount,
  focusAudit,
  hasLiveRegion: !!liveRegion
});
"#,
        (1280, 800),
        false,
    )
    .expect("CRM browser test must emit JSON report");

    let contrast_checked = crm_report["contrastChecked"].as_u64().unwrap_or(0) as usize;
    let contrast_unresolved = crm_report["contrastUnresolved"].as_u64().unwrap_or(1) as usize;
    let contrast_defects = extract_element_keys(crm_report["contrastFailed"].as_array(), "text");
    let contrast_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_3_COMPUTED_CONTRAST",
            "CRM 1280x800 light",
            contrast_checked,
            10,
            contrast_unresolved,
            contrast_defects.clone(),
            crm_known_contrast_baseline,
        ),
        contrast_checked,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        if contrast_res.observed_defects.is_empty() {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "TreeWalker full text population ({contrast_checked} checked, {} excluded)",
            crm_report["contrastExcluded"].as_u64().unwrap_or(0)
        )),
        Some("1280x800 light".into()),
        format!(
            "checked={contrast_checked}, failed={}, unresolved={contrast_unresolved}",
            contrast_res.observed_defects.len()
        ),
    );

    let fa = &crm_report["focusAudit"];
    let visited = fa["uniqueVisited"].as_u64().unwrap_or(0) as usize;
    let total_tab = fa["totalTabbables"].as_u64().unwrap_or(0) as usize;
    let vis_failed = extract_element_keys(fa["visibleFailed"].as_array(), "label");
    let obs_failed = extract_element_keys(fa["obscuredFailed"].as_array(), "label");
    let vis_res = check_ok(
        enforce_baseline(
            "WCAG_2_4_7_FOCUS_VISIBLE",
            "CRM 1280x800 real CDP Tab sweep",
            visited,
            total_tab.max(4),
            0,
            vis_failed.clone(),
            &[],
        ),
        visited,
    );
    let obs_res = check_ok(
        enforce_baseline(
            "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
            "CRM 1280x800 real CDP Tab sweep",
            visited,
            total_tab.max(4),
            0,
            obs_failed.clone(),
            crm_known_focus_obscured_baseline,
        ),
        visited,
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        if vis_res.observed_defects.is_empty() && visited == total_tab {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "{visited}/{total_tab} visible tabbable controls compared against unfocused baseline"
        )),
        Some("real CDP Tab sweep".into()),
        format!("visibleFailed={}", vis_res.observed_defects.len()),
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        if obs_res.observed_defects.is_empty() && visited == total_tab {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "{visited}/{total_tab} visible tabbable controls checked via elementFromPoint"
        )),
        Some("1280x800".into()),
        format!("obscuredFailed={}", obs_res.observed_defects.len()),
    );

    let targets_checked = crm_report["targetsChecked"].as_u64().unwrap_or(0) as usize;
    let target_defects = extract_element_keys(crm_report["targetsFailed"].as_array(), "text");
    let _ = check_ok(
        enforce_baseline(
            "WCAG_2_5_8_TARGET_SIZE_24PX",
            "CRM 1280x800 light",
            targets_checked,
            4,
            0,
            target_defects.clone(),
            &[],
        ),
        targets_checked,
    );
    assert!(
        failures.is_empty(),
        "CRM Tier 2 regression enforcement failures ({}):\n- {}",
        failures.len(),
        failures.join("\n- ")
    );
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
    ledger.tier2_browser.record_status(
        "WCAG_4_1_3_STATUS_MESSAGES",
        Tier2CheckStatus::Partial,
        Some(
            "DOM live-region presence verified; actual AT announcement requires Tier 3 human review"
                .into(),
        ),
        Some("1280x800".into()),
        "CRM status region present; AT speech verified in Tier 3",
    );
    // Ledger aggregate rolls up honestly from individual checks (never hardcoding that CRM must fail!).
    let dpr_entry = ledger
        .tier2_browser
        .checks
        .iter()
        .find(|c| c.id == "WCAG_1_4_4_VIEWPORT_DPR_EMULATION")
        .expect("CRM ledger must retain upserted WCAG_1_4_4_VIEWPORT_DPR_EMULATION check");
    assert_eq!(dpr_entry.wcag_sc, vec!["1.4.4".to_owned()]);
    assert_eq!(dpr_entry.status, "partial");
    let any_fail = ledger
        .tier2_browser
        .checks
        .iter()
        .any(|c| c.status == "fail");
    assert_eq!(
        ledger.tier2_browser.status,
        if any_fail { "fail" } else { "partial" },
        "Tier 2 aggregate must accurately reflect per-check outcomes"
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

    // Narrowly documented pre-existing fixed-px font declarations in `examples/document-editor/app.wodget`.
    // Contrast, focus visibility, focus obstruction, target size, 320px reflow, and 640x400@2x layout
    // all have empty baselines (zero permitted regressions).
    let ed_known_contrast_baseline: &[&str] = &[];
    let ed_known_fixed_px_text_baseline: &[&str] = &[
        "button.tool|+ Block",
        "button.tool|Bold",
        "button.tool|Code",
        "button.tool|Export Markdown",
        "button.tool|Heading 2",
        "button.tool|Italic",
        "button.tool|Paragraph",
        "button.tool|Redo",
        "button.tool|Strike",
        "button.tool|Undo",
        "h1.editor-title|Document Editor",
        "p.editor-sub|Ordinary typed DocDocument r",
        "p.status|Editor ready (0 blocks, rev ",
    ];
    let ed_known_fixed_px_ctrl_baseline: &[&str] = &[
        "button.tool|+ Block",
        "button.tool|Bold",
        "button.tool|Code",
        "button.tool|Export Markdown",
        "button.tool|Heading 2",
        "button.tool|Italic",
        "button.tool|Paragraph",
        "button.tool|Strike",
    ];
    let ed_known_resize_layout_baseline: &[&str] = &[];
    let ed_known_dpr_layout_baseline: &[&str] = &[];
    let ed_known_reflow_layout_baseline: &[&str] = &[];

    let mut failures: Vec<String> = Vec::new();
    let mut check_ok =
        |res: Result<CheckEnforcementResult, String>, fallback_count: usize| match res {
            Ok(r) => r,
            Err(e) => {
                failures.push(e);
                CheckEnforcementResult {
                    measured_count: fallback_count,
                    observed_defects: BTreeSet::new(),
                    resolved_baseline_defects: Vec::new(),
                }
            }
        };

    // 1. 320px Reflow (1.4.10) compared against independent 100% baseline at 1280x800@1x
    let ed_reflow = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
await setMetrics(320,720,1);
await pause(120);
const audit=evaluateResizedLayout(baseline,{mode:'reflow-320'});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("Document Editor 320px reflow report");
    let ed_reflow_total = ed_reflow["totalTextEls"].as_u64().unwrap_or(0) as usize;
    let ed_reflow_defects = extract_layout_defects(&ed_reflow);
    let reflow_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_10_REFLOW_320",
            "Document Editor 1280x800@1x -> 320x720@1x reflow",
            ed_reflow_total,
            5,
            0,
            ed_reflow_defects.clone(),
            ed_known_reflow_layout_baseline,
        ),
        ed_reflow_total,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_10_REFLOW_320",
        if reflow_res.observed_defects.is_empty() {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "Document Editor 320x720 reflow compared against independent 1280x800@1x baseline ({ed_reflow_total} text elements)"
        )),
        Some("1280x800@1x -> 320x720@1x".into()),
        format!(
            "overflow={}px, layoutDefects={}",
            ed_reflow["overflowPx"].as_u64().unwrap_or(0),
            reflow_res.observed_defects.len()
        ),
    );

    // 2. WCAG 1.4.4 Resize Text:
    //    (a) Root text scaling (`html.fontSize = 200%`) against independent 100% baseline
    let ed_resize_text = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(100);
const audit=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("Editor text-resize audit report");
    let ed_total_text = ed_resize_text["totalTextEls"].as_u64().unwrap_or(0) as usize;
    let ed_total_ctrls = ed_resize_text["totalControls"].as_u64().unwrap_or(0) as usize;
    let ed_unscaled_text =
        extract_element_keys(ed_resize_text["unscaledFixedPx"].as_array(), "text");
    let ed_unscaled_ctrls =
        extract_element_keys(ed_resize_text["unscaledControls"].as_array(), "label");
    let ed_resize_layout_defects = extract_layout_defects(&ed_resize_text);

    let resize_text_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_TEXT_SCALE",
            "Document Editor 1280x800@1x -> html.fontSize=200%",
            ed_total_text,
            5,
            0,
            ed_unscaled_text.clone(),
            ed_known_fixed_px_text_baseline,
        ),
        ed_total_text,
    );
    let resize_ctrl_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_CTRL_SCALE",
            "Document Editor 1280x800@1x -> html.fontSize=200%",
            ed_total_ctrls,
            4,
            0,
            ed_unscaled_ctrls.clone(),
            ed_known_fixed_px_ctrl_baseline,
        ),
        ed_total_ctrls,
    );
    let resize_layout_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_RESIZE_TEXT_200_LAYOUT",
            "Document Editor 1280x800@1x -> html.fontSize=200%",
            ed_total_text,
            5,
            0,
            ed_resize_layout_defects.clone(),
            ed_known_resize_layout_baseline,
        ),
        ed_total_text,
    );

    //    (b) Viewport/DPR emulation (`640x400@2x` switched dynamically from independent 1280x800@1x baseline)
    let ed_dpr_emulation = run_browser_viewport_report(
        &artifacts,
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<200&&!document.querySelector('.toolbar');i++)await pause(25);
await pause(150);
const baseline=captureResizeBaseline();
await setMetrics(640,400,2);
await pause(120);
const audit=evaluateResizedLayout(baseline,{mode:'viewport-dpr-emulation'});
emitReport(audit);
"#,
        (1280, 800),
        false,
    )
    .expect("Editor 640x400@2x viewport/DPR emulation report");
    assert_eq!(ed_dpr_emulation["currentViewport"]["dpr"], 2);
    assert_eq!(ed_dpr_emulation["configUnchanged"], false);
    assert_eq!(
        ed_dpr_emulation["scaledCount"], 0,
        "viewport/DPR emulation must never fabricate CSS text scaling: {ed_dpr_emulation}"
    );
    let ed_dpr_layout_defects = extract_layout_defects(&ed_dpr_emulation);
    let dpr_layout_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_4_VIEWPORT_DPR_EMULATION",
            "Document Editor 1280x800@1x -> 640x400@2x viewport/DPR emulation",
            ed_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0) as usize,
            5,
            0,
            ed_dpr_layout_defects.clone(),
            ed_known_dpr_layout_baseline,
        ),
        ed_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0) as usize,
    );

    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        if resize_text_res.observed_defects.is_empty()
            && resize_ctrl_res.observed_defects.is_empty()
            && resize_layout_res.observed_defects.is_empty()
        {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "Document Editor root text-only 200% scaling compared against independent 1280x800@1x baseline ({ed_total_text} text, {ed_total_ctrls} controls)"
        )),
        Some("1280x800@1x -> html.fontSize=200%".into()),
        format!(
            "unscaledText={}/{ed_total_text}, unscaledControls={}/{ed_total_ctrls}, layoutDefects={}",
            resize_text_res.observed_defects.len(),
            resize_ctrl_res.observed_defects.len(),
            resize_layout_res.observed_defects.len()
        ),
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_4_VIEWPORT_DPR_EMULATION",
        if dpr_layout_res.observed_defects.is_empty() {
            Tier2CheckStatus::Partial
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "Document Editor 640x400@2x viewport/DPR emulation from independent 1280x800@1x baseline ({} text); real browser page zoom is not exposed by CDP and requires Tier 3 manual verification",
            ed_dpr_emulation["totalTextEls"].as_u64().unwrap_or(0)
        )),
        Some("1280x800@1x -> 640x400@2x viewport/DPR emulation (not browser page zoom)".into()),
        format!(
            "cssScaledCount=0, overflow={}px, layoutDefects={}",
            ed_dpr_emulation["overflowPx"].as_u64().unwrap_or(0),
            dpr_layout_res.observed_defects.len()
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
const targetAudit=auditFullTargetSizes();
const focusAudit=await auditKeyboardFocus(key,64);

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
  targetsFailed: targetAudit.failed,
  focusAudit,
  beforeStatus,
  afterStatus
});
"#,
        (1280, 800),
        false,
    )
    .expect("Document Editor browser test must emit JSON report");

    let contrast_checked = editor_report["contrastChecked"].as_u64().unwrap_or(0) as usize;
    let contrast_unresolved = editor_report["contrastUnresolved"].as_u64().unwrap_or(1) as usize;
    let contrast_defects = extract_element_keys(editor_report["contrastFailed"].as_array(), "text");
    let contrast_res = check_ok(
        enforce_baseline(
            "WCAG_1_4_3_COMPUTED_CONTRAST",
            "Document Editor 1280x800 light",
            contrast_checked,
            5,
            contrast_unresolved,
            contrast_defects.clone(),
            ed_known_contrast_baseline,
        ),
        contrast_checked,
    );
    ledger.tier2_browser.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        if contrast_res.observed_defects.is_empty() {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!(
            "TreeWalker full text population ({contrast_checked} rendered text nodes)"
        )),
        Some("1280x800 light".into()),
        format!(
            "checked={contrast_checked}, failed={}, unresolved={contrast_unresolved}",
            contrast_res.observed_defects.len()
        ),
    );

    let fa = &editor_report["focusAudit"];
    let visited = fa["uniqueVisited"].as_u64().unwrap_or(0) as usize;
    let total_tab = fa["totalTabbables"].as_u64().unwrap_or(0) as usize;
    let vis_failed = extract_element_keys(fa["visibleFailed"].as_array(), "label");
    let obs_failed = extract_element_keys(fa["obscuredFailed"].as_array(), "label");
    let vis_res = check_ok(
        enforce_baseline(
            "WCAG_2_4_7_FOCUS_VISIBLE",
            "Document Editor 1280x800 real CDP Tab sweep",
            visited,
            total_tab.max(4),
            0,
            vis_failed.clone(),
            &[],
        ),
        visited,
    );
    let obs_res = check_ok(
        enforce_baseline(
            "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
            "Document Editor 1280x800 real CDP Tab sweep",
            visited,
            total_tab.max(4),
            0,
            obs_failed.clone(),
            &[],
        ),
        visited,
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        if vis_res.observed_defects.is_empty() && visited == total_tab {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!("{visited}/{total_tab} Tab-reached controls")),
        Some("real CDP Tab sweep".into()),
        format!("visibleFailed={}", vis_res.observed_defects.len()),
    );
    ledger.tier2_browser.record_status(
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        if obs_res.observed_defects.is_empty() && visited == total_tab {
            Tier2CheckStatus::Pass
        } else {
            Tier2CheckStatus::Fail
        },
        Some(format!("{visited}/{total_tab} Tab-reached controls")),
        Some("1280x800".into()),
        format!("obscuredFailed={}", obs_res.observed_defects.len()),
    );

    let targets_checked = editor_report["targetsChecked"].as_u64().unwrap_or(0) as usize;
    let target_defects = extract_element_keys(editor_report["targetsFailed"].as_array(), "text");
    let _ = check_ok(
        enforce_baseline(
            "WCAG_2_5_8_TARGET_SIZE_24PX",
            "Document Editor 1280x800 light",
            targets_checked,
            4,
            0,
            target_defects.clone(),
            &[],
        ),
        targets_checked,
    );
    assert!(
        failures.is_empty(),
        "Document Editor Tier 2 regression enforcement failures ({}):\n- {}",
        failures.len(),
        failures.join("\n- ")
    );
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
    let dpr_entry = ledger
        .tier2_browser
        .checks
        .iter()
        .find(|c| c.id == "WCAG_1_4_4_VIEWPORT_DPR_EMULATION")
        .expect("Editor ledger must retain upserted WCAG_1_4_4_VIEWPORT_DPR_EMULATION check");
    assert_eq!(dpr_entry.wcag_sc, vec!["1.4.4".to_owned()]);
    assert_eq!(dpr_entry.status, "partial");
    let any_fail = ledger
        .tier2_browser
        .checks
        .iter()
        .any(|c| c.status == "fail");
    assert_eq!(
        ledger.tier2_browser.status,
        if any_fail { "fail" } else { "partial" },
        "Tier 2 aggregate must accurately reflect per-check outcomes"
    );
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
const audit=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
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
const audit=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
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

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn r2_p2_04_grouped_opacity_contrast_measurement_in_chromium() {
    let policy = single_actor_policy();
    // Reproduce the exact P2-04 grouped-opacity case AND exercise opaque/transparent child
    // backgrounds, nested opacity, semi-transparent foregrounds, high-contrast control,
    // faded text, gradient, and unsupported blend/filter/backdrop-filter effects.
    let src = r#"
app "GroupedOpacityContrast" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; font-size: 16px; }
    .wrapper { opacity: 0.5; }
    .card { background: #000000; color: #ffffff; padding: 8px; }
    .nested-outer { opacity: 0.5; }
    .nested-inner { opacity: 0.5; }
    .nested-bg-outer { opacity: 0.5; background: #000000; padding: 8px; }
    .nested-bg-inner { opacity: 0.5; background: #000000; color: #ffffff; padding: 8px; }
    .faded-wrap { opacity: 0.2; }
    .faded-text { color: #111111; }
    .semi-fg-fail { color: rgba(0, 0, 0, 0.4); }
    .semi-fg-pass { color: rgba(0, 0, 0, 0.85); }
    .hc-wrap { opacity: 0.8; }
    .hc-card { background: #000000; color: #ffffff; padding: 8px; }
    .grad-box { background: linear-gradient(90deg, #111111, #eeeeee); color: #111111; padding: 8px; }
  }
  actor main {
    view {
      <section>
        <div class="wrapper"><p class="card p204-repro">Grouped opacity failure</p></div>
        <div class="nested-outer"><div class="nested-inner"><p class="card p204-nested">Nested double opacity</p></div></div>
        <div class="nested-bg-outer"><p class="nested-bg-inner p204-nested-bg">Nested dark bg opacity</p></div>
        <div class="faded-wrap"><p class="faded-text p204-faded">Transparent child faded</p></div>
        <p class="semi-fg-fail p204-semi-fail">Semi transparent fg low</p>
        <p class="semi-fg-pass p204-semi-pass">Semi transparent fg high</p>
        <div class="hc-wrap"><p class="hc-card p204-hc">High contrast grouped</p></div>
        <div class="grad-box p204-grad">Gradient unresolved</div>
      </section>
    }
  }
}
"#;
    let rep = run_browser_viewport_report(
        &compile(src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.p204-grad');i++)await pause(20);
const probe=sel=>{
  const el=document.querySelector(sel);
  const res=resolveEffectiveColors(el);
  const ratio=(res.fg&&res.bg)?contrastRatio(res.fg,res.bg):null;
  return {fg:res.fg,bg:res.bg,unresolvedReason:res.unresolvedReason,ratio};
};
// Also test unsupported CSS effects (mix-blend-mode, filter, backdrop-filter) via DOM probes
const mkProbe=(styleProp,styleVal)=>{
  const d=document.createElement('div');
  d.style[styleProp]=styleVal;
  d.style.color='#111111';
  d.textContent='Unsupported effect';
  document.body.append(d);
  const res=resolveEffectiveColors(d);
  d.remove();
  return res;
};
const audit=auditVisibleContrast();
emitReport({
  repro: probe('.p204-repro'),
  nested: probe('.p204-nested'),
  nestedBg: probe('.p204-nested-bg'),
  faded: probe('.p204-faded'),
  semiFail: probe('.p204-semi-fail'),
  semiPass: probe('.p204-semi-pass'),
  hc: probe('.p204-hc'),
  grad: probe('.p204-grad'),
  blend: mkProbe('mixBlendMode','multiply'),
  cssFilter: mkProbe('filter','blur(2px)'),
  backdrop: mkProbe('backdropFilter','blur(4px)'),
  audit
});
"#,
        (1024, 768),
        false,
    )
    .expect("P2-04 grouped opacity contrast report");

    let near = |actual: f64, expected: f64| (actual - expected).abs() <= 1.0;

    // 1. Exact spec reproduction: body #fff -> .wrapper opacity:0.5 -> .card bg:#000 color:#fff
    //    Independent analytical result: bg = 0.5*0 + 0.5*255 = 127.5, fg = 0.5*255 + 0.5*255 = 255.0
    //    Contrast(#fff, rgb(127.5,127.5,127.5)) ~= 3.98 < 4.5 -> MUST FAIL!
    let repro = &rep["repro"];
    assert!(near(repro["fg"]["r"].as_f64().unwrap(), 255.0), "{repro}");
    assert!(near(repro["bg"]["r"].as_f64().unwrap(), 127.5), "{repro}");
    let repro_ratio = repro["ratio"].as_f64().unwrap();
    assert!(
        (repro_ratio - 3.98).abs() < 0.15 && repro_ratio < 4.5,
        "grouped opacity repro must fail with ~3.98:1 (white on mid-gray), got {repro}"
    );
    assert!(
        rep["audit"]["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["text"].as_str().unwrap_or("").contains("Grouped opacity")),
        "auditVisibleContrast must fail the P2-04 repro: {rep}"
    );

    // 2. Nested opacity 0.5 inside 0.5 over #fff: bg = 0.25*0 + 0.75*255 = 191.25, fg = 255 -> ~1.97:1 FAIL!
    let nested = &rep["nested"];
    assert!(near(nested["fg"]["r"].as_f64().unwrap(), 255.0), "{nested}");
    assert!(
        near(nested["bg"]["r"].as_f64().unwrap(), 191.25),
        "{nested}"
    );
    assert!(nested["ratio"].as_f64().unwrap() < 2.2, "{nested}");

    // 3. Nested opacity WITH intermediate dark background (#000):
    //    Inner group (#000 bg, #fff fg) @0.5 over outer #000 bg -> inside outer: bg=#000, fg=127.5;
    //    Outer group @0.5 over #fff -> bg=127.5, fg=191.25 -> FAIL!
    let nested_bg = &rep["nestedBg"];
    assert!(
        near(nested_bg["bg"]["r"].as_f64().unwrap(), 127.5),
        "{nested_bg}"
    );
    assert!(
        near(nested_bg["fg"]["r"].as_f64().unwrap(), 191.25),
        "{nested_bg}"
    );
    assert!(nested_bg["ratio"].as_f64().unwrap() < 2.5, "{nested_bg}");

    // 4. Transparent child background inside .faded-wrap { opacity: 0.2 } with #111 (17) text over #fff:
    //    bg = 255, fg = 0.2*17 + 0.8*255 = 207.4 -> FAIL!
    let faded = &rep["faded"];
    assert!(near(faded["bg"]["r"].as_f64().unwrap(), 255.0), "{faded}");
    assert!(near(faded["fg"]["r"].as_f64().unwrap(), 207.4), "{faded}");
    assert!(faded["ratio"].as_f64().unwrap() < 2.0, "{faded}");

    // 5. Semi-transparent foregrounds: rgba(0,0,0,0.4) -> fg=153 over 255 (FAIL) vs rgba(0,0,0,0.85) -> fg=38.25 (PASS)
    let sf_fail = &rep["semiFail"];
    assert!(
        near(sf_fail["fg"]["r"].as_f64().unwrap(), 153.0),
        "{sf_fail}"
    );
    assert!(sf_fail["ratio"].as_f64().unwrap() < 3.5, "{sf_fail}");
    let sf_pass = &rep["semiPass"];
    assert!(
        near(sf_pass["fg"]["r"].as_f64().unwrap(), 38.25),
        "{sf_pass}"
    );
    assert!(sf_pass["ratio"].as_f64().unwrap() > 12.0, "{sf_pass}");

    // 6. High-contrast grouped control: opacity: 0.8 -> bg = 0.8*0 + 0.2*255 = 51, fg = 255 -> ~12.6:1 PASS!
    let hc = &rep["hc"];
    assert!(near(hc["bg"]["r"].as_f64().unwrap(), 51.0), "{hc}");
    assert!(near(hc["fg"]["r"].as_f64().unwrap(), 255.0), "{hc}");
    assert!(hc["ratio"].as_f64().unwrap() > 11.0, "{hc}");
    assert!(
        !rep["audit"]["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["text"].as_str().unwrap_or("").contains("High contrast")),
        "high-contrast control must pass: {rep}"
    );

    // 7. Unsupported effects return honest unresolved reasons!
    assert_eq!(rep["grad"]["unresolvedReason"], "background-image");
    assert_eq!(rep["blend"]["unresolvedReason"], "mix-blend-mode");
    assert_eq!(rep["cssFilter"]["unresolvedReason"], "css-filter");
    assert_eq!(rep["backdrop"]["unresolvedReason"], "backdrop-filter");
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn r2_p2_05_distinct_zoom_modes_independent_baseline_and_no_change_control() {
    let policy = single_actor_policy();

    // 1. Clean relative-unit app: test (a) no-change control (MUST FAIL both modes!),
    //    (b) real 200% root text scaling (MUST PASS), and (c) 640x400@2x viewport/DPR
    //    emulation from independent 100% baseline (scaledCount === 0, status === 'partial'!).
    let clean_rel_src = r#"
app "CleanResizeModes" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 1rem; margin: 0; }
    .h { font-size: 1.5rem; margin: 0 0 0.75rem 0; }
    .p { font-size: 1rem; line-height: 1.5; max-width: 45ch; }
    .btn { font-size: 1rem; padding: 0.5rem 1rem; min-height: 2.5rem; background: #0f5f54; color: #ffffff; border: 0; border-radius: 6px; }
  }
  actor main {
    state clicks: number = 0;
    action inc() { set clicks = clicks + 1; }
    view {
      <section>
        <h1 class="h">Resizable Heading</h1>
        <p class="p">Relative copy that scales cleanly to 200 percent.</p>
        <button type="button" class="btn" on:click={inc()}>Clicks: {clicks}</button>
      </section>
    }
  }
}
"#;
    let clean_rep = run_browser_viewport_report(
        &compile(clean_rel_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.btn');i++)await pause(20);
const baseline=captureResizeBaseline();

// (a) No-change controls: calling evaluateResizedLayout without changing anything MUST FAIL!
const noChangeText=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
const noChangeDpr=evaluateResizedLayout(baseline,{mode:'viewport-dpr-emulation'});
const noChangeReflow=evaluateResizedLayout(baseline,{mode:'reflow-320'});

// (b) Real 200% root text scaling
document.documentElement.style.fontSize='200%';
await pause(80);
const realTextScale=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
document.querySelector('.btn').click();
await pause(40);
const btnAfterTextScale=document.querySelector('.btn').textContent.trim();

// Reset root fontSize to 100%, then (c) switch to 640x400@2x viewport/DPR emulation!
document.documentElement.style.fontSize='';
await pause(40);
await setMetrics(640,400,2);
await pause(100);
const dprEmulation=evaluateResizedLayout(baseline,{mode:'viewport-dpr-emulation'});

emitReport({
  noChangeText,
  noChangeDpr,
  noChangeReflow,
  realTextScale,
  btnAfterTextScale,
  dprEmulation
});
"#,
        (1280, 800),
        false,
    )
    .expect("P2-05 clean modes report");

    // No-change controls MUST ALL FAIL and NEVER auto-count elements as scaled!
    assert_eq!(clean_rep["noChangeText"]["status"], "fail", "{clean_rep}");
    assert_eq!(clean_rep["noChangeText"]["scaledCount"], 0, "{clean_rep}");
    assert_eq!(
        clean_rep["noChangeText"]["configUnchanged"], true,
        "{clean_rep}"
    );
    assert_eq!(clean_rep["noChangeDpr"]["status"], "fail", "{clean_rep}");
    assert_eq!(clean_rep["noChangeDpr"]["scaledCount"], 0, "{clean_rep}");
    assert_eq!(
        clean_rep["noChangeDpr"]["configUnchanged"], true,
        "{clean_rep}"
    );
    assert_eq!(clean_rep["noChangeReflow"]["status"], "fail", "{clean_rep}");

    // Real 200% root text scaling PASSES with controls remaining functional!
    assert_eq!(clean_rep["realTextScale"]["status"], "pass", "{clean_rep}");
    assert!(clean_rep["realTextScale"]["scaledCount"].as_u64().unwrap() >= 3);
    assert_eq!(clean_rep["btnAfterTextScale"], "Clicks: 1");

    // 640x400@2x viewport/DPR emulation MUST report scaledCount == 0 and status == 'partial' (NOT 'pass')!
    assert_eq!(
        clean_rep["dprEmulation"]["status"], "partial",
        "viewport/DPR emulation must be labeled partial (not pass) when layout holds: {clean_rep}"
    );
    assert_eq!(
        clean_rep["dprEmulation"]["scaledCount"], 0,
        "viewport/DPR emulation must never fabricate CSS text scaling: {clean_rep}"
    );
    assert_eq!(clean_rep["dprEmulation"]["configUnchanged"], false);
    assert_eq!(clean_rep["dprEmulation"]["currentViewport"]["dpr"], 2);
    assert_eq!(clean_rep["dprEmulation"]["currentViewport"]["width"], 640);

    // 2. Lost controls + clipped text at 640x400@2x -> MUST FAIL viewport-dpr-emulation!
    let broken_dpr_src = r#"
app "BrokenEmulationLayout" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 1rem; margin: 0; }
    .clip-box { font-size: 1rem; max-width: 100%; overflow: hidden; white-space: nowrap; }
    .drop-btn { font-size: 1rem; padding: 0.5rem 1rem; }
    @media (max-width: 700px) {
      .drop-btn { display: none; }
      .clip-box { max-width: 80px; }
    }
  }
  actor main {
    action noop() {}
    view {
      <section>
        <p class="clip-box">Important operational status line that clips narrowly</p>
        <button type="button" class="drop-btn" on:click={noop()}>Primary Submit</button>
      </section>
    }
  }
}
"#;
    let broken_rep = run_browser_viewport_report(
        &compile(broken_dpr_src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.drop-btn');i++)await pause(20);
const baseline=captureResizeBaseline();
await setMetrics(640,400,2);
await pause(100);
emitReport(evaluateResizedLayout(baseline,{mode:'viewport-dpr-emulation'}));
"#,
        (1280, 800),
        false,
    )
    .expect("broken emulation layout report");
    assert_eq!(
        broken_rep["status"], "fail",
        "lost controls and clipping at 640x400@2x must fail: {broken_rep}"
    );
    assert!(
        broken_rep["unreachableControls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["label"] == "Primary Submit"),
        "must detect lost control at 640x400@2x: {broken_rep}"
    );
    assert!(
        !broken_rep["clipped"].as_array().unwrap().is_empty(),
        "must detect clipped text at 640x400@2x: {broken_rep}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn r2_p2_03_browser_regression_isolation_and_coverage_enforcement() {
    let policy = single_actor_policy();
    // Fixture A: has a documented pre-existing fixed-px text defect AND introduces a brand-new
    // contrast defect + a brand-new focus-visibility defect -> each new defect MUST fail its
    // own independent check despite the pre-existing resize defect!
    let regressed_src = r#"
app "RegressedWithExistingFixedPx" {
  layout workspace;
  style {
    body { background: #ffffff; color: #111111; padding: 16px; }
    .legacy-fixed { font-size: 14px; color: #111111; }
    .new-low-contrast { font-size: 1rem; color: #cccccc; }
    .ok-btn { font-size: 1rem; padding: 8px 12px; background: #0f5f54; color: #ffffff; border: 0; }
    .ok-btn:focus-visible { outline: 3px solid #111111; outline-offset: 2px; }
    .bad-focus-btn { font-size: 1rem; padding: 8px 12px; background: #0f5f54; color: #ffffff; border: 0; }
    .bad-focus-btn:focus-visible { outline: none; }
  }
  actor main {
    action noop() {}
    view {
      <section>
        <p class="legacy-fixed">Legacy fixed note</p>
        <p class="new-low-contrast">Newly broken contrast</p>
        <button type="button" class="ok-btn" on:click={noop()}>Good Focus</button>
        <button type="button" class="bad-focus-btn" on:click={noop()}>No Focus</button>
      </section>
    }
  }
}
"#;
    let probe = r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<100;i++){if(f())return;await pause(20);}throw Error('timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(30);};
await wait(()=>document.querySelector('.ok-btn'));
const contrast=auditVisibleContrast();
const focus=await auditKeyboardFocus(key,16);
const baseline=captureResizeBaseline();
document.documentElement.style.fontSize='200%';
await pause(80);
const resize=evaluateResizedLayout(baseline,{mode:'root-text-scale',minScaleRatio:1.85});
emitReport({contrast,focus,resize});
"#;
    let reg_rep = run_browser_viewport_report(
        &compile(regressed_src, &policy).unwrap(),
        probe,
        (1024, 768),
        false,
    )
    .expect("regressed fixture report");

    let resize_baseline = &["p.legacy-fixed|Legacy fixed note"];
    // Pre-existing baselined resize defect passes baseline check...
    enforce_baseline(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        "fixture",
        reg_rep["resize"]["totalTextEls"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(reg_rep["resize"]["unscaledFixedPx"].as_array(), "text"),
        resize_baseline,
    )
    .expect("baselined legacy fixed-px defect should match baseline");

    // ...yet the new contrast defect MUST fail its own check independently!
    let contrast_err = enforce_baseline(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "fixture",
        reg_rep["contrast"]["checked"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(reg_rep["contrast"]["failed"].as_array(), "text"),
        &[],
    )
    .expect_err("new contrast defect must fail independently even when resize already fails");
    assert!(
        contrast_err.contains("Newly broken contrast"),
        "{contrast_err}"
    );

    // ...and the new focus defect MUST fail its own check independently!
    let focus_err = enforce_baseline(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "fixture",
        reg_rep["focus"]["uniqueVisited"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(reg_rep["focus"]["visibleFailed"].as_array(), "label"),
        &[],
    )
    .expect_err("new focus defect must fail independently even when resize already fails");
    assert!(focus_err.contains("No Focus"), "{focus_err}");

    // Fixture B: fixing the baselined fixed-px defect MUST PASS (never requiring defect retention)!
    let fixed_src = regressed_src
        .replace("font-size: 14px;", "font-size: 1rem;")
        .replace("color: #cccccc;", "color: #111111;")
        .replace(
            ".bad-focus-btn:focus-visible { outline: none; }",
            ".bad-focus-btn:focus-visible { outline: 3px solid #111111; outline-offset: 2px; }",
        );
    let fixed_rep = run_browser_viewport_report(
        &compile(&fixed_src, &policy).unwrap(),
        probe,
        (1024, 768),
        false,
    )
    .expect("fixed fixture report");
    let fixed_resize = enforce_baseline(
        "WCAG_1_4_4_RESIZE_TEXT_200",
        "fixed fixture",
        fixed_rep["resize"]["totalTextEls"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(fixed_rep["resize"]["unscaledFixedPx"].as_array(), "text"),
        resize_baseline,
    )
    .expect("fixing a baselined defect must always pass");
    assert_eq!(fixed_resize.resolved_baseline_defects.len(), 1);
    enforce_baseline(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "fixed fixture",
        fixed_rep["contrast"]["checked"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(fixed_rep["contrast"]["failed"].as_array(), "text"),
        &[],
    )
    .expect("clean contrast must pass");
    enforce_baseline(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "fixed fixture",
        fixed_rep["focus"]["uniqueVisited"].as_u64().unwrap() as usize,
        2,
        0,
        extract_element_keys(fixed_rep["focus"]["visibleFailed"].as_array(), "label"),
        &[],
    )
    .expect("clean focus must pass");
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn r2_p1_02_chromium_computed_color_parity_with_static_contrast_engine() {
    let policy = single_actor_policy();
    // Verify real Chromium getComputedStyle matches src/analysis/a11y_contrast.rs for:
    // (a) :root alias (--alias: var(--ink)) vs body --ink override:
    //     Chromium resolves var(--alias) at :root (#eeeeee), NOT body (#111111)!
    // (b) Component scoped style specificity ([data-w-s].card = (0,2,0)) beats global .card (0,1,0),
    //     while higher-specificity global body .card.card (0,2,1) overrides scoped style!
    let src = r#"
app "StaticEngineChromiumParity" {
  layout workspace;
  tokens {
    light {
      --ink: #eeeeee;
      --alias: var(--ink);
    }
  }
  style {
    body { --ink: #111111; background: #ffffff; color: #111111; }
    .by-alias { color: var(--alias); }
    .by-ink { color: var(--ink); }
    .card { --card-ink: #eeeeee; color: var(--card-ink); }
    body .hi-card.hi-card { --hi-ink: #eeeeee; color: var(--hi-ink); }
  }
  component ScopedCards {
    scoped style {
      .card { --card-ink: #111111; color: var(--card-ink); }
      .hi-card { --hi-ink: #111111; color: var(--hi-ink); }
    }
    view {
      <div>
        <p class="card scoped-wins">Scoped wins over global class</p>
        <p class="hi-card global-hi-wins">Global higher specificity wins</p>
      </div>
    }
  }
  actor main {
    view {
      <section>
        <p class="by-alias">Root alias stays light</p>
        <p class="by-ink">Body override is dark</p>
        <ScopedCards></ScopedCards>
      </section>
    }
  }
}
"#;
    let rep = run_browser_viewport_report(
        &compile(src, &policy).unwrap(),
        r#"
const pause=ms=>new Promise(r=>setTimeout(r,ms));
for(let i=0;i<100&&!document.querySelector('.global-hi-wins');i++)await pause(20);
emitReport({
  byAlias: getComputedStyle(document.querySelector('.by-alias')).color,
  byInk: getComputedStyle(document.querySelector('.by-ink')).color,
  scopedWins: getComputedStyle(document.querySelector('.scoped-wins')).color,
  globalHiWins: getComputedStyle(document.querySelector('.global-hi-wins')).color
});
"#,
        (1024, 768),
        false,
    )
    .expect("P1-02 Chromium parity report");
    assert_eq!(
        rep["byAlias"], "rgb(238, 238, 238)",
        "Chromium resolves :root alias at :root (#eeeeee), matching static engine: {rep}"
    );
    assert_eq!(
        rep["byInk"], "rgb(17, 17, 17)",
        "Chromium applies body --ink override (#111111), matching static engine: {rep}"
    );
    assert_eq!(
        rep["scopedWins"], "rgb(17, 17, 17)",
        "Chromium gives scoped [data-w-s].card (0,2,0) priority over global .card (0,1,0): {rep}"
    );
    assert_eq!(
        rep["globalHiWins"], "rgb(238, 238, 238)",
        "Chromium gives global body .hi-card.hi-card (0,2,1) priority over scoped [data-w-s].hi-card (0,2,0): {rep}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn r2_p1_03_chromium_managed_roving_menu_real_keyboard_focus_and_activation() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = r#"
app "ManagedRovingMenuBrowser" {
  import { FocusInput, FocusReply } from "./libraries/ui/focus.wodget";
  layout workspace;
  capability focus_input mutation(FocusInput) -> FocusReply;
  actor main {
    uses focus_input;
    ref item0: element_ref<focusable>;
    ref item1: element_ref<focusable>;
    state active_idx: number = 0;
    state chosen: text = "";
    action pick(val: text) { set chosen = val; }
    action nav(key: text) concurrency latest lifetime actor {
      if (key == "ArrowDown") {
        set active_idx = 1;
        let ok_down = await focus_input(FocusInput { target: item1, prevent_scroll: true });
      }
      if (key == "ArrowUp") {
        set active_idx = 0;
        let ok_up = await focus_input(FocusInput { target: item0, prevent_scroll: true });
      }
      if (key == "Enter" || key == " ") {
        if (active_idx == 0) { set chosen = "a"; } else { set chosen = "b"; }
      }
    }
    view {
      <section>
        <h1>Managed Roving Menu</h1>
        <div role="menu" aria-label="Actions" on:keydown={nav(event.key)}>
          <div class="m0" ref={item0} role="menuitem" tabindex={if active_idx == 0 then 0 else -1} on:click={pick("a")}>Option A</div>
          <div class="m1" ref={item1} role="menuitem" tabindex={if active_idx == 1 then 0 else -1} on:click={pick("b")}>Option B</div>
        </div>
        <p class="chosen-val">{chosen}</p>
      </section>
    }
  }
}
"#;
    let tmp_app = repo_root.join(".tmp_p1_03_roving_menu_browser.wodget");
    fs::write(&tmp_app, src).unwrap();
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
        "actors": { "main": { "reads": [], "uses": ["focus_input"] } }
    }))
    .unwrap();

    let checked = linked
        .check_profile_with_options(
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: false,
                require_wcag_aa: true,
            },
        )
        .expect("real-focus managed roving menu must pass strict WCAG AA");
    let artifacts = web::emit(&checked);

    run_browser_viewport(
        &artifacts,
        r#"
const q=s=>document.querySelector(s),pause=ms=>new Promise(r=>setTimeout(r,ms));
const wait=async f=>{for(let i=0;i<200;i++){if(f())return;await pause(25);}throw Error('roving menu timeout');};
const key=async k=>{document.documentElement.dataset.testKey=k;await wait(()=>!document.documentElement.dataset.testKey);await pause(50);};
await wait(()=>q('.m0')&&q('.m1'));
const m0=q('.m0'), m1=q('.m1');
m0.focus();
expect(document.activeElement===m0,'initial focus on Option A');
await key('ArrowDown');
await wait(()=>document.activeElement===m1);
expect(m1.tabIndex===0&&m0.tabIndex===-1,'roving tabindex updated after ArrowDown');
await key('Enter');
await wait(()=>q('.chosen-val').textContent.trim()==='b');
expect(q('.chosen-val').textContent.trim()==='b','Enter activated Option B via keyboard');
await key('ArrowUp');
await wait(()=>document.activeElement===m0);
expect(m0.tabIndex===0&&m1.tabIndex===-1,'ArrowUp restored real DOM focus to Option A');
"#,
        (1024, 768),
        false,
    );
}

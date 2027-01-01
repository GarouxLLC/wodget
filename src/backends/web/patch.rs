//! Prepare patches without mutating retained DOM. Commit failures recover at the actor view boundary.
pub(crate) const SOURCE: &str = concat!(include_str!("move_child.mjs"), include_str!("patch.mjs"));

const SVG_VALIDATOR_SOURCE: &str = r#"const SVG_NS='http://www.w3.org/2000/svg';
const SVG_NUM_RE=/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;
const SVG_HEX_RE=/^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const SVG_UDEC_RE=/^(?:\d+(?:\.\d+)?|\.\d+)$/;
const SVG_WSP_RE=/[ \t\r\n]/;
const SVG_DOMINANT_BASELINES=new Set(['auto','middle','central','hanging','alphabetic','text-before-edge','text-after-edge']);
const SVG_TEXT_ANCHORS=new Set(['start','middle','end']);
const SVG_POINTER_EVENTS=new Set(['none','auto','visiblePainted','fill','stroke','all']);
const SVG_NUM_FINITE=new Set(['width','height','cx','cy','r','x','y','x1','x2','y1','y2','fx','fy','dx','dy','stroke-width','stroke-dashoffset']);
const SVG_NUM_NONNEG=new Set(['rx','ry']);
const SVG_NUM_UNIT=new Set(['opacity','fill-opacity','stroke-opacity','offset','stop-opacity']);
function svgParseNum(s){if(!SVG_NUM_RE.test(s))return null;const n=Number(s);return Number.isFinite(n)?n:null;}
function svgNumList(s){
 let i=0,len=s.length;const out=[];
 while(i<len&&SVG_WSP_RE.test(s[i]))i++;
 while(i<len){
  const start=i;
  while(i<len&&!SVG_WSP_RE.test(s[i])&&s[i]!==',')i++;
  if(i===start)return null;
  const n=svgParseNum(s.slice(start,i));if(n===null)return null;
  out.push(n);
  while(i<len&&SVG_WSP_RE.test(s[i]))i++;
  if(i<len&&s[i]===','){i++;while(i<len&&SVG_WSP_RE.test(s[i]))i++;if(i===len)return null;}
 }
 return out;
}
function svgValidPaint(s){
 if(typeof s!=='string'||s.length>__IFC_LIMIT_attribute_bytes__)return false;
 if(s==='none'||s==='currentColor'||s==='transparent'||SVG_HEX_RE.test(s))return true;
 const open=s.indexOf('(');if(open<3||!s.endsWith(')'))return false;
 const fn=s.slice(0,open);if(!['rgb','rgba','hsl','hsla'].includes(fn))return false;
 const args=s.slice(open+1,-1),comma=args.includes(',');
 let parts;
 if(comma){if(args.includes('/'))return false;parts=args.split(',').map(p=>p.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,''));}
 else{const groups=args.split('/');if(groups.length>2)return false;const head=groups[0].replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,'');parts=head?head.split(/[ \t\r\n]+/):[];if(parts.length!==3)return false;if(groups.length===2)parts.push(groups[1].replace(/^[ \t\r\n]+|[ \t\r\n]+$/g,''));}
 if(parts.length<3||parts.length>4)return false;
 const isRgb=fn.startsWith('rgb'),isHsl=fn.startsWith('hsl');
 if(comma&&isRgb){const p0=parts[0].endsWith('%');if(parts[1].endsWith('%')!==p0||parts[2].endsWith('%')!==p0)return false;}
 for(let i=0;i<parts.length;i++){
  const p=parts[i],pct=p.endsWith('%');
  if(isHsl&&i<3&&((i===0&&pct)||(i>0&&!pct)))return false;
  const tok=isHsl&&i===0&&p.endsWith('deg')?p.slice(0,-3):pct?p.slice(0,-1):p;
  if(!SVG_UDEC_RE.test(tok))return false;
  const n=Number(tok),max=pct?100:i===3?1:isHsl?(i===0?360:0):255;
  if(!Number.isFinite(n)||n<0||n>max)return false;
 }
 return true;
}
function svgValidTransform(s){
 if(typeof s!=='string'||s.length>__IFC_LIMIT_attribute_bytes__)return false;
 let i=0,len=s.length,ops=0;
 while(i<len&&SVG_WSP_RE.test(s[i]))i++;
 while(i<len){
  const ns=i;while(i<len&&/[A-Za-z]/.test(s[i]))i++;
  const fn=s.slice(ns,i);
  if(!['translate','rotate','scale','skewX','skewY','matrix'].includes(fn))return false;
  if(i>=len||s[i]!=='(')return false;
  i++;const as=i;
  while(i<len&&s[i]!==')'){if(s[i]==='(')return false;i++;}
  if(i>=len||s[i]!==')')return false;
  const nums=svgNumList(s.slice(as,i));if(!nums)return false;
  i++;
  const k=nums.length;
  const ok=fn==='translate'||fn==='scale'?k===1||k===2:fn==='rotate'?k===1||k===3:fn==='skewX'||fn==='skewY'?k===1:k===6;
  if(!ok||++ops>8)return false;
  while(i<len&&SVG_WSP_RE.test(s[i]))i++;
  if(i<len&&s[i]===','){i++;while(i<len&&SVG_WSP_RE.test(s[i]))i++;if(i===len)return false;}
 }
 return true;
}
function svgScanPathNum(s,start){
 let i=start,len=s.length;
 if(i<len&&(s[i]==='+'||s[i]==='-'))i++;
 const is=i;while(i<len&&s[i]>='0'&&s[i]<='9')i++;
 const id=i-is;let fd=0;
 if(i<len&&s[i]==='.'){i++;const fs=i;while(i<len&&s[i]>='0'&&s[i]<='9')i++;fd=i-fs;}
 if(id===0&&fd===0)return -1;
 if(i<len&&(s[i]==='e'||s[i]==='E')){i++;if(i<len&&(s[i]==='+'||s[i]==='-'))i++;const es=i;while(i<len&&s[i]>='0'&&s[i]<='9')i++;if(i===es)return -1;}
 const n=Number(s.slice(start,i));
 return Number.isFinite(n)?i:-1;
}
function svgValidPath(s){
 if(typeof s!=='string'||s.length>__IFC_LIMIT_attribute_bytes__)return false;
 let i=0,len=s.length;
 while(i<len&&SVG_WSP_RE.test(s[i]))i++;
 if(i===len)return true;
 let first=true;
 while(i<len){
  const c=s[i];
  if(first){if(c!=='M'&&c!=='m')return false;first=false;}
  else if(!'MmLlHhVvCcSsQqTtAaZz'.includes(c))return false;
  i++;
  const arity=c==='Z'||c==='z'?0:c==='H'||c==='h'||c==='V'||c==='v'?1:c==='M'||c==='m'||c==='L'||c==='l'||c==='T'||c==='t'?2:c==='S'||c==='s'||c==='Q'||c==='q'?4:c==='C'||c==='c'?6:7;
  if(arity===0){while(i<len&&SVG_WSP_RE.test(s[i]))i++;continue;}
  let count=0;
  while(true){
   while(i<len&&SVG_WSP_RE.test(s[i]))i++;
   let comma=false;
   if(count>0&&i<len&&s[i]===','){comma=true;i++;while(i<len&&SVG_WSP_RE.test(s[i]))i++;}
   if(i===len){if(comma)return false;break;}
   if(!comma&&/[A-Za-z]/.test(s[i]))break;
   const pos=count%arity;
   if((c==='A'||c==='a')&&(pos===3||pos===4)){if(s[i]!=='0'&&s[i]!=='1')return false;i++;}
   else{const next=svgScanPathNum(s,i);if(next<0)return false;i=next;}
   count++;
  }
  if(count===0||count%arity!==0)return false;
 }
 return true;
}
function validateSvgAttr(name,value){
 if(SVG_NUM_NONNEG.has(name)){if(typeof value!=='number'||!Number.isFinite(value)||value<0)fail('VALUE_REJECTED');return;}
 if(SVG_NUM_UNIT.has(name)){if(typeof value!=='number'||!Number.isFinite(value)||value<0||value>1)fail('VALUE_REJECTED');return;}
 if(SVG_NUM_FINITE.has(name)){if(typeof value!=='number'||!Number.isFinite(value))fail('VALUE_REJECTED');return;}
 if(name==='viewBox'){if(typeof value!=='string'||value.length>__IFC_LIMIT_attribute_bytes__)fail('VALUE_REJECTED');const nums=svgNumList(value);if(!nums||nums.length!==4||nums[2]<0||nums[3]<0)fail('VALUE_REJECTED');return;}
 if(name==='d'){if(!svgValidPath(value))fail('VALUE_REJECTED');return;}
 if(name==='points'){if(typeof value!=='string'||value.length>__IFC_LIMIT_attribute_bytes__)fail('VALUE_REJECTED');const nums=svgNumList(value);if(!nums||nums.length%2!==0)fail('VALUE_REJECTED');return;}
 if(name==='stroke-dasharray'){if(typeof value!=='string'||value.length>__IFC_LIMIT_attribute_bytes__)fail('VALUE_REJECTED');if(value!=='none'){const nums=svgNumList(value);if(!nums||nums.length<1||nums.length>32||nums.some(v=>v<0))fail('VALUE_REJECTED');}return;}
 if(name==='fill'||name==='stroke'||name==='stop-color'){if(!svgValidPaint(value))fail('VALUE_REJECTED');return;}
 if(name==='transform'){if(!svgValidTransform(value))fail('VALUE_REJECTED');return;}
 if(name==='dominant-baseline'){if(typeof value!=='string'||!SVG_DOMINANT_BASELINES.has(value))fail('VALUE_REJECTED');return;}
 if(name==='text-anchor'){if(typeof value!=='string'||!SVG_TEXT_ANCHORS.has(value))fail('VALUE_REJECTED');return;}
 if(name==='pointer-events'){if(typeof value!=='string'||!SVG_POINTER_EVENTS.has(value))fail('VALUE_REJECTED');return;}
 if(name==='clip-path'||name==='marker-start'||name==='marker-mid'||name==='marker-end')fail('VALUE_REJECTED');
}"#;

fn nodes_have_svg(nodes: &[crate::ir::Node]) -> bool {
    nodes.iter().any(|n| match n {
        crate::ir::Node::Element { tag, children, .. } => {
            super::admission::svg_tag(tag) || nodes_have_svg(children)
        }
        crate::ir::Node::Fragment { children, .. }
        | crate::ir::Node::Scope { children, .. }
        | crate::ir::Node::Each { children, .. } => nodes_have_svg(children),
        crate::ir::Node::Slot { fallback, .. } => nodes_have_svg(fallback),
        crate::ir::Node::If { yes, no, .. } => nodes_have_svg(yes) || nodes_have_svg(no),
        _ => false,
    })
}

pub(super) fn has_svg(program: &crate::ir::Program) -> bool {
    program
        .actors
        .iter()
        .any(|a| a.all_views().any(nodes_have_svg))
}

/// Feature-gate SVG presentation runtime helpers so non-SVG bundles stay byte-stable.
pub(super) fn svg_runtime(program: &crate::ir::Program, mut source: String) -> String {
    if !has_svg(program) {
        return source;
    }
    let prepare_with_validator = format!("{SVG_VALIDATOR_SOURCE}\nfunction prepareUpdate(a,r,v){{");
    let edits = [
        (
            "const svg=['svg','g','circle','rect','line','path','text','polyline','polygon'].includes(n.tag);",
            "const svg=['svg','g','circle','rect','line','path','text','polyline','polygon','ellipse','tspan','defs','linearGradient','radialGradient','stop','clipPath','marker'].includes(n.tag);",
        ),
        (
            "const scoped=['id','for','aria-labelledby','aria-describedby'].includes(name);el.setAttribute(name,scoped?value.split(/\\s+/).map(id=>localId(a,id,scope)).join(' '):value);",
            "const scoped=['id','for','aria-labelledby','aria-describedby'].includes(name);const urlRef=svg&&['fill','stroke','clip-path','marker-start','marker-mid','marker-end'].includes(name)?/^url\\(#([A-Za-z_][A-Za-z0-9_-]*)\\)$/.exec(value):null;el.setAttribute(name,scoped?value.split(/\\s+/).map(id=>localId(a,id,scope)).join(' '):urlRef?'url(#'+localId(a,urlRef[1],scope)+')':value);",
        ),
        (
            "function prepareUpdate(a,r,v){",
            prepare_with_validator.as_str(),
        ),
        (
            "const commits=r.children.map(c=>prepareUpdate(a,c,v));",
            "if(r.el.namespaceURI===SVG_NS)for(const [name,slot]of Object.entries(n.dynamic))validateSvgAttr(name,v[slot]);\n const commits=r.children.map(c=>prepareUpdate(a,c,v));",
        ),
    ];
    for (old, new) in edits {
        assert_eq!(
            source.matches(old).count(),
            1,
            "SVG runtime hook changed: {old}"
        );
        source = source.replacen(old, new, 1);
    }
    source
}

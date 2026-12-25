//! Native descriptor preparation is pure; property application is a commit effect.
pub(crate) const SOURCE: &str = r#"
const uix=program.features.profile==='web-uix-1';
let nativeFocusDepth=0;
function nativeValidationFocus(a,el){
 // Host validation navigation must not turn private validity into author
 // focus/blur effects, including effects in a different actor.
 if(focusManaged(a)){
   if(a.focusPending||a.focusCommitting||a.focusRecovering)return;
   try{if(!focusHostEligible(a,el))return;}catch{if(a.root)a.root.dataset.referenceDiagnostic='validation_focus_failed';return;}
 }
 nativeFocusDepth++;try{el?.focus();}finally{nativeFocusDepth--;}
}
const nativeBooleans=new Set(['hidden','inert','disabled','required','readonly','open','indeterminate','multiple']);
const nativeRecords=new WeakMap(),nativeOptionKeys=new WeakMap();
function nativeComposing(el,event){return !!(event.isComposing||controlStates.get(el)?.composing||controlStates.get(event.target)?.composing);}
function nativeAttribute(el,name,value){
 if(!uix)return false;
 if(name.startsWith('native:'))return true;
 if(name==='group'||name==='option')return true;
 if(name==='indeterminate'){el.indeterminate=value===true||value==='true';return true;}
 if(nativeBooleans.has(name)){el.toggleAttribute(name,value===true||value==='true');return true;}
 return false;
}
function nativeBlocked(el){return uix&&!!(el.closest('[inert],[hidden]')||el.matches(':disabled'));}
function nativeFormValidation(form){
 const issues=[];let first=null;
 for(const [index,el]of Array.from(form.elements).entries()){
  if(!el.isConnected||!form.contains(el)||el.form!==form||el.matches(':disabled'))continue;
  const c=controlStates.get(el),validity=el.validity;
  const tooShort=el.willValidate&&typeof el.value==='string'&&el.value.length>0&&el.minLength>=0&&el.value.length<el.minLength;
  const code=c?.composing?'composing':c?.invalid?'invalid_draft':tooShort?'tooShort':el.willValidate&&!validity.valid?['valueMissing','typeMismatch','tooLong','tooShort','rangeUnderflow','rangeOverflow','stepMismatch','badInput','customError'].find(k=>validity[k])||'invalid':null;
  if(code){issues.push({index,code});if(!first&&!nativeBlocked(el)&&typeof el.focus==='function')first=el;}
 }
 return {issues,first};
}
function nativeRole(tag,attrs){
 const type=attrs.type||'text',key=tag==='input'?'input:'+(['text','search','email','password','tel','url'].includes(type)?'text':type):tag;
 return attrs.role||(tag==='select'&&(attrs.multiple===true||attrs.multiple==='true')?'listbox':null)||program.nativeAria.roles[key]?.[0]||'generic';
}
function nativeAria(tag,attrs,ancestors){
 const role=nativeRole(tag,attrs);
 const live={status:'polite',log:'polite',alert:'assertive'}[role];
 if(live&&Object.hasOwn(attrs,'aria-live')&&attrs['aria-live']!==live)fail('UIX_ARIA_LIVE');
 if(tag==='select'&&(attrs.multiple===true||attrs.multiple==='true')&&role!=='listbox')fail('UIX_ARIA_ROLE');
 for(const [name,roles]of Object.entries(program.nativeAria.states))if(Object.hasOwn(attrs,name)&&!roles.includes(role))fail('UIX_ARIA_STATE');
 if(attrs['aria-checked']==='mixed'&&!['checkbox','menuitemcheckbox'].includes(role))fail('UIX_ARIA_STATE');
 for(const name of ['aria-rowcount','aria-colcount','aria-rowindex','aria-colindex','aria-setsize','aria-posinset'])if(Object.hasOwn(attrs,name)){
  const value=Number(attrs[name]);if(!Number.isSafeInteger(value)||value<1&&!(value===-1&&['aria-rowcount','aria-colcount','aria-setsize'].includes(name)))fail('UIX_ARIA_BOUNDS');
 }
 const min=attrs['aria-valuemin'],max=attrs['aria-valuemax'],now=attrs['aria-valuenow'];
 if(min!==undefined&&max!==undefined&&Number(min)>Number(max)||now!==undefined&&(min!==undefined&&Number(now)<Number(min)||max!==undefined&&Number(now)>Number(max)))fail('UIX_ARIA_BOUNDS');
 const owners={tab:['tablist'],option:['listbox','combobox'],row:['grid','table','rowgroup'],rowgroup:['grid','table'],gridcell:['row'],columnheader:['row'],rowheader:['row'],menuitem:['menu','menubar'],menuitemcheckbox:['menu','menubar'],menuitemradio:['menu','menubar']};
 if(owners[role]&&!ancestors.some(owner=>owners[role].includes(owner)))fail('UIX_ARIA_RELATIONSHIP');
 return role;
}
const rangePlans=new WeakMap();
const nativeNodeIds=new WeakMap();let nextNativeNode=0;
function nativeNodeId(n){if(!nativeNodeIds.has(n))nativeNodeIds.set(n,++nextNativeNode);return nativeNodeIds.get(n);}
function rangePlan(n){
 if(!n.attrs['native:range'])return null;
 let plan=rangePlans.get(n);if(!plan){const p=JSON.parse(n.attrs['native:range']);plan={...p,min:BigInt(p.min),step:BigInt(p.step)};rangePlans.set(n,plan);}return plan;
}
function rangePoint(p,i){return Number(String(p.min+p.step*BigInt(i))+'e-'+p.scale);}
function rangeNearest(p,value){
 if(!Number.isFinite(value))fail('UIX_RANGE');
 let low=0,high=p.last;
 while(low<high){const mid=Math.floor((low+high)/2);if(rangePoint(p,mid)<value)low=mid+1;else high=mid;}
 const previous=Math.max(0,low-1),above=rangePoint(p,low),below=rangePoint(p,previous);
 const midpoint=Number(String((2n*p.min+p.step*BigInt(low+previous))*5n)+'e-'+(p.scale+1));
 return value<midpoint?below:above;
}
function nativeChildren(nodes,v,context){
 const out=[];
 for(const n of nodes){
  if(n.kind==='scope')out.push(...nativeChildren(n.children,n.slot===undefined?v:v[n.slot][1],n.slot===undefined?context:{...context,component:v[n.slot][0]}));
  else if(n.kind==='fragment')out.push(...nativeChildren(n.children,v,{...context,component:JSON.stringify([context.component,n.id,context.rows])}));
  else if(n.kind==='if'){const [branch,child]=v[n.slot];out.push(...nativeChildren(branch?n.yes:n.no,child,context));}
  else if(n.kind==='each')for(const [key,child]of v[n.slot])out.push(...nativeChildren(n.body,child,{...context,rows:[...context.rows,key]}));
  else if(n.kind!=='text'||String(v[n.slot]).trim())out.push([n,v,context]);
 }
 return out;
}
function nativeOptions(nodes,v,context){
 const options=[];
 for(const [n,values,ctx]of nativeChildren(nodes,v,context)){
  if(n.tag==='option')options.push(n.dynamic.value===undefined?n.attrs.value:values[n.dynamic.value]);
  else if(n.tag==='optgroup')options.push(...nativeOptions(n.children,values,ctx));
 }
 return options;
}
function nativePlan(nodes,v,parent=null,interactive=false,context={component:'actor',form:'root',rows:[],roles:[]},groups=new Map()){
 if(!uix)return;
 const children=nativeChildren(nodes,v,context);let summaries=0,legends=0;
 for(let index=0;index<children.length;index++){
  const [n,v,context]=children[index];
  if(n.kind!=='element'){if(['select','optgroup'].includes(parent)||interactive&&n.kind==='host')fail('UIX_CONTENT');continue;}
  if(n.tag==='summary'&&(parent!=='details'||index!==0||++summaries>1))fail('UIX_CONTENT');
  if(n.tag==='legend'&&(parent!=='fieldset'||index!==0||++legends>1))fail('UIX_CONTENT');
  if(n.tag==='option'&&!['select','optgroup'].includes(parent)||n.tag==='optgroup'&&parent!=='select')fail('UIX_CONTENT');
  if(parent==='select'&&!['option','optgroup'].includes(n.tag)||parent==='optgroup'&&n.tag!=='option')fail('UIX_CONTENT');
  if(interactive&&(['button','input','select','textarea','a','summary','details','dialog'].includes(n.tag)||Object.keys(n.events).some(name=>n.tag!=='img'||!['load','error'].includes(name))||['tabindex','focus-on-mount','autofocus'].some(name=>n.attrs[name]!==undefined||n.dynamic[name]!==undefined)))fail('UIX_CONTENT');
  const attrs={...n.attrs};for(const [name,slot]of Object.entries(n.dynamic))attrs[name]=v[slot];
  if(attrs.tabindex!==undefined&&![0,-1,'0','-1'].includes(attrs.tabindex))fail('UIX_TABINDEX');
  const model=n.binding?v[n.binding.slot]:attrs.value;
  if(n.tag==='input'&&['date','time','datetime-local','month','week'].includes(attrs.type)&&!nativeDateValid(attrs.type,model))fail('UIX_NATIVE_VALUE');
  if(['input','textarea'].includes(n.tag)&&typeof model==='string'&&attrs.maxlength!==undefined&&model.length>Number(attrs.maxlength))fail('UIX_BOUNDS');
  const role=nativeAria(n.tag,attrs,context.roles);
  if(n.tag==='select'){
   const b=n.binding||{type:'text',slot:n.dynamic.value},list=!!b.type.list,keyType=b.type.list||b.type,keys=nativeOptions(n.children,v,context).map(key=>typed(key,keyType));
   if(new Set(keys).size!==keys.length)fail('UIX_SELECTION');
   if(list){const selected=v[b.slot];if(new Set(selected).size!==selected.length||!(attrs.multiple===true||attrs.multiple==='true')&&selected.length>1)fail('UIX_SELECTION');}
  }
  if(n.tag==='input'&&attrs.type==='radio'){
   const key=JSON.stringify([context.component,context.form,attrs.group]),b=n.binding;
   let group=groups.get(key);if(!group){group={state:b.state,type:JSON.stringify(b.type),options:new Set()};groups.set(key,group);}
   if(group.state!==b.state||group.type!==JSON.stringify(b.type)||group.options.has(attrs.option))fail('UIX_SELECTION');
   group.options.add(attrs.option);
  }
  const range=rangePlan(n);
  if(range){const value=n.binding?v[n.binding.slot]:attrs.value;if(rangeNearest(range,value)!==value)fail('UIX_RANGE');}
  if(n.tag==='progress'){
   const max=Number(attrs.max??1),value=attrs.value===undefined?null:Number(attrs.value);
   if(!Number.isFinite(max)||max<=0||value!==null&&(!Number.isFinite(value)||value<0||value>max))fail('UIX_BOUNDS');
  }
  if(n.tag==='meter'){
   const min=Number(attrs.min??0),max=Number(attrs.max??1),value=Number(attrs.value),low=Number(attrs.low??min),high=Number(attrs.high??max),optimum=Number(attrs.optimum??(min/2+max/2));
   if(![min,max,value,low,high,optimum].every(Number.isFinite)||min>=max||value<min||value>max||low<min||high>max||low>high||optimum<min||optimum>max)fail('UIX_BOUNDS');
  }
  nativePlan(n.children,v,n.tag,interactive||['button','option'].includes(n.tag)||role==='option',{...context,roles:[...context.roles,role],form:n.tag==='form'?JSON.stringify([nativeNodeId(n),context.rows]):context.form},groups);
 }
}
function nativeSync(a){
 if(!uix)return;
 const groups=new Map(),roots=actorRoots(a);
 for(const [si,root]of roots.entries())for(const el of root.querySelectorAll('input[type=radio]')){
  const c=controlStates.get(el),r=c?.record;if(!r)continue;
  const scopePrefix=a.roots?'s'+si+'-':'';
  const name='lab-radio-'+scopePrefix+r.lifetime.nativeComponent+'-'+r.lifetime.nativeForm+'-'+r.n.attrs.group;
  el.name=name;let group=groups.get(name);if(!group){group=[];groups.set(name,group);}group.push(r);
 }
 for(const group of groups.values()){
  const selected=group[0].v[group[0].n.binding.slot];
  const found=selected!==null&&group.some(r=>r.v[r.n.dynamic.option]===selected);
  for(const r of group){const c=controlStates.get(r.el);c.model=selected;c.option=r.v[r.n.dynamic.option];r.el.checked=found&&c.option===selected;r.el.dataset.selectionMissing=String(selected!==null&&!found);}
 }
 for(const root of roots)for(const el of root.querySelectorAll('select')){
  const r=nativeRecords.get(el);if(!r)continue;const b=r.n.binding||{type:'text',slot:r.n.dynamic.value};
  const value=r.v[b.slot],list=!!b.type.list,selected=list?value:[value],keys=[];
  for(const [i,option]of Array.from(el.options).entries()){
   const o=nativeRecords.get(option);if(!o)fail('UIX_SELECTION');
   const key=o.n.dynamic.value===undefined?o.n.attrs.value:o.v[o.n.dynamic.value];
   keys.push(key);nativeOptionKeys.set(option,key);option.value=!el.multiple&&i===0&&key===''&&option.parentElement===el?'':String(i);option.selected=selected.includes(key);
  }
  if(!el.multiple&&!selected.some(key=>keys.includes(key)))el.selectedIndex=-1;
  const missing=selected.some(key=>!keys.includes(key));el.dataset.selectionMissing=String(missing);el.setCustomValidity(missing&&el.required?'selection_missing':'');
  controlStates.get(el).model=value;
 }
}
"#;

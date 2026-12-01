//! Web implementation of the deterministic form transitions; IO stays elsewhere.
pub const SOURCE: &str = r#"
let nextFormOwner=0;
function formInitial(draft,owner=++nextFormOwner,epoch=0){const flags={},versions={};for(const k of Object.keys(draft)){flags[k]=false;versions[k]=0;}return {draft,baseline:draft,dirty:false,dirty_fields:{...flags},touched:{...flags},submitted:false,generation:0,baseline_generation:0,owner,epoch,versions,accepted:-1,server_issues:[]};}
function formInitValue(v,t){return t.form?typed(formInitial(v.draft),t):typed(v,t);}
function formShape(v,t,depth,budget){
 const inner=t.form||t.submission||t.issue||t.flags,fields=program.records[inner.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('VALUE_REJECTED');
 function record(types){if(Object.keys(v).length!==Object.keys(types).length)fail('VALUE_REJECTED');const out={};for(const[k,ty]of Object.entries(types))out[k]=typed(own(v,k),ty,depth+1,budget);return harden(out);}
 if(t.issue){const out=record({field:{option:'text'},code:'text',message:'text'});if(out.field!==null&&!Object.hasOwn(fields,out.field)||!['required','invalid','conflict','server'].includes(out.code))fail('VALUE_REJECTED');return out;}
 if(t.flags)return record(Object.fromEntries(Object.keys(fields).map(k=>[k,'bool'])));
 const types={draft:inner,baseline:inner,generation:'number',owner:'number',epoch:'number',versions:'number'};
 if(t.form)Object.assign(types,{dirty:'bool',dirty_fields:{flags:inner},touched:{flags:inner},submitted:'bool',baseline_generation:'number',accepted:'number',server_issues:{list:{issue:inner}}});
 if(Object.keys(v).length!==Object.keys(types).length)fail('VALUE_REJECTED');const out={};
 for(const[k,ty]of Object.entries(types)){if(k==='versions'){const versions=own(v,k);if(!versions||Object.keys(versions).length!==Object.keys(fields).length)fail('VALUE_REJECTED');out[k]={};for(const f of Object.keys(fields)){const n=own(versions,f);if(!Number.isSafeInteger(n)||n<0)fail('VALUE_REJECTED');out[k][f]=n;}}else out[k]=typed(own(v,k),ty,depth+1,budget);}
 for(const k of ['generation','owner','epoch',...(t.form?['baseline_generation','accepted']:[])])if(!Number.isSafeInteger(out[k])||out[k]<(k==='accepted'?-1:0))fail('VALUE_REJECTED');
 return harden(out);
}
function formValueKey(value){return JSON.stringify(value,(_key,v)=>typeof contentBranded==='function'&&contentBranded(v)?contentStore.snapshot(v):v);}
function formRecompute(f){const dirty_fields={};for(const k of Object.keys(f.draft))dirty_fields[k]=formValueKey(f.draft[k])!==formValueKey(f.baseline[k]);return {...f,dirty_fields,dirty:Object.values(dirty_fields).some(Boolean)};}
function formEdit(f,k,v){if(!Object.hasOwn(f.draft,k))fail('STATE_DENIED');return formRecompute({...f,generation:f.generation+1,versions:{...f.versions,[k]:f.generation+1},draft:{...f.draft,[k]:v},server_issues:[]});}
function formOp(name,t,...args){return formOpActor(null,name,t,...args);}
function formOpActor(actor,name,t,...args){
 const check=(v,type)=>typed(v,type,0,{n:0,actor});
 const f=args[0],inner=t.form||t, ticket=args[1];let out;
 if(name==='form_capture')return check({draft:f.draft,baseline:f.baseline,generation:f.generation,owner:f.owner,epoch:f.epoch,versions:f.versions},{submission:inner});
 if(name==='field_issue'||name==='server_issue'||name==='form_issue'){const generic=name==='form_issue',field=generic?null:args[1],offset=generic?1:2;return check({field:field!==null&&Object.hasOwn(program.records[inner.record],field)?field:null,code:args[offset],message:args[offset+1]},{issue:inner});}
 if(name==='form_issues')return check([...args[1],...f.server_issues],{list:{issue:inner}});
 if(name==='form_reset')out=formInitial(args[1],f.owner,f.epoch+1);
 if(name==='form_refresh')out=f.dirty||args[2]===true?f:formInitial(args[1],f.owner,f.epoch+1);
 if(name==='form_touch')out={...f,touched:{...f.touched,[args[1]]:true}};
 if(name==='form_submit')out={...f,submitted:true,touched:Object.fromEntries(Object.keys(f.touched).map(k=>[k,true]))};
 if(name==='form_accept'||name==='form_errors'){
   if(ticket.owner!==f.owner||ticket.epoch!==f.epoch||ticket.generation<=f.accepted)return f;
   if(name==='form_errors')out=ticket.generation===f.generation?{...f,server_issues:args[2]}:f;
   else {const canonical=check(args[2],inner),draft={...f.draft};for(const k of Object.keys(draft))if(f.versions[k]===ticket.versions[k])draft[k]=canonical[k];out=formRecompute({...f,draft,baseline:canonical,baseline_generation:f.baseline_generation+1,accepted:ticket.generation,submitted:false,server_issues:[]});}
 }
 if(!out)fail('TYPE_DENIED');return check(out,t);
}
"#;

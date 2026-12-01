pub(crate) const SOURCE: &str = r#"
const executions=new WeakMap(),dataVersions=new Map();
function version(a,key){return key.startsWith('data:')?(dataVersions.get(key)||0):(a.versions.get(key)||0);}
function changed(a,store,field,t){commits++;const key='data:'+store+'.'+field;dataVersions.set(key,(dataVersions.get(key)||0)+1);if(t&&executions.get(t).versions.has(key))executions.get(t).versions.set(key,version(a,key));for(const peer of actors.values())invalidate(peer,key);}
function current(a,t){
 if(!a.live||a.rendering)fail('EFFECT_PHASE_DENIED');
 const execution=executions.get(t);if(!execution||execution.actor!==a)fail('ACTION_DENIED');
 if(execution.cancelled||execution.owner&&!execution.owner.current()||[...execution.versions].some(([k,v])=>version(a,k)!==v))fail('STALE_ACTION');
}
function replaceState(fields,path,value,actor=null,retain=true){
 if(!Array.isArray(path)||!path.length||!Object.hasOwn(fields,path[0]))fail('STATE_DENIED');
 const field=fields[path[0]];
 const check=(v,t)=>typed(v,t,0,{n:0,actor});
 const assign=v=>{const next=check(v,field.type);if(retain)contentRetain(actor,field,next);field.value=next;};
 if(field.type.form&&path.length>1){if(path[1]!=='draft'||path.length<3)fail('STATE_DENIED');const draft={value:field.value.draft,type:field.type.form};replaceState({draft},['draft',...path.slice(2)],value,actor,false);assign(formEdit(field.value,path[2],draft.value[path[2]]));return;}
 function replace(old,type,i){if(i===path.length)return check(value,type);if(!type.record||!Object.hasOwn(program.records[type.record],path[i]))fail('STATE_DENIED');const out={...old};Object.defineProperty(out,path[i],{value:replace(old[path[i]],program.records[type.record][path[i]],i+1),enumerable:true,configurable:true,writable:true});return out;}
 assign(replace(field.value,field.type,1));
}
function setState(a,path,value){replaceState(a.config.state,path,value,a);const key="state:"+path[0];a.versions.set(key,version(a,key)+1);invalidate(a,key);
}

"#;

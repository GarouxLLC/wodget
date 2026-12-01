//! Instance cells use compiler use identities and keyed paths; actors own authority.
pub(crate) const SOURCE: &str = r#"
function instanceScope(a,id,path){
 if(!a.rendering||!a.nextInstances||!Object.hasOwn(a.config.scopeFields,id)||typeof path!=='string'||path.length>__IFC_LIMIT_scope_path_bytes__)fail('SCOPE_DENIED');
 if(!a.nextInstances.has(path)&&a.nextInstances.size>=__IFC_LIMIT_scope_instances__)fail('SCOPE_LIMIT');
 let instance=a.nextInstances.get(path)||a.instances.get(path);
 if(a.probing&&!instance)fail('SCOPE_DISPOSED');
 if(!instance){if(a.nextInstances.size>=__IFC_LIMIT_scope_instances__)fail('SCOPE_LIMIT');const state={};for(const [name,f]of Object.entries(a.config.scopeFields[id]))state[name]={type:f.type,value:formInitValue(f.value,f.type)};instance={id,path,state};a.nextInstances.set(path,instance);}
 if(instance.id!==id)fail('SCOPE_DENIED');a.nextInstances.set(path,instance);return path;
}
function instance(a,path){const value=(a.nextInstances||a.instances).get(path);if(!value)fail('SCOPE_DISPOSED');return value;}
function setScope(a,path,field,value){const cell=instance(a,path);replaceState(cell.state,field,value,a);const key='scope:'+path+':'+field[0];a.versions.set(key,version(a,key)+1);invalidate(a,'state:'+field[0]);return key;}
"#;

//! Accepted mutation results mark only admitted query families stale.
pub(crate) const SOURCE: &str = r#"
function mutationAccepted(op,result){
 const queries=new Set();
 for(const rule of op.invalidates)if(rule.when===null||result.tag===rule.when)for(const name of rule.queries)queries.add(name);
 if(!queries.size)return;
 for(const a of actors.values())if(a.live)for(const [name,cfg]of Object.entries(a.config.resources))if(cfg.kind==='query'&&queries.has(cfg.operation)){
   queryCacheDrop(a,name);a.resources[name].force=true;a.resources[name].invalidation++;a.dirtyResources.add(name);dirtyActors.add(a);
 }
 schedule();
}
"#;

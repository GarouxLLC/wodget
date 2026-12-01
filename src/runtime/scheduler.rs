//! Dependency-driven scheduling. The host owns rendering; resources own IO orchestration.
pub(crate) const SOURCE: &str = r#"
const dirtyActors=new Set();
function flushViews(){for(const a of [...dirtyActors]){if(a.live){try{flushResources(a);}catch(e){host.rejected(a,e.code||'RUNTIME_ERROR');}if(a.dirtyView){a.dirtyView=false;host.render(a);}}if(!a.dirtyResources.size&&!a.dirtyView)dirtyActors.delete(a);}}
function invalidate(a,key){
 if(!a.live)return;
 if(a.config.reactivity.view.includes(key))a.dirtyView=true;
 for(const [name,dependencies]of Object.entries(a.config.reactivity.resources))if(dependencies.includes(key))a.dirtyResources.add(name);
 if(a.dirtyView||a.dirtyResources.size)dirtyActors.add(a);
 schedule();
}
function schedule(){if(scheduled||!dirtyActors.size)return;scheduled=true;queueMicrotask(()=>{
 scheduled=false;const batch=[...dirtyActors];dirtyActors.clear();
 for(const a of batch){if(!a.live)continue;
 try{flushResources(a);}catch(e){host.rejected(a,e.code||'RUNTIME_ERROR');}
 if(a.dirtyView){a.dirtyView=false;host.render(a);}
 }
});}
"#;

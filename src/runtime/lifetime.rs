//! Host-independent ownership. Renderers attach cleanup without exposing their records.
pub(crate) const SOURCE: &str = r#"
let nextLifetime=0,nextExecution=0;
function initBehaviorScopes(a){a.behaviorGroups=new Map();a.behaviorActions=new Map();a.behaviorResources=new Map();for(const cfg of a.config.behaviorScopes){const group={cfg,owner:null,initial:new Map(cfg.states.map(n=>[n,structuredClone(a.config.state[n].value)]))};a.behaviorGroups.set(cfg.name,group);for(const n of cfg.actions)a.behaviorActions.set(n,group);for(const n of cfg.resources)a.behaviorResources.set(n,group);}}
function behaviorEnabled(a,name){const group=a.behaviorResources.get(name);return !group||!!group.owner?.live;}
function lifetime(parent=null){
 const scope={id:++nextLifetime,live:true,parent,children:new Set(),executions:new Set(),cleanup:new Set(),
  dispose(){if(!this.live)return [];this.live=false;const errors=[],attempt=f=>{try{f();}catch(e){errors.push(e);}};for(const child of [...this.children])errors.push(...child.dispose());for(const execution of [...this.executions])attempt(()=>execution.abort());for(const release of this.cleanup)attempt(release);this.cleanup.clear();this.children.clear();this.parent?.children.delete(this);return errors;}
 };if(parent){if(!parent.live)fail('SCOPE_DISPOSED');parent.children.add(scope);}return scope;
}
"#;

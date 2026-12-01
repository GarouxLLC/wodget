//! Accepted-view observations. Candidate planning is separate from queued action delivery.
use serde::Serialize;

pub const BINDING_ENTRIES: usize = crate::limits::DEFAULT.observation_binding_entries;
pub const BINDING_UNITS: usize = crate::limits::DEFAULT.observation_binding_units;
pub const ACTOR_ENTRIES: usize = crate::limits::DEFAULT.observation_actor_entries;
// Room for independent large control families, while both levels remain bounded.
pub const ACTOR_UNITS: usize = crate::limits::DEFAULT.observation_actor_units;
pub const BINDING_DELIVERIES: usize = crate::limits::DEFAULT.observation_binding_deliveries;
pub const ACTOR_DELIVERIES: usize = crate::limits::DEFAULT.observation_actor_deliveries;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Usage {
    pub entries: usize,
    /// JavaScript string length: structural encoding in UTF-16 code units.
    pub units: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Binding,
    Actor,
}

/// Pure reference decision; runtime snapshots and delivery are separate effects.
pub fn admit(binding: Usage, actor: Usage, incoming: Usage) -> Result<(), Limit> {
    if binding.entries.saturating_add(incoming.entries)
        > crate::limits::observation_binding_entries()
        || binding.units.saturating_add(incoming.units) > crate::limits::observation_binding_units()
    {
        return Err(Limit::Binding);
    }
    if actor.entries.saturating_add(incoming.entries) > crate::limits::observation_actor_entries()
        || actor.units.saturating_add(incoming.units) > crate::limits::observation_actor_units()
    {
        return Err(Limit::Actor);
    }
    Ok(())
}

pub(crate) fn emit() -> String {
    format!(
        "const observationLimits={{bindingEntries:{binding_entries},bindingUnits:{binding_units},actorEntries:{actor_entries},actorUnits:{actor_units},bindingDeliveries:{binding_deliveries},actorDeliveries:{actor_deliveries}}};\n{SOURCE}",
        binding_entries = crate::limits::observation_binding_entries(),
        binding_units = crate::limits::observation_binding_units(),
        actor_entries = crate::limits::observation_actor_entries(),
        actor_units = crate::limits::observation_actor_units(),
        binding_deliveries = crate::limits::observation_binding_deliveries(),
        actor_deliveries = crate::limits::observation_actor_deliveries(),
    )
}
const SOURCE: &str = r#"
function observationCapacity(binding,actor,incoming){
 if(binding.entries+incoming.entries>observationLimits.bindingEntries||binding.units+incoming.units>observationLimits.bindingUnits)return 'binding';
 if(actor.entries+incoming.entries>observationLimits.actorEntries||actor.units+incoming.units>observationLimits.actorUnits)return 'actor';
 return null;
}
function prepareObservations(a){
 if(!uix||a.observationBlocked)return [];
 const plans=[];
 function visit(records){for(const r of records){
  const binding=r.n.events?.observe;
  if(binding&&!r.observationBlocked){
   const captures=binding.captures.map(i=>r.v[i]);
   const raw=a.instance.events[binding.evaluator](binding.reads_payload?harden({}):null,harden(captures)),parameters=a.config.actions[binding.action];
   if(!Array.isArray(raw)||!parameters||raw.length!==parameters.length)fail('TYPE_DENIED');
   const args=raw.map((value,index)=>typedLocal(a,value,parameters[index].ty));
   const snapshot=localSnapshot(args);
   if(snapshot!==r.observationSnapshot)plans.push({r,binding,args,snapshot,units:snapshot.length});
  }
  if(r.children)visit(r.children);
 }}
 visit(a.tree);return plans;
}
function observationLimit(a){
 a.observationBlocked=true;a.observationQueue=[];a.observationUnits=0;
 a.root.dataset.observationError='OBSERVER_LIMIT';setStatus(a,'Rejected: OBSERVER_LIMIT');
}
function observationBindingLimit(a,r){
 r.observationBlocked=true;r.observationEntries=0;r.observationUnits=0;
 a.observationQueue=(a.observationQueue||[]).filter(p=>{if(p.r!==r)return true;a.observationUnits-=p.units;return false;});
 r.el.dataset.observationError='OBSERVER_LIMIT';a.root.dataset.observationError='OBSERVER_LIMIT';setStatus(a,'Rejected: OBSERVER_LIMIT');
}
function publishObservations(a,plans){
 if(!plans.length||a.observationBlocked)return;
 a.observationQueue??=[];a.observationUnits??=0;
 for(const p of plans){
  if(p.r.observationBlocked)continue;
  const bound={entries:p.r.observationEntries||0,units:p.r.observationUnits||0},limit=observationCapacity(bound,{entries:a.observationQueue.length,units:a.observationUnits},{entries:1,units:p.units});
  if(limit==='binding'){observationBindingLimit(a,p.r);continue;}
  if(limit==='actor'){observationLimit(a);return;}
  p.r.observationEntries=bound.entries+1;p.r.observationUnits=bound.units+p.units;
  p.r.observationSnapshot=p.snapshot;a.observationQueue.push(p);a.observationUnits+=p.units;
 }
 if(a.observationDraining)return;
 a.observationDraining=true;
 queueMicrotask(async()=>{
  let work=0;const bindingWork=new Map();
  try{
   while(a.live&&!a.observationBlocked&&a.observationQueue.length){
    const next=a.observationQueue[0],count=(bindingWork.get(next.r)||0)+1;
    if(count>observationLimits.bindingDeliveries){observationBindingLimit(a,next.r);continue;}
    if(++work>observationLimits.actorDeliveries){observationLimit(a);break;}
    bindingWork.set(next.r,count);
    const p=a.observationQueue.shift();a.observationUnits-=p.units;p.r.observationEntries--;p.r.observationUnits-=p.units;
    const current=()=>a.live&&p.r.live&&p.r.lifetime.live&&p.r.el.isConnected;
    if(current()){
     const scopes=[...new Set([p.r.lifetime,a.behaviorActions.get(p.binding.action)?.owner].filter(Boolean))];
     let retired;const cancelled=new Promise(resolve=>{retired=()=>resolve(false);});
     for(const scope of scopes)scope.cleanup.add(retired);
     try{await Promise.race([dispatch(a,p.binding.action,p.args,false,{scope:p.r.lifetime,retainOwner:true,current}),cancelled]);}
     catch(e){setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));}
     finally{for(const scope of scopes)scope.cleanup.delete(retired);}
    }
   }
  }catch(e){setStatus(a,'Rejected: '+(e.code||'RUNTIME_ERROR'));}
  finally{a.observationDraining=false;if(!a.live){a.observationQueue=[];a.observationUnits=0;}}
 });
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_and_aggregate_limits_are_independent_and_exact() {
        let empty = Usage::default();
        for (binding, actor, incoming, expected) in [
            (
                empty,
                empty,
                Usage {
                    entries: crate::limits::observation_binding_entries(),
                    units: crate::limits::observation_binding_units(),
                },
                Ok(()),
            ),
            (
                empty,
                empty,
                Usage {
                    entries: crate::limits::observation_binding_entries() + 1,
                    units: 0,
                },
                Err(Limit::Binding),
            ),
            (
                empty,
                empty,
                Usage {
                    entries: 1,
                    units: crate::limits::observation_binding_units() + 1,
                },
                Err(Limit::Binding),
            ),
            (
                empty,
                Usage {
                    entries: crate::limits::observation_actor_entries() - 1,
                    units: crate::limits::observation_actor_units() - 1,
                },
                Usage {
                    entries: 1,
                    units: 1,
                },
                Ok(()),
            ),
            (
                empty,
                Usage {
                    entries: crate::limits::observation_actor_entries(),
                    units: 0,
                },
                Usage {
                    entries: 1,
                    units: 0,
                },
                Err(Limit::Actor),
            ),
            (
                empty,
                Usage {
                    entries: 0,
                    units: crate::limits::observation_actor_units(),
                },
                Usage {
                    entries: 1,
                    units: 1,
                },
                Err(Limit::Actor),
            ),
            (
                Usage {
                    entries: usize::MAX,
                    units: 0,
                },
                empty,
                Usage {
                    entries: 1,
                    units: 0,
                },
                Err(Limit::Binding),
            ),
        ] {
            assert_eq!(admit(binding, actor, incoming), expected);
        }
    }
}

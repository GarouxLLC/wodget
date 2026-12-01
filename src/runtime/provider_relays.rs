//! Runtime lookup for independently approved, statically extracted endpoints.
pub(crate) const SOURCE: &str = r#"
const pnRelayEnds=new Set(),pnInvalidationRelays=new Map(),pnLateRelays=new Set(metadata.late_relays);
for(const relay of metadata.relays){
 for(const end of [...relay.writers,...relay.readers]){const e=end.endpoint;pnRelayEnds.add(JSON.stringify([e.actor,e.port,e.name]));}
 if(relay.location.kind==='invalidation')for(const writer of relay.writers){const key=JSON.stringify([writer.endpoint.actor,writer.endpoint.name]);let entries=pnInvalidationRelays.get(key);if(!entries){entries=[];pnInvalidationRelays.set(key,entries);}entries.push(relay);}
}
function pnRelayRequire(actor,port,name){if(pnRetired||!pnRelayEnds.has(JSON.stringify([actor,port,name])))fail('CAP_DENIED');}
function pnLateReceiptAllowed(op){return !pnRetired&&(pnInvalidationRelays.get(JSON.stringify([op.actor,op.name]))||[]).some(r=>pnLateRelays.has(r.id));}
function mutationAccepted(op,result,late=false){
 if(pnRetired||op.pnRelayed)return;
 const selected=new Map();
 for(const relay of pnInvalidationRelays.get(JSON.stringify([op.actor,op.name]))||[]){
  if(late&&!pnLateRelays.has(relay.id)||relay.location.when!==null&&result.tag!==relay.location.when)continue;
  for(const reader of relay.readers){const e=reader.endpoint,a=actors.get(e.actor);if(!a?.live)continue;
   for(const [name,cfg]of Object.entries(a.config.resources))if(cfg.kind==='query'&&cfg.operation===relay.location.query){selected.set(JSON.stringify([e.actor,name]),[a,name]);}
  }
 }
 for(const [a,name]of selected.values()){queryCacheDrop(a,name);a.resources[name].force=true;a.resources[name].invalidation++;a.dirtyResources.add(name);dirtyActors.add(a);}
 op.pnRelayed=true;
 if(selected.size)schedule();
}
"#;

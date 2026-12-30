
const actorFunctions=__ACTOR_EXPORTS__;
function observeActor(w,slot,declaredName){
  const ex=slot.ex;
  w.u32(slot.idx);
  w.str(slot.name);
  w.str(declaredName);
  w.str(typeof slot.requiredCapabilities==='number'?slot.requiredCapabilities:'invalid');
  w.u8(slot.needsWir);
  for(const resource of slot.pins){
    w.u32(resource.id);
    w.str(resource.sha256);
    w.u32(resource.bytes);
  }
  const header=slot.wirBytes?.subarray(0,9);
  w.u8(header?.length||0);
  if(header)for(const byte of header)w.u8(byte);
  w.u32(typeof ex?.actor_abi_version==='function'?ex.actor_abi_version():0);
  w.u32(typeof ex?.actor_capabilities_flags==='function'?ex.actor_capabilities_flags():0);
  w.u8(ex?.memory instanceof WebAssembly.Memory);
  for(const name of actorFunctions)w.u8(typeof ex?.[name]==='function');
}

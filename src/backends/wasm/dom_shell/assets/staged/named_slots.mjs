// Report only declaration facts. Both early and bound channels use
// the same Rust table constructor and sequential slot identifiers.
function encodeNamedSlots(actorCount,names,surfaces){
  const w=new BW(128);
  w.u32(0xffffffff);
  w.u32(actorCount);
  for(let i=0;i<actorCount;i++)w.str(names?.[i]);
  w.str(JSON.stringify(surfaces??[]));
  return w.out();
}

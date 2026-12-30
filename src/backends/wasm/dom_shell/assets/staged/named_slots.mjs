// Both early streaming and the bound session submit exactly one named
// table. DomBrokerState validates the complete ownership table at install.
function encodeNamedSlots(actorCount, declared) {
  const owners = new Map(declared);
  for (let actor = 0; actor < actorCount && owners.size < MAX_TOTAL_SURFACES; actor++) {
    const slot = 'a' + actor;
    if (!owners.has(slot)) owners.set(slot, actor);
  }
  const w = new BW(64 + owners.size * 32);
  w.u32(actorCount);
  w.u32(owners.size);
  let id = 1;
  for (const [name, actor] of owners) {
    w.u32(id++);
    w.u32(actor);
    w.u8(0);
    w.str(name);
  }
  w.u32(0);
  return w.out();
}

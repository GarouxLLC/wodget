
function earlyObservation(channel, tag, bytes) {
  const reply = channel.request(tag, 4 + bytes.length, (view, buffer, offset) => {
    view.setUint32(offset, bytes.length, true);
    buffer.set(bytes, offset + 4);
  });
  if (reply.tag !== WORK) return false;
  reply.end();
  return true;
}

function adoptHostRoots(step,ticket,roots){
  return step.request(ADOPT,36+roots.length,(_,a,p)=>{a.set(ticket,p);a.set(roots,p+36);});
}
function matchHostReplay(step,owner,turn,bytes,kind=MATCH_REPLAY){
  return step.request(OBSERVE,33+bytes.length,(v,a,p)=>{
    a[p]=kind;a.set(owner,p+1);v.setBigUint64(p+21,turn,true);
    v.setUint32(p+29,bytes.length,true);a.set(bytes,p+33);
  });
}
function replaceHostActor(step,owner,idx){
  return step.request(OBSERVE,25,(v,a,p)=>{a[p]=REPLACE_ACTOR;a.set(owner,p+1);v.setUint32(p+21,idx,true);});
}
function releaseHostEffects(step,owner){return step.request(OBSERVE,21,(_,a,p)=>{a[p]=RELEASE_HELD;a.set(owner,p+1);});}
function restoreHostSnapshots(step,owner){return step.request(OBSERVE,21,(_,a,p)=>{a[p]=RESTORE_SNAPSHOTS;a.set(owner,p+1);});}
function observeHostSubtree(step,owner,event,bytes){
  return step.request(OBSERVE,25+bytes.length,(v,a,p)=>{
    a[p]=event;a.set(owner,p+1);v.setUint32(p+21,bytes.length,true);a.set(bytes,p+25);
  });
}

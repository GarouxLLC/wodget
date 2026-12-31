
function observeHostResponse(step,id,event,attempt,bytes){
  return step.observeEffect(id,event,4+bytes.length,(v,a,p)=>{
    v.setUint32(p,attempt,true);a.set(bytes,p+4);
  });
}
function observeHostBody(step,id,phase,bytes){
  return step.observeEffect(id,HOST_BODY,5+bytes.length,(v,a,p)=>{
    a[p]=phase;
    v.setUint32(p+1,bytes.length,true);a.set(bytes,p+5);
  });
}


function executor(root,actor,onEvent){
  const nodes=new Map(), listeners=new Map();
  const node=id=>{const el=nodes.get(id);guard(el && (!el.isConnected || root.contains(el)));return el;};
  function forget(id){
    for(const [name,fn] of listeners.get(id)||[])nodes.get(id)?.removeEventListener(name,fn);
    listeners.delete(id);
    nodes.delete(id);
  }
  function listen(id,name,lid,flags){
    const el=node(id),map=listeners.get(id)||new Map();
    const old=map.get(name);
    if(old){el.removeEventListener(name,old);map.delete(name);}
    if(!lid)return;
    const fn=e=>{
      if(nodes.get(id)!==el||map.get(name)!==fn||!root.contains(el))return;
      onEvent(lid,flags,e);
    };
    map.set(name,fn);
    listeners.set(id,map);
    el.addEventListener(name,fn);
  }
  function apply([tag,id,x,y,z]){
    switch(tag){
      case 0:guard(actor===x && (!nodes.has(id)||nodes.get(id)===root));nodes.set(id,root);break;
      case 1:nodes.set(id,y?document.createElementNS('http://www.w3.org/2000/svg',x):document.createElement(x));break;
      case 2:nodes.set(id,document.createTextNode(x));break;
      case 3:node(id).data=x;break;
      case 7:listen(id,x,y,z);break;
      case 8:node(id).insertBefore(node(x),y?node(y):null);break;
      case 9:node(id).remove();for(const released of x)forget(released);break;
      default:throw Error('unsupported fixture command');
    }
  }
  function dispose(){
    for(const [id,el] of nodes){
      if(el!==root && el.parentNode===root)el.remove();
      forget(id);
    }
  }
  return {apply,dispose};
}

function createFixtureHost(ex,root,slots,onEvent,recordTimer){
  const metrics={calls:0,copied:0};
  const step=new HostChannel(ex,metrics);
  const reply=step.bind(slots,2);
  guard(reply.tag===BOUND && reply.u()===1);
  const owner=reply.take(20).slice(),maxFrame=reply.u(),maxBytes=reply.u();
  reply.end();
  const dom=executor(root,0,onEvent);
  let turn=1n,busy=false,closed=false;
  function close(){
    if(closed)return;
    closed=true;
    try{guard(step.dispose().tag===CLEANUP);}finally{dom.dispose();}
  }
  function fail(){closed=true;dom.dispose();}
  function run(frame){
    guard(!busy && !closed && frame.length<=maxFrame);
    busy=true;
    try{
      const r=step.prepare(owner,turn,frame);
      if(r.tag===RETIRE){r.retirement(owner);fail();return false;}
      guard(r.tag===APPLY);
      const {ticket,ops}=decodeBatch(r,maxBytes,frame,owner,turn);
      let i=0,failed=false;
      try{
        for(;i<ops.length;i++)dom.apply(ops[i]);
      }catch{
        failed=true;
      }
      const work=step.finish(ticket,i,failed);
      if(work.tag===RETIRE){work.retirement(owner);fail();return false;}
      guard(work.tag===WORK && work.u()===ops.length);
      work.take(28);
      const intents=work.u();
      work.take(8);
      guard([0,2,3].includes(work.y()));
      for(let i=0;i<4;i++)work.total();
      const count=work.u(),timers=[];
      guard(count===intents);
      for(let j=0;j<count;j++){
        guard(work.short()===3 && work.u()===8);
        timers.push([work.u(),work.u()]);
      }
      work.end();
      turn++;
      for(const args of timers)recordTimer(...args);
      return true;
    }catch(err){fail();throw err;}
    finally{busy=false;}
  }
  return {run,close,metrics};
}

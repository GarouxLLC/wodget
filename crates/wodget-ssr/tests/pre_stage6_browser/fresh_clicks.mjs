// Diagnostic page only. Read the clock at existing export boundaries.
// Keep the extra wrappers out of acceptance samples. Compute intervals
// after the click and check that no extra broker or actor turn occurred.
async list=>{
  const root=document.querySelector('main');
  const modules=await Promise.all([import('/reference.mjs'),import('/dom-shell.mjs')]);
  const instantiate=WebAssembly.instantiate;
  const rows=[[],[]];
  let sample=null;
  WebAssembly.instantiate=async(...args)=>{
    const instance=await instantiate(...args);
    const exports=Object.assign(Object.create(null),instance.exports);
    for(const name of ['actor_dispatch_event','broker_wfrm_input_ptr','broker_host_input_ptr',
                        'broker_validate_frame','broker_host_step','broker_output_len']){
      const target=exports[name];
      if(!target)continue;
      const actor=name==='actor_dispatch_event';
      const input=name.endsWith('_input_ptr');
      const length=name==='broker_output_len';
      exports[name]=(...params)=>{
        if(!sample)return target(...params);
        const t=performance.now();
        const result=target(...params);
        const end=performance.now();
        if(actor){
          sample.enter=t;
          sample.exit=end;
          sample.actors++;
        }else if(input){
          sample.requests[sample.inputs++]=t;
        }else if(length){
          sample.replies[sample.outputs++]=end;
        }else{
          sample.begin[sample.calls]=t;
          sample.end[sample.calls++]=end;
        }
        return result;
      };
    }
    return {exports};
  };
  try{
    for(let i=0;i<100;i++)for(const k of [i%2,1-i%2]){
      const app=await modules[k].mount(root,{config:k?'/manifest.json':'/reference.json'});
      if(list)root.querySelector('.seed-btn').click();
      const buttons=(list?['.ins-btn','.rev-btn','.rem-btn']:['button']).map(q=>root.querySelector(q));
      function measure(button){
        const s={actors:0,enter:0,exit:0,inputs:0,outputs:0,calls:0,
          requests:[0,0],replies:[0,0],begin:[0,0],end:[0,0]};
        sample=s;
        const start=performance.now();
        button.click();
        const stop=performance.now();
        sample=null;
        if(s.actors!==1 || s.inputs!==1+k || s.calls!==1+k || s.outputs!==1+k)
          throw Error('unexpected turn');
        const timeline=[start,s.enter,s.exit,s.requests[0],s.begin[0],s.end[0],s.replies[0]];
        if(k)timeline.push(s.requests[1],s.begin[1],s.end[1],s.replies[1]);
        timeline.push(stop);
        if(timeline.some((t,index)=>index && t<timeline[index-1]))throw Error('out of order');
        // Wire time includes the input allocation, request encoding,
        // output pointer and length. The caller still has to copy the reply.
        const wire=i=>s.begin[i]-s.requests[i]+(s.replies[i]-s.end[i]);
        const row={
          before:s.enter-start,actor:s.exit-s.enter,handoff:s.requests[0]-s.exit,
          prepareIO:wire(0),validate:s.end[0]-s.begin[0],
          apply:(k?s.requests[1]:stop)-s.replies[0],
          finishIO:k?wire(1):0,finish:k?s.end[1]-s.begin[1]:0,
          publish:k?stop-s.replies[1]:0,total:stop-start
        };
        row.other=row.total-row.actor-row.validate-row.finish;
        for(const key in row)row[key]*=1000;
        return row;
      }
      for(let j=0;j<10;j++){
        const row=measure(buttons[0]);
        if(list){
          // Sum only the three measured clicks, excluding diagnostic work.
          for(let n=1;n<buttons.length;n++){
            const next=measure(buttons[n]);
            for(const key in row)row[key]+=next[key];
          }
        }else if(buttons[0].textContent!==String(j+1))throw Error('counter mismatch');
        rows[k].push(row);
      }
      if(list && (root.querySelectorAll('.row-item').length!==100 ||
          root.querySelector('.row-item').textContent!=='k0'))throw Error('list mismatch');
      app.unmount();
    }
    return rows;
  }finally{WebAssembly.instantiate=instantiate;}
}

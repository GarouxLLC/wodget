(async()=>{
  const {mount}=await import('/dom-shell.mjs');
  const root=document.querySelector('main'),rows=[];
  const native=Object.getOwnPropertyDescriptor(Node.prototype,'nodeValue');
  let previous=null;
  for(const mode of ['focus','nested','cancelable','captureError','recursiveCapture','limit','overflow','dispose','remount']){
    const commits=[];
    const app=await mount(root,{config:'/manifest.json',onFrameCommit:e=>commits.push(e.frameApplyCount)});
    const initial=app.getStats();
    function previousPublication() {
      const current=app.getStats();
      for(const name of ['vdomNodesLive','actionsTotal','rendersTotal','stateCommitsTotal']){
        if(current[name]!==initial[name])throw Error(mode+' published pending '+name);
      }
      return current.frameApplyCount;
    }
    const button=root.querySelector('button'),input=root.querySelector('input');
    const text=button.firstChild;
    let during=null,afterInput=null,seen=null,focus=0;
    input.addEventListener('focus',()=>focus++);
    Object.defineProperty(text,'nodeValue',{configurable:true,get:native.get,set(value){
      delete this.nodeValue;
      native.set.call(this,value);
      during=previousPublication();
      input.focus();
      seen=root.querySelector('.seen').textContent;
      if(mode==='nested')button.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true}));
      if(mode==='cancelable')input.dispatchEvent(new FocusEvent('focus',{cancelable:true}));
      if(mode==='captureError'){
        const event=new FocusEvent('focus');
        Object.defineProperty(event,'cancelable',{get(){throw Error('failed sample');}});
        input.dispatchEvent(event);
      }
      if(mode==='recursiveCapture'){
        const event=new FocusEvent('focus');
        Object.defineProperty(event,'cancelable',{get(){
          button.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true}));
          return false;
        }});
        input.dispatchEvent(event);
      }
      if(mode==='limit'||mode==='overflow'){
        const count=mode==='limit'?256:257;
        for(let i=1;i<count;i++)input.dispatchEvent(new FocusEvent('focus'));
      }
      afterInput=previousPublication();
      if(mode==='dispose')app.unmount();
    }});
    previous?.click();
    button.click();
    const stats=app.getStats();
    const row={mode,during,afterInput,seen,focus,events:stats.eventCount,after:root.querySelector('.seen')?.textContent,
      faults:stats.isolatedActorFaults,frames:stats.frameApplyCount,
      terminal:stats.terminalEffectMappings,commits};
    app.unmount();
    if(stats.frameApplyCount===1){
      const closed=app.getStats();
      for(const name of ['actionsTotal','rendersTotal','stateCommitsTotal']){
        if(closed[name]!==initial[name])throw Error(mode+' lost published '+name);
      }
    }
    previous=button;
    rows.push({...row,children:root.childNodes.length});
  }
  return rows;
})()

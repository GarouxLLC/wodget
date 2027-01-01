export async function local({profile,pins,module,root,out,bootstrap,applyFrame,assert,data}) {
  const stage=n=>{data.transferPhase=String(n);};
  stage(1);
  const image=await (await fetch("/image0")).arrayBuffer();
  const nodes=new Map(), events=[];
  // Record only the linear-memory size for this test's single static helper.
  const instantiate=WebAssembly.instantiate;
  let memory;
  if(pins.path==="WebStatic"){
    WebAssembly.instantiate=async (...args)=>{
      const result=await instantiate(...args);
      memory=result.instance.exports.memory;
      data.initialBytes=String(memory.buffer.byteLength);
      return result;
    };
  }
  const initial=out.firstChild;
  let mounting=true;
  const delayed=profile==="save" && pins.path==="WebStatic" && !initial;
  const rejected=profile==="save" && pins.path==="WebStatic" && !!initial;
  const now=performance.now.bind(performance);
  let clicks=0;
  document.addEventListener("click",event=>{
    if(!event.target.matches?.("a[download]"))return;
    clicks++;
    if(delayed)Object.defineProperty(performance,"now",{configurable:true,value:()=>now()+31000});
  },true);
  if(initial) assert(data.streamInputs==="pass","streaming");
  const host=await bootstrap(pins,module,image,root,{
    prepare(value,count){
      if(rejected&&!mounting)throw Error("reject save view");
      return {apply(){
        const target=mounting?document.createElement("section"):out;
        if(typeof value==="string"){
          const p=document.createElement("p");
          p.textContent=value;
          target.replaceChildren(p);
        } else applyFrame(value,count,pins.path==="Staged",nodes,target);
        if(mounting){
          if(initial) assert(out.isEqualNode(target),"SSR mismatch");
          for(const [k,n] of nodes){
            if(n===target)nodes.set(k,out);
            else if(initial)nodes.set(k,n.nodeType===3?initial.firstChild:initial);
          }
          if(!initial)out.replaceChildren(...target.childNodes);
          mounting=false;
        }
        return count;
      }};
    },
    observe(event){events.push(event);}
  });
  if(pins.path==="WebStatic") WebAssembly.instantiate=instantiate;
  root.querySelector(":scope > button")?.remove();
  host.mount();
  const started=performance.now();
  const live=root.querySelector('[role="status"]');
  const urls=new Set(), create=URL.createObjectURL, revoke=URL.revokeObjectURL;
  if (profile==="combined") data.transferStart=String(performance.timeOrigin+started);
  URL.createObjectURL=function(blob){const url=create.call(this,blob);assert(!urls.size,"URL budget");urls.add(url);return url;};
  URL.revokeObjectURL=function(url){assert(urls.delete(url),"double revoke");return revoke.call(this,url);};
  const button=label=>Array.from(root.querySelectorAll(".wodget-picker button")).find(b=>b.textContent===label);
  const wait=async (f,name)=>{
    const end=now()+30000;
    while(!f()){
      assert(now()<end,"timeout "+name);
      await new Promise(resolve=>setTimeout(resolve,20));
    }
  };
  async function key(label) {
    const b=button(label);
    assert(b && !b.disabled,label);
    b.focus();
    data.testKey="Enter";
    await wait(()=>!data.testKey,label);
  }
  async function select(file) {
    data.testFiles=file;
    await key("Choose");
    await wait(()=>!data.testFiles && (file==="twins" ? root.querySelectorAll("li").length===2 : !button("Choose").disabled),"selection");
  }
  const count=()=>events.filter(e=>e.status==="finished").length;
  async function read() {
    const before=count();
    await key("Read first");
    await wait(()=>count()===before+1,"read");
  }
  const reads=profile!=="save", saves=profile!=="read";
  assert(Boolean(button("Save"))===saves && Boolean(button("Read first"))===reads &&
         Boolean(button("Choose"))===reads, "profile controls");
  button("Save")?.click();
  button("Read first")?.click();
  assert(!events.some(e=>e.status==="issued"),"untrusted activation");
  const expected=reads?"first\r\nsecond 🌊\n":"Local note";
  if(reads){
    stage(2);
    await select("broken");
    await read();
    assert(out.textContent==="Read failed\n","no partial decoding");
    stage(3);
    await select("unicode");
    await read();
    assert(out.textContent==="Read complete\n"+expected && live.textContent==="Read complete","strict UTF-8 and status");
  }
  if(saves){
    stage(4);
    data.testDownload="pending";
    await key("Save");
    await wait(()=>!data.testDownload,"download");
    assert(clicks===1 && events.filter(e=>e.phase==="save" && e.evidence?.tag==="Returned").length===1,"one requested observation");
    if(rejected)assert(live.textContent.includes("Check the result") && !out.textContent.includes("Save requested"),"safe rollback");
    else assert(out.textContent==="Save requested\n"+expected && live.textContent==="Save requested","request acknowledgement");
    assert(urls.size===(delayed?0:1) && !document.querySelector("a[download]"),"URL lifetime and temporary anchor");
  }
  if(profile==="combined"){
    stage(5);
    button("Upload").addEventListener("click",event=>{
      if(event.isTrusted)data.transferEnd=String(performance.timeOrigin+performance.now());
    },{capture:true});
    await key("Upload");
    await wait(()=>live.textContent==="accepted","combined upload");
  }
  if(reads){
    stage(6);
    await key("Release first");
    assert(!root.querySelector("li"),"release");
    if(profile!=="text"){
      stage(7);
      await select("twins");
      assert(root.querySelectorAll("li").length===2,"equal names");
      await key("Release first");
      stage(8);
      assert(root.querySelectorAll("li").length===1,"one survivor");
      await read();
      assert(out.textContent==="Read complete\nsecond identity","survivor identity");
      await key("Release first");
      assert(!root.querySelector("li") && !button("Choose").disabled,"capacity restored");
    }
  }
  stage(9);
  host.close();
  assert(!urls.size,"all URLs revoked");
  URL.createObjectURL=create;URL.revokeObjectURL=revoke;
  assert(events.filter(e=>e.status==="revoked").length===Number(saves),"object URL cleanup");
  assert(!JSON.stringify(events).includes("second") && !root.querySelector(".wodget-picker"),"privacy");
  if(memory) data.finalBytes=String(memory.buffer.byteLength);
  assert(!performance.getEntriesByType("resource").some(e=>
    e.startTime>=started && (!data.transferEnd || e.startTime+performance.timeOrigin < +data.transferEnd) && ["fetch","xmlhttprequest","beacon"].includes(e.initiatorType)),
    "network operation during local processing");
  data.testResult="pass";
}

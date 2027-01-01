import {bootstrap} from "./bootstrap.mjs";
const root=document.querySelector("main"),button=root.querySelector("button"),out=root.querySelector("section");
const data=document.documentElement.dataset;
const assert=(x,m="assert")=>{if(!x)throw Error(m);};
const rejects=f=>{try{f();}catch{return;}throw Error("expected refusal");};
function fail(error){document.querySelector("pre").textContent+=" "+String(error)+" "+error.stack;data.testResult="fail";}
function click(){
  return new Promise(resolve=>{
    button.addEventListener("click",resolve,{once:true});
    const next=()=>{
      if(data.testClick){setTimeout(next,20);return;}
      const r=button.getBoundingClientRect();
      data.testClick=JSON.stringify([r.x+4,r.y+4]);
    };next();
  });
}
// Fixture-only consumer for the projection's closed p/text vocabulary.
function applyFrame(bytes,count,staged,nodes,target){
  const d=new DataView(bytes.buffer);
  let i=0;
  const u8=()=>d.getUint8(i++),u16=()=>{i+=2;return d.getUint16(i-2,true);},u32=()=>{i+=4;return d.getUint32(i-4,true);};
  const str=()=>{const n=u32(); i+=n;return new TextDecoder().decode(bytes.slice(i-n,i));};
  if(!staged){assert(u32()===0x5746524d && u32()===count);}
  for(let j=0;j<count;j++){
    const tag=staged?u16():u8();
    let end;
    if(staged){const size=u32();end=i+size;assert(u32()===j);}
    const id=u32();
    if(tag===0){u32();str();nodes.set(id,target);}
    else if(tag===1){assert(str()==="p");u8();nodes.set(id,document.createElement("p"));}
    else if(tag===2)nodes.set(id,document.createTextNode(str()));
    else if(tag===3)nodes.get(id).data=str();
    else if(tag===8)nodes.get(id).insertBefore(nodes.get(u32()),nodes.get(u32())||null);
    else throw Error("unexpected projection command "+tag);
    if(staged)assert(end===i,"frame length");
  }
  return count;
}

async function main(){
  if(typeof lockdown==="function")lockdown();
  const plans=await (await fetch("/pins")).json(),module=await (await fetch("/helper")).arrayBuffer();
  const pdf={name:"example.pdf",media:"application/pdf",bytes:4};
  const note={name:"example.txt",media:"text/plain",bytes:4};
  if(plans[0].case==="network"){
    const {upload}=await import("/upload.mjs");
    return upload({plans,module,root,out,bootstrap,assert,rejects,data});
  }
  if(plans[0].case==="rows"){
    const {selection}=await import("/selection.mjs");
    return selection({plans,module,root,out,bootstrap,applyFrame,assert,rejects,data});
  }
  for(const [i,{pins,ssr,case:mode}] of plans.entries()){
    const label=document.querySelector("pre");
    label.textContent=pins.path+" "+mode;
    const image=await (await fetch("/image"+i)).arrayBuffer();
    const nodes=new Map(),observed=[];
    let reject=false,partial=false,mount=true,throwHooks=false;
    const render={
      observe(r){observed.push(r);if(throwHooks)throw Error("observer");},
      prepare(value,count){
        if(reject)throw Error("before apply");
        return {commit(){if(throwHooks)throw Error("commit");},apply(){
          if(partial)throw Error("during apply");
          const target=mount?document.createElement("section"):out;
          if(typeof value==="string"){
            const p=document.createElement("p");p.textContent=value;target.replaceChildren(p);
          }else applyFrame(value,count,pins.path==="Staged",nodes,target);
          if(mount){
            mount=false;
            const adopted=out.isEqualNode(target);
            for(const [k,node] of nodes){
              if(node===target)nodes.set(k,out);
              else if(adopted)nodes.set(k,node.nodeType===3?out.firstChild.firstChild:out.firstChild);
            }
            if(!adopted)out.replaceChildren(...target.childNodes);
          }
          return count;
        }};
      }
    };
    const load=(p,url)=>bootstrap(p,module,image,root,render,url);
    const refused=async(p,url)=>{
      try{await load(p,url);}catch{return;}
      throw Error("unexpected install");
    };
    if(i===0){
      const meta=document.querySelector("meta[http-equiv]");
      const next=meta.nextSibling;
      document.body.append(meta);
      await refused(pins);
      document.head.append(meta);
      await refused(pins);
      document.head.insertBefore(meta,next);
      await refused({...pins,shell:[]}, "/stale.mjs");
      await refused(pins,"/stale.mjs");
      assert(!globalThis.staleRan,"stale shell evaluated");
      await refused({...pins,csp:Array(32).fill(0)});
      await refused({...pins,ir:63});
      await refused({...pins,program:Array(32).fill(1)});
    }
    out.innerHTML=ssr;
    const prior=out.textContent;
    const host=await load(pins);
    rejects(()=>host.begin("send"));
    const replay=new Event("click");
    rejects(()=>host.choose(replay));
    if(mode==="local")out.textContent="wrong server tree";
    const first=out.firstChild;
    await new Promise((resolve,reject)=>{
      button.addEventListener("click",e=>{
        try{
          rejects(()=>host.choose(e));
          host.mount();
          rejects(()=>host.choose(e));
          resolve();
        }catch(error){reject(error);}
      },{once:true});click();
    });
    assert((out.firstChild===first)===(mode!=="local"),"adopt or fallback");
    assert(out.textContent===prior,"mount "+out.textContent.slice(0,80));
    rejects(()=>host.choose(replay));
    const choose=()=>new Promise((resolve,reject)=>{
      button.addEventListener("click",e=>{
        try{
          const offer=host.choose(e);
          rejects(()=>host.choose(e));
          resolve(offer);
        }catch(error){reject(error);}
      },{once:true});
      click();
    });
    const pick=async rows=>(await choose())(rows);
    const disposed=()=>observed.filter(r=>r.status==="disposed").length;
    const recorded=(phase,tag)=>observed.some(r=>r.phase===phase&&r.evidence?.tag===tag);
    label.textContent+=" select";
    if(mode==="large"){
      assert((await pick([pdf])).status==="published");
      const before=out.textContent;
      assert((await pick([{...pdf,name:"a".repeat(251)+".pdf"}])).status==="failed");
      assert(disposed()===1&&out.textContent===before,"no-frame cleanup");
      assert((await pick([pdf])).status==="published");
      host.close();
      assert(disposed()===3);
      continue;
    }
    if(mode==="alias"){
      assert((await pick([note])).status==="published");
      assert((await pick([note])).status==="published");
      assert(disposed()===1);
      const stale=host.resume(host.begin("previous"));
      assert(stale.evidence.tag==="Failed"&&out.textContent==="Stale\n");
      assert(host.resume(host.begin("discard")).evidence.tag==="Returned");
      assert(host.begin("read_first").status==="ready");
      host.close();
      assert(disposed()===2);
      continue;
    }
    if(mode==="hooks"){
      assert((await pick([note,note])).status==="published");
      const release=host.begin("discard");
      throwHooks=true;
      rejects(()=>host.resume(release));
      assert(recorded("resumed","Returned"),"post-ack hook lost evidence");
      assert(disposed()===2,"observer interrupted disposal");
      throwHooks=false;
      host.close();
      assert(disposed()===2);
      continue;
    }
    if(mode==="local"){
      assert((await pick([note,note])).status==="published");
      const ready=host.begin("read_first");
      rejects(()=>host.cancel({...ready}));
      const done=host.cancel(ready);
      rejects(()=>host.cancel(ready));
      assert(host.resume(done).status==="finished"&&out.textContent==="Cancelled\n");
      const release=host.begin("discard");
      assert(release.status==="settling");
      reject=true;
      const failed=host.resume(release);
      assert(recorded("resumed","Returned"));
      if(pins.path!=="Staged"){
        assert(failed.status==="recovering");
        assert(host.recover(failed).status==="retired");
        assert(recorded("recovery","Returned"));
      }
      assert(recorded("retired","Returned"),"lost release");
      host.close();
      assert(disposed()===2);
      continue;
    }
    const offer=await choose();
    assert(offer([pdf]).status==="published"&&out.textContent==="example.pdf\nReady","delivery");
    rejects(()=>offer([]));
    assert((await pick([])).status==="cancelled"&&out.textContent.endsWith("Selection cancelled"));
    for(const rows of [Array(9).fill(pdf),[{...pdf,name:"\ud800"}],[{...pdf,media:"\udfff"}],[{...pdf,name:"a".repeat(70000)}],[note]]){
      assert((await pick(rows)).status==="failed"&&out.textContent==="example.pdf\nSelection failed","invalid offer");
    }
    assert((await pick([pdf])).status==="published");
    assert(disposed()===1);
    const ready=host.begin("send");
    assert(ready.status==="ready");
    const done=host.cancel(ready);
    assert(host.resume(done).status==="finished"&&out.textContent==="example.pdf\nUpload cancelled");
    const final=host.cancel(host.begin("send"));
    reject=true;
    const failed=host.resume(final);
    if(pins.path!=="Staged"){
      assert(failed.status==="recovering");
      reject=false;partial=true;
      assert(host.recover(failed).status==="retired");
      assert(recorded("recovery","Cancelled"));
    }
    assert(recorded("retired","Cancelled"),"lost cancellation");
    rejects(()=>host.begin("send"));
    host.close();
    assert(disposed()===2);
  }
  data.testResult="pass";
}
main().catch(fail);

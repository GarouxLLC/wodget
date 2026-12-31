import {installTransfer} from "./shell.mjs";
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
function applyFrame(bytes,count,staged,nodes){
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
    if(tag===0){u32();str();nodes.set(id,out);}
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
  lockdown();
  const plans=await (await fetch("/pins")).json(),module=await (await fetch("/helper")).arrayBuffer();
  const completed=[];
  for(const [i,pins] of plans.entries()){
    document.querySelector("pre").textContent=pins.path;
    const image=await (await fetch("/image"+i)).arrayBuffer();
    const nodes=new Map();
    let leaf, file, reject=false, partial=false;
    const render={
      projection:state => state.status,
      prepare(value,count,state){
        if(reject)throw Error("before apply");
        return {
          retained:state.mask ?? (state.file?1:0),
          apply(){
            if(partial)throw Error("after entry");
            if(typeof value==="string"){out.textContent=value;return 1;}
            return applyFrame(value,count,pins.path==="Staged",nodes);
          },
          commit(){if(state.file)leaf=state.file;}
        };
      }
    };
    let mismatch=false;
    try{await installTransfer({...pins,ir:61},module,image,root,render);}catch{mismatch=true;}
    assert(mismatch);
    document.querySelector("pre").textContent+=" install";
    const host=await installTransfer(pins,module,image,root,render);
    rejects(()=>host.begin("send"));
    out.replaceChildren();
    document.querySelector("pre").textContent+=" mount";
    host.mount(()=>({status:"Idle"}));
    assert(out.textContent==="Idle","mount "+out.textContent);
    rejects(()=>host.choose(new Event("click"),"choose_file",false));
    const local=i>=plans.length/2;
    const choose=()=>new Promise((resolve,reject)=>{
      button.addEventListener("click",e=>{
        try{
          const offer=host.choose(e,local?"choose_notes":"choose_file",local);
          rejects(()=>host.choose(e,"choose_file",false));
          resolve(offer);
        }catch(e){reject(e);}
      },{once:true});
      click();
    });
    document.querySelector("pre").textContent+=" choose";
    const offer=await choose();
    if(local){
      let a,b;
      const note={name:"same.txt",media:"text/plain",bytes:4};
      const published=offer([note,note],"picked",rows=>{
        [a,b]=rows.map(r=>r.file);
        assert(a!==b && Object.keys(rows[0]).sort().join(",")==="file,name");
        return {mask:3,status:"Selected"};
      });
      assert(published.status==="published");
      const stage=(action,port,f)=>host.stage(host.begin(action),port,f,Array(32).fill(2),0,"parked",()=>({status:"Waiting"}));
      const finish=(done,outcome)=>{
        const run=host.resume(done);
        assert(run.outcome===outcome);
        assert(host.finish(run,"recovered",()=>({status:"Recovered"})).status==="finished");
      };
      finish(stage("discard","release_note",a),"Returned");
      finish(stage("read_first","read_note",a),"Failed");
      const ready=stage("read_first","read_note",b);
      assert(ready.status==="ready");
      finish(host.cancel(ready),"Cancelled");
      host.close();
      completed.push(pins.path+"-local");
      continue;
    }
    const selected=offer([{name:"example.pdf",media:"application/pdf",bytes:4}],"picked",rows=>{
      file=rows[0].file;
      assert(rows[0].name==="example.pdf" && rows[0].media_type==="application/pdf" && rows[0].size===4);
      assert(!("selection_id" in rows[0]) && !("bytes" in rows[0]));
      return {file,status:"Selected"};
    });
    assert(selected.status==="published" && leaf===file && out.textContent==="Selected","delivery "+JSON.stringify(selected));
    rejects(()=>offer([],"picked",()=>({})));
    rejects(()=>JSON.stringify(leaf));
    assert(Object.isFrozen(leaf));
    const context=Array(32).fill(8);
    const run=host.begin("send");
    const stage=(ticket,f)=>host.stage(ticket,"upload_document",f,context,1,"parked",()=>({status:"Waiting"}));
    rejects(()=>stage(run,{}));
    const ready=stage(run,leaf);
    assert(ready.status==="ready" && out.textContent==="Waiting","stage");
    const done=host.cancel(ready);
    assert(done.status==="settling");
    const resumed=host.resume(done);
    assert(resumed.outcome==="Cancelled");
    assert(host.finish(resumed,"recovered",()=>({status:"Recovered"})).status==="finished");
    assert(out.textContent==="Recovered");
    const fresh=host.begin("send");
    rejects(()=>host.cancel(ready));
    rejects(()=>stage(run,leaf));
    rejects(()=>stage({...fresh},leaf));
    reject=true;
    const failed=stage(fresh,leaf);
    if(pins.path==="Staged")assert(failed.status==="retired");
    else{
      assert(failed.status==="recovering" && out.textContent==="Recovered");
      reject=false;partial=true;
      assert(host.recover(failed,"recovered",()=>({status:"Recovered"})).status==="retired");
    }
    rejects(()=>host.begin("send"));
    host.close();
    completed.push(pins.path);
  }
  document.querySelector("pre").textContent=completed.join(" ");
  data.testResult="pass";
}
main().catch(fail);

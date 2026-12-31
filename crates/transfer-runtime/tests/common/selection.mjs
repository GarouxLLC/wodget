// Local-only CDP fixture. The driver supplies fixed synthetic files after a
// real Page.fileChooserOpened event. No file content reaches this harness.
export async function selection({plans,module,root,out,bootstrap,applyFrame,assert,rejects,data}){
  root.querySelector("button").remove();
  const log=document.querySelector("pre");
  const measurements=[];
  const wait=async (predicate,reason,limit=3500)=>{
    const end=performance.now()+limit;
    while(!predicate()){
      if(performance.now()>end)throw Error(reason);
      await new Promise(resolve=>setTimeout(resolve,12));
    }
  };
  const key=async key=>{
    data.testKey=key;
    await wait(()=>!data.testKey,"key delivery");
  };
  for(const [i,{pins,ssr,case:mode}] of plans.entries()){
    log.textContent=pins.path+" "+mode;
    const image=await (await fetch("/image"+i)).arrayBuffer();
    const nodes=new Map(),events=[],times=[];
    let mounting=true;
    const render={
      observe:r=>events.push(r),
      prepare(value,count){
        return {apply(){
          const target=mounting?document.createElement("section"):out;
          if(typeof value==="string"){
            const p=document.createElement("p");
            p.textContent=value;target.replaceChildren(p);
          }else applyFrame(value,count,pins.path==="Staged",nodes,target);
          if(mounting){
            mounting=false;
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
    if(mode==="rows"&&i!==0)out.innerHTML=ssr;
    if(mode==="single")out.replaceChildren();
    if(mode==="fallback")out.textContent="stale";
    const first=out.firstChild;
    const host=await bootstrap(pins,module,image,root,render);
    const replay=new MouseEvent("click",{bubbles:true});
    rejects(()=>host.choose(replay));
    assert(!root.querySelector("input,button"),"SSR activated");
    host.mount();
    assert((out.firstChild===first)===(mode==="rows"),"adoption");
    const group=root.querySelector(".wodget-picker");
    const [button,dismiss]=group.querySelectorAll("button");
    const status=group.querySelector("[role=status]");
    const rows=()=>Array.from(group.querySelectorAll("li"));
    const input=()=>group.querySelector("input");
    const announcements=[];
    const watcher=new MutationObserver(records=>announcements.push(...records));
    watcher.observe(status,{childList:true});
    let start;
    button.addEventListener("click",()=>{start=performance.now();},true);
    button.addEventListener("click",event=>{
      if(!event.isTrusted)return;
      rejects(()=>host.choose(event));
      const field=input();
      assert(field&&field.type==="file"&&!field.form&&!field.name&&!field.hasAttribute("capture")&&!field.webkitdirectory,"input shape");
      assert(field.multiple===(mode!=="single")&&field.accept===(mode==="single"?"application/pdf":"text/plain"),"filters");
      times.push(performance.now()-start);
    });
    button.dispatchEvent(replay);button.click();
    assert(!input(),"replay");
    const pick=async choice=>{
      log.textContent=pins.path+" "+mode+" "+choice;
      button.focus();
      const before=announcements.length;
      data.testFiles=choice;
      await key("Enter");
      await wait(()=>!data.testFiles,"native chooser "+status.textContent);
      if(choice==="hold")return;
      await wait(()=>!input()&&!button.disabled,"settle");
      assert(document.activeElement===button,"restore focus");
      assert(announcements.length===before+2,"one pending and one terminal announcement");
    };
    if(mode==="single"){
      await pick("pdf");
      assert(rows().length===1&&out.textContent.includes("test.pdf")&&!rows()[0].querySelector("button"),"single");
    }else if(mode==="fallback"){
      await pick("hold");
      assert(!dismiss.hidden&&button.disabled,"pending");
      const stale=input();
      dismiss.focus();await key("Enter");
      assert(!input()&&document.activeElement===button&&out.textContent==="Selection cancelled","dismiss");
      await pick("hold");
      stale.dispatchEvent(new Event("cancel"));
      assert(input()!==null,"late cancel");
      input().dispatchEvent(new Event("cancel"));
      assert(!input()&&status.textContent.includes("cancelled"),"cancel listener");
      if(pins.path==="WebStatic"){
        await pick("hold");
        await wait(()=>!input(),"picker expiry",7000);
        assert(button.getAttribute("aria-invalid")==="true"&&out.textContent==="Selection failed","expiry");
      }
      await pick("hold");
    }else{
      assert(button.textContent==="Choose notes"&&button.getAttribute("aria-describedby").includes(status.id));
      await pick("two");
      assert(rows().length===2&&rows()[0].textContent.includes("note.txt (4 bytes)")&&rows()[1].textContent.includes("second.txt (8 bytes)"),"ordered metadata");
      assert(getComputedStyle(button).outlineStyle!=="none","visible focus");
      const selection=()=>events.filter(r=>r.status==="published").at(-1);
      const oldControl=rows()[0].querySelector("button");
      assert(selection().heldBytes===12);
      await pick("two");
      assert(!oldControl.isConnected && rows().length===2,"reselection");
      await pick("same");
      assert(rows().length===2&&rows()[0].querySelector("button").ariaLabel!==rows()[1].querySelector("button").ariaLabel,"duplicate names");
      const remove=rows()[1].querySelector("button");
      remove.focus();await key("Enter");
      assert(rows().length===1&&out.textContent==="File removed"&&document.activeElement===rows()[0].querySelector("button"),"remove");
      await pick("exact");
      for(const bad of ["over","mixed","peak"]){
        await pick(bad);
        assert(rows().length===1&&rows()[0].textContent.includes("exact.txt")&&button.getAttribute("aria-errormessage")===status.id,"atomic failure");
      }
      await pick("one");
      assert(button.getAttribute("aria-invalid")===null&&rows().length===1,"retry");
      rows()[0].querySelector("button").focus();await key("Enter");
      assert(rows().length===0&&document.activeElement===button,"remove last");
    }
    assert(times.length===events.filter(r=>r.status==="open").length,"synchronous input");
    watcher.disconnect();
    host.close();
    assert(!input()&&!root.querySelector("button"),"teardown");
    assert(events.filter(r=>r.status==="disposed").length===(mode==="rows"?8:mode==="single"?1:0),"physical disposal");
    assert(events.every(r=>!("selected" in r)&&!JSON.stringify(r).includes("note.txt")),"private observer");
    measurements.push([pins.path,mode,times.map(t=>+t.toFixed(2)),Math.max(...events.map(r=>r.heldBytes??0))]);
  }
  log.textContent=JSON.stringify(measurements);
  data.testResult="pass";
}

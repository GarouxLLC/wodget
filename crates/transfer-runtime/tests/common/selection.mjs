// Local-only CDP fixture. The driver supplies fixed synthetic files after a
// real Page.fileChooserOpened event. No file content reaches this harness.
export async function selection({plans,module,root,out,bootstrap,applyFrame,assert,rejects,data}){
  assert(data.streamInputs==="pass","keyboard and pointer during streaming");
  const placeholder=root.querySelector("button");
  const reports=[],rejections=[];
  window.addEventListener("unhandledrejection",event=>rejections.push(event.reason));
  window.addEventListener("error",event=>{
    if(event.message.includes("TRANSFER_OBSERVER")){
      reports.push(event.message);
      event.preventDefault();
    }
  });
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
  for(const [i,{pins,case:mode}] of plans.entries()){
    log.textContent=pins.path+" "+mode;
    const image=await (await fetch("/image"+i)).arrayBuffer();
    const nodes=new Map(),events=[],times=[];
    const observedUI=[];
    let mounting=true,throwObserver=false,rejectFrame=false,partial=false;
    let remounts=0;
    const render={
      remount(){remounts++;},
      observe(r){
        events.push(r);
        if(throwObserver&&["settling","finished"].includes(r.status)){
          observedUI.push([r.status,rows().length,status.textContent,
            document.activeElement===rows()[0]?.querySelector("button")]);
          if(r.status==="settling")throw 0;
          return Promise.reject(Error("note.txt"));
        }
      },
      prepare(value,count){
        if(rejectFrame){rejectFrame=false;throw Error("synthetic frame rejection");}
        return {apply(){
          if(partial) throw Error("partial selection");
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
    if(mode!=="rows")out.replaceChildren();
    if(mode==="fallback")out.textContent="stale";
    const first=out.firstChild;
    const host=await bootstrap(pins,module,image,root,render);
    const replay=new MouseEvent("click",{bubbles:true});
    rejects(()=>host.choose(replay));
    if(mode==="rows"||mode==="fallback"){
      // Pause adoption after installation, while a trusted gesture is live.
      // The stale server button has no native binding and cannot queue one.
      root.prepend(placeholder);
      const early=[];
      const record=event=>{
        if(!event.isTrusted)return;
        rejects(()=>host.choose(event));
        early.push(event.detail?"pointer":"key");
      };
      placeholder.addEventListener("click",record);
      placeholder.focus();
      await key("Enter");
      const rect=placeholder.getBoundingClientRect();
      data.testClick=JSON.stringify([rect.x+4,rect.y+4]);
      await wait(()=>!data.testClick,"early pointer");
      placeholder.removeEventListener("click",record);
      assert(early.join()==="key,pointer"&&!root.querySelector("input,.wodget-picker"),"trusted pre-adoption");
      placeholder.remove();
    }
    assert(!root.querySelector("input,button"),"SSR activated");
    host.mount();
    assert((out.firstChild===first)===(mode==="rows"),"adoption");
    await new Promise(resolve=>setTimeout(resolve,20));
    assert(!root.querySelector("input")&&!events.some(e=>e.status==="open"),"queued early activation");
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
    const pick=async (choice,full=false)=>{
      log.textContent=pins.path+" "+mode+" "+choice;
      button.focus();
      const before=announcements.length;
      data.testFiles=choice;
      await key("Enter");
      await wait(()=>!data.testFiles,"native chooser "+status.textContent);
      if(choice==="hold")return;
      await wait(()=>!input()&&button.disabled===full,"settle");
      assert(document.activeElement===(full?(group.querySelector("li button:enabled")??status):button),"restore focus");
      assert(announcements.length===before+2,"one pending and one terminal announcement");
    };
    if(mode==="disabled"){
      assert(button.disabled,"disabled picker");
    }else if(mode==="disabled-remove"){
      await pick("peak",true);
      assert(rows()[0].querySelector("button").disabled&&document.activeElement===status&&
          status.textContent.includes("Restart this session"),"disabled remove at capacity");
    }else if(mode==="clear"){
      await pick("two");
      const stale=rows()[0].querySelector("button");
      await pick("hold");
      dismiss.focus();await key("Enter");
      assert(rows().length===0&&!stale.isConnected&&out.textContent==="Selection cancelled","committed list cleared");
      await pick("one");
      assert(rows().length===1,"replacement after cancellation");
    }else if(mode==="single"){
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
      await pick("hold");
      assert(rows().every(row=>row.querySelector("button").disabled),"removal during pending replacement");
      dismiss.focus();await key("Enter");
      assert(rows().length===2&&rows().every(row=>!row.querySelector("button").disabled),"removal after dismissal");
      await pick("two");
      assert(!oldControl.isConnected && rows().length===2,"reselection");
      await pick("same");
      assert(rows().length===2&&rows()[0].querySelector("button").ariaLabel!==rows()[1].querySelector("button").ariaLabel,"duplicate names");
      const hint=group.querySelector("p");
      assert(hint.textContent.includes("up to 2 files")&&hint.textContent.includes("131064 bytes available"),"remaining budget");
      if(pins.path==="WebStatic"){
        rejectFrame=true;
        rows()[1].querySelector("button").focus();await key("Enter");
        assert(rows().length===2&&status.textContent.includes("did not finish")&&events.some(e=>e.status==="recovering"),"release recovery");
      }
      const beforeReports=reports.length;
      throwObserver=true;
      const remove=rows()[1].querySelector("button");
      remove.focus();await key("Enter");
      assert(rows().length===1&&out.textContent==="File removed"&&document.activeElement===rows()[0].querySelector("button"),"remove");
      throwObserver=false;
      assert(observedUI.length===2&&observedUI.every(([,count,message,focused])=>
        count===1&&message==="File removed. 1 selected."&&focused),"observation before UI reconciliation");
      assert(reports.length===beforeReports+2&&reports.every(message=>!message.includes("note.txt"))&&
        rejections.length===0&&events.some(r=>r.status==="finished"&&r.evidence?.tag==="Returned"),"observer interrupted settlement");
      await pick("exact");
      for(const bad of ["over","mixed","peak"]){
        await pick(bad);
        assert(rows().length===1&&rows()[0].textContent.includes("exact.txt")&&button.getAttribute("aria-errormessage")===status.id,"atomic failure");
      }
      await pick("one");
      assert(button.getAttribute("aria-invalid")===null&&rows().length===1,"retry");
      rows()[0].querySelector("button").focus();await key("Enter");
      assert(rows().length===0&&document.activeElement===button,"remove last");
      await pick("peak",true);
      assert(button.disabled&&hint.textContent.includes("Remove a file"),"full budget");
      await key("Enter");
      assert(rows().length===1&&!button.disabled&&hint.textContent.includes("65536 bytes available"),"capacity restored after drop");
    }
    assert(times.length===events.filter(r=>r.status==="open").length,"synchronous input");
    watcher.disconnect();
    if(mode==="single"){
      partial=true;
      button.focus();data.testFiles="pdf";
      await key("Enter");
      await wait(()=>root.querySelector('[role="alert"]'),"remount");
      assert(document.activeElement.textContent==="Reload view"&&!group.isConnected,"focused remount");
      await key("Enter");
      assert(remounts===1,"one keyboard remount request");
      host.close();
      root.replaceChildren(out);
    } else host.close();
    assert(!input()&&!root.querySelector("button"),"teardown");
    assert(events.filter(r=>r.status==="disposed").length===(mode==="rows"?10:mode==="clear"?3:mode==="disabled-remove"?2:mode==="single"?2:0),"physical disposal");
    assert(events.every(r=>!("selected" in r)&&!JSON.stringify(r).includes("note.txt")),"private observer");
    measurements.push([pins.path,mode,times.map(t=>+t.toFixed(2)),Math.max(...events.map(r=>r.heldBytes??0))]);
  }
  log.textContent=JSON.stringify(measurements);
  data.testResult="pass";
}

export async function upload({plans,module,root,out,bootstrap,assert,rejects,data}) {
  const wait = async (test,reason) => {
    const deadline = performance.now()+10000;
    while (!test()) {
      if (performance.now()>deadline) throw Error(reason+" "+events.map(e=>e.status));
      await new Promise(resolve=>setTimeout(resolve,20));
    }
  };
  const events=[];
  const image=await (await fetch("/image0")).arrayBuffer();
  const host=await bootstrap(plans[0].pins,module,image,root,{
    prepare(text,count){return {apply(){out.textContent=text;return count;}};},
    observe(event){events.push(event);}
  });
  root.querySelector(":scope > button")?.remove();
  host.mount();
  const button=label=>Array.from(root.querySelectorAll(".wodget-picker button")).find(b=>b.textContent===label);
  const choose=button("Choose file"), send=button("Upload");
  assert(send.disabled,"send before pick");
  data.testFiles="pdf";
  choose.focus();
  data.testKey="Enter";
  await wait(()=>!data.testKey&&!data.testFiles&&!send.disabled,"pick");
  send.click();
  rejects(()=>host.begin("send"));
  assert(!events.some(e=>e.status==="issued"),"untrusted send");
  send.focus();
  data.testKey="Enter";
  await wait(()=>events.some(e=>e.status==="finished"),"settlement");
  assert(out.textContent.includes("accepted"),"result "+out.textContent);
  assert(!/synthetic|staging|dispatch|test\.pdf|request_id|upload_id/.test(JSON.stringify(events)),"private data");
  host.close();
  data.testResult="pass";
}

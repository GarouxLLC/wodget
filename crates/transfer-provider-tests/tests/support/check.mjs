// Trusted test harness. Public instrumentation records only bounded outcomes.
import {applyFrame} from "./projection.mjs";
import {bootstrap} from "./bootstrap.mjs";
const data = document.documentElement.dataset;
const root = document.querySelector("main"), out = root.querySelector("section");
let stage = "bootstrap", diagnostic = false;
// Count unexpected host diagnostics without persisting their arguments.
for (const name of ["debug", "log", "info", "warn", "error", "trace"]) {
  console[name] = () => { diagnostic = true; };
}
for (const name of ["error", "unhandledrejection"]) {
  addEventListener(name, event => { diagnostic = true; event.preventDefault(); });
}
// Observe starts synchronously, including repeated assets and starts
// that have not completed when the trusted click arrives. Never retain URLs.
function monitor() {
  let armed = false, early = false, activated = false;
  return {
    arm() {armed = true;},
    start() {if (armed && !activated) early = true;},
    activate(trusted) {if (armed && trusted) activated = true;},
    valid() {return activated && !early;}
  };
}
const traffic = monitor();
let aborts = 0;
const stamp = () => String(performance.timeOrigin+performance.now());
for (const [owner, name] of [[window,"fetch"],[XMLHttpRequest.prototype,"send"],[navigator,"sendBeacon"]]) {
  const original = owner[name];
  owner[name] = function(...args) {
    traffic.start();
    if(name==="fetch" && args[1]?.method==="PUT"){
      check(args[1].signal instanceof AbortSignal);
      args[1].signal.addEventListener("abort",()=>aborts++,{once:true});
    }
    return Reflect.apply(original,this,args);
  };
}
function validNotice(n,size,replacing=false) {
  const fields = ["abort","admitted","cleanup","closed","deadline","dropIndex","enabled","evidence","frame","heldBytes","live","phase","status"];
  return Object.keys(n).sort().join() === fields.join() &&
    ["quiet","open","candidate","published","awaiting","ready","issued","settling","finished","retired","disposed","discarded","aborted","recovery","recovering"].includes(n.status) &&
    ["resumed","retired","recovery"].includes(n.phase) && n.frame === null && n.abort === (n.status === "aborted") &&
    [n.live,n.enabled,n.closed].every(v => typeof v === "boolean") &&
    (n.deadline === null || Number.isSafeInteger(n.deadline) && n.deadline >= 0 &&
       n.deadline <= performance.now()/1000 + 301) &&
    [0,1].includes(n.admitted) && ([0,size].includes(n.heldBytes) || replacing && n.heldBytes===2*size) &&
    (n.status === "disposed" ? n.dropIndex === 0 && n.cleanup?.physical===(n.closed?0:1) && n.cleanup.idle===n.closed &&
      Object.keys(n.cleanup).sort().join()==="idle,physical" : n.dropIndex === null && n.cleanup===null) &&
    (n.evidence === null || n.evidence.tag === "Returned" && Object.keys(n.evidence).join() === "tag" ||
      n.evidence.tag === "Unknown" && Object.keys(n.evidence).sort().join() === "id,tag" &&
      n.evidence.id==="request-1-0-1");
}
function validText(text) {
  return ["No file selected\nChoose a file","test.pdf\nReady","test.pdf\nattachment-17","test.pdf\nUpload outcome uncertain"].includes(text);
}
const disposed = events => events.filter(e => e.status === "disposed" && e.dropIndex === 0).length === 1;
function regressions() {
  for (const delayed of [true,false]) {
    const counter = monitor();
    counter.arm();
    if (delayed) counter.activate(false);
    counter.start();
    counter.activate(true);
    check(!counter.valid());
  }
  const event = {cleanup:null,status:"quiet",phase:"retired",evidence:null,heldBytes:0,enabled:true,
    admitted:0,dropIndex:null,frame:null,deadline:null,abort:false,live:true,closed:false};
  check(validNotice(event,352));
  check(!validNotice({...event,evidence:{tag:"Unknown",id:["request-1-0-1"]}},352));
  for (const extra of ["2030-01-01T00:00:00Z","opaque",[37,80,68,70],new Uint8Array(4)]) {
    check(!validNotice({...event,extra},352) && !validNotice({...event,status:extra},352));
    check(!validText(extra));
  }
  const unknown=new Uint8Array(18);
  unknown.set([3,0,12,0,0,0,0,0,0,0,42]); // SetText on an absent node
  let denied=false;
  try{applyFrame(unknown,1,true,new Map(),null,()=>true);}catch{denied=true;}
  check(denied);
  const drop = {...event,closed:true,status:"disposed",dropIndex:0,cleanup:{physical:0,idle:true}};
  check(validNotice(drop,352) && !validNotice({...drop,cleanup:{physical:1,idle:true}},352));
  for(const bytes of [new Uint8Array([7]),new Uint8Array([2,0,13,0,0,0,0,0,0,0,1,0,0,0,1,0,0,0,65])]){
    let rejected=false;
    try{applyFrame(bytes,bytes.length===1?0:1,true,null,null,validText);}catch{rejected=true;}
    check(rejected);
  }
  check(!disposed([]) && disposed([drop]) && !disposed([drop,drop]));
}
function check(value) { if (!value) throw Error("fixture assertion"); }
async function wait(test) {
  const until = performance.now() + 12000;
  while (!test()) {
    check(performance.now() < until);
    await new Promise(resolve => setTimeout(resolve, 15));
  }
}
async function main() {
  stage = "SES setup";
  if (typeof lockdown === "function") {
    lockdown();
    // Start application observation after SES has installed its intrinsics.
    diagnostic = false;
  }
  stage = "pins";
  const {pins, size, fault, hydrated} = await (await fetch("/pins")).json();
  stage = "harness checks";
  regressions();
  const events = [];
  const asset = async path => (await fetch(path)).arrayBuffer();
  const nodes = new Map(), initial = out.firstChild;
  let mounted = false, frames = 0, replacing=false;
  stage = "helper install";
  const host = await bootstrap(pins, await asset("/helper"), await asset("/image"), root, {
    prepare(value,count) {
      frames++;
      // Inspect every command first, even if this transaction is rejected.
      try{
        if(typeof value==="string")check(validText(value) && count===1);
        else applyFrame(value,count,pins.path==="Staged",nodes,out,validText);
      }catch{diagnostic=true;throw Error("invalid delivery");}
      if (fault === "Reject" && frames === 4) throw Error("synthetic rejection");
      return {apply() {
        if (fault === "Partial" && frames === 4) throw Error("synthetic partial");
        const target = mounted ? out : document.createElement("section");
        if (typeof value === "string") {
          const p = document.createElement("p");
          p.textContent = value;
          target.replaceChildren(p);
        } else applyFrame(value,count,pins.path === "Staged",nodes,target);
        if (!validText(target.textContent)) diagnostic = true;
        if (!mounted) {
          mounted = true;
          if (hydrated && !target.isEqualNode(out)) diagnostic = true;
          for (const [id,node] of nodes) {
            if (node === target) nodes.set(id,out);
            else if (hydrated) nodes.set(id,node.nodeType === 3 ? initial.firstChild : initial);
          }
          if (!hydrated) out.replaceChildren(...target.childNodes);
        }
        return count;
      }};
    },
    observe(event) {
      if (!validNotice(event,size,replacing)) diagnostic = true;
      events.push({status:event.status,dropIndex:event.dropIndex,tag:event.evidence?.tag});
    }
  });
  stage = "adoption";
  host.mount();
  check(!diagnostic && (!hydrated || initial === out.firstChild));
  const button = text => Array.from(root.querySelectorAll("button")).find(b => b.textContent === text);
  const pick = button("Choose file"), upload = button("Upload");
  stage = "selection";
  check(upload.disabled);
  upload.addEventListener("click",e => {traffic.activate(e.isTrusted);if(e.isTrusted)data.transferEnd=stamp();},{capture:true});
  data.transferStart=stamp();
  traffic.arm();
  data.testFiles = "pdf";
  pick.focus();
  data.testKey = "Enter";
  await wait(() => !data.testKey && !data.testFiles && !upload.disabled);
  const row = root.querySelector("li").textContent;
  check(row.includes("test.pdf") && row.includes(size + " bytes"));
  check(!events.some(e => e.status === "issued"));
  check(!performance.getEntriesByType("resource").some(e =>
    e.name.includes("/documents/") || e.name.includes("/staging/")));
  check(!diagnostic);
  stage = "authorization";
  upload.focus();
  data.testKey = "Enter";
  stage = "settlement";
  if (fault === "Cancel") {
    const stop = button("Cancel upload");
    await wait(() => !data.testKey && !stop.hidden);
    check(document.activeElement===stop);
    const end = performance.now()+12000;
    while ((await fetch("/stored")).status !== 204) {
      check(performance.now() < end);
      await new Promise(resolve => setTimeout(resolve,25));
    }
    stop.focus();
    data.testKey = "Enter";
    await wait(()=>!data.testKey && aborts===1);
    check((await fetch("/aborted")).status===204);
    check(document.activeElement===upload);
  }
  const retired = fault === "Partial" || (fault === "Reject" && pins.path === "Staged");
  await wait(() => events.some(e => e.status === (retired ? "retired" : "finished")));
  stage = "terminal evidence";
  const success = ["None","Reject","Partial"].includes(fault);
  check(events.filter(e => e.tag).map(e => e.tag).join() === (success ? "Returned" : "Unknown"));
  if (retired) check(button("Reload view") && root.querySelector('[role="alert"]'));
  else if (fault === "Reject") check(out.textContent.endsWith("Ready") && !upload.disabled &&
    root.querySelector('[role="status"]').textContent.includes("Check the result"));
  else check(out.textContent.endsWith(success ? "attachment-17" : "Upload outcome uncertain"));
  if(fault==="Cancel"){
    replacing=true;
    data.testFiles="pdf";
    pick.focus();
    data.testKey="Enter";
    await wait(()=>!data.testKey&&!data.testFiles&&events.filter(e=>e.status==="published").length===2);
    replacing=false;
    check(events.filter(e=>e.tag).length===1 && aborts===1 && !upload.disabled);
  }
  host.close();
  stage = "cleanup";
  check(!root.querySelector(".wodget-picker"));
  check(traffic.valid() && (fault==="Cancel" ? events.filter(e=>e.status==="disposed").length===2 : disposed(events)));
  await new Promise(resolve => setTimeout(resolve, 0));
  check(!diagnostic && document.cookie === "");
  check(localStorage.length === 0 && sessionStorage.length === 0);
  document.querySelector("pre").textContent = "confirmed";
  data.testResult = "pass";
}
main().catch(() => {
  document.querySelector("pre").textContent = stage;
  data.testResult = "fail";
});

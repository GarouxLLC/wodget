// Exercise the real 6C apply and hydration queue fragments in a connected DOM.
// The surrounding broker, frame decoding and actor registry are outside this unit.
const stats = {disposed:false};
let held = true;
const strictHydrationHold = false;
const isHydrationGateBlocked = () => held;
const isActorFaulted = () => false;
const guard = condition => { if (!condition) throw Error("command rejected"); };
const canMutatePatchNode = (node, actor) => node?._actorIdx === actor;
const region = document.createElement("p");
const text = document.createTextNode("Original");
region.append(text);
document.body.append(region);
region._actorIdx = text._actorIdx = 0;
const slot = {idx:0, nodes:new Map([[1,region],[2,text]])};
const patch = op => applyCommand(slot, op, []);
const mutations = new MutationObserver(() => {});
mutations.observe(region,{subtree:true, attributes:true, characterData:true});
for (const decision of ["rollback","dispose","confirm"]) {
  held = true;
  patch([4,1,"role","alert",0]);
  patch([3,2,"Intermediate"]);
  patch([5,1,"role",0]);
  patch([4,1,"role","status",0]);
  patch([3,2,"Final"]);
  flushPendingDeferredDomOps();
  if (mutations.takeRecords().length || text.data !== "Original") throw Error("premature publication");
  if (decision === "rollback") clearPendingDeferredForActor(0);
  if (decision === "dispose") clearAllPendingDeferredState();
  held = false;
  flushPendingDeferredDomOps();
  flushPendingDeferredDomOps();
  const records = mutations.takeRecords();
  if (decision !== "confirm" && records.length) throw Error("stale publication");
  if (decision === "confirm" && (records.length !== 2 || region.role !== "status" || text.data !== "Final"))
    throw Error("expected only final role and text");
}
held = true;
patch([3,2,"Final"]);
patch([4,1,"role","status",0]);
held = false;
flushPendingDeferredDomOps();
if (mutations.takeRecords().length) throw Error("unchanged value published twice");
held = true;
patch([3,2,"Stale"]);
const ordinary = document.createElement("p");
ordinary.append(text);
patch([3,2,"Moved"]);
document.body.append(ordinary);
held = false;
flushPendingDeferredDomOps();
if (text.data !== "Moved") throw Error("an older write survived a keyed move");
ordinary.remove();
mutations.disconnect();
region.remove();
return true;

import {bootstrap} from "./bootstrap.mjs";
import {applyFrame} from "./projection.mjs";
if (typeof lockdown === "function") lockdown();
const root = document.querySelector("main");
const out = root.querySelector("section");
const signal = reviewRetirement.signal;
let host;
function close() {
  const current = host;
  host = undefined;
  try { current?.close(); } finally { root.replaceChildren(); }
}
signal.addEventListener("abort", close, {once:true});
window.addEventListener("pagehide", () => reviewRetirement.abort(), {once:true});
window.addEventListener("pageshow", event => { if (event.persisted) location.reload(); });
async function load(path, headers) {
  const response = await fetch(path, {signal, headers});
  if (response.status === 401) retireReview();
  if (!response.ok) throw Error("ATTACHMENT_UNAVAILABLE");
  return response;
}
const generation = document.querySelector('meta[name="review-generation"]').content;
// A second sign-in can rotate the server session before its page runs.
// Recheck independently of the broadcast and of any file selection.
let checking = false;
async function checkSession() {
  if (checking || signal.aborted) return;
  checking = true;
  try {
    const response = await fetch("/session-state", {
      headers: {"X-Review-Generation":generation}, cache:"no-store", redirect:"error",
      signal: AbortSignal.any([signal, AbortSignal.timeout(5000)])
    });
    if (response.status !== 204) retireReview();
  } catch {
    if (!signal.aborted) retireReview();
  } finally {
    checking = false;
  }
}
const heartbeat = setInterval(checkSession, 3000);
signal.addEventListener("abort", () => clearInterval(heartbeat), {once:true});
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") checkSession();
}, {signal});
async function start() {
  const pins = await (await load("pins", {"X-Review-Generation":generation})).json();
  const asset = async path => (await load(path)).arrayBuffer();
  const nodes = new Map();
  let first = true;
  host = await bootstrap(pins,await asset("/helper"),await asset("/image"),root,{
    prepare(value,count) {
      const staged = pins.path === "Staged";
      if (typeof value !== "string") applyFrame(value,count,staged,nodes,out,() => true);
      return {apply() {
        const target = first ? document.createElement("section") : out;
        if (typeof value === "string") {
          const p = document.createElement("p");
          p.textContent = value;
          target.replaceChildren(p);
        } else applyFrame(value,count,staged,nodes,target);
        if (first) {
          if (out.hasChildNodes() && !out.isEqualNode(target)) throw Error("SSR mismatch");
          for (const [id,n] of nodes) {
            if (n === target) nodes.set(id,out);
            else if (out.firstChild) nodes.set(id,n.nodeType === 3 ? out.firstChild.firstChild : out.firstChild);
          }
          if (!out.firstChild) out.replaceChildren(...target.childNodes);
          first = false;
        }
        return count;
      }};
    },
    observe() {}
  });
  if (signal.aborted) close();
  else host.mount();
}
try {
  await start();
} catch (error) {
  if (!signal.aborted) {
    close();
    root.textContent = "Attachment unavailable. Return to review and check history.";
    throw error;
  }
}

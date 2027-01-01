
// The caller supplies a trusted actor identity, never an actor argument.
// Each actor has a private WASM instance, including its navigation counter.
const previewOwners = new Map();
function documentPreview(actor,root,emit,cfg,current,recovering=false,site=null,keys=[]) {
  if (actor == null) throw Error("PREVIEW_OWNER");
  if (!previewOwners.has(actor)) previewOwners.set(actor,{next:0});
  const owner = previewOwners.get(actor);
  let node = ++owner.next;
  let frame, ticket = 0, change = 0, live = true, prior, accepted;
  function retire() {
    if (ticket) owner.broker.release(node, ticket);
    ticket = 0;
    if (frame) previewRetirements.delete(frame);
    frame?.remove();
    frame = null;
    accepted = undefined;
  }
  function unavailable() {
    const seq = ++change;
    retire();
    queueMicrotask(() => {
      if (live && seq === change && root.isConnected) emit({state:"unavailable"});
    });
  }
  function dispose() {
    live = false;
    retire();
    window.removeEventListener("pagehide", dispose);
    window.removeEventListener("wodget:revoke-views", dispose);
  }
  window.addEventListener("pagehide", dispose);
  window.addEventListener("wodget:revoke-views", dispose);
  const api = {
    dispose,
    park() {
      if (!live || !ticket || !frame?.isConnected || !document.body.moveBefore) return;
      document.body.moveBefore(frame,null);
      previewRetirements.delete(frame);
      const saved = {frame,ticket,node,accepted,cfg:JSON.stringify(cfg),site,keys};
      frame = null;
      ticket = 0;
      owner.parked = saved;
      saved.discard = () => {
        if (owner.parked !== saved) return;
        owner.parked = null;
        if (saved.claimed) return;
        saved.frame.remove();
        owner.broker.release(saved.node,saved.ticket);
      };
      queueMicrotask(saved.discard);
    },
    recover() {
      if (recovering) {
        recovering = false;
        const saved = owner.parked;
        if (saved && !saved.claimed && site && saved.site === site && saved.keys.length === keys.length &&
            keys.every((key,i) => saved.keys[i] === key) &&
            saved.accepted === prior && saved.cfg===JSON.stringify(cfg) && root.isConnected) {
          root.moveBefore(saved.frame,null);
          ({frame,ticket,node,accepted} = saved);
          previewRetirements.set(frame,unavailable);
          saved.claimed = true;
        } else if (!saved) {
          unavailable();
        } else {
          // Restoration visits all sites synchronously. A previously denied
          // sibling must not replay a callback that commits the failed edit.
          const seq = change;
          queueMicrotask(() => {
            if (!saved.claimed && live && seq === change && root.isConnected) unavailable();
          });
        }
      }
    },
    update(value) {
      const key = JSON.stringify(value);
      if (key === prior) return;
      prior = key;
      const seq = ++change;
      if (recovering) return;
      // Only a retained, committed node can acknowledge the reservation.
      queueMicrotask(() => {
        if (!live || change !== seq || !root.isConnected) return;
        let state = "unavailable";
        try {
          if (!current(value)) return;
          // Successful replacement may have queued its update before the
          // removal. Synchronous rollback has already reclaimed its frame.
          owner.parked?.discard();
          if (cfg?.version !== 1 || cfg.route !== "revision_pdf_v1" ||
              cfg.max_live_views !== 1 || location.origin !== cfg.parent_origin ||
              new URL(cfg.origin).origin !== cfg.origin || !cfg.origin.startsWith("https://") ||
              cfg.origin === location.origin || !navigator.pdfViewerEnabled ||
              !value || Object.keys(value).sort().join() !== "id,revision" ||
              typeof value.id !== "string" || typeof value.revision !== "string" ||
              value.id.length > 128 || value.revision.length > 128) throw Error();
          if (!owner.broker) {
            const bytes = Uint8Array.from("__PREVIEW_MODULE__".match(/../g), x => parseInt(x,16));
            owner.broker = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
          }
          const b = owner.broker;
          if (b.version() !== 1) throw Error();
          b.begin();
          for (const c of value.id + "/" + value.revision) b.push(c.codePointAt(0));
          const next = b.prepare(node);
          if (!next || next === ticket) {
            if (next) return;
            throw Error();
          }
          retire();
          ticket = next;
          frame = document.createElement("iframe");
          previewRetirements.set(frame,unavailable);
          frame.title = root.getAttribute("aria-label") || "PDF document under review";
          frame.referrerPolicy = "no-referrer";
          frame.width = "100%";
          frame.height = "100%";
          frame.setAttribute("allow", "camera 'none'; microphone 'none'; geolocation 'none'; payment 'none'; fullscreen 'none'");
          root.append(frame);
          const length = frame.isConnected && current(value) && b.accept(node,ticket);
          if (!length) throw Error();
          frame.src = cfg.origin + new TextDecoder().decode(new Uint8Array(b.memory.buffer,b.address(),length));
          accepted = key;
          state = "requested";
        } catch { retire(); }
        if (live && change === seq && root.isConnected) emit({state});
      });
    }
  };
  return api;
}

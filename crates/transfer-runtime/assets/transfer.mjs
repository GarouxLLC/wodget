// Classic script so the SRI-checked element owns its exact installer.
(()=>{
// Trusted shell only. Never endow an actor with the helper, port or buffers.
const encode = new TextEncoder(), decode = new TextDecoder("utf-8", {fatal:true});
const gestures = new WeakSet();
const deny = () => { throw new Error("TRANSFER_REJECTED"); };

async function pinned(bytes, expected) {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  if (expected.length !== hash.length || !hash.every((n,i) => n === expected[i])) deny();
}

// The loader pins this module and supplies an independent deployment record.
// No lazy fallback to an ordinary actor when the helper cannot be installed.
document.currentScript.installReviewedTransfer=async function installTransfer(pins, moduleBytes, packageBytes, root, render) {
  const image = new Uint8Array(packageBytes).slice();
  const module = new Uint8Array(moduleBytes).slice();
  const init = encode.encode(JSON.stringify(pins));
  pins = JSON.parse(decode.decode(init));
  await Promise.all([pinned(module,pins.module),pinned(image,pins.image)]);
  const {instance:{exports:w}} = await WebAssembly.instantiate(module,{});
  if (w.transfer_version() !== 2) deny();
  function write(bytes, rest) {
    const n = bytes.length + (rest?.length || 0);
    const p = w.transfer_buffer(n);
    if (!p) deny();
    const b = new Uint8Array(w.memory.buffer,p,n);
    b.set(bytes);
    if (rest) b.set(rest,bytes.length);
  }
  write(init,image);
  if (w.transfer_install(init.length) !== 0) deny();
  const start = 12 + new DataView(image.buffer).getUint32(8,true);
  let project = null;
  if (pins.path === "WebSes") {
    if (typeof Compartment !== "function" || typeof harden !== "function") deny();
    project = new Compartment().evaluate(decode.decode(image.subarray(start)));
  } else if (pins.path === "WebStatic") {
    // Static builds supply the compiler's own function. No dynamic evaluation.
    project = state => state.status;
    if (Function.prototype.toString.call(project) !== decode.decode(image.subarray(start)).trim()) deny();
  }

  const steps = new WeakMap();
  let live = false, closed = false, busy = false, picking = null;
  let sequence = 0, timer, adoptedAt = Infinity;

  function send(message, step) {
    if (closed && message.op !== "Poll") deny();
    const previous = step === undefined ? 0n : steps.get(step);
    if (previous === undefined) deny();
    write(encode.encode(JSON.stringify(message)));
    const n = w.transfer_step(BigInt(Math.floor(performance.now() / 1000)), previous);
    if (n < 0) deny();
    const result = JSON.parse(decode.decode(new Uint8Array(w.memory.buffer, w.transfer_buffer(0), n)));
    live = result.live;
    closed = result.closed;
    if (closed || ["candidate", "cancelled", "failed"].includes(result.status)) picking = null;
    if (result.cursor) steps.set(result, BigInt(result.cursor));
    delete result.cursor;
    clearTimeout(timer);
    if (!result.frame && result.deadline !== null && !closed) {
      timer = setTimeout(pump, Math.max(0, result.deadline * 1000 - performance.now()));
    }
    return result;
  }

  // Keep observations until cleanup completes. A callback can throw after
  // a successful final ack has already removed the action from the broker.
  const notices = [];
  function apply(turn) {
    if (!turn.frame) return turn;
    const {key, count, bytes, status} = turn.frame;
    let result = 0, applied = 0, tx;
    try {
      tx = render.prepare(project ? project({status}) : new Uint8Array(bytes), count);
      result = 2;
      if (tx.apply() === count) {
        applied = count;
        result = 1;
      }
    } catch {
      // Failure after entering apply is partial, even with zero reported patches.
    }
    try {
      const ack = send({op:"Ack", key, result, applied});
      if (turn.evidence) {
        ack.evidence = turn.evidence;
        ack.phase = turn.phase;
      }
      if (["failed", "cancelled"].includes(turn.status) && ack.live) {
        ack.status = result === 1 ? turn.status : "rejected";
      }
      if (result === 1 && ack.live) tx.commit?.();
      else tx?.rollback?.();
      return ack;
    } catch (error) {
      if (turn.evidence) notices.push({phase:turn.phase, evidence:turn.evidence, status:"retired"});
      if (!closed) send({op:"Close"});
      throw error;
    }
  }

  // Closing stops admission only. Poll through retirement and disposal even
  // when preparation returned no frame or a host hook failed.
  function drain() {
    for (;;) {
      const next = send({op:"Poll"});
      if (!next.frame && next.status === "quiet" && !next.evidence) return;
      notices.push(apply(next));
    }
  }
  function finishTurn() {
    try {
      drain();
    } finally {
      let failure;
      for (const notice of notices.splice(0)) {
        try { render.observe?.(notice); }
        catch (error) { failure ??= error; }
      }
      busy = false;
      if (failure) throw failure;
    }
  }
  function pump() {
    if (busy) return;
    busy = true;
    finishTurn();
  }
  function turn(message, step) {
    if (busy || closed || (!live && message.op !== "Mount" && message.op !== "Close")) deny();
    busy = true;
    try {
      drain();
      const result = apply(send(message, step));
      if (result.evidence) notices.push(result);
      return result;
    } finally {
      finishTurn();
    }
  }

  function offerMessage(rows) {
    try {
      if (!Array.isArray(rows) || rows.length > 8) return {op:"Fail"};
      const bounded = [];
      for (const row of rows) {
        const {name, media, bytes} = row;
        if (typeof name !== "string" || name.length > 4096 || /[\uD800-\uDFFF]/u.test(name) ||
            typeof media !== "string" || media.length > 4096 || /[\uD800-\uDFFF]/u.test(media) ||
            !Number.isSafeInteger(bytes) || bytes < 0) return {op:"Fail"};
        bounded.push({name, media, bytes});
      }
      const message = {op:"Offer", rows:bounded};
      if (encode.encode(JSON.stringify(message)).length <= 65536) return message;
    } catch {
      // A malformed envelope still terminates this exact picker.
    }
    return {op:"Fail"};
  }
  return Object.freeze({
    mount() {
      const result = turn({op:"Mount"});
      if (result.live) adoptedAt = performance.now();
      return result;
    },
    choose(event) {
      if (!live || busy || picking || !root.isConnected || !(event instanceof Event) ||
          !event.isTrusted || event.timeStamp <= adoptedAt || event.type !== "click" ||
          !event.currentTarget || !root.contains(event.currentTarget) ||
          !navigator.userActivation.isActive || gestures.has(event)) deny();
      gestures.add(event);
      const result = turn({op:"Pick", serial:++sequence, trusted:true, active:true});
      if (result.status !== "open") deny();
      const request = {};
      picking = request;
      return rows => {
        if (busy || picking !== request) deny();
        const message = offerMessage(rows);
        if (picking !== request) deny();
        picking = null;
        return turn(message);
      };
    },
    begin: action => turn({op:"Begin", action}),
    cancel: step => turn({op:"Cancel"}, step),
    resume: step => turn({op:"Resume"}, step),
    recover: step => turn({op:"Recover"}, step),
    close() { if (!closed) turn({op:"Close"}); else pump(); }
  });
};
})();

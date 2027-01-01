// Classic script so the SRI-checked element owns its exact installer.
(()=>{
const createLocal = document.currentScript.createLocal;
delete document.currentScript.createLocal;
const createTransport = document.currentScript.createTransport;
delete document.currentScript.createTransport;
const nativePicker = document.currentScript.createPicker;
delete document.currentScript.createPicker;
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
  if (w.transfer_version() !== 7) deny();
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
  const files = [];
  let outstanding, retiring = false;
  const local = createLocal?.(files, (step, bytes) => {
    if (step !== outstanding || !live || closed) return;
    outstanding = undefined;
    turn({op:"ReadReply",bytes}, step);
  });
  const network = createTransport?.(files, (step, status, body) => {
    if (step !== outstanding || !live || closed) return;
    outstanding = undefined;
    turn({op:"NetworkReply", status, body}, step);
  });
  const io = local || network;
  let ui, config, offered;
  let live = false, closed = false, busy = false, picking = null;
  let sequence = 0, timer, adoptedAt = Infinity;

  function send(message, step) {
    if (closed && !["Poll","Dropped","Aborted"].includes(message.op)) deny();
    const previous = step === undefined ? 0n : steps.get(step);
    if (previous === undefined) deny();
    if (message.op === "ReadReply") write(Uint8Array.of(0), message.bytes);
    else write(encode.encode(JSON.stringify(message)));
    const epoch = Math.floor(Date.now() / 1000);
    const n = w.transfer_step(BigInt(Math.floor(performance.now() / 1000)), previous,
      Number.isSafeInteger(epoch) && epoch > 0 ? BigInt(epoch) : 0n);
    if (n < 0) deny();
    const result = JSON.parse(decode.decode(new Uint8Array(w.memory.buffer, w.transfer_buffer(0), n)));
    if (result.config) config = result.config;
    if (message.op === "Offer" && config) {
      if (!offered || (result.admitted && result.admitted !== offered.length)) deny();
      if (result.admitted) files.push(...offered);
      offered.length = 0;
    }
    live = result.live;
    if (result.closed && !closed && message.op !== "Close" && config) retiring = true;
    closed = result.closed;
    if (closed || ["candidate", "cancelled", "failed"].includes(result.status)) picking = null;
    if (result.cursor) steps.set(result, BigInt(result.cursor));
    delete result.cursor;
    const download = result.export;
    delete result.export;
    if (download) {
      const requested = local.save(download);
      return send({op:"SaveIssued",serial:download.serial,requested});
    }
    if (result.revoke !== null) local.revoke(result.revoke);
    delete result.revoke;
    const request = result.dispatch;
    delete result.dispatch;
    if (request) {
      outstanding = result;
      (request.method === "READ" ? local : network).issue(request, result);
    }
    if (result.abort) {
      outstanding = undefined;
      local?.abort();
      network?.abort();
      send({op:"Aborted"});
    }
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
    let acknowledged = false;
    try {
      const ack = send({op:"Ack", key, result, applied});
      acknowledged = ack.status === "finished";
      // A rejected terminal frame is followed by the single recovery
      // observation. Do not publish two terminal notifications.
      if (turn.evidence && (turn.phase === "save" || (!ack.closed && ack.status !== "recovering"))) {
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
      if (config && !closed) retiring = true;
      // An outstanding recovery still owns the observation. Closing will
      // drain it through retirement even if the rollback hook threw.
      if (turn.evidence && (turn.phase === "save" || acknowledged)) notices.push({phase:turn.phase, evidence:turn.evidence, status:"retired"});
      if (!closed) send({op:"Close"});
      throw error;
    }
  }

  // Closing stops admission only. Poll through retirement and disposal even
  // when preparation returned no frame or a host hook failed.
  function drain() {
    for (;;) {
      const next = send({op:"Poll"});
      if (!next.frame && next.status === "quiet" && !next.evidence) return next;
      if (config && next.status === "disposed") {
        if (next.dropIndex !== null) {
          if (next.dropIndex >= files.length) deny();
          files.splice(next.dropIndex, 1);
        }
        const receipt = send({op:"Dropped"}).cleanup;
        if (receipt.held !== files.length) deny();
        next.cleanup = {physical:files.length, idle:receipt.idle};
      }
      advance(next, true);
    }
  }
  function reportObserverFailure() {
    globalThis.reportError?.(Error("TRANSFER_OBSERVER"));
  }
  function finishTurn() {
    let failure, failed = false;
    try {
      // Reconcile once from the final state, after all physical drops.
      const snapshot = drain();
      if (!closed) ui?.update(snapshot, notices, !!outstanding);
    } finally {
      try {
        if (closed) {
          ui?.destroy();
          files.length = 0;
          local?.close();
          if (retiring && root.isConnected) {
            retiring = false;
            const alert = document.createElement("p");
            alert.setAttribute("role", "alert");
            alert.textContent = "The view could not be updated. Check the result before trying again.";
            const restart = document.createElement("button");
            restart.type = "button";
            restart.textContent = "Reload view";
            restart.addEventListener("click", e => {
              if (e.isTrusted && restart.parentNode === root) {
                if (render.remount) render.remount();
                else location.reload();
              }
            });
            root.replaceChildren(alert, restart);
            restart.focus();
          }
        }
        for (const notice of notices.splice(0)) {
          try {
            if (config) {
              const {announcement, selected, config: settings, capacity, follow, uploads, canSave, ...summary} = notice;
              if (!io && steps.has(notice)) steps.set(summary, steps.get(notice));
              // A rejected observer promise must never expose the original
              // exception through unhandledrejection or delay the gesture.
              const result = render.observe?.(summary);
              if (result != null) Promise.resolve(result).catch(reportObserverFailure);
            } else render.observe?.(notice);
          } catch (error) {
            if (!failed) failure = error;
            failed = true;
          }
        }
      } finally {
        busy = false;
      }
      if (failed) {
        if (!config) throw failure;
        // No callback failure may strand a release, suppress a picker
        // launch, or put user-controlled details in automatic diagnostics.
        queueMicrotask(reportObserverFailure);
      }
    }
  }
  function pump() {
    if (busy) return;
    busy = true;
    finishTurn();
  }
  function advance(first, polling = false) {
    let result = apply(first);
    if (polling || result.evidence || config) notices.push(result);
    while (result.follow) {
      result = apply(send({op:result.follow}, result));
      notices.push(result);
    }
    return result;
  }
  function turn(message, step) {
    if (busy || closed || (!live && message.op !== "Mount" && message.op !== "Close")) deny();
    busy = true;
    try {
      // Rust arbitrates a deadline against the matching reply atomically.
      // Polling first would retire the ticket and then deliver a stale reply.
      if (message.op !== "Close" && message.op !== "NetworkReply" && message.op !== "ReadReply") drain();
      return advance(send(message, step));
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
  function claim(event, owner) {
    if (!live || busy || picking || !root.isConnected || !(event instanceof Event) ||
        !event.isTrusted || event.timeStamp <= adoptedAt || event.type !== "click" ||
        !event.currentTarget || !root.contains(event.currentTarget) ||
        (config && (!owner || event.currentTarget !== owner || owner.disabled)) ||
        !navigator.userActivation.isActive || gestures.has(event)) deny();
    gestures.add(event);
  }
  function upload(event, owner, action) {
    claim(event, owner);
    turn({op:"Upload", action});
  }
  function save(event, owner) {
    claim(event, owner);
    turn({op:"Save",serial:++sequence,active:navigator.userActivation.isActive,trusted:event.isTrusted});
  }
  function cancelTransfer(event, owner) {
    if (!outstanding) return;
    claim(event, owner);
    turn({op:"Cancel"}, outstanding);
  }
  function open(event, owner) {
    claim(event, owner);
    const result = turn({op:"Pick", serial:++sequence, trusted:true, active:true});
    if (result.status !== "open") deny();
    const request = {};
    picking = request;
    return (rows, physical) => {
      if (busy || picking !== request) deny();
      const message = rows === null ? {op:"Dismiss"} : offerMessage(rows);
      if (picking !== request) deny();
      picking = null;
      offered = physical;
      try {
        return turn(message);
      } finally {
        if (offered) offered.length = 0;
        offered = undefined;
      }
    };
  }
  function close() {
    if (!closed) turn({op:"Close"});
    else pump();
  }
  function remove(id) {
    if (picking || !live) deny();
    return turn({op:"Remove", id});
  }
  return Object.freeze({
    mount() {
      const result = turn({op:"Mount"});
      if (result.live) {
        try {
          if (config) {
            ui = nativePicker(root, config, open, remove, close, upload, cancelTransfer, save);
            ui.update(result, []);
          }
          adoptedAt = performance.now();
        } catch (error) {
          close();
          throw error;
        }
      }
      return result;
    },
    choose(event) {
      if (config) deny();
      return open(event);
    },
    begin: action => turn({op:"Begin", action}),
    cancel: step => turn({op:"Cancel"}, step),
    resume: step => turn({op:"Resume"}, step),
    recover: step => turn({op:"Recover"}, step),
    close
  });
};
})();

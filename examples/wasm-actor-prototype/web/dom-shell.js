(() => {
  'use strict';
  // Ultra-thin JS DOM Shell for Wodget's Two-WASM-Module Microkernel (<=350 lines).
  // ZERO compiled actor JS, ZERO ses.js, ZERO eval/Function, ZERO app logic.
  const nativeFetch = globalThis.fetch.bind(globalThis);
  const enc = new TextEncoder(), dec = new TextDecoder();
  const WFRM = 0x5746524d, SVG_NS = 'http://www.w3.org/2000/svg', ORIGIN_SAME = 1, ORIGIN_OTHER = 2, ACTOR_ID = 1, WORK_LIMIT = 500_000;
  const METHODS = { GET: 0, POST: 1, PUT: 2, PATCH: 3, DELETE: 4 };
  const BOOL_PROPS = ['', 'checked', 'disabled', 'hidden', 'inert', 'readOnly', 'required', 'open'];

  class BW {
    constructor(cap = 256) { this.b = new Uint8Array(cap); this.n = 0; }
    grow(x) { if (this.n + x <= this.b.length) return; let k = this.b.length * 2; while (k < this.n + x) k *= 2; const nb = new Uint8Array(k); nb.set(this.b.subarray(0, this.n)); this.b = nb; }
    u8(v) { this.grow(1); this.b[this.n++] = v & 255; }
    u32(v) { this.grow(4); new DataView(this.b.buffer, this.n, 4).setUint32(0, v >>> 0, true); this.n += 4; }
    i32(v) { this.grow(4); new DataView(this.b.buffer, this.n, 4).setInt32(0, v | 0, true); this.n += 4; }
    f64(v) { this.grow(8); new DataView(this.b.buffer, this.n, 8).setFloat64(0, Number(v), true); this.n += 8; }
    bytes(a) { this.u32(a.length); this.grow(a.length); this.b.set(a, this.n); this.n += a.length; }
    str(s) { this.bytes(enc.encode(String(s ?? ''))); }
    grant(g) { this.u32(g.actor); this.u32(g.capability); this.u32(g.binding); this.u32(g.export); this.u32(g.plan); this.u8(g.kind); }
    owner(o) { this.u8(o.k); if (o.k === 1) { this.u32(o.actor); this.u32(o.inst); this.u32(o.gen); } else if (o.k === 2) { this.grant(o.grant); this.u32(o.inst); this.u32(o.gen); this.u32(o.inv); } }
    req(r) { this.u32(r.origin); this.u8(r.method); this.u8(r.credentials); this.u32(r.fields.length); for (const f of r.fields) { this.u32(f.name); this.u8(f.channel); this.bytes(f.value); } this.u8(r.hasBody ? 1 : 0); this.bytes(r.body); }
    out() { return this.b.subarray(0, this.n); }
  }

  class BR {
    constructor(u8) { this.u8 = u8; this.dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength); this.o = 0; }
    u8v() { return this.u8[this.o++]; }
    u32() { const v = this.dv.getUint32(this.o, true); this.o += 4; return v; }
    str() { const n = this.u32(); const s = dec.decode(this.u8.subarray(this.o, this.o + n)); this.o += n; return s; }
    grant() { return { actor: this.u32(), capability: this.u32(), binding: this.u32(), export: this.u32(), plan: this.u32(), kind: this.u8v() }; }
    inv() { return { grant: this.grant(), inst: this.u32(), gen: this.u32(), inv: this.u32(), step: this.u32(), live: !!this.u8v(), issued: !!this.u8v() }; }
    obs() { const t = this.u8v(); if (t === 0 || t === 1 || t === 8 || t === 9) return { t }; if (t === 2) return { t, slot: this.u32() }; if (t === 3) return { t, call: this.inv(), slot: this.u32() }; if (t === 4) return { t, call: this.inv(), inst: this.u32(), gen: this.u32(), alive: !!this.u8v() }; return { t, inv: this.u32() }; }
  }

  const S = {
    ready: false, error: null, config: null, actorWasmBytes: 0, brokerWasmBytes: 0, wirBytes: 0,
    eventCount: 0, syncPreventCount: 0, controlledInputWrites: 0, patchTotal: 0,
    brokerSteps: 0, dispatches: 0, blockedAttacks: 0, inFlight: 0, drawerOpen: true,
    patchUs: [], brokerUs: [], telemetry: [0, 0, 0, 0, 0, 0, 0], logs: [],
  };
  let actorEx = null, brokerEx = null, apiSlot = 0, lastDisp = null, hud = null, dragSrc = 0, dragTgts = [], dragIdx = -1;
  const nodes = new Map(), listeners = new Map(), inFlightCtrl = new Map(), timers = new Map();
  const avg = (a) => (a.length ? a.reduce((x, y) => x + y, 0) / a.length : 0);
  const mk = (tag, cls, txt) => { const e = document.createElement(tag); if (cls) e.className = cls; if (txt !== undefined) e.textContent = txt; return e; };

  const makeWasi = (mem) => ({
    wasi_snapshot_preview1: {
      environ_get: () => 0, fd_write: () => 0, proc_exit: (c) => { throw new Error(`wasm proc_exit(${c})`); },
      environ_sizes_get: (c, s) => { const d = new DataView(mem().buffer); d.setUint32(c >>> 0, 0, true); d.setUint32(s >>> 0, 0, true); return 0; },
    },
  });

  function callWasm(ex, pre, fn, payload) {
    const t0 = performance.now();
    if (payload && payload.length) { const p = ex[`${pre}_input_ptr`](payload.length) >>> 0; new Uint8Array(ex.memory.buffer, p, payload.length).set(payload); }
    else if (payload) ex[`${pre}_input_ptr`](0);
    const rc = payload ? ex[fn](payload.length) : ex[fn]();
    const op = ex[`${pre}_output_ptr`]() >>> 0, ol = ex[`${pre}_output_len`]() >>> 0, out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(ex.memory.buffer, op, ol));
    return { rc, out, us: (performance.now() - t0) * 1000 };
  }
  function brokerStep(w) {
    const r = callWasm(brokerEx, 'broker', 'broker_step', w.out());
    if (r.rc < 0) throw new Error(`broker_step rc=${r.rc}`);
    S.brokerSteps += 1; S.brokerUs.push(r.us); return { obs: new BR(r.out).obs(), us: r.us };
  }
  function pushLog(kind, method, path, us) { S.logs.unshift({ kind, method, path, us }); if (S.logs.length > 32) S.logs.length = 32; renderHud(); }
  function setDragHighlight(srcId, tgtId) {
    for (const n of nodes.values()) if (n.nodeType === 1) { n.removeAttribute('data-drag-active'); n.removeAttribute('data-drag-target-active'); }
    if (nodes.get(srcId)) nodes.get(srcId).setAttribute('data-drag-active', 'true');
    if (nodes.get(tgtId)) nodes.get(tgtId).setAttribute('data-drag-target-active', 'true');
  }
  function dispatchDragDrop(srcId, tgtId) {
    setDragHighlight(0, 0); dragSrc = 0; dragTgts = []; dragIdx = -1;
    const w = new BW(16); w.u8(1); w.u32(srcId); w.u32(tgtId);
    const r = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out());
    S.eventCount += 1; S.patchUs.push(r.us); if (r.rc === 0) applyFrame(r.out);
  }

  function bindDrag(el, id) {
    if (el._dragBound) return; el._dragBound = true;
    el.addEventListener('dragstart', (e) => {
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      dragSrc = id; if (e.dataTransfer) { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', String(id)); }
    });
    el.addEventListener('dragover', (e) => { if (dragSrc && el.hasAttribute('data-drag-target')) { e.preventDefault(); S.syncPreventCount += 1; } });
    el.addEventListener('drop', (e) => { if (dragSrc && el.hasAttribute('data-drag-target')) { e.preventDefault(); S.syncPreventCount += 1; dispatchDragDrop(dragSrc, id); } });
    el.addEventListener('keydown', (e) => {
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      if ((e.key === ' ' || e.code === 'Space') && !dragSrc) {
        e.preventDefault(); S.syncPreventCount += 1; dragSrc = id;
        const surf = el.closest('[data-drag-surface]') || document, col = el.closest('[data-drag-target]');
        dragTgts = Array.from(surf.querySelectorAll('[data-drag-target]')).map((n) => n._wid).filter(Boolean);
        dragIdx = col ? Math.max(0, dragTgts.indexOf(col._wid)) : 0;
        setDragHighlight(dragSrc, dragTgts[dragIdx] || 0);
      } else if (dragSrc === id && /^(Arrow(Down|Right|Up|Left)|Enter|Escape)$/.test(e.key)) {
        e.preventDefault(); S.syncPreventCount += 1;
        if (e.key === 'Escape') { dragSrc = 0; dragTgts = []; dragIdx = -1; setDragHighlight(0, 0); }
        else if (e.key === 'Enter') { if (dragTgts[dragIdx]) dispatchDragDrop(dragSrc, dragTgts[dragIdx]); }
        else if (dragTgts.length) { dragIdx = (dragIdx + ((e.key === 'ArrowDown' || e.key === 'ArrowRight') ? 1 : -1) + dragTgts.length) % dragTgts.length; setDragHighlight(dragSrc, dragTgts[dragIdx]); }
      }
    });
  }

  function encodeDomEvent(lid, ev, flags, e) {
    const w = new BW(128), t = e.target;
    const mods = (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
    w.u8(0); w.u32(lid);
    if ((flags & 4) || ev === 'input' || ev === 'change') {
      const val = t && 'value' in t ? String(t.value ?? '') : '', num = t && (t.type === 'number' || t.type === 'range') ? Number(val) : NaN;
      w.u8(1); w.str(val); w.u8(t && t.checked ? 1 : 0); w.u8(Number.isFinite(num) ? 1 : 0); if (Number.isFinite(num)) w.f64(num);
    } else if (ev === 'keydown' || ev === 'keyup') {
      w.u8(2); w.str(e.key || ''); w.str(e.code || ''); w.u8(mods); w.u8(e.repeat ? 1 : 0); w.u8(e.isComposing ? 1 : 0); w.str(t && 'value' in t ? t.value : '');
    } else if (ev.startsWith('pointer') || ev === 'click') {
      w.u8(3); w.u8(mods); w.f64(e.clientX || 0); w.f64(e.clientY || 0); w.i32(e.button || 0); w.u32(e.buttons || 0); w.i32(e.pointerId || 0);
    } else if (ev === 'toggle') { w.u8(4); w.u8(t && t.open ? 1 : 0); }
    else { w.u8(0); w.u8(mods); }
    return w.out();
  }

  function applyFrame(bytes) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const appEl = document.getElementById('app'), pCount = r.u32();
    S.patchTotal += pCount;
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 0) {
        const rid = r.u32(); r.u32(); const name = r.str();
        if (!nodes.has(rid)) { const d = mk('div'); d.dataset.actorRoot = name; appEl.appendChild(d); nodes.set(rid, d); }
      } else if (op === 1) {
        const id = r.u32(), tag = r.str(), svg = r.u8v();
        const el = svg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
        if (!svg && tag === 'button') el.type = 'button';
        el._wid = id;
        if (!svg && (tag === 'input' || tag === 'textarea')) {
          el.addEventListener('compositionstart', () => { el._comp = true; });
          el.addEventListener('compositionend', () => { el._comp = false; });
        }
        nodes.set(id, el);
      } else if (op === 2) { nodes.set(r.u32(), document.createTextNode(r.str())); }
      else if (op === 3) { const n = nodes.get(r.u32()), t = r.str(); if (n) n.nodeValue = t; }
      else if (op === 4) { const id = r.u32(), k = r.str(), v = r.str(), el = nodes.get(id); if (el) { el.setAttribute(k, v); if (k === 'data-drag-source' || k === 'data-drag-target') bindDrag(el, id); } }
      else if (op === 5) { const el = nodes.get(r.u32()), k = r.str(); if (el) el.removeAttribute(k); }
      else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) { const v = r.str(); if (el) { if (el.tagName === 'SELECT') el._pv = v; if (!el._comp && el.value !== v) { el.value = v; S.controlledInputWrites += 1; } } }
        else { const b = !!r.u8v(); if (el && BOOL_PROPS[pk]) el[BOOL_PROPS[pk]] = b; }
      } else if (op === 7) {
        const id = r.u32(), ev = r.str(), lid = r.u32(), flags = r.u8v(), el = nodes.get(id), key = `${id}:${ev}`;
        if (el && listeners.has(key)) { el.removeEventListener(ev, listeners.get(key)); listeners.delete(key); }
        if (el && lid !== 0) {
          const fn = (e) => {
            if ((flags & 1) || (flags & 8)) { e.preventDefault(); S.syncPreventCount += 1; }
            if (flags & 2) e.stopPropagation();
            if (ev === 'input' && el._comp) return;
            const res = callWasm(actorEx, 'actor', 'actor_dispatch_event', encodeDomEvent(lid, ev, flags, e));
            S.eventCount += 1; S.patchUs.push(res.us); if (res.rc === 0) applyFrame(res.out);
          };
          el.addEventListener(ev, fn); listeners.set(key, fn);
        }
      } else if (op === 8) {
        const p = nodes.get(r.u32()), c = nodes.get(r.u32()), b = r.u32();
        if (p && c) { p.insertBefore(c, b ? nodes.get(b) || null : null); if (p.tagName === 'SELECT' && p._pv !== undefined && p.value !== p._pv) p.value = p._pv; }
      } else if (op === 9) { const id = r.u32(), n = nodes.get(id); if (n && n.parentNode) n.parentNode.removeChild(n); nodes.delete(id); }
      else if (op === 10) { const el = nodes.get(r.u32()), open = !!r.u8v(), modal = !!r.u8v(); if (el && el.tagName === 'DIALOG' && el.open !== open) open ? (modal ? el.showModal() : el.show()) : el.close(); }
      else if (op === 11) { const el = nodes.get(r.u32()), open = !!r.u8v(); if (el && el.showPopover) { try { open ? el.showPopover() : el.hidePopover(); } catch {} } }
      else if (op === 12) { const el = nodes.get(r.u32()), ps = !!r.u8v(); if (el && el.focus) el.focus({ preventScroll: ps }); }
    }
    const eCount = r.u32(), effects = [];
    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) effects.push({ k: 1, id: r.u32(), actor: r.u32(), opKind: r.u8v(), op: r.str(), body: r.str() });
      else if (ek === 2) effects.push({ k: 2, id: r.u32() });
      else if (ek === 3) effects.push({ k: 3, id: r.u32(), ms: r.u32() });
    }
    for (let i = 0; i < 7; i++) S.telemetry[i] = r.u32();
    renderHud();
    for (const ef of effects) void runEffect(ef);
  }

  function buildWireReq(urlStr, methodStr, hasBody, bodyBytes, contentType) {
    const parsed = new URL(urlStr, location.href), rawP = urlStr.split('?')[0].split('#')[0];
    const segs = (rawP.includes('..') || rawP.includes('\\') ? rawP : parsed.pathname).split('/').filter(Boolean);
    const fields = segs.map((s, i) => ({ name: i, channel: 0, value: enc.encode(s) }));
    if (contentType) fields.push({ name: fields.length, channel: 2, value: enc.encode(contentType) });
    return { origin: parsed.origin === location.origin ? ORIGIN_SAME : ORIGIN_OTHER, method: METHODS[methodStr] ?? 99, credentials: 0, fields, hasBody, body: bodyBytes };
  }

  function brokerMediate(route, wireReq) {
    const cw = new BW(64);
    cw.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 }); cw.u8(1); cw.u32(apiSlot); cw.grant(route.grant); cw.u32(route.slot); cw.u32(route.slot); cw.u32(1); cw.u8(0);
    const opened = brokerStep(cw);
    if (opened.obs.t !== 3) return { ok: false, us: opened.us, obs: opened.obs };
    const call = opened.obs.call, handle = opened.obs.slot, adapter = { k: 2, grant: call.grant, inst: call.inst, gen: call.gen, inv: call.inv };
    const iw = new BW(256); iw.owner(adapter); iw.u8(2); iw.u32(handle); iw.u32(call.inv); iw.u32(route.slot); iw.u32(route.slot); iw.req(wireReq);
    const issued = brokerStep(iw);
    if (issued.obs.t !== 4) { const kw = new BW(32); kw.owner({ k: 0 }); kw.u8(6); kw.u32(call.inv); brokerStep(kw); return { ok: false, us: issued.us, obs: issued.obs }; }
    return { ok: true, us: issued.us, obs: issued.obs, adapter, handle, inv: call.inv, slot: route.slot, wireReq };
  }

  function deliverError(id, code, msg) { const w = new BW(64); w.u32(id); w.str(code); w.str(msg); const res = callWasm(actorEx, 'actor', 'actor_deliver_error', w.out()); if (res.rc === 0) applyFrame(res.out); }
  async function runEffect(ef) {
    if (ef.k === 2) { const c = inFlightCtrl.get(ef.id); if (c) { c.abort(); inFlightCtrl.delete(ef.id); } const t = timers.get(ef.id); if (t) { clearTimeout(t); timers.delete(ef.id); } return; }
    if (ef.k === 3) { timers.set(ef.id, setTimeout(() => { timers.delete(ef.id); const w = new BW(32); w.u32(ef.id); w.str('null'); const r = callWasm(actorEx, 'actor', 'actor_deliver_response', w.out()); if (r.rc === 0) applyFrame(r.out); }, ef.ms)); return; }
    const slot = S.config.op_to_slot[ef.op], route = slot !== undefined ? S.config.routes[slot] : null;
    if (!route) { S.blockedAttacks += 1; pushLog('DENIED', 'POST', ef.op, 0); deliverError(ef.id, 'denied', 'undeclared'); return; }
    const bodyBytes = enc.encode(ef.body || '{}'), wireReq = buildWireReq(route.path, route.method, route.method !== 'GET', bodyBytes, route.method !== 'GET' ? 'application/json' : null);
    const m = brokerMediate(route, wireReq);
    if (!m.ok || m.obs.t !== 4) { S.blockedAttacks += 1; pushLog('DENIED', route.method, route.path, m.us); deliverError(ef.id, 'denied', 'broker denied'); return; }
    lastDisp = { ...m, path: route.path, method: route.method }; S.dispatches += 1; S.inFlight += 1; pushLog('DISPATCH', route.method, route.path, m.us);
    const ctrl = new AbortController(); inFlightCtrl.set(ef.id, ctrl);
    try {
      const resp = await nativeFetch(route.path, { method: route.method, headers: { 'content-type': 'application/json' }, body: route.method === 'GET' ? undefined : ef.body, credentials: 'omit', signal: ctrl.signal });
      const text = await resp.text();
      const rw = new BW(48); rw.owner(m.adapter); rw.u8(3); rw.u32(m.inv); rw.u32(1); rw.u8(0); brokerStep(rw);
      if (!resp.ok) { deliverError(ef.id, 'io_failure', `HTTP ${resp.status}`); return; }
      const dw = new BW(text.length + 16); dw.u32(ef.id); dw.str(text);
      const res = callWasm(actorEx, 'actor', 'actor_deliver_response', dw.out()); S.patchUs.push(res.us); if (res.rc === 0) applyFrame(res.out);
    } catch (err) { deliverError(ef.id, 'io_failure', String(err && err.message || err)); }
    finally { inFlightCtrl.delete(ef.id); S.inFlight -= 1; renderHud(); }
  }

  function runAmbient(method, label) {
    const w = new BW(32); w.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 }); w.u8(9);
    const r = brokerStep(w), denied = r.obs.t === 0;
    if (denied) { S.blockedAttacks += 1; pushLog('DENIED', method, label, r.us); }
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }
  async function testUnauthorizedFetch(path = '/admin/secret') {
    await readyPromise; if (!S.config.routes[0]) return { ...runAmbient('GET', path), path };
    const m = brokerMediate(S.config.routes[0], buildWireReq(path, 'GET', false, new Uint8Array(0), null)), denied = !m.ok && m.obs.t === 0;
    if (denied) { S.blockedAttacks += 1; pushLog('DENIED', 'GET', path, m.us); }
    return { denied, path, observation: denied ? 'Denied' : 'Other', brokerUs: m.us };
  }
  async function testReplayAttack() {
    await readyPromise; if (!lastDisp) return runAmbient('REPLAY', 'no-grant ambient');
    const w = new BW(256); w.owner(lastDisp.adapter); w.u8(2); w.u32(lastDisp.handle); w.u32(lastDisp.inv); w.u32(lastDisp.slot); w.u32(lastDisp.slot); w.req(lastDisp.wireReq);
    const r = brokerStep(w), denied = r.obs.t === 0;
    if (denied) { S.blockedAttacks += 1; pushLog('DENIED', 'REPLAY', `inv#${lastDisp.inv} ${lastDisp.path}`, r.us); }
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }
  async function testAmbientAttack() { await readyPromise; return runAmbient('AMBIENT', 'globalThis.fetch'); }

  function mountHud() {
    if (hud || !document.body || !S.config) return;
    const pill = (c, l) => { const p = mk('span', `lab-actor-pill ${c}`), v = mk('span', 'lab-actor-pill-val', '0'); p.append(mk('span', 'lab-actor-pill-label', l), v); return { p, v }; };
    const btn = (id, c, l, fn) => { const b = mk('button', `lab-actor-btn ${c}`, l); b.id = id; b.type = 'button'; b.addEventListener('click', fn); return b; };
    const bar = mk('aside', 'lab-actor-bar'); bar.id = 'lab-actor-bar';
    const left = mk('div', 'lab-actor-left'), brand = mk('span', 'lab-actor-brand'), dot = mk('span', 'lab-actor-dot'), tabs = mk('nav', 'lab-actor-tabs');
    brand.append(dot, mk('span', '', 'WASM Actors'));
    for (const t of S.config.tabs) { const a = mk('a', t.id === S.config.app_id ? 'lab-actor-tab lab-actor-tab-active' : 'lab-actor-tab', t.label); a.href = t.href; a.title = t.subtitle; tabs.append(a); }
    left.append(brand, tabs);
    const metrics = mk('div', 'lab-actor-metrics'), pJs = pill('lab-actor-pill-zero', 'Actor JS / SES:'), pWasm = pill('lab-actor-pill-wasm', 'Actor+Broker WASM:'), pPatch = pill('lab-actor-pill-patch', 'Patch / Broker:'), pBlk = pill('lab-actor-pill-blocked', 'Dispatches / Blocked:');
    metrics.append(pJs.p, pWasm.p, pPatch.p, pBlk.p);
    const acts = mk('div', 'lab-actor-actions'), bLog = btn('lab-actor-btn-log', '', 'Telemetry ▾', () => { S.drawerOpen = !S.drawerOpen; renderHud(); });
    acts.append(btn('lab-actor-btn-unauth', 'lab-actor-btn-attack', 'Unauthorized', () => void testUnauthorizedFetch()), btn('lab-actor-btn-replay', 'lab-actor-btn-attack', 'Replay', () => void testReplayAttack()), bLog);
    bar.append(left, metrics, acts);
    const drawer = mk('aside', 'lab-actor-drawer'); drawer.id = 'lab-actor-drawer';
    const head = mk('div', 'lab-actor-drawer-head'), tw = mk('div'), meta = mk('div', 'lab-actor-drawer-meta', '');
    tw.append(mk('div', 'lab-actor-drawer-title', `Two-WASM Microkernel · ${S.config.app_label}`), meta);
    head.append(tw, btn('lab-actor-drawer-close', '', '×', () => { S.drawerOpen = false; renderHud(); }));
    const planes = mk('div', 'lab-actor-planes'), pl1 = mk('div', 'lab-actor-plane'), pl2 = mk('div', 'lab-actor-plane');
    pl1.append(mk('div', 'lab-actor-plane-k', 'ELIMINATED ACTOR JS + SES'), mk('div', 'lab-actor-plane-v', '0 B loaded'));
    pl2.append(mk('div', 'lab-actor-plane-k', 'LIVE WASM PLANES (O(1) BROKER)'), mk('div', 'lab-actor-plane-v', ''));
    planes.append(pl1, pl2);
    const logList = mk('ul', 'lab-actor-log'); logList.id = 'lab-actor-log';
    drawer.append(head, planes, logList); document.body.append(bar, drawer);
    hud = { dot, pJs: pJs.v, pWasm: pWasm.v, pPatch: pPatch.v, pBlk: pBlk.v, bLog, drawer, meta, pl1v: pl1.lastChild, pl2v: pl2.lastChild, logList };
    renderHud();
  }

  function renderHud() {
    if (!hud || !S.config) return;
    hud.dot.classList.toggle('lab-actor-dot-error', Boolean(S.error));
    hud.pJs.textContent = '0 B / 0 B';
    hud.pWasm.textContent = `${(S.actorWasmBytes / 1024).toFixed(0)}+${(S.brokerWasmBytes / 1024).toFixed(0)} KB`;
    hud.pPatch.textContent = `${avg(S.patchUs).toFixed(0)}µs / ${avg(S.brokerUs).toFixed(0)}µs`;
    hud.pBlk.textContent = `${S.dispatches} / ${S.blockedAttacks}`;
    hud.bLog.textContent = `Telemetry (${S.logs.length}) ${S.drawerOpen ? '▾' : '▸'}`;
    hud.pl1v.textContent = `0 B (saved ${((S.config.baseline_app_js_bytes + S.config.baseline_ses_js_bytes) / 1024).toFixed(1)} KB)`;
    hud.pl2v.textContent = `${S.telemetry[0]} nodes · ${S.patchTotal} patches · ${S.brokerSteps} steps`;
    hud.meta.textContent = `${(S.wirBytes / 1024).toFixed(1)} KB .wir · ${S.config.routes.length} verified routes · ${S.config.actor_count} actor(s)`;
    hud.drawer.classList.toggle('lab-actor-collapsed', !S.drawerOpen);
    hud.logList.replaceChildren();
    for (const e of S.logs.slice(0, 4)) {
      const li = mk('li', 'lab-actor-log-row');
      li.append(mk('span', `lab-actor-badge ${e.kind === 'DISPATCH' ? 'lab-actor-badge-dispatch' : 'lab-actor-badge-denied'}`, e.kind), mk('span', 'lab-actor-log-path', `${e.method} ${e.path}`), mk('span', 'lab-actor-log-us', e.us > 0 ? `${e.us.toFixed(0)}µs` : '<100µs'));
      hud.logList.append(li);
    }
  }

  async function boot() {
    const base = document.documentElement.dataset.appBase || '/apps/crm-board/';
    const [cR, wR, aR, bR] = await Promise.all([nativeFetch(`${base}config.json`, { cache: 'no-store' }), nativeFetch(`${base}app.wir`, { cache: 'no-store' }), nativeFetch('/actor_wasm_runtime.wasm', { cache: 'no-store' }), nativeFetch('/fetch_broker_wasm.wasm', { cache: 'no-store' })]);
    S.config = await cR.json();
    const [wBuf, aBuf, bBuf] = await Promise.all([wR.arrayBuffer(), aR.arrayBuffer(), bR.arrayBuffer()]);
    S.wirBytes = wBuf.byteLength; S.actorWasmBytes = aBuf.byteLength; S.brokerWasmBytes = bBuf.byteLength;
    globalThis.fetch = () => Promise.reject(new Error('WASM_BROKER_DENIED: ambient fetch disabled'));

    let aMem = null, bMem = null;
    const [aInst, bInst] = await Promise.all([WebAssembly.instantiate(aBuf, makeWasi(() => aMem)), WebAssembly.instantiate(bBuf, makeWasi(() => bMem))]);
    actorEx = aInst.instance.exports; aMem = actorEx.memory; brokerEx = bInst.instance.exports; bMem = brokerEx.memory;
    if ((actorEx.actor_abi_version() >>> 0) !== 1 || (brokerEx.broker_abi_version() >>> 0) !== 1) throw new Error('ABI mismatch');

    const iw = new BW(1024), rs = S.config.routes;
    iw.u32(1); iw.u32(0); iw.u32(WORK_LIMIT);
    for (let k = 0; k < 2; k++) { iw.u32(rs.length); for (const r of rs) iw.grant(r.grant); }
    iw.u32(rs.length);
    for (const r of rs) {
      iw.u32(r.plan.origin); iw.u8(r.plan.method); iw.u8(r.plan.credentials); iw.u32(r.plan.request_bytes); iw.u32(r.plan.fields.length);
      for (const f of r.plan.fields) { iw.u32(f.name); iw.u8(f.channel); iw.u32(f.max_bytes); if (f.fixed != null) { iw.u8(1); iw.bytes(enc.encode(f.fixed)); } else iw.u8(0); }
    }
    if (callWasm(brokerEx, 'broker', 'broker_init', iw.out()).rc !== 0) throw new Error('broker_init failed');
    const pw = new BW(256); pw.u32(rs.length + 16); pw.u32(rs.length);
    for (const r of rs) { pw.u8(1); pw.grant(r.grant); pw.u32(r.slot); pw.u32(r.slot); }
    if (callWasm(brokerEx, 'broker', 'broker_check_plan', pw.out()).rc !== 0) throw new Error('broker_check_plan rejected');
    const ew = new BW(32); ew.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 }); ew.u8(0);
    const enter = brokerStep(ew); if (enter.obs.t !== 2) throw new Error('broker Enter failed');
    apiSlot = enter.obs.slot;

    if (callWasm(actorEx, 'actor', 'actor_load_program', new Uint8Array(wBuf)).rc < 0) throw new Error('actor_load_program failed');
    const mRes = callWasm(actorEx, 'actor', 'actor_mount', null); S.patchUs.push(mRes.us);
    if (mRes.rc !== 0) throw new Error(`actor_mount rc=${mRes.rc}`);
    mountHud(); applyFrame(mRes.out); S.ready = true; document.documentElement.dataset.ready = 'true'; renderHud();
  }

  const readyPromise = boot().catch((err) => { S.error = String(err && err.message || err); document.documentElement.dataset.ready = 'false'; const a = document.getElementById('app'); if (a) a.textContent = `WASM Actor Shell Error: ${S.error}`; renderHud(); throw err; });
  globalThis.__WODGET_ACTOR_SHELL__ = Object.freeze({
    readyPromise, testUnauthorizedFetch, testReplayAttack, testAmbientAttack,
    toggleDrawer(open) { S.drawerOpen = typeof open === 'boolean' ? open : !S.drawerOpen; renderHud(); },
    getLogs() { return S.logs.slice(); },
    getStats: () => ({
      appId: S.config ? S.config.app_id : null, ready: S.ready, error: S.error, compiledActorJsBytes: 0, sesJsBytes: 0,
      baselineAppJsBytes: S.config ? S.config.baseline_app_js_bytes : 0, baselineSesJsBytes: S.config ? S.config.baseline_ses_js_bytes : 0,
      actorWasmBytes: S.actorWasmBytes, brokerWasmBytes: S.brokerWasmBytes, wirBytes: S.wirBytes,
      eventCount: S.eventCount, syncPreventCount: S.syncPreventCount, controlledInputWrites: S.controlledInputWrites,
      patchTotal: S.patchTotal, avgPatchUs: Number(avg(S.patchUs).toFixed(2)), avgBrokerUs: Number(avg(S.brokerUs).toFixed(2)),
      brokerSteps: S.brokerSteps, dispatches: S.dispatches, blockedAttacks: S.blockedAttacks, inFlight: S.inFlight,
      vdomNodesLive: S.telemetry[0], actionsTotal: S.telemetry[4], rendersTotal: S.telemetry[5], stateCommitsTotal: S.telemetry[6],
    }),
  });
})();

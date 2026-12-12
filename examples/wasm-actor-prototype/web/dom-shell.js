(() => {
  'use strict';
  // Ultra-thin JS DOM Shell for Wodget's Two-WASM-Module Microkernel.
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
    brokerSteps: 0, dispatches: 0, blockedAttacks: 0, inFlight: 0, drawerOpen: false,
    patchUs: [], brokerUs: [], telemetry: [0, 0, 0, 0, 0, 0, 0], logs: [],
    timing: { bootStartMs: 0, fetchDoneMs: 0, wasmInstMs: 0, mountMs: 0, bootDoneMs: 0 },
  };
  let actorEx = null, brokerEx = null, apiSlot = 0, lastDisp = null, hud = null, dragSession = null, guardSeq = 0;
  const nodes = new Map(), listeners = new Map(), inFlightCtrl = new Map(), timers = new Map(), hostViews = new Map(), historyWatchers = new Map(), navGuards = new Set();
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
  function deliverJson(id, val) {
    const text = typeof val === 'string' ? val : JSON.stringify(val);
    const dw = new BW(text.length + 16); dw.u32(id); dw.str(text);
    const res = callWasm(actorEx, 'actor', 'actor_deliver_response', dw.out());
    S.patchUs.push(res.us); if (res.rc === 0) applyFrame(res.out);
  }
  function deliverError(id, code, msg) { const w = new BW(64); w.u32(id); w.str(code); w.str(msg); const res = callWasm(actorEx, 'actor', 'actor_deliver_error', w.out()); if (res.rc === 0) applyFrame(res.out); }
  function dispatchJsonEvent(lid, obj) {
    if (!lid) return;
    const w = new BW(128); w.u8(0); w.u32(lid); w.u8(6); w.str(JSON.stringify(obj));
    const r = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out());
    S.eventCount += 1; S.patchUs.push(r.us); if (r.rc >= 0) applyFrame(r.out);
  }

  // ---- Route URL parsing & formatting for history_watch / history_push / history_replace ----
  function routeSpecs(cfg) {
    if (!cfg || !cfg.routes) return [];
    const entries = Object.entries(cfg.routes).map(([tag, spec]) => {
      const segs = spec.path === '/' ? [] : spec.path.slice(1).split('/');
      const literals = segs.filter((s) => !s.startsWith(':')).length;
      return { tag, spec, segs, literals };
    });
    entries.sort((a, b) => b.literals - a.literals);
    return entries;
  }
  function parseRouteUrl(cfg, pathname, search) {
    const base = (S.config && S.config.base_path) || '/';
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    let rel = pathname.startsWith(trimBase) ? pathname.slice(trimBase.length) : pathname;
    if (!rel || rel === '/index.html') rel = '/';
    if (!rel.startsWith('/')) rel = '/' + rel;
    if (rel.length > 1 && rel.endsWith('/')) rel = rel.slice(0, -1);
    const parts = rel === '/' ? [] : rel.slice(1).split('/').map((p) => { try { return decodeURIComponent(p); } catch { return p; } });
    const params = new URLSearchParams(search || '');
    for (const { tag, spec, segs } of routeSpecs(cfg)) {
      if (segs.length !== parts.length) continue;
      const payload = {}; let ok = true;
      for (let i = 0; i < segs.length; i++) {
        if (segs[i].startsWith(':')) payload[segs[i].slice(1)] = parts[i];
        else if (segs[i] !== parts[i]) { ok = false; break; }
      }
      if (!ok) continue;
      const qSpec = spec.query || {};
      for (const [qk, field] of Object.entries(qSpec)) payload[field] = params.has(qk) ? params.get(qk) : null;
      const hasFields = Object.keys(payload).length > 0;
      return { route: { tag, value: hasFields ? payload : null } };
    }
    if (cfg && cfg.fallback) return { route: { tag: cfg.fallback, value: null } };
    return { route: null };
  }
  function formatRouteUrl(cfg, route) {
    const base = (S.config && S.config.base_path) || '/';
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    const spec = cfg && cfg.routes && route && cfg.routes[route.tag];
    if (!spec) return base;
    const val = (route && route.value) || {};
    let path = spec.path === '/' ? '/' : '/' + spec.path.slice(1).split('/').map((s) => s.startsWith(':') ? encodeURIComponent(String(val[s.slice(1)] ?? '')) : s).join('/');
    const q = new URLSearchParams();
    for (const [qk, field] of Object.entries(spec.query || {})) {
      if (val[field] !== null && val[field] !== undefined && val[field] !== '') q.set(qk, String(val[field]));
    }
    const qs = q.toString();
    return trimBase + path + (qs ? `?${qs}` : '');
  }
  function notifyHistoryWatchers() {
    for (const [id, watcher] of Array.from(historyWatchers.entries())) {
      deliverJson(id, parseRouteUrl(watcher.cfg, location.pathname, location.search));
    }
  }
  async function allowNavigation() {
    for (const g of Array.from(navGuards)) { if (!(await g.ask())) return false; }
    return true;
  }
  function syncRouteHref(el) {
    const op = el.dataset.routeOp, arg = el.dataset.routeArg;
    const hostOp = op && S.config && S.config.host_ops && S.config.host_ops[op];
    if (hostOp && arg) {
      try { el.setAttribute('href', formatRouteUrl(hostOp.configuration, JSON.parse(arg))); } catch {}
    }
    if (!el._routeClickBound && op) {
      el._routeClickBound = true;
      el.addEventListener('click', (e) => {
        if (listeners.has(`${el._wid}:click`)) return;
        e.preventDefault(); S.syncPreventCount += 1;
        const hOp = S.config.host_ops && S.config.host_ops[el.dataset.routeOp];
        if (!hOp || !el.dataset.routeArg) return;
        void (async () => {
          if (!(await allowNavigation())) return;
          const url = formatRouteUrl(hOp.configuration, JSON.parse(el.dataset.routeArg));
          if (hOp.adapter === 'history_replace') history.replaceState(null, '', url);
          else history.pushState(null, '', url);
          notifyHistoryWatchers();
        })();
      });
    }
  }

  // ---- Classic-Parity Pointer & Keyboard Drag & Drop (Preview + Column Highlight) ----
  const dragStyle = (el, vals) => { for (const [k, v] of Object.entries(vals)) el.style.setProperty(k, v, 'important'); };
  function makeSafeDragClone(srcEl) {
    const orig = (srcEl.closest && srcEl.closest('[data-drag-preview]')) || srcEl;
    if (orig.matches('canvas,video,audio,iframe,object') || orig.querySelector('canvas,video,audio,iframe,object')) {
      const fb = mk('div', 'lab-drag-fallback', srcEl.getAttribute('aria-label') || srcEl.textContent || 'Item');
      dragStyle(fb, { background: '#fff', color: '#222', padding: '8px', border: '1px solid #888' }); fb.inert = true; fb.setAttribute('aria-hidden', 'true'); return fb;
    }
    const clone = orig.cloneNode(true), os = [orig, ...orig.querySelectorAll('*')], cs = [clone, ...clone.querySelectorAll('*')];
    clone.inert = true;
    for (let i = 0; i < cs.length; i++) {
      const el = cs[i], o = os[i]; if (!o) continue;
      const st = getComputedStyle(o); for (const n of st) el.style.setProperty(n, st.getPropertyValue(n));
      el.style.animation = 'none'; el.style.transition = 'none'; el.style.setProperty('pointer-events', 'none', 'important');
      for (const a of Array.from(el.attributes)) if (/^(id|for|autofocus|aria-|data-|on)/.test(a.name)) el.removeAttribute(a.name);
      if (el.matches('input,textarea,select,button')) el.disabled = true;
      el.setAttribute('tabindex', '-1');
    }
    clone.setAttribute('aria-hidden', 'true'); return clone;
  }
  function setDragOver(s, tgt) { if (s.targetEl === tgt) return; if (s.targetEl) s.targetEl.removeAttribute('data-drag-over'); s.targetEl = tgt || null; if (s.targetEl) s.targetEl.setAttribute('data-drag-over', 'true'); }
  function hitDragTarget(s, x, y) {
    const surf = s.surfaceEl || document, srcCol = s.sourceEl.closest('[data-drag-target]');
    const ok = (el) => el && el.hasAttribute && el.hasAttribute('data-drag-target') && el !== srcCol && el.getAttribute('data-drag-disabled') !== 'true';
    for (let cur = document.elementFromPoint(x, y); cur && (surf === document || surf.contains(cur)); cur = cur.parentElement) if (ok(cur)) return cur;
    for (const el of surf.querySelectorAll('[data-drag-target]')) { if (!ok(el)) continue; const r = el.getBoundingClientRect(); if (r.width > 0 && r.height > 0 && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom) return el; }
    return null;
  }
  function cancelDrag() {
    if (!dragSession) return;
    const s = dragSession; dragSession = null;
    if (s.abort) s.abort.abort(); if (s.previewEl) s.previewEl.remove(); if (s.overlayHost) s.overlayHost.remove();
    for (const n of nodes.values()) if (n.nodeType === 1) { n.removeAttribute('data-dragging'); n.removeAttribute('data-drag-over'); }
  }
  function activateDrag(s) {
    if (s.active) return; s.active = true; s.sourceEl.setAttribute('data-dragging', 'true');
    const host = mk('div', 'lab-drag-layer'); host.setAttribute('aria-hidden', 'false');
    dragStyle(host, { all: 'initial', display: 'contents', visibility: 'visible', opacity: '1', 'pointer-events': 'none' });
    const shadow = host.attachShadow({ mode: 'open' }); document.body.appendChild(host); s.overlayHost = host;
    if (!s.keyboard) {
      const orig = (s.sourceEl.closest && s.sourceEl.closest('[data-drag-preview]')) || s.sourceEl, clone = makeSafeDragClone(s.sourceEl);
      clone.classList.add('lab-drag-overlay');
      dragStyle(clone, { position: 'fixed', 'z-index': '2147483647', 'pointer-events': 'none', opacity: '.9', 'box-shadow': '0 8px 24px #0003', margin: '0' });
      clone.style.width = `${orig.getBoundingClientRect().width}px`; clone.style.left = `${s.x + 12}px`; clone.style.top = `${s.y + 12}px`;
      shadow.appendChild(clone); s.previewEl = clone;
    }
  }
  function dispatchDragDrop(srcId, tgtId) { cancelDrag(); const w = new BW(16); w.u8(1); w.u32(srcId); w.u32(tgtId); const r = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out()); S.eventCount += 1; S.patchUs.push(r.us); if (r.rc >= 0) applyFrame(r.out); }
  function bindDrag(el, id) {
    if (el._dragBound) return; el._dragBound = true;
    el.addEventListener('dragstart', (e) => { if (el.hasAttribute('data-drag-source') && !el.disabled) e.preventDefault(); });
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || !e.isPrimary || !el.hasAttribute('data-drag-source') || el.disabled) return;
      const surf = el.closest('[data-drag-surface]') || document; if (surf !== document && surf.getAttribute('data-drag-disabled') === 'true') return;
      cancelDrag(); const abort = new AbortController(), sig = { signal: abort.signal };
      const s = { srcId: id, sourceEl: el, surfaceEl: surf, keyboard: false, active: false, pointerId: e.pointerId, startX: e.clientX, startY: e.clientY, x: e.clientX, y: e.clientY, targetEl: null, targets: [], targetIdx: -1, previewEl: null, overlayHost: null, abort };
      dragSession = s; try { el.setPointerCapture(e.pointerId); } catch {}
      window.addEventListener('blur', () => { if (dragSession === s) cancelDrag(); }, sig);
      el.addEventListener('pointermove', (mv) => {
        if (dragSession !== s || mv.pointerId !== s.pointerId) return;
        s.x = mv.clientX; s.y = mv.clientY;
        if (!s.active && Math.hypot(s.x - s.startX, s.y - s.startY) >= 5) activateDrag(s);
        if (s.active) { mv.preventDefault(); if (s.previewEl) { s.previewEl.style.left = `${s.x + 12}px`; s.previewEl.style.top = `${s.y + 12}px`; } setDragOver(s, hitDragTarget(s, s.x, s.y)); }
      }, sig);
      el.addEventListener('pointerup', (up) => {
        if (dragSession !== s || up.pointerId !== s.pointerId) return;
        if (!s.active) { cancelDrag(); return; }
        const hit = hitDragTarget(s, up.clientX, up.clientY) || s.targetEl;
        if (hit && hit._wid) dispatchDragDrop(s.srcId, hit._wid); else cancelDrag();
      }, sig);
      el.addEventListener('pointercancel', (ce) => { if (dragSession === s && ce.pointerId === s.pointerId) cancelDrag(); }, sig);
      el.addEventListener('lostpointercapture', (le) => { if (dragSession === s && le.pointerId === s.pointerId) cancelDrag(); }, sig);
    });
    el.addEventListener('keydown', (e) => {
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      if ((e.key === ' ' || e.code === 'Space') && !dragSession) {
        const surf = el.closest('[data-drag-surface]') || document, srcCol = el.closest('[data-drag-target]');
        if (surf !== document && surf.getAttribute('data-drag-disabled') === 'true') return;
        e.preventDefault(); S.syncPreventCount += 1;
        const tgts = Array.from(surf.querySelectorAll('[data-drag-target]')).filter((n) => n._wid && n !== srcCol);
        if (!tgts.length) return;
        const s = { srcId: id, sourceEl: el, surfaceEl: surf, keyboard: true, active: false, pointerId: -1, startX: 0, startY: 0, x: 0, y: 0, targetEl: null, targets: tgts, targetIdx: 0, previewEl: null, overlayHost: null, abort: new AbortController() };
        dragSession = s; activateDrag(s); setDragOver(s, tgts[0]);
      } else if (dragSession && dragSession.keyboard && dragSession.srcId === id && /^(Arrow(Down|Right|Up|Left)|Enter| |Escape)$/.test(e.key)) {
        e.preventDefault(); S.syncPreventCount += 1;
        if (e.key === 'Escape') cancelDrag();
        else if (e.key === 'Enter' || e.key === ' ') { const t = dragSession.targetEl || dragSession.targets[dragSession.targetIdx]; if (t && t._wid) dispatchDragDrop(dragSession.srcId, t._wid); else cancelDrag(); }
        else if (dragSession.targets.length) { dragSession.targetIdx = (dragSession.targetIdx + ((e.key === 'ArrowDown' || e.key === 'ArrowRight') ? 1 : -1) + dragSession.targets.length) % dragSession.targets.length; setDragOver(dragSession, dragSession.targets[dragSession.targetIdx]); }
      }
    });
  }

  // ---- Host View Adapters (`OP_SYNC_HOST`) ----
  function mountHostView(el, adapter, cfg, getLid) {
    if (adapter === 'canvas_points') {
      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Point plot. Use left and right arrows to select a point.');
      canvas.style.width = '100%'; canvas.style.height = '260px'; canvas.style.display = 'block'; canvas.style.cursor = 'pointer';
      el.replaceChildren(canvas);
      const ctx = canvas.getContext('2d');
      let scene = { points: [], selected: '' }, active = 0, live = true;
      const pos = (p) => [28 + Math.min(100, Math.max(0, p.x)) * (canvas.width - 56) / 100, 24 + Math.min(100, Math.max(0, p.y)) * (canvas.height - 48) / 100];
      const draw = () => {
        if (!live || !ctx) return;
        canvas.width = Math.max(200, Math.min(2048, el.clientWidth || 640)); canvas.height = 260;
        ctx.fillStyle = '#edf4ee'; ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.strokeStyle = '#d3e3d8'; ctx.lineWidth = 1;
        for (let g = 1; g < 5; g++) {
          const gx = (canvas.width * g) / 5, gy = (canvas.height * g) / 5;
          ctx.beginPath(); ctx.moveTo(gx, 0); ctx.lineTo(gx, canvas.height); ctx.stroke();
          ctx.beginPath(); ctx.moveTo(0, gy); ctx.lineTo(canvas.width, gy); ctx.stroke();
        }
        ctx.font = '600 12px system-ui, sans-serif';
        for (const p of scene.points || []) {
          const [x, y] = pos(p), sel = p.id === scene.selected;
          if (sel) { ctx.beginPath(); ctx.arc(x, y, 13, 0, Math.PI * 2); ctx.fillStyle = 'rgba(29,78,216,0.18)'; ctx.fill(); }
          ctx.beginPath(); ctx.arc(x, y, sel ? 8 : 6, 0, Math.PI * 2); ctx.fillStyle = sel ? '#1d4ed8' : '#1b5e44'; ctx.fill();
          ctx.strokeStyle = '#ffffff'; ctx.lineWidth = 2; ctx.stroke();
          const rightEdge = x > canvas.width - 135;
          ctx.textAlign = rightEdge ? 'right' : 'left';
          ctx.fillStyle = '#162620'; ctx.fillText(p.label, rightEdge ? x - 12 : x + 12, y + 4);
        }
      };
      const choose = (idx) => {
        if (!live || !scene.points || !scene.points.length) return;
        active = (idx + scene.points.length) % scene.points.length;
        dispatchJsonEvent(getLid(), { id: scene.points[active].id });
      };
      canvas.addEventListener('keydown', (e) => {
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { e.preventDefault(); S.syncPreventCount += 1; choose(active + (e.key === 'ArrowRight' ? 1 : -1)); }
        else if (e.key === 'Enter') choose(active);
      });
      canvas.addEventListener('click', (e) => {
        const rect = canvas.getBoundingClientRect(), x = (e.clientX - rect.left) * canvas.width / rect.width, y = (e.clientY - rect.top) * canvas.height / rect.height;
        let nearest = -1, dist = Infinity;
        (scene.points || []).forEach((p, i) => { const [px, py] = pos(p), d = (x - px) ** 2 + (y - py) ** 2; if (d < dist) { dist = d; nearest = i; } });
        if (nearest >= 0) choose(nearest);
      });
      const ro = new ResizeObserver(draw); ro.observe(el);
      return {
        update(v) { scene = v || { points: [], selected: '' }; active = Math.max(0, (scene.points || []).findIndex((p) => p.id === scene.selected)); draw(); },
        dispose() { live = false; ro.disconnect(); canvas.remove(); },
      };
    }
    if (adapter === 'timer_countdown') {
      let handle = null, state = null, live = true;
      const clear = () => { if (handle !== null) { clearTimeout(handle); handle = null; } };
      const schedule = () => {
        clear();
        if (!live || !state || state.paused || state.fired) return;
        handle = setTimeout(() => {
          handle = null; if (!live || !state || state.paused || state.fired) return;
          state.remaining = 0; state.fired = true;
          dispatchJsonEvent(getLid(), { token: state.token });
        }, Math.max(0, Math.ceil(state.remaining)));
      };
      return {
        update(v) {
          const now = performance.now();
          if (state && state.token === v.token && state.milliseconds === v.milliseconds) {
            const rem = state.paused || state.fired ? state.remaining : Math.max(0, state.remaining - Math.max(0, now - state.at));
            state = { milliseconds: v.milliseconds, token: v.token, paused: !!v.paused, remaining: rem, at: now, fired: state.fired };
          } else {
            state = { milliseconds: v.milliseconds, token: v.token, paused: !!v.paused, remaining: Number(v.milliseconds) || 0, at: now, fired: false };
          }
          schedule();
        },
        dispose() { live = false; clear(); },
      };
    }
    if (adapter === 'timer_once') {
      let handle = null, lastTok = null, live = true;
      return {
        update(v) {
          if (!v || v.token === lastTok) return;
          lastTok = v.token; if (handle !== null) clearTimeout(handle);
          handle = setTimeout(() => { handle = null; if (live) dispatchJsonEvent(getLid(), {}); }, Math.max(0, Number(v.milliseconds) || 0));
        },
        dispose() { live = false; if (handle !== null) clearTimeout(handle); },
      };
    }
    if (adapter === 'shortcut') {
      let cur = { enabled: false };
      const onKey = (e) => {
        if (!cur.enabled || e.defaultPrevented || e.repeat || e.isComposing || !cfg) return;
        if (e.target && e.target.closest && e.target.closest('input,textarea,select,[contenteditable]')) return;
        if (e.key.toLowerCase() === String(cfg.key || '').toLowerCase() && !!e.ctrlKey === !!cfg.ctrl && !!e.altKey === !!cfg.alt && !!e.shiftKey === !!cfg.shift && !!e.metaKey === !!cfg.meta) {
          e.preventDefault(); S.syncPreventCount += 1; dispatchJsonEvent(getLid(), {});
        }
      };
      document.addEventListener('keydown', onKey);
      return { update(v) { cur = v || { enabled: false }; }, dispose() { document.removeEventListener('keydown', onKey); } };
    }
    if (adapter === 'navigation_guard') {
      let cur = { dirty: false, answer: 0, allow: false }, pending = null;
      const g = {
        ask() {
          if (!cur.dirty) return Promise.resolve(true);
          if (pending) return Promise.resolve(false);
          return new Promise((resolve) => {
            const id = ++guardSeq; pending = { id, resolve };
            queueMicrotask(() => { if (pending && pending.id === id) dispatchJsonEvent(getLid(), { id }); });
          });
        },
      };
      navGuards.add(g);
      return {
        update(v) { cur = v || cur; if (pending && cur.answer === pending.id) { const p = pending; pending = null; p.resolve(!!cur.allow); } },
        dispose() { navGuards.delete(g); if (pending) { const p = pending; pending = null; p.resolve(false); } },
      };
    }
    if (adapter === 'relative_clock') {
      let handle = null, live = true;
      return {
        update(v) {
          if (handle !== null) clearInterval(handle);
          const ms = Math.max(1000, Number(v && v.interval_ms) || 60000);
          queueMicrotask(() => { if (live) dispatchJsonEvent(getLid(), { now: Math.floor(Date.now() / 1000) }); });
          handle = setInterval(() => { if (live) dispatchJsonEvent(getLid(), { now: Math.floor(Date.now() / 1000) }); }, ms);
        },
        dispose() { live = false; if (handle !== null) clearInterval(handle); },
      };
    }
    return { update() {}, dispose() {} };
  }
  function syncHostView(nodeId, op, lid, argJson) {
    const el = nodes.get(nodeId); if (!el) return;
    const hostOp = S.config && S.config.host_ops && S.config.host_ops[op];
    const adapter = hostOp ? hostOp.adapter : op, cfg = hostOp ? hostOp.configuration : null;
    let entry = hostViews.get(nodeId);
    if (!entry || entry.op !== op) {
      if (entry) entry.inst.dispose();
      entry = { op, lid, inst: null };
      entry.inst = mountHostView(el, adapter, cfg, () => entry.lid);
      hostViews.set(nodeId, entry);
    }
    entry.lid = lid;
    try { entry.inst.update(JSON.parse(argJson || '{}')); } catch {}
  }

  function encodeDomEvent(lid, ev, flags, e) {
    const w = new BW(128), t = e.target;
    const mods = (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
    w.u8(0); w.u32(lid);
    if ((flags & 4) || ev === 'input' || ev === 'change') {
      const val = t && 'value' in t ? String(t.value ?? '') : '', num = t && (t.type === 'number' || t.type === 'range') ? Number(val) : NaN;
      w.u8(1); w.str(val); w.u8(t && t.checked ? 1 : 0); w.u8(Number.isFinite(num) ? 1 : 0); if (Number.isFinite(num)) w.f64(num);
    } else if (ev === 'keydown' || ev === 'keyup') {
      w.u8(2); w.str(e.key || ''); w.str(e.code || ''); w.u8(mods); w.u8(e.repeat ? 1 : 0); w.u8(e.isComposing ? 1 : 0); w.str(t && 'value' in t ? t.value : ''); w.f64(e.timeStamp || 0);
    } else if (ev.startsWith('pointer') || ev === 'click') {
      w.u8(3); w.u8(mods); w.f64(e.clientX || 0); w.f64(e.clientY || 0); w.i32(e.button || 0); w.u32(e.buttons || 0); w.i32(e.pointerId || 0);
    } else if (ev === 'toggle') {
      const open = e.newState ? e.newState === 'open' : Boolean(t && (t.open || (t.matches && t.matches(':popover-open'))));
      w.u8(4); w.u8(open ? 1 : 0);
    } else if (ev === 'cancel') {
      w.u8(5); w.str('escape');
    } else { w.u8(0); w.u8(mods); }
    return w.out();
  }

  function positionAnchoredPopover(el) {
    const aid = el.dataset.anchor; if (!aid) return;
    const anchor = document.getElementById(aid); if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    el.style.position = 'fixed';
    el.style.margin = '0';
    el.style.left = `${Math.max(8, Math.min(window.innerWidth - 220, Math.round(rect.left)))}px`;
    el.style.top = `${Math.max(52, Math.min(window.innerHeight - 80, Math.round(rect.bottom + 4)))}px`;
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
        if (!nodes.has(rid)) { const d = mk('div'); d.dataset.actorRoot = name; d.dataset.compartment = name; if (S.config && S.config.profile === 'web-uix-1') { d.dataset.ifcActor = name; } appEl.appendChild(d); nodes.set(rid, d); }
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
      else if (op === 4) {
        const id = r.u32(), k = r.str(), v = r.str(), el = nodes.get(id);
        if (el) {
          el.setAttribute(k, v);
          if (k === 'data-drag-source' || k === 'data-drag-target') bindDrag(el, id);
          if (k === 'data-route-op' || k === 'data-route-arg') syncRouteHref(el);
        }
      } else if (op === 5) { const el = nodes.get(r.u32()), k = r.str(); if (el) el.removeAttribute(k); }
      else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) { const v = r.str(); if (el) { if (el.tagName === 'SELECT') el._pv = v; if (!el._comp && el.value !== v) { el.value = v; S.controlledInputWrites += 1; } } }
        else { const b = !!r.u8v(); if (el && BOOL_PROPS[pk]) el[BOOL_PROPS[pk]] = b; }
      } else if (op === 7) {
        const id = r.u32(), ev = r.str(), lid = r.u32(), flags = r.u8v(), el = nodes.get(id), key = `${id}:${ev}`;
        if (el && listeners.has(key)) {
          const prev = listeners.get(key);
          if (ev === 'focuswithin') { el.removeEventListener('focusin', prev.inFn); el.removeEventListener('focusout', prev.outFn); }
          else el.removeEventListener(ev, prev);
          listeners.delete(key);
        }
        if (el && lid !== 0) {
          if (ev === 'focuswithin') {
            const inFn = () => { if (!el._fw) { el._fw = true; dispatchJsonEvent(lid, { within: true }); } };
            const outFn = (e) => { if (el._fw && (!e.relatedTarget || !el.contains(e.relatedTarget))) { el._fw = false; dispatchJsonEvent(lid, { within: false }); } };
            el.addEventListener('focusin', inFn); el.addEventListener('focusout', outFn);
            listeners.set(key, { inFn, outFn });
          } else {
            const fn = (e) => {
              if ((flags & 1) || (flags & 8)) { e.preventDefault(); S.syncPreventCount += 1; }
              if (flags & 2) e.stopPropagation();
              if (ev === 'input' && el._comp) return;
              const res = callWasm(actorEx, 'actor', 'actor_dispatch_event', encodeDomEvent(lid, ev, flags, e));
              if (res.rc >= 0) {
                if ((res.rc & 1) && !e.defaultPrevented) { e.preventDefault(); S.syncPreventCount += 1; }
                if (res.rc & 2) e.stopPropagation();
              }
              S.eventCount += 1; S.patchUs.push(res.us); if (res.rc >= 0) applyFrame(res.out);
            };
            el.addEventListener(ev, fn); listeners.set(key, fn);
          }
        }
      } else if (op === 8) {
        const p = nodes.get(r.u32()), c = nodes.get(r.u32()), b = r.u32();
        if (p && c) { p.insertBefore(c, b ? nodes.get(b) || null : null); if (p.tagName === 'SELECT' && p._pv !== undefined && p.value !== p._pv) p.value = p._pv; }
      } else if (op === 9) {
        const id = r.u32(), n = nodes.get(id), hv = hostViews.get(id);
        if (hv) { hv.inst.dispose(); hostViews.delete(id); }
        if (n && n.parentNode) n.parentNode.removeChild(n);
        nodes.delete(id);
      } else if (op === 10) {
        const el = nodes.get(r.u32()), open = !!r.u8v(), modal = !!r.u8v();
        if (el && el.tagName === 'DIALOG' && el.open !== open) { try { open ? (modal ? el.showModal() : el.show()) : el.close(); } catch {} }
      } else if (op === 11) {
        const el = nodes.get(r.u32()), open = !!r.u8v();
        if (el && el.showPopover) {
          try {
            if (open) { if (!el.matches(':popover-open')) el.showPopover(); positionAnchoredPopover(el); }
            else {
              const hadFocus = el.contains(document.activeElement);
              if (el.matches(':popover-open')) el.hidePopover();
              if (hadFocus && el.dataset.focusFallback) { const fb = document.getElementById(el.dataset.focusFallback); if (fb && fb.focus) fb.focus({ preventScroll: true }); }
            }
          } catch {}
        }
      } else if (op === 12) { const el = nodes.get(r.u32()), ps = !!r.u8v(); if (el && el.focus) el.focus({ preventScroll: ps }); }
      else if (op === 13) { syncHostView(r.u32(), r.str(), r.u32(), r.str()); }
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

  async function runHostOp(ef, hostOp) {
    const adapter = hostOp.adapter, cfg = hostOp.configuration || {};
    let arg = null; try { arg = JSON.parse(ef.body || 'null'); } catch {}
    if (adapter === 'history_watch') {
      historyWatchers.set(ef.id, { op: ef.op, cfg });
      deliverJson(ef.id, parseRouteUrl(cfg, location.pathname, location.search));
      return;
    }
    if (adapter === 'history_push' || adapter === 'history_replace') {
      if (!(await allowNavigation())) { deliverError(ef.id, 'cancelled', 'navigation blocked'); return; }
      const url = formatRouteUrl(cfg, arg);
      if (adapter === 'history_replace') history.replaceState(null, '', url);
      else history.pushState(null, '', url);
      const next = parseRouteUrl(cfg, location.pathname, location.search);
      notifyHistoryWatchers();
      deliverJson(ef.id, next);
      return;
    }
    if (adapter === 'preference_read' || adapter === 'preference_write') {
      const k = JSON.stringify(['wodget-pref', cfg.namespace, cfg.session, cfg.version, cfg.key]);
      try {
        if (adapter === 'preference_write') { sessionStorage.setItem(k, JSON.stringify({ value: arg })); deliverJson(ef.id, { value: arg }); }
        else { const raw = sessionStorage.getItem(k); deliverJson(ef.id, raw ? JSON.parse(raw) : { value: null }); }
      } catch { deliverJson(ef.id, { value: null }); }
      return;
    }
    if (adapter === 'session_info') {
      deliverJson(ef.id, { available: sessionStorage.getItem('interface-signed-out') !== 'yes', principal: 'user:local:synthetic-user', name: 'Synthetic member' });
      return;
    }
    if (adapter === 'session_end') { sessionStorage.setItem('interface-signed-out', 'yes'); deliverJson(ef.id, {}); return; }
    if (adapter === 'focus') {
      const t = arg && arg.target;
      const el = typeof t === 'number' ? nodes.get(t) : (typeof t === 'string' ? document.getElementById(t) : (t && t.id ? document.getElementById(t.id) : null));
      if (el && el.focus) { el.focus({ preventScroll: Boolean(arg && arg.prevent_scroll) }); deliverJson(ef.id, { tag: 'Ok', value: 'focused' }); }
      else deliverJson(ef.id, { tag: 'Ok', value: 'not_mounted' });
      return;
    }
    if (adapter === 'scroll_to') {
      const t = arg && arg.target;
      const el = typeof t === 'number' ? nodes.get(t) : (typeof t === 'string' ? document.getElementById(t) : (t && t.id ? document.getElementById(t.id) : null));
      if (el && el.scrollIntoView) el.scrollIntoView({ behavior: 'auto', block: 'nearest' });
      deliverJson(ef.id, { tag: 'Ok', value: el ? 'scrolled' : 'not_mounted' });
      return;
    }
    if (adapter === 'external_open') { deliverJson(ef.id, {}); return; }
    if (adapter === 'clipboard_write') {
      try { if (navigator.clipboard && arg && arg.text) await navigator.clipboard.writeText(String(arg.text)); } catch {}
      deliverJson(ef.id, { tag: 'Ok', value: 'copied' });
      return;
    }
    deliverError(ef.id, 'unsupported', `unknown host adapter ${adapter}`);
  }

  async function runEffect(ef) {
    if (ef.k === 2) {
      historyWatchers.delete(ef.id);
      const c = inFlightCtrl.get(ef.id); if (c) { c.abort(); inFlightCtrl.delete(ef.id); }
      const t = timers.get(ef.id); if (t) { clearTimeout(t); timers.delete(ef.id); }
      return;
    }
    if (ef.k === 3) { timers.set(ef.id, setTimeout(() => { timers.delete(ef.id); deliverJson(ef.id, 'null'); }, ef.ms)); return; }
    const hostOp = S.config.host_ops && S.config.host_ops[ef.op];
    if (hostOp) { await runHostOp(ef, hostOp); return; }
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
      deliverJson(ef.id, text);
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
    const left = mk('div', 'lab-actor-left'), brand = mk('span', 'lab-actor-brand'), dot = mk('span', 'lab-actor-dot');
    brand.append(dot, mk('span', '', 'WASM Actors'));
    const sel = mk('select', 'lab-actor-select'); sel.setAttribute('aria-label', 'Switch app');
    for (const t of S.config.tabs) { const o = mk('option', '', t.label); o.value = t.href; if (t.id === S.config.app_id) o.selected = true; sel.append(o); }
    sel.addEventListener('change', () => { location.assign(sel.value); });
    const modeLink = mk('a', 'lab-actor-mode-link', 'Compare Classic JS+SES'); modeLink.href = S.config.classic_base_path;
    left.append(brand, sel, modeLink);
    const metrics = mk('div', 'lab-actor-metrics'), pJs = pill('lab-actor-pill-zero', 'Actor JS / SES:'), pWasm = pill('lab-actor-pill-wasm', 'Actor+Broker WASM:'), pPatch = pill('lab-actor-pill-patch', 'Patch / Broker:'), pBlk = pill('lab-actor-pill-blocked', 'Dispatches / Blocked:');
    metrics.append(pJs.p, pWasm.p, pPatch.p, pBlk.p);
    const acts = mk('div', 'lab-actor-actions'), bLog = btn('lab-actor-btn-log', '', 'Telemetry ▸', () => { S.drawerOpen = !S.drawerOpen; renderHud(); });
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
    S.timing.bootStartMs = performance.now();
    const base = document.documentElement.dataset.appBase || '/apps/crm/';
    const [cR, wR, aR, bR] = await Promise.all([nativeFetch(`${base}config.json`, { cache: 'no-store' }), nativeFetch(`${base}app.wir`, { cache: 'no-store' }), nativeFetch('/actor_wasm_runtime.wasm', { cache: 'no-store' }), nativeFetch('/fetch_broker_wasm.wasm', { cache: 'no-store' })]);
    S.config = await cR.json();
    const [wBuf, aBuf, bBuf] = await Promise.all([wR.arrayBuffer(), aR.arrayBuffer(), bR.arrayBuffer()]);
    S.timing.fetchDoneMs = performance.now();
    S.wirBytes = wBuf.byteLength; S.actorWasmBytes = aBuf.byteLength; S.brokerWasmBytes = bBuf.byteLength;
    globalThis.fetch = () => Promise.reject(new Error('WASM_BROKER_DENIED: ambient fetch disabled'));

    let aMem = null, bMem = null;
    const [aInst, bInst] = await Promise.all([WebAssembly.instantiate(aBuf, makeWasi(() => aMem)), WebAssembly.instantiate(bBuf, makeWasi(() => bMem))]);
    S.timing.wasmInstMs = performance.now();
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

    window.addEventListener('popstate', () => notifyHistoryWatchers());
    document.addEventListener('click', (e) => {
      const a = e.target && e.target.closest ? e.target.closest('.site-header a[href]') : null;
      if (!a || !S.config || !historyWatchers.size) return;
      const href = a.getAttribute('href') || '';
      if (href.startsWith(S.config.base_path)) {
        e.preventDefault();
        history.pushState(null, '', href);
        notifyHistoryWatchers();
      }
    });

    if (callWasm(actorEx, 'actor', 'actor_load_program', new Uint8Array(wBuf)).rc < 0) throw new Error('actor_load_program failed');
    const mRes = callWasm(actorEx, 'actor', 'actor_mount', null); S.patchUs.push(mRes.us);
    S.timing.mountMs = performance.now();
    if (mRes.rc !== 0) throw new Error(`actor_mount rc=${mRes.rc}`);
    mountHud(); applyFrame(mRes.out); S.ready = true; S.timing.bootDoneMs = performance.now(); document.documentElement.dataset.ready = 'true'; renderHud();
  }

  const readyPromise = boot().catch((err) => { S.error = String(err && err.message || err); document.documentElement.dataset.ready = 'false'; const a = document.getElementById('app'); if (a) a.textContent = `WASM Actor Shell Error: ${S.error}`; renderHud(); throw err; });
  globalThis.__WODGET_ACTOR_SHELL__ = Object.freeze({
    readyPromise, testUnauthorizedFetch, testReplayAttack, testAmbientAttack,
    toggleDrawer(open) { S.drawerOpen = typeof open === 'boolean' ? open : !S.drawerOpen; renderHud(); },
    getLogs() { return S.logs.slice(); },
    getTiming() { return { ...S.timing }; },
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

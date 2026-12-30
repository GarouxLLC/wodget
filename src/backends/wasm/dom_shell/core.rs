//! Core ultra-thin DOM patcher, broker bridge, native controls, and boot harness
//! always included in `dom-shell.mjs`.

pub(super) const TOP_LEVEL_CORE: &str = r#"// Wodget First-Class WebAssembly Target — Ultra-Thin DOM Shell (ES Module).
// ZERO compiled actor JS, ZERO ses.js, ZERO eval/Function/innerHTML.

const snapshottedFetch = globalThis.fetch.bind(globalThis);
const enc = new TextEncoder();
const dec = new TextDecoder();
const decFatal = new TextDecoder('utf-8', { fatal: true });
const mountedRoots = new WeakSet();

function ambientFetchDisabled() {
  return Promise.reject(new Error('WASM_BROKER_DENIED: ambient fetch disabled'));
}

function isWasmMemoryAllocationError(err) {
  if (!err || typeof err !== 'object') return false;
  if (err.code === 'WASM_MEMORY_ALLOCATION_FAILED') return true;
  const isRange = err instanceof RangeError || err.name === 'RangeError';
  if (!isRange) return false;
  const msg = typeof err.message === 'string' ? err.message : '';
  return /out of memory|cannot allocate.*wasm|wasm.*memory|could not allocate.*memory|memory.*allocat/i.test(msg);
}

function makeWasmAllocationError(cause, role, requestedActors, instantiatedActors) {
  if (cause && typeof cause === 'object' && cause.code === 'WASM_MEMORY_ALLOCATION_FAILED') {
    return cause;
  }
  const reqCount = Number.isInteger(requestedActors) && requestedActors >= 0 ? requestedActors : 0;
  const okCount = Number.isInteger(instantiatedActors) && instantiatedActors >= 0 ? instantiatedActors : 0;
  const roleLabel = role === 'broker' ? 'broker' : 'actor';
  const msg = `WASM_MEMORY_ALLOCATION_FAILED: failed to allocate WebAssembly linear memory during ${roleLabel} instantiation `
    + `(requestedActors=${reqCount}, instantiatedActors=${okCount}). `
    + 'The browser may have insufficient available WebAssembly memory reservations or too many concurrently live WebAssembly instances; '
    + 'ensure prior mounts are unmounted and no longer retained.';
  let err;
  try {
    err = new Error(msg, { cause });
  } catch {
    err = new Error(msg);
    err.cause = cause;
  }
  if (err.cause === undefined && cause !== undefined) err.cause = cause;
  err.code = 'WASM_MEMORY_ALLOCATION_FAILED';
  err.role = roleLabel;
  err.requestedActors = reqCount;
  err.instantiatedActors = okCount;
  return err;
}

function cloneDetachedStats(src) {
  if (!src || typeof src !== 'object') {
    return {
      ready: false,
      disposed: true,
      actorMemoryBytes: 0,
      brokerMemoryBytes: 0,
      telemetry: [0, 0, 0, 0, 0, 0, 0],
      lastErrors: [],
    };
  }
  const out = { ...src };
  out.telemetry = Array.isArray(src.telemetry)
    ? src.telemetry.map((v) => Number(v) || 0)
    : [0, 0, 0, 0, 0, 0, 0];
  out.lastErrors = Array.isArray(src.lastErrors)
    ? src.lastErrors.map((e) => ({
      code: String(e && e.code || ''),
      message: String(e && e.message || ''),
    }))
    : [];
  return out;
}

function createDetachedAppHandle(live) {
  let disposing = false;
  let disposedStats = null;
  const handle = Object.freeze({
    unmount() {
      if (!live || disposing) return;
      disposing = true;
      const target = live;
      try {
        target.dispose();
      } finally {
        try {
          disposedStats = cloneDetachedStats(target.snapshotDisposedStats());
        } catch {
          disposedStats = cloneDetachedStats(null);
        }
        live = null;
        disposing = false;
        try {
          if (typeof globalThis !== 'undefined' && globalThis.__WODGET_WASM__ === handle) {
            globalThis.__WODGET_WASM__ = null;
          }
        } catch {}
      }
    },
    getStats() {
      if (live) return live.getStats();
      return cloneDetachedStats(disposedStats);
    },
    testUnauthorizedFetch(path = '/admin/secret') {
      if (live) return live.testUnauthorizedFetch(path);
      return { denied: true, path, observation: 'Denied', brokerUs: 0 };
    },
    testCrossActorCall(actorId, opName) {
      if (live) return live.testCrossActorCall(actorId, opName);
      return { denied: true, observation: 'Denied', brokerUs: 0 };
    },
    testReplayAttack() {
      if (live) return live.testReplayAttack();
      return { denied: true, observation: 'Denied', brokerUs: 0 };
    },
    testAmbientAttack() {
      if (live) return live.testAmbientAttack();
      return { denied: true, observation: 'Denied', brokerUs: 0 };
    },
  });
  return handle;
}

const WFRM = 0x5746524d;
const DOM_VOCAB_ABI_VERSION = 1;
const WFRM_ABI_VERSION = 1;
const SHARED_MULTI_ACTOR_SENTINEL = 0xffffffff;
const ERR_LIMIT_EXCEEDED = -6;
const ERR_RUNTIME = -10;
const CAP_NEEDS_WIR = 1;
const CAP_SSR_HTML = 2;
const CAP_HYDRATE = 4;
const CAP_ISOLATED_BIND = 16;

function decodeUtf8Strict(bytes, label = 'response') {
  try {
    return decFatal.decode(bytes);
  } catch {
    const err = new Error(`INVALID_UTF8_RESPONSE: ${label} is not valid UTF-8`);
    err.code = 'protocol';
    throw err;
  }
}
const SVG_NS = 'http://www.w3.org/2000/svg';
const SLOT_ID_RE = /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/;
const SHA256_HEX_RE = /^[0-9a-f]{64}$/;
const ALLOWED_LAYOUT_TAGS = new Set([
  'div', 'section', 'main', 'header', 'footer', 'nav', 'aside', 'article',
  'span', 'p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'ul', 'ol', 'li',
  'figure', 'figcaption',
]);
const MAX_LAYOUT_DEPTH = 32;
const MAX_LAYOUT_NODES = 512;
const MAX_LAYOUT_SLOTS = 64;
const MAX_SURFACES_PER_ACTOR = 64;
const MAX_TOTAL_SURFACES = 1023;

function isReservedShellAttr(name, allowWodgetCid = false) {
  const lower = String(name || '').toLowerCase();
  if (
    lower === 'data-wodget'
    || lower === 'data-actor-root'
    || lower === 'data-compartment'
    || lower === 'data-ifc-actor'
  ) {
    return true;
  }
  if (lower.startsWith('data-wodget-')) {
    return !(allowWodgetCid && name === 'data-wodget-cid');
  }
  return false;
}

function isAllowedLayoutAttr(name) {
  if (typeof name !== 'string' || !name || name.length > 64) return false;
  if (name === 'class' || name === 'id' || name === 'role') return true;
  if (name.startsWith('aria-')) {
    return /^aria-[a-z0-9-]+$/.test(name);
  }
  if (name.startsWith('data-')) {
    if (isReservedShellAttr(name, false)) return false;
    return /^data-[a-z0-9_-]+$/.test(name);
  }
  return false;
}
const ORIGIN_NONE = 0;
const ORIGIN_SAME = 1;
const ACTOR_ID = 1;
const WORK_LIMIT = 500_000;
const METHOD_NAMES = Object.freeze(['GET', 'POST', 'PUT', 'PATCH', 'DELETE']);
const METHODS = Object.freeze({ GET: 0, POST: 1, PUT: 2, PATCH: 3, DELETE: 4 });
const BOOL_PROPS = Object.freeze(['', 'checked', 'disabled', 'hidden', 'inert', 'readOnly', 'required', 'open']);

class BW {
  constructor(cap = 256) { this.b = new Uint8Array(cap); this.n = 0; }
  grow(x) {
    if (this.n + x <= this.b.length) return;
    let k = this.b.length * 2;
    while (k < this.n + x) k *= 2;
    const nb = new Uint8Array(k);
    nb.set(this.b.subarray(0, this.n));
    this.b = nb;
  }
  u8(v) { this.grow(1); this.b[this.n++] = v & 255; }
  u32(v) { this.grow(4); new DataView(this.b.buffer, this.n, 4).setUint32(0, v >>> 0, true); this.n += 4; }
  i32(v) { this.grow(4); new DataView(this.b.buffer, this.n, 4).setInt32(0, v | 0, true); this.n += 4; }
  f64(v) { this.grow(8); new DataView(this.b.buffer, this.n, 8).setFloat64(0, Number(v), true); this.n += 8; }
  bytes(a) { this.u32(a.length); this.grow(a.length); this.b.set(a, this.n); this.n += a.length; }
  str(s) { this.bytes(enc.encode(String(s ?? ''))); }
  grant(g) {
    this.u32(g.actor); this.u32(g.capability); this.u32(g.binding);
    this.u32(g.export); this.u32(g.plan); this.u8(g.kind);
  }
  owner(o) {
    this.u8(o.k);
    if (o.k === 1) { this.u32(o.actor); this.u32(o.inst); this.u32(o.gen); }
    else if (o.k === 2) { this.grant(o.grant); this.u32(o.inst); this.u32(o.gen); this.u32(o.inv); }
  }
  atoms(list) {
    this.u32(list.length);
    for (const a of list) {
      this.u8(a.tag);
      if (a.tag === 1) this.u8(a.handle ?? 3);
    }
  }
  req(r) {
    this.u32(r.origin); this.u8(r.method); this.u8(r.credentials);
    this.u32(r.fields.length);
    for (const f of r.fields) { this.u32(f.name); this.u8(f.channel); this.bytes(f.value); }
    this.u8(r.hasBody ? 1 : 0);
    this.bytes(r.body);
  }
  out() { return this.b.subarray(0, this.n); }
}

class BR {
  constructor(u8) { this.u8 = u8; this.dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength); this.o = 0; }
  u8v() { return this.u8[this.o++]; }
  u32() { const v = this.dv.getUint32(this.o, true); this.o += 4; return v; }
  str() { const n = this.u32(); const s = dec.decode(this.u8.subarray(this.o, this.o + n)); this.o += n; return s; }
  grant() { return { actor: this.u32(), capability: this.u32(), binding: this.u32(), export: this.u32(), plan: this.u32(), kind: this.u8v() }; }
  inv() { return { grant: this.grant(), inst: this.u32(), gen: this.u32(), inv: this.u32(), step: this.u32(), live: !!this.u8v(), issued: !!this.u8v() }; }
  obs() {
    const t = this.u8v();
    if (t === 0 || t === 1 || t === 8 || t === 9) return { t };
    if (t === 2) return { t, slot: this.u32() };
    if (t === 3) return { t, call: this.inv(), slot: this.u32() };
    if (t === 4) return { t, call: this.inv(), inst: this.u32(), gen: this.u32(), alive: !!this.u8v() };
    return { t, inv: this.u32() };
  }
}

function makeWasiImports(getMem, allowedSet) {
  const fullWasi = {
    environ_get: () => 0,
    fd_write: () => 0,
    fd_close: () => 0,
    fd_seek: () => 0,
    proc_exit: (c) => { throw new Error(`wasm proc_exit(${c})`); },
    environ_sizes_get: (c, s) => {
      const d = new DataView(getMem().buffer);
      d.setUint32(c >>> 0, 0, true);
      d.setUint32(s >>> 0, 0, true);
      return 0;
    },
  };
  if (!allowedSet) return { wasi_snapshot_preview1: fullWasi };
  const filtered = {};
  for (const [name, fn] of Object.entries(fullWasi)) {
    if (allowedSet.has(`wasi_snapshot_preview1.${name}`) || allowedSet.has(`wasi_snapshot_preview1:${name}`)) {
      filtered[name] = fn;
    }
  }
  return Object.keys(filtered).length ? { wasi_snapshot_preview1: filtered } : {};
}

function callWasm(ex, pre, fn, payload) {
  const t0 = performance.now();
  if (payload && payload.length) {
    const p = ex[`${pre}_input_ptr`](payload.length) >>> 0;
    if (p === 0) {
      const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: ${pre}_input_ptr(${payload.length}) failed`);
      err.code = 'budget';
      throw err;
    }
    new Uint8Array(ex.memory.buffer, p, payload.length).set(payload);
  } else if (payload) {
    ex[`${pre}_input_ptr`](0);
  }
  const rc = payload ? ex[fn](payload.length) : ex[fn]();
  const op = ex[`${pre}_output_ptr`]() >>> 0;
  const ol = ex[`${pre}_output_len`]() >>> 0;
  const out = new Uint8Array(ol);
  if (ol) out.set(new Uint8Array(ex.memory.buffer, op, ol));
  return { rc, out, us: (performance.now() - t0) * 1000 };
}

function parseRangePlan(raw) {
  try {
    const p = JSON.parse(raw);
    if (p && typeof p.min === 'string' && typeof p.step === 'string' && Number.isInteger(p.scale) && Number.isInteger(p.last)) {
      return { min: BigInt(p.min), step: BigInt(p.step), scale: p.scale, last: p.last };
    }
  } catch {}
  return null;
}

function rangePoint(p, i) {
  return Number(String(p.min + p.step * BigInt(i)) + 'e-' + p.scale);
}

function rangeNearest(p, value) {
  if (!Number.isFinite(value)) return NaN;
  let low = 0, high = p.last;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (rangePoint(p, mid) < value) low = mid + 1;
    else high = mid;
  }
  const previous = Math.max(0, low - 1);
  const above = rangePoint(p, low);
  const below = rangePoint(p, previous);
  const midpoint = Number(String((2n * p.min + p.step * BigInt(low + previous)) * 5n) + 'e-' + (p.scale + 1));
  return value < midpoint ? below : above;
}

function snapRangeValue(el, rawVal) {
  const num = Number(rawVal);
  if (!Number.isFinite(num)) return NaN;
  if (el._rangePlan) return rangeNearest(el._rangePlan, num);
  const min = el.min !== '' && Number.isFinite(Number(el.min)) ? Number(el.min) : 0;
  const max = el.max !== '' && Number.isFinite(Number(el.max)) ? Number(el.max) : 100;
  const stepStr = el.step;
  if (stepStr === 'any') return Math.min(max, Math.max(min, num));
  const step = stepStr !== '' && Number.isFinite(Number(stepStr)) && Number(stepStr) > 0 ? Number(stepStr) : 1;
  const clamped = Math.min(max, Math.max(min, num));
  const steps = Math.round((clamped - min) / step);
  const snapped = min + steps * step;
  return Number(Math.min(max, Math.max(min, snapped)).toPrecision(12));
}

function nativeDateValid(kind, s) {
  if (typeof s !== 'string' || s.length > 64) return false;
  if (s === '') return true;
  const leap = (y) => y % 4 === 0 && (y % 100 !== 0 || y % 400 === 0);
  const date = (v) => {
    const m = /^([0-9]{4})-([0-9]{2})-([0-9]{2})$/.exec(v);
    if (!m) return false;
    const y = Number(m[1]), month = Number(m[2]), day = Number(m[3]);
    return y > 0 && month > 0 && month <= 12 && day > 0 && day <= [31, leap(y) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  };
  const time = (v) => {
    const m = /^([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.[0-9]{1,3})?)?$/.exec(v);
    return !!m && Number(m[1]) < 24 && Number(m[2]) < 60 && (m[3] === undefined || Number(m[3]) < 60);
  };
  if (kind === 'date') return date(s);
  if (kind === 'time') return time(s);
  if (kind === 'datetime-local') { const parts = s.split('T'); return parts.length === 2 && date(parts[0]) && time(parts[1]); }
  if (kind === 'month') { const m = /^([0-9]{4})-([0-9]{2})$/.exec(s); return !!m && Number(m[1]) > 0 && Number(m[2]) > 0 && Number(m[2]) <= 12; }
  if (kind === 'week') {
    const m = /^([0-9]{4})-W([0-9]{2})$/.exec(s);
    if (!m) return false;
    const year = Number(m[1]), y = year - 1;
    const weekday = (365 * y + Math.floor(y / 4) - Math.floor(y / 100) + Math.floor(y / 400)) % 7;
    return year > 0 && Number(m[2]) > 0 && Number(m[2]) <= 52 + Number(weekday === 3 || (weekday === 2 && leap(year)));
  }
  return false;
}

function resolveResourceUrl(src, base, allowedOrigins = null) {
  if (typeof src !== 'string') return src;
  const checkPath = src.startsWith('./') ? src.slice(2) : src;
  if (hasUnsafeBasePath(checkPath)) {
    throw new Error('INVALID_RESOURCE_URL: unsafe or malformed resource URL');
  }
  let parsed;
  try {
    parsed = new URL(src, base);
  } catch {
    throw new Error('INVALID_RESOURCE_URL: malformed resource URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_RESOURCE_URL: disallowed resource URL scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_RESOURCE_URL: userinfo not permitted in resource URL');
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_RESOURCE_URL: query or hash not permitted in resource URL');
  }
  if (allowedOrigins && !allowedOrigins.has(parsed.origin)) {
    throw new Error(`INVALID_RESOURCE_URL: unauthorized resource origin ${parsed.origin}`);
  }
  return parsed.href;
}

function hasUnsafeBasePath(raw) {
  if (typeof raw !== 'string' || !raw) return true;
  if (/[\u0000-\u0020\u007f\\?#]/.test(raw) || raw.startsWith('//')) return true;
  if (/%(?![0-9a-fA-F]{2})/.test(raw) || /%(?:[01][0-9a-f]|20|23|25|2e|2f|3f|5c|7f)/i.test(raw)) return true;
  let pathPart = raw;
  const schemeMatch = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.exec(raw);
  if (schemeMatch) {
    const scheme = schemeMatch[0].toLowerCase();
    if (scheme !== 'http://' && scheme !== 'https://') return true;
    const slashIdx = raw.indexOf('/', schemeMatch[0].length);
    const rawAuthority = slashIdx === -1
      ? raw.slice(schemeMatch[0].length)
      : raw.slice(schemeMatch[0].length, slashIdx);
    if (rawAuthority.includes('@')) return true;
    pathPart = slashIdx === -1 ? '/' : raw.slice(slashIdx);
  } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) {
    return true;
  }
  for (const seg of pathPart.split('/')) {
    if (seg === '.' || seg === '..') return true;
  }
  return false;
}

function collectAllowedAssetOrigins(hostEnv, config) {
  const allowed = new Set();
  if (typeof location === 'undefined') {
    allowed.add('http://localhost');
  } else if (location.origin && location.origin !== 'null') {
    allowed.add(location.origin);
  }
  const addOrigin = (raw) => {
    if (typeof raw !== 'string' || !raw) return;
    try {
      const parsed = new URL(raw);
      if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
        allowed.add(parsed.origin);
      }
    } catch {}
  };
  if (hostEnv && Array.isArray(hostEnv.allowedAssetOrigins)) {
    for (const o of hostEnv.allowedAssetOrigins) addOrigin(o);
  }
  if (config && typeof config === 'object') {
    if (config.origins && typeof config.origins === 'object') {
      for (const o of Object.keys(config.origins)) addOrigin(o);
    }
  }
  return allowed;
}

function collectAllowedImageOrigins(allowedAssetOrigins, config) {
  const allowed = new Set(allowedAssetOrigins);
  if (config && typeof config === 'object' && Array.isArray(config.img_origins)) {
    for (const raw of config.img_origins) {
      if (typeof raw !== 'string' || !raw) continue;
      try {
        const parsed = new URL(raw);
        if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
          allowed.add(parsed.origin);
        }
      } catch {}
    }
  }
  return allowed;
}

function validateApplicationBase(raw) {
  if (raw === null || raw === undefined || raw === '') return '/';
  if (hasUnsafeBasePath(raw)) {
    throw new Error('INVALID_APPLICATION_BASE: unsafe or malformed applicationBase');
  }
  const isAbsUrl = /^https?:\/\//i.test(raw);
  if (!isAbsUrl && !raw.startsWith('/')) {
    throw new Error('INVALID_APPLICATION_BASE: applicationBase must be an absolute path or same-origin URL');
  }
  const baseHref = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  let parsed;
  try {
    parsed = new URL(raw, baseHref);
  } catch {
    throw new Error('INVALID_APPLICATION_BASE: malformed applicationBase URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_APPLICATION_BASE: disallowed applicationBase scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_APPLICATION_BASE: userinfo not permitted in applicationBase');
  }
  if (typeof location !== 'undefined' && location.origin === 'null' && /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(raw)) {
    throw new Error(`INVALID_APPLICATION_BASE: cross-origin applicationBase ${parsed.origin} rejected under opaque origin`);
  }
  if (typeof location !== 'undefined' && location.origin && location.origin !== 'null' && parsed.origin !== location.origin) {
    throw new Error(`INVALID_APPLICATION_BASE: cross-origin applicationBase ${parsed.origin} rejected`);
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_APPLICATION_BASE: query or hash not permitted in applicationBase');
  }
  let p = parsed.pathname || '/';
  if (!p.startsWith('/')) p = '/' + p;
  if (!p.endsWith('/')) p += '/';
  return p;
}

function validateAssetBase(raw, allowedOrigins) {
  if (hasUnsafeBasePath(raw)) {
    throw new Error('INVALID_ASSET_BASE: unsafe or malformed assetBase');
  }
  const baseHref = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  let parsed;
  try {
    parsed = new URL(raw, baseHref);
  } catch {
    throw new Error('INVALID_ASSET_BASE: malformed assetBase URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_ASSET_BASE: disallowed assetBase scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_ASSET_BASE: userinfo not permitted in assetBase');
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_ASSET_BASE: query or hash not permitted in assetBase');
  }
  if (allowedOrigins && !allowedOrigins.has(parsed.origin)) {
    throw new Error(`INVALID_ASSET_BASE: unauthorized asset origin ${parsed.origin}`);
  }
  if (!parsed.pathname.endsWith('/')) {
    parsed.pathname += '/';
  }
  return parsed;
}

async function loadBinaryResource(src, fetcher, cacheMode = 'no-store') {
  if (src instanceof Uint8Array) return src;
  if (src instanceof ArrayBuffer) return new Uint8Array(src);
  if (typeof src === 'string') {
    const resp = await fetcher(src, { cache: cacheMode, redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch ${src}: HTTP ${resp.status}`);
    return new Uint8Array(await resp.arrayBuffer());
  }
  throw new Error('invalid binary resource input');
}

function copyIntoPrivateUint8Array(rawBytes) {
  const copy = new Uint8Array(rawBytes.byteLength);
  copy.set(rawBytes);
  return copy;
}

function hasExclusiveNativeBufferOwnership(src, fetcher, rawBytes) {
  return (
    typeof src === 'string'
    && fetcher === snapshottedFetch
    && rawBytes instanceof Uint8Array
    && rawBytes.byteOffset === 0
    && rawBytes.byteLength === rawBytes.buffer.byteLength
  );
}

async function loadWasmModule(src, fetcher, artifactBytesHint = 0) {
  const hint = Number(artifactBytesHint);
  const fallbackBytes = Number.isFinite(hint) && hint > 0 ? hint : 0;
  if (src instanceof WebAssembly.Module) return { mod: src, bytesLen: fallbackBytes };
  if (typeof src === 'string') {
    const cacheMode = fetcher === snapshottedFetch ? 'default' : 'no-store';
    const resp = await fetcher(src, { cache: cacheMode, redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch ${src}: HTTP ${resp.status}`);
    if (typeof WebAssembly.compileStreaming === 'function' && fetcher === snapshottedFetch) {
      const streamResp = typeof resp.clone === 'function' ? resp.clone() : resp;
      try {
        const mod = await WebAssembly.compileStreaming(Promise.resolve(streamResp));
        if (streamResp !== resp && resp.body && typeof resp.body.cancel === 'function') {
          resp.body.cancel().catch(() => {});
        }
        const cl = resp.headers ? Number(resp.headers.get('content-length')) : 0;
        const encHeader = resp.headers ? resp.headers.get('content-encoding') : null;
        const bytesLen = (!encHeader && Number.isFinite(cl) && cl > 0) ? cl : fallbackBytes;
        return { mod, bytesLen };
      } catch {
        if (streamResp === resp) throw new Error(`failed to compile wasm module ${src}`);
        // Fall back to arrayBuffer() + WebAssembly.compile() without a second network request.
        const bytes = new Uint8Array(await resp.arrayBuffer());
        const mod = await WebAssembly.compile(bytes);
        return { mod, bytesLen: bytes.length };
      }
    }
    const raw = new Uint8Array(await resp.arrayBuffer());
    const bytes = hasExclusiveNativeBufferOwnership(src, fetcher, raw)
      ? raw
      : copyIntoPrivateUint8Array(raw);
    const mod = await WebAssembly.compile(bytes);
    return { mod, bytesLen: bytes.length };
  }
  const raw = await loadBinaryResource(src, fetcher);
  const bytes = copyIntoPrivateUint8Array(raw);
  const mod = await WebAssembly.compile(bytes);
  return { mod, bytesLen: bytes.length };
}

const compiledWasmModuleCache = new Map();
const MAX_COMPILED_WASM_CACHE = 8;

async function loadVerifiedWasmModule(src, fetcher, expectedSha256, artifactSha256 = null, expectedBytes = null, role = 'actor') {
  const errCode = role === 'broker' ? 'BROKER_MODULE_DIGEST_MISMATCH' : 'ACTOR_MODULE_DIGEST_MISMATCH';
  if (typeof expectedSha256 !== 'string' || !SHA256_HEX_RE.test(expectedSha256)) {
    const err = new Error(`${errCode}: invalid expected sha256 for ${role} module`);
    err.code = errCode;
    throw err;
  }
  if (artifactSha256 && (typeof artifactSha256 !== 'string' || !SHA256_HEX_RE.test(artifactSha256) || artifactSha256 !== expectedSha256)) {
    const err = new Error(`${errCode}: conflicting expected sha256 for ${role} module`);
    err.code = errCode;
    throw err;
  }
  if (src instanceof WebAssembly.Module) {
    const err = new Error(`${errCode}: precompiled WebAssembly.Module override for ${role} cannot be sha256-verified; pass URL or Uint8Array bytes`);
    err.code = errCode;
    throw err;
  }
  const cacheMode = fetcher === snapshottedFetch ? 'default' : 'no-store';
  const rawBytes = await loadBinaryResource(src, fetcher, cacheMode);
  // Finding 4: retain the zero-copy path ONLY when exclusive buffer ownership
  // is guaranteed (native snapshottedFetch returning a fresh full-buffer
  // Uint8Array). Snapshot custom-transport responses and caller-supplied
  // Uint8Array/ArrayBuffer inputs into private storage BEFORE async SHA-256
  // verification and WebAssembly.compile.
  const snapshot = hasExclusiveNativeBufferOwnership(src, fetcher, rawBytes)
    ? rawBytes
    : copyIntoPrivateUint8Array(rawBytes);
  if (expectedBytes !== null && expectedBytes !== undefined) {
    if (!Number.isInteger(expectedBytes) || expectedBytes <= 0 || snapshot.byteLength !== expectedBytes) {
      const err = new Error(`${errCode}: byte length mismatch for ${typeof src === 'string' ? src : role} (expected ${expectedBytes}, got ${snapshot.byteLength})`);
      err.code = errCode;
      throw err;
    }
  }
  const actual = await sha256Hex(snapshot);
  if (actual !== expectedSha256 || (artifactSha256 && actual !== artifactSha256)) {
    const mismatchCode = role === 'broker' ? 'BROKER_MODULE_DIGEST_MISMATCH' : 'ACTOR_MODULE_DIGEST_MISMATCH';
    const err = new Error(`${mismatchCode}: sha256 mismatch for ${typeof src === 'string' ? src : role} (expected ${expectedSha256}, got ${actual})`);
    err.code = mismatchCode;
    throw err;
  }
  const cacheKey = `${expectedSha256}:${snapshot.byteLength}`;
  let mod = compiledWasmModuleCache.get(cacheKey);
  if (!(mod instanceof WebAssembly.Module)) {
    mod = await WebAssembly.compile(snapshot);
    if (!(mod instanceof WebAssembly.Module)) {
      const err = new Error(`${errCode}: WebAssembly.compile did not return a WebAssembly.Module for ${role}`);
      err.code = errCode;
      throw err;
    }
    if (compiledWasmModuleCache.size >= MAX_COMPILED_WASM_CACHE) {
      const oldest = compiledWasmModuleCache.keys().next().value;
      if (oldest !== undefined) compiledWasmModuleCache.delete(oldest);
    }
    compiledWasmModuleCache.set(cacheKey, mod);
  }
  return { mod, bytesLen: snapshot.length };
}

function validateBrokerInstanceExports(ex, requirePhase45Surface, cfg = null) {
  if (!ex || !(ex.memory instanceof WebAssembly.Memory)) {
    const err = new Error('RUNTIME_INCOMPATIBLE: broker module missing WebAssembly.Memory export');
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  const requiredBase = [
    'broker_abi_version', 'broker_dom_vocab_abi_version', 'broker_wfrm_abi_version',
    'broker_input_ptr', 'broker_wfrm_input_ptr', 'broker_neutral_input_ptr', 'broker_replay_input_ptr',
    'broker_output_ptr', 'broker_output_len',
    'broker_init', 'broker_check_plan', 'broker_step', 'broker_check_data',
    'broker_evaluate_neutral_response', 'broker_validate_credentials',
    'broker_admit_host_op', 'broker_init_host_grants', 'broker_admit_host_op_cached',
    'broker_init_replay_ops', 'broker_validate_slot_table', 'broker_admit_capability_pin',
    'broker_init_dom_slots', 'broker_reset_actor_dom', 'broker_validate_frame', 'broker_adopt_subtree',
    'broker_hydration_begin', 'broker_hydration_mark_actor_bound', 'broker_hydration_confirm',
    'broker_hydration_is_live', 'broker_hydration_state', 'broker_admit_replay_entry',
  ];
  for (const fn of requiredBase) {
    if (typeof ex[fn] !== 'function') {
      const err = new Error(`RUNTIME_INCOMPATIBLE: broker module missing required export ${fn}`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  if ((ex.broker_abi_version() >>> 0) !== 1) {
    const err = new Error('WASM actor/broker ABI version mismatch');
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  const brokerVocabAbi = ex.broker_dom_vocab_abi_version() >>> 0;
  if (brokerVocabAbi !== DOM_VOCAB_ABI_VERSION) {
    const err = new Error(`DOM_VOCAB_ABI_MISMATCH: broker dom_vocab_abi_version ${brokerVocabAbi} !== ${DOM_VOCAB_ABI_VERSION}`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  if (cfg && cfg.dom_vocab_abi_version !== undefined && cfg.dom_vocab_abi_version !== null) {
    if (!Number.isInteger(cfg.dom_vocab_abi_version) || (cfg.dom_vocab_abi_version >>> 0) !== DOM_VOCAB_ABI_VERSION) {
      const err = new Error(`DOM_VOCAB_ABI_MISMATCH: manifest dom_vocab_abi_version ${String(cfg.dom_vocab_abi_version)} !== ${DOM_VOCAB_ABI_VERSION}`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  const brokerWfrmAbi = ex.broker_wfrm_abi_version() >>> 0;
  if (brokerWfrmAbi !== WFRM_ABI_VERSION) {
    const err = new Error(`WFRM_ABI_MISMATCH: broker wfrm_abi_version ${brokerWfrmAbi} !== ${WFRM_ABI_VERSION}`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  if (cfg && cfg.wfrm_abi_version !== undefined && cfg.wfrm_abi_version !== null) {
    if (!Number.isInteger(cfg.wfrm_abi_version) || (cfg.wfrm_abi_version >>> 0) !== WFRM_ABI_VERSION) {
      const err = new Error(`WFRM_ABI_MISMATCH: manifest wfrm_abi_version ${String(cfg.wfrm_abi_version)} !== ${WFRM_ABI_VERSION}`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  if (requirePhase45Surface) {
    for (const fn of [
      'broker_neutral_input_ptr', 'broker_evaluate_neutral_response',
      'broker_validate_credentials', 'broker_admit_capability_pin',
    ]) {
      if (typeof ex[fn] !== 'function') {
        const err = new Error(`RUNTIME_INCOMPATIBLE: broker module missing required Phase 4.5 export ${fn}`);
        err.code = 'RUNTIME_INCOMPATIBLE';
        throw err;
      }
    }
  }
}

function parseRequiredCapabilities(raw, label) {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < 0 || raw > 0xffffffff) {
    const err = new Error(`RUNTIME_INCOMPATIBLE: invalid required_capabilities (${String(raw)}) for ${label}`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  return raw >>> 0;
}

function validateActorInstanceExports(ex, opts) {
  const label = (opts && opts.label) || 'actor';
  if (!ex || !(ex.memory instanceof WebAssembly.Memory)) {
    const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) missing WebAssembly.Memory export`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  const requiredBase = [
    'actor_abi_version', 'actor_input_ptr', 'actor_output_ptr', 'actor_output_len',
    'actor_mount', 'actor_dispatch_event', 'actor_deliver_response', 'actor_deliver_error',
  ];
  for (const fn of requiredBase) {
    if (typeof ex[fn] !== 'function') {
      const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) missing required export ${fn}`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  if ((ex.actor_abi_version() >>> 0) !== 1) {
    const err = new Error('WASM actor/broker ABI version mismatch');
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  const requiredCaps = opts && opts.requiredCapabilities !== undefined && opts.requiredCapabilities !== null
    ? parseRequiredCapabilities(opts.requiredCapabilities, label)
    : null;
  if (opts && (opts.requireCapsExport || requiredCaps !== null) && typeof ex.actor_capabilities_flags !== 'function') {
    const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) missing required export actor_capabilities_flags`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  const flags = typeof ex.actor_capabilities_flags === 'function'
    ? (ex.actor_capabilities_flags() >>> 0)
    : CAP_NEEDS_WIR;
  const needsWir = requiredCaps !== null
    ? ((requiredCaps & CAP_NEEDS_WIR) !== 0 || Boolean(opts && opts.needsWir))
    : Boolean(opts && opts.needsWir);
  if (needsWir) {
    if ((flags & CAP_NEEDS_WIR) === 0 || typeof ex.actor_load_program !== 'function') {
      const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) lacks CAP_NEEDS_WIR or actor_load_program`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  const requireHydration = requiredCaps !== null
    ? ((requiredCaps & CAP_HYDRATE) !== 0 || Boolean(opts && opts.requireHydration))
    : Boolean(opts && opts.requireHydration);
  if (requireHydration) {
    if (
      (flags & CAP_HYDRATE) === 0
      || typeof ex.actor_hydrate !== 'function'
      || typeof ex.actor_hydrate_prepare !== 'function'
    ) {
      const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) lacks required SSR hydration capability (CAP_HYDRATE) or exports`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  const requireIsolated = requiredCaps !== null
    ? ((requiredCaps & CAP_ISOLATED_BIND) !== 0 || Boolean(opts && opts.requireIsolated))
    : Boolean(opts && opts.requireIsolated);
  if (requireIsolated) {
    if (opts && typeof opts.validateIsolated === 'function') {
      opts.validateIsolated(ex, label, flags);
    } else {
      const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) requires per-actor isolation capability (CAP_ISOLATED_BIND) but dom-shell lacks isolated runtime support`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
  if (requiredCaps !== null && ((flags & requiredCaps) >>> 0) !== requiredCaps) {
    const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) capabilities 0x${flags.toString(16)} do not satisfy required_capabilities 0x${requiredCaps.toString(16)}`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
  return flags;
}

async function loadConfig(src, fetcher, baseHref = undefined) {
  if (src && typeof src === 'object') return src;
  if (typeof src === 'string') {
    if (fetcher === snapshottedFetch && typeof document !== 'undefined' && typeof location !== 'undefined') {
      const resolveBase = baseHref || location.href;
      let resolvedSrc = null;
      try {
        resolvedSrc = new URL(src, resolveBase).href;
      } catch {}
      if (resolvedSrc) {
        const docManifest = document.documentElement && document.documentElement.dataset
          ? document.documentElement.dataset.wodgetManifest
          : null;
        let resolvedDocManifest = null;
        if (docManifest) {
          try {
            resolvedDocManifest = new URL(docManifest, resolveBase).href;
          } catch {}
        }
        for (const inlineEl of document.querySelectorAll('script[type="application/json"][data-wodget-manifest]')) {
          if (!inlineEl.textContent) continue;
          const tag = inlineEl.getAttribute('data-wodget-manifest');
          let matches = false;
          if (tag && tag !== 'true') {
            try {
              matches = new URL(tag, resolveBase).href === resolvedSrc;
            } catch {}
          } else if (resolvedDocManifest && resolvedDocManifest === resolvedSrc) {
            matches = true;
          }
          if (matches) {
            return JSON.parse(inlineEl.textContent);
          }
        }
      }
    }
    const resp = await fetcher(src, { cache: 'no-store', redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch config ${src}: HTTP ${resp.status}`);
    return resp.json();
  }
  throw new Error('missing manifest/config for mount()');
}
"#;

pub(super) const TOP_LEVEL_PER_ACTOR_HELPERS: &str = r#"
async function runBoundedWork(items, limit, worker) {
  const n = items.length;
  if (n === 0) return [];
  if (n === 1) return [await worker(items[0], 0)];
  const concurrency = Math.max(1, Math.min(limit, n));
  const out = new Array(n);
  let nextIdx = 0;
  let firstErr = null;
  const runWorker = async () => {
    while (firstErr === null) {
      const idx = nextIdx++;
      if (idx >= n) break;
      try {
        out[idx] = await worker(items[idx], idx);
      } catch (err) {
        if (firstErr === null) firstErr = err;
        break;
      }
    }
  };
  const workers = new Array(concurrency);
  for (let w = 0; w < concurrency; w++) workers[w] = runWorker();
  await Promise.all(workers);
  if (firstErr !== null) {
    out.length = 0;
    throw firstErr;
  }
  return out;
}

function callWasmWithArg(ex, pre, fn, payload, extraArg) {
  const t0 = performance.now();
  const len = payload ? payload.length : 0;
  if (len) {
    const p = ex[`${pre}_input_ptr`](len) >>> 0;
    if (p === 0) {
      const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: ${pre}_input_ptr(${len}) failed`);
      err.code = 'budget';
      throw err;
    }
    new Uint8Array(ex.memory.buffer, p, len).set(payload);
  } else {
    ex[`${pre}_input_ptr`](0);
  }
  const rc = ex[fn](len >>> 0, extraArg >>> 0);
  const op = ex[`${pre}_output_ptr`]() >>> 0;
  const ol = ex[`${pre}_output_len`]() >>> 0;
  const out = new Uint8Array(ol);
  if (ol) out.set(new Uint8Array(ex.memory.buffer, op, ol));
  return { rc, out, us: (performance.now() - t0) * 1000 };
}

async function loadVerifiedBinaryResource(src, fetcher, expectedSha256 = null, cacheMode = 'no-store', expectedBytes = null) {
  const rawBytes = await loadBinaryResource(src, fetcher, cacheMode);
  const snapshot = new Uint8Array(rawBytes.byteLength);
  snapshot.set(rawBytes);
  if (expectedBytes !== null && expectedBytes !== undefined) {
    if (!Number.isInteger(expectedBytes) || expectedBytes <= 0 || snapshot.byteLength !== expectedBytes) {
      const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: byte length mismatch for ${typeof src === 'string' ? src : 'inline WIR slice'} (expected ${expectedBytes}, got ${snapshot.byteLength})`);
      err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
      throw err;
    }
  }
  if (expectedSha256) {
    if (typeof expectedSha256 !== 'string' || !SHA256_HEX_RE.test(expectedSha256)) {
      const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: invalid expected sha256 for ${typeof src === 'string' ? src : 'inline WIR slice'}`);
      err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
      throw err;
    }
    const actual = await sha256Hex(snapshot);
    if (actual !== expectedSha256) {
      const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: sha256 mismatch for ${typeof src === 'string' ? src : 'inline WIR slice'} (expected ${expectedSha256}, got ${actual})`);
      err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
      throw err;
    }
  }
  return snapshot;
}

function validateIsolatedBrokerExports(ex) {
  for (const fn of [
    'broker_init_relays', 'broker_begin_relay_drain',
    'broker_route_store_write_batch', 'broker_route_invalidation', 'broker_retire_actor',
  ]) {
    if (typeof ex[fn] !== 'function') {
      const err = new Error(`RUNTIME_INCOMPATIBLE: broker module missing required isolated relay export ${fn}`);
      err.code = 'RUNTIME_INCOMPATIBLE';
      throw err;
    }
  }
}

function validateIsolatedActorExports(ex, label, flags) {
  if (
    (flags & CAP_ISOLATED_BIND) === 0
    || typeof ex.actor_bind_isolated_actor !== 'function'
    || typeof ex.actor_deliver_store_update !== 'function'
    || typeof ex.actor_deliver_store_update_batch !== 'function'
    || typeof ex.actor_deliver_invalidation !== 'function'
  ) {
    const err = new Error(`RUNTIME_INCOMPATIBLE: actor module (${label}) lacks required per-actor isolation capability (CAP_ISOLATED_BIND) or exports`);
    err.code = 'RUNTIME_INCOMPATIBLE';
    throw err;
  }
}
"#;

pub(super) const MOUNT_OPEN_PREAMBLE_HEAD: &str = r#"
/**
 * Mounts a Wodget WebAssembly actor bundle into `rootEl` with optional injected
 * WASM capabilities, injected JS capabilities, transport, session, and history.
 */
export async function mount(rootEl, hostEnv = {}) {
  if (!rootEl) throw new Error('mount() requires a target DOM root element');
  if (mountedRoots.has(rootEl)) {
    throw new Error('WODGET_ALREADY_MOUNTED: target root element already has an active mount');
  }
  mountedRoots.add(rootEl);
  let mountCommitted = false;
  let mountAborted = false;
  let unmountStarted = false;
  let finalDisposedStats = null;
  let disposeOnMountError = null;
  try {
  const rawConfirmReplay = hostEnv ? hostEnv.confirmReplay : undefined;
  if (rawConfirmReplay !== undefined && rawConfirmReplay !== null && typeof rawConfirmReplay !== 'function') {
    throw new TypeError('SSR confirmReplay must be a function');
  }
  const confirmReplay = rawConfirmReplay ?? null;
"#;

pub(super) const MOUNT_OPEN_PREAMBLE_TAIL: &str = r#"
  const snapshotInlineBytes = (v) => {
    if (v instanceof Uint8Array || v instanceof ArrayBuffer) {
      return copyIntoPrivateUint8Array(v);
    }
    if (v && typeof v === 'object' && !(v instanceof WebAssembly.Module)) {
      const out = Object.create(null);
      for (const k of Object.keys(v)) {
        const entry = v[k];
        out[k] = (entry instanceof Uint8Array || entry instanceof ArrayBuffer)
          ? copyIntoPrivateUint8Array(entry)
          : entry;
      }
      return out;
    }
    return v;
  };
  let snapHostBrokerWasm = hostEnv ? snapshotInlineBytes(hostEnv.brokerWasm) : undefined;
  let snapHostActorWasm = hostEnv ? snapshotInlineBytes(hostEnv.actorWasm) : undefined;
  const baseFetch = (hostEnv.transport && typeof hostEnv.transport.fetch === 'function')
    ? hostEnv.transport.fetch.bind(hostEnv.transport)
    : snapshottedFetch;
  const hostCredentialsInput = Object.prototype.hasOwnProperty.call(hostEnv, 'credentials')
    ? hostEnv.credentials
    : null;
  const hostGetCredentials = typeof hostEnv.getCredentials === 'function'
    ? hostEnv.getCredentials.bind(hostEnv)
    : null;

  const docDataset = (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset)
    ? document.documentElement.dataset
    : null;
  const rawConfigSrc = hostEnv.config || hostEnv.manifest;
  const preConfigObj = (rawConfigSrc && typeof rawConfigSrc === 'object') ? rawConfigSrc : null;
  const preAllowedAssetOrigins = collectAllowedAssetOrigins(hostEnv, preConfigObj);
  const rawExplicitAssetBase = hostEnv.assetBase
    ?? (docDataset && docDataset.wodgetAssetBase ? docDataset.wodgetAssetBase : null);
  const initialAssetBase = rawExplicitAssetBase
    ? validateAssetBase(rawExplicitAssetBase, preAllowedAssetOrigins)
    : null;
  const defaultConfigBase = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  const configSrc = typeof rawConfigSrc === 'string'
    ? resolveResourceUrl(rawConfigSrc, initialAssetBase || defaultConfigBase, preAllowedAssetOrigins)
    : rawConfigSrc;
  const config = await loadConfig(configSrc, baseFetch, initialAssetBase ? initialAssetBase.href : undefined);
  const allowedAssetOrigins = collectAllowedAssetOrigins(hostEnv, config);
  const allowedImageOrigins = collectAllowedImageOrigins(allowedAssetOrigins, config);
  const rawAppBase = hostEnv.applicationBase
    ?? (docDataset && docDataset.appBase ? docDataset.appBase : null)
    ?? (config && config.base_path)
    ?? '/';
  const applicationBase = validateApplicationBase(rawAppBase);
  const assetBase = rawExplicitAssetBase
    ? validateAssetBase(rawExplicitAssetBase, allowedAssetOrigins)
    : (typeof rawConfigSrc === 'string'
      ? validateAssetBase(new URL('.', new URL(configSrc, defaultConfigBase)).href, allowedAssetOrigins)
      : validateAssetBase(applicationBase, allowedAssetOrigins));
  const valueProfile = config.value_profile ?? 'bounded';
  const runtimeRefs = config.runtime || {};
  const lookupArtifactEntry = (ref) => {
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return null;
    if (Object.prototype.hasOwnProperty.call(config.artifacts, ref)) {
      return config.artifacts[ref];
    }
    const cleaned = ref.replace(/^\.\//, '');
    if (Object.prototype.hasOwnProperty.call(config.artifacts, cleaned)) {
      return config.artifacts[cleaned];
    }
    return null;
  };
  const lookupRuntimeArtifactEntry = (ref) => {
    const direct = lookupArtifactEntry(ref);
    if (direct) return direct;
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return null;
    const cleaned = ref.replace(/^\.\//, '');
    const baseName = cleaned.split('/').pop();
    if (baseName && Object.prototype.hasOwnProperty.call(config.artifacts, baseName)) {
      return config.artifacts[baseName];
    }
    return null;
  };
  const resolveRuntimePin = (manifestRef, role, required) => {
    const errCode = role === 'broker' ? 'BROKER_MODULE_DIGEST_MISMATCH' : 'ACTOR_MODULE_DIGEST_MISMATCH';
    const entry = lookupRuntimeArtifactEntry(manifestRef);
    let sha256 = null;
    let bytes = null;
    if (entry && typeof entry === 'object') {
      if (entry.sha256 !== undefined && entry.sha256 !== null) {
        if (typeof entry.sha256 !== 'string' || !SHA256_HEX_RE.test(entry.sha256)) {
          const err = new Error(`${errCode}: invalid ${role} sha256 in manifest.artifacts for ${manifestRef}`);
          err.code = errCode;
          throw err;
        }
        sha256 = entry.sha256;
      }
      if (entry.bytes !== undefined && entry.bytes !== null) {
        if (!Number.isInteger(entry.bytes) || entry.bytes <= 0) {
          const err = new Error(`${errCode}: invalid ${role} byte length in manifest.artifacts for ${manifestRef}`);
          err.code = errCode;
          throw err;
        }
        bytes = entry.bytes;
      }
    }
    if (required && (!sha256 || bytes === null)) {
      const err = new Error(`${errCode}: missing ${role} sha256/bytes pin in manifest.artifacts for ${manifestRef}`);
      err.code = errCode;
      throw err;
    }
    return { sha256, bytes };
  };
  const isSsrHydrateMount = Boolean(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true');
  const requireHydrationSurface = Boolean(
    isSsrHydrateMount
    && config.dom_shell_features
    && config.dom_shell_features.has_hydration === true
  );
  const inlineObjIds = new WeakMap();
  let nextInlineObjId = 0;
  const inlineObjId = (obj) => {
    let id = inlineObjIds.get(obj);
    if (id === undefined) {
      id = ++nextInlineObjId;
      inlineObjIds.set(obj, id);
    }
    return id;
  };
  const validateWirBytes = (bytes) => {
    if (!bytes) return;
    // The operator manifest and actor program must select the same value policy.
    if (bytes.byteLength < 8) {
      throw new Error('WIR header truncated');
    }
    const wirHeader = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const wirVersion = wirHeader.getUint32(4, true);
    const hasProfileByte = wirVersion === 6 || wirVersion === 8 || wirVersion === 9 || wirVersion >= 10;
    if (hasProfileByte && bytes.byteLength < 9) {
      throw new Error(`WIR v${wirVersion} profile header truncated`);
    }
    const profileTag = hasProfileByte ? wirHeader.getUint8(8) : 0;
    const wirValueProfile = profileTag === 0 ? 'bounded' : profileTag === 1 ? 'complete' : null;
    if (!wirValueProfile || wirValueProfile !== valueProfile) {
      throw new Error('WIR value profile differs from manifest');
    }
  };
"#;

pub(super) const MOUNT_OPEN_ACTORS_LEGACY: &str = r#"  const declaredIsolation = config.actor_isolation;
  if (
    declaredIsolation !== undefined
    && declaredIsolation !== null
    && declaredIsolation !== 'per_actor'
    && declaredIsolation !== 'shared'
    && declaredIsolation !== 'not_applicable'
  ) {
    const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
    err.code = 'ACTOR_ISOLATION_MISMATCH';
    throw err;
  }
  if (declaredIsolation === 'per_actor') {
    const err = new Error('ACTOR_ISOLATION_MISMATCH: manifest requires per_actor isolation but dom-shell was built without per-actor isolation');
    err.code = 'ACTOR_ISOLATION_MISMATCH';
    throw err;
  }
  if (declaredIsolation === 'shared') {
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires positive integer manifest.actor_count');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (typeof runtimeRefs.wir !== 'string' || !runtimeRefs.wir) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  } else if (declaredIsolation === 'not_applicable') {
    if (Number(config.actor_count) !== 0) {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: not_applicable mode requires manifest.actor_count === 0 (got ${String(config.actor_count)})`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  }
  const sharedRequiredCaps = parseRequiredCapabilities(config.required_capabilities, 'actor');
  let actorModuleRefs = null;
  let primaryActorModRef = null;
  let primaryActorArtifactSha256 = null;
  if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
    if (!Array.isArray(runtimeRefs.actor_modules)) {
      const err = new Error('INVALID_ACTOR_MODULES: manifest.runtime.actor_modules must be an array');
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    if (runtimeRefs.actor_modules.length > 0) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        const err = new Error('INVALID_ACTOR_MODULES: manifest.actor_count must be a positive integer');
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (runtimeRefs.actor_modules.length > 1) {
        const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: bundle dom-shell was built without per-actor isolation');
        err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
        throw err;
      }
      const modRef = runtimeRefs.actor_modules[0];
      if (!modRef || typeof modRef !== 'object' || Array.isArray(modRef)) {
        const err = new Error('INVALID_ACTOR_MODULES: actor_module entry must be an object');
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (!Number.isInteger(modRef.actor_idx) || modRef.actor_idx < 0 || modRef.actor_idx >= declaredActorCount) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_idx out of range (${String(modRef.actor_idx)})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (typeof modRef.actor_name !== 'string' || !modRef.actor_name) {
        const err = new Error(`INVALID_ACTOR_MODULES: missing actor_name for actor_idx ${modRef.actor_idx}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (Array.isArray(config.actor_names) && config.actor_names[modRef.actor_idx] !== modRef.actor_name) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_name mismatch for actor_idx ${modRef.actor_idx}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (typeof modRef.wasm !== 'string' || !modRef.wasm) {
        const err = new Error(`INVALID_ACTOR_MODULES: missing wasm path for actor_module ${modRef.actor_name}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (typeof modRef.sha256 !== 'string' || !SHA256_HEX_RE.test(modRef.sha256)) {
        const err = new Error(`INVALID_ACTOR_MODULES: invalid sha256 digest for actor_module ${modRef.actor_name}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      const artEntry = lookupRuntimeArtifactEntry(modRef.wasm);
      if (artEntry && artEntry.sha256 !== undefined && artEntry.sha256 !== null) {
        if (typeof artEntry.sha256 !== 'string' || !SHA256_HEX_RE.test(artEntry.sha256) || artEntry.sha256 !== modRef.sha256) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        primaryActorArtifactSha256 = artEntry.sha256;
      }
      if (declaredActorCount !== 1) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_modules count (1) must match manifest.actor_count (${declaredActorCount})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      primaryActorModRef = modRef;
      actorModuleRefs = [modRef];
    }
  }
  const isPerActor = false;
  const primaryRequiredCaps = primaryActorModRef
    ? parseRequiredCapabilities(primaryActorModRef.required_capabilities, primaryActorModRef.actor_name)
    : null;
  const explicitRequiredCaps = primaryRequiredCaps !== null ? primaryRequiredCaps : sharedRequiredCaps;
  const brokerManifestRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';
  const brokerPin = resolveRuntimePin(brokerManifestRef, 'broker', declaredIsolation != null);
  const brokerSrc = resolveResourceUrl(snapHostBrokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm', assetBase, allowedAssetOrigins);
  const artifactBytesHint = (ref) => {
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return 0;
    const cleaned = ref.replace(/^\.\//, '');
    const direct = Object.prototype.hasOwnProperty.call(config.artifacts, cleaned) ? config.artifacts[cleaned] : null;
    if (direct && Number.isFinite(Number(direct.bytes))) return Number(direct.bytes);
    const baseName = cleaned.split('/').pop();
    const byName = baseName && Object.prototype.hasOwnProperty.call(config.artifacts, baseName) ? config.artifacts[baseName] : null;
    return byName && Number.isFinite(Number(byName.bytes)) ? Number(byName.bytes) : 0;
  };
  const wirCacheMode = baseFetch === snapshottedFetch ? 'default' : 'no-store';

  const hasWirRef = hostEnv.wir !== undefined
    ? hostEnv.wir != null
    : (primaryActorModRef ? Boolean(primaryActorModRef.needs_wir) : runtimeRefs.wir != null);
  const wirSrc = hasWirRef
    ? resolveResourceUrl(hostEnv.wir || (primaryActorModRef && primaryActorModRef.wir) || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)
    : null;
  const actorManifestRef = (primaryActorModRef && primaryActorModRef.wasm) || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
  const actorPin = resolveRuntimePin(actorManifestRef, 'actor', declaredIsolation === 'shared');
  const actorExpectedSha = primaryActorModRef ? primaryActorModRef.sha256 : actorPin.sha256;
  const actorArtSha = primaryActorArtifactSha256 || actorPin.sha256;
  const actorWasmRef = snapHostActorWasm || (primaryActorModRef && primaryActorModRef.wasm) || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
  const actorSrc = resolveResourceUrl(actorWasmRef, assetBase, allowedAssetOrigins);
  if (actorExpectedSha && actorSrc instanceof WebAssembly.Module) {
    const err = new Error('ACTOR_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for actorWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  if (brokerPin.sha256 && brokerSrc instanceof WebAssembly.Module) {
    const err = new Error('BROKER_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'BROKER_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  if (
    typeof actorSrc === 'string'
    && typeof brokerSrc === 'string'
    && actorSrc === brokerSrc
    && actorExpectedSha
    && brokerPin.sha256
    && (actorExpectedSha !== brokerPin.sha256 || (actorPin.bytes !== null && brokerPin.bytes !== null && actorPin.bytes !== brokerPin.bytes))
  ) {
    const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting sha256/size pins for shared URL ${actorSrc}`);
    err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  let aMem = null;
  let bMem = null;
  let actorEx = null;
  let brokerEx = null;
  const actorLoadPromise = actorExpectedSha
    ? loadVerifiedWasmModule(actorSrc, baseFetch, actorExpectedSha, actorArtSha, actorPin.bytes, 'actor')
    : loadWasmModule(actorSrc, baseFetch, artifactBytesHint(actorManifestRef));
  const brokerLoadPromise = brokerPin.sha256
    ? loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')
    : loadWasmModule(brokerSrc, baseFetch, artifactBytesHint(brokerManifestRef));
  const brokerReadyPromise = brokerLoadPromise.then(async (bRes) => {
    if (!confirmReplay && !mountAborted && rootEl && rootEl.dataset && rootEl.dataset.wodgetSsr === 'true') {
      const inst = await WebAssembly.instantiate(bRes.mod, makeWasiImports(() => bMem, null));
      const ex = inst && inst.exports ? inst.exports : null;
      if (!mountAborted && ex) {
        brokerEx = ex;
        bMem = ex.memory || null;
        try {
          if (typeof registerEarlyBrokerSwapAdmitter === 'function') {
            registerEarlyBrokerSwapAdmitter(rootEl, brokerEx, config, declaredIsolation, config.actor_count);
          }
        } catch {}
      }
    }
    return bRes;
  });
  const [wirRes, actorRes, brokerRes] = await Promise.all([
    wirSrc != null ? loadBinaryResource(wirSrc, baseFetch, wirCacheMode) : Promise.resolve(null),
    actorLoadPromise,
    brokerReadyPromise,
  ]);
  let wirBytes = wirRes;
  let actorLoaded = actorRes;
  let brokerLoaded = brokerRes;
  snapHostBrokerWasm = undefined;
  snapHostActorWasm = undefined;
  const totalActorWasmBytes = actorLoaded.bytesLen;
  const totalWirBytes = wirBytes ? wirBytes.length : 0;
  validateWirBytes(wirBytes);

  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = ambientFetchDisabled;
  }

  {
    const requestedActorCount = declaredIsolation === 'not_applicable' ? 0 : 1;
    let instantiatedActors = 0;
    const disposePartialLegacy = () => {
      mountAborted = true;
      try {
        if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
          globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
        }
      } catch {}
      const aEx = actorEx;
      actorEx = null;
      aMem = null;
      if (aEx && typeof aEx.actor_dispose === 'function') {
        try { aEx.actor_dispose(); } catch {}
      }
      const bEx = brokerEx;
      brokerEx = null;
      bMem = null;
      if (bEx && typeof bEx.broker_step === 'function') {
        try {
          const dw = new BW(16);
          dw.owner({ k: 0 });
          dw.u8(7);
          callWasm(bEx, 'broker', 'broker_step', dw.out());
        } catch {}
      }
      actorLoaded = null;
      brokerLoaded = null;
      wirBytes = null;
    };
    disposeOnMountError = disposePartialLegacy;
    const abortAndClassify = (err, role) => {
      mountAborted = true;
      return isWasmMemoryAllocationError(err)
        ? makeWasmAllocationError(err, role, requestedActorCount, instantiatedActors)
        : err;
    };
    const instActor = async () => {
      if (mountAborted) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
      } catch (err) {
        throw abortAndClassify(err, 'actor');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
        return null;
      }
      instantiatedActors = 1;
      actorEx = ex;
      aMem = ex ? ex.memory : null;
      return null;
    };
    const instBroker = async () => {
      if (mountAborted || brokerEx) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(brokerLoaded.mod, makeWasiImports(() => bMem, null));
      } catch (err) {
        throw abortAndClassify(err, 'broker');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.broker_step === 'function') {
          try {
            const dw = new BW(16);
            dw.owner({ k: 0 });
            dw.u8(7);
            callWasm(ex, 'broker', 'broker_step', dw.out());
          } catch {}
        }
        return null;
      }
      brokerEx = ex;
      bMem = ex ? ex.memory : null;
      return null;
    };
    let settled = await Promise.allSettled([instActor(), instBroker()]);
    let firstReject = null;
    for (const s of settled) {
      if (s.status === 'rejected') {
        if (isWasmMemoryAllocationError(s.reason)) {
          firstReject = s.reason;
          break;
        }
        if (firstReject === null) firstReject = s.reason;
      }
    }
    settled = null;
    if (firstReject !== null) throw firstReject;
  }
  validateBrokerInstanceExports(brokerEx, declaredIsolation != null, config);
  const capFlags = validateActorInstanceExports(actorEx, {
    label: (primaryActorModRef && primaryActorModRef.actor_name) || 'actor',
    requiredCapabilities: explicitRequiredCaps,
    needsWir: declaredIsolation !== 'not_applicable' && hasWirRef,
    requireHydration: declaredIsolation != null && declaredIsolation !== 'not_applicable' && requireHydrationSurface,
    requireCapsExport: declaredIsolation != null,
  });
"#;

pub(super) const MOUNT_OPEN_ACTORS_PER_ACTOR: &str = r#"  const declaredIsolation = config.actor_isolation;
  if (
    declaredIsolation !== undefined
    && declaredIsolation !== null
    && declaredIsolation !== 'per_actor'
    && declaredIsolation !== 'shared'
    && declaredIsolation !== 'not_applicable'
  ) {
    const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
    err.code = 'ACTOR_ISOLATION_MISMATCH';
    throw err;
  }
  const explicitPerActor = declaredIsolation === 'per_actor';
  if (explicitPerActor) {
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires positive integer manifest.actor_count');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires non-empty manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules.length !== declaredActorCount) {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: actor_modules length (${runtimeRefs.actor_modules.length}) must match manifest.actor_count (${declaredActorCount})`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode forbids aggregate manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (!config.relays || typeof config.relays !== 'object' || Array.isArray(config.relays)) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (hostEnv.wir !== undefined && hostEnv.wir !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.wir cannot replace per-actor WIR slices in per_actor mode; use hostEnv.actorWir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  } else if (declaredIsolation === 'shared') {
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires positive integer manifest.actor_count');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (typeof runtimeRefs.wir !== 'string' || !runtimeRefs.wir) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  } else if (declaredIsolation === 'not_applicable') {
    if (Number(config.actor_count) !== 0) {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: not_applicable mode requires manifest.actor_count === 0 (got ${String(config.actor_count)})`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  }

  const resolvePerActorOverride = (overrides, modRef, refPath, allowBaseName = false) => {
    if (overrides === undefined || overrides === null) return undefined;
    if (Array.isArray(overrides)) return overrides[modRef.actor_idx];
    if (typeof overrides === 'object' && !(overrides instanceof Uint8Array) && !(overrides instanceof ArrayBuffer) && !(overrides instanceof WebAssembly.Module)) {
      const idxKey = String(modRef.actor_idx);
      if (Object.prototype.hasOwnProperty.call(overrides, idxKey)) return overrides[idxKey];
      if (Object.prototype.hasOwnProperty.call(overrides, modRef.actor_name)) return overrides[modRef.actor_name];
      if (typeof refPath === 'string') {
        if (Object.prototype.hasOwnProperty.call(overrides, refPath)) return overrides[refPath];
        const cleaned = refPath.replace(/^\.\//, '');
        if (Object.prototype.hasOwnProperty.call(overrides, cleaned)) return overrides[cleaned];
        if (allowBaseName) {
          const baseName = cleaned.split('/').pop();
          if (baseName && Object.prototype.hasOwnProperty.call(overrides, baseName)) return overrides[baseName];
        }
      }
    }
    return undefined;
  };
  if (
    hostEnv.actorWir !== undefined
    && hostEnv.actorWir !== null
    && (typeof hostEnv.actorWir !== 'object' || hostEnv.actorWir instanceof Uint8Array || hostEnv.actorWir instanceof ArrayBuffer)
  ) {
    const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.actorWir must be an array or map keyed by actor index, actor name, or slice path');
    err.code = 'ACTOR_ISOLATION_MISMATCH';
    throw err;
  }

  const sharedRequiredCaps = parseRequiredCapabilities(config.required_capabilities, 'actor');
  let actorModuleRefs = null;
  let primaryActorModRef = null;
  let primaryActorArtifactSha256 = null;
  const validatedActorSpecs = [];
  if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
    if (!Array.isArray(runtimeRefs.actor_modules)) {
      const err = new Error('INVALID_ACTOR_MODULES: manifest.runtime.actor_modules must be an array');
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    if (runtimeRefs.actor_modules.length > 0) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        const err = new Error('INVALID_ACTOR_MODULES: manifest.actor_count must be a positive integer');
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      const seenActorIdxs = new Set();
      const urlExpectedSha = new Map();
      const wirUrlExpectedPin = new Map();
      for (let orderIdx = 0; orderIdx < runtimeRefs.actor_modules.length; orderIdx++) {
        const modRef = runtimeRefs.actor_modules[orderIdx];
        if (!modRef || typeof modRef !== 'object' || Array.isArray(modRef)) {
          const err = new Error('INVALID_ACTOR_MODULES: actor_module entry must be an object');
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (!Number.isInteger(modRef.actor_idx) || modRef.actor_idx < 0 || modRef.actor_idx >= declaredActorCount) {
          const err = new Error(`INVALID_ACTOR_MODULES: actor_idx out of range (${String(modRef.actor_idx)})`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (explicitPerActor && modRef.actor_idx !== orderIdx) {
          const err = new Error(`INVALID_ACTOR_MODULES: per_actor actor_modules must be in contiguous actor_idx order (expected ${orderIdx}, got ${modRef.actor_idx})`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (seenActorIdxs.has(modRef.actor_idx)) {
          const err = new Error(`INVALID_ACTOR_MODULES: duplicate actor_idx ${modRef.actor_idx}`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        seenActorIdxs.add(modRef.actor_idx);
        if (typeof modRef.actor_name !== 'string' || !modRef.actor_name) {
          const err = new Error(`INVALID_ACTOR_MODULES: missing actor_name for actor_idx ${modRef.actor_idx}`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (Array.isArray(config.actor_names) && config.actor_names[modRef.actor_idx] !== modRef.actor_name) {
          const err = new Error(`INVALID_ACTOR_MODULES: actor_name mismatch for actor_idx ${modRef.actor_idx}`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (typeof modRef.wasm !== 'string' || !modRef.wasm) {
          const err = new Error(`INVALID_ACTOR_MODULES: missing wasm path for actor_module ${modRef.actor_name}`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        if (typeof modRef.sha256 !== 'string' || !SHA256_HEX_RE.test(modRef.sha256)) {
          const err = new Error(`INVALID_ACTOR_MODULES: invalid sha256 digest for actor_module ${modRef.actor_name}`);
          err.code = 'INVALID_ACTOR_MODULES';
          throw err;
        }
        const modRequiredCaps = parseRequiredCapabilities(modRef.required_capabilities, modRef.actor_name);
        const artEntry = lookupRuntimeArtifactEntry(modRef.wasm);
        let artSha = null;
        let artBytes = null;
        if (artEntry && typeof artEntry === 'object') {
          if (artEntry.sha256 !== undefined && artEntry.sha256 !== null) {
            if (typeof artEntry.sha256 !== 'string' || !SHA256_HEX_RE.test(artEntry.sha256) || artEntry.sha256 !== modRef.sha256) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            artSha = artEntry.sha256;
          }
          if (artEntry.bytes !== undefined && artEntry.bytes !== null) {
            if (!Number.isInteger(artEntry.bytes) || artEntry.bytes <= 0) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: invalid byte length in manifest.artifacts for ${modRef.wasm}`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            artBytes = artEntry.bytes;
          }
        }
        if (explicitPerActor && artBytes === null) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing runtime byte length in manifest.artifacts for ${modRef.actor_name}`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        const modWasmUrl = resolveResourceUrl(modRef.wasm, assetBase, allowedAssetOrigins);
        if (urlExpectedSha.has(modWasmUrl) && urlExpectedSha.get(modWasmUrl) !== modRef.sha256) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting sha256 digests for shared module ${modWasmUrl}`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        urlExpectedSha.set(modWasmUrl, modRef.sha256);
        let modWirSrc = null;
        let modWirKey = null;
        let modWirSha = null;
        let modWirBytes = null;
        let usesSharedWir = false;
        if (modRef.needs_wir) {
          if (explicitPerActor) {
            if (typeof modRef.wir !== 'string' || !modRef.wir) {
              const err = new Error(`INVALID_ACTOR_MODULES: per_actor module ${modRef.actor_name} requires portable wir slice path`);
              err.code = 'INVALID_ACTOR_MODULES';
              throw err;
            }
            const defaultWirUrl = resolveResourceUrl(modRef.wir, assetBase, allowedAssetOrigins);
            const wirArt = lookupArtifactEntry(modRef.wir);
            if (!wirArt || typeof wirArt.sha256 !== 'string' || !SHA256_HEX_RE.test(wirArt.sha256)) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing or invalid wir sha256 in manifest.artifacts for ${modRef.actor_name}`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            if (!Number.isInteger(wirArt.bytes) || wirArt.bytes <= 0) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing or invalid wir byte length in manifest.artifacts for ${modRef.actor_name}`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            modWirSha = wirArt.sha256;
            modWirBytes = wirArt.bytes;
            const overrideWir = resolvePerActorOverride(hostEnv.actorWir, modRef, modRef.wir, false);
            if (overrideWir !== undefined && overrideWir !== null) {
              if (typeof overrideWir === 'string') {
                modWirSrc = resolveResourceUrl(overrideWir, assetBase, allowedAssetOrigins);
                modWirKey = `url:${modWirSrc}#sha256:${modWirSha}`;
              } else if (overrideWir instanceof Uint8Array || overrideWir instanceof ArrayBuffer) {
                modWirSrc = overrideWir;
                modWirKey = `inline:${inlineObjId(overrideWir)}#sha256:${modWirSha}`;
              } else {
                const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid hostEnv.actorWir entry for actor ${modRef.actor_name}`);
                err.code = 'ACTOR_ISOLATION_MISMATCH';
                throw err;
              }
            } else {
              modWirSrc = defaultWirUrl;
              modWirKey = `url:${defaultWirUrl}#sha256:${modWirSha}`;
            }
          } else if (modRef.wir && !hostEnv.wir) {
            const defaultWirUrl = resolveResourceUrl(modRef.wir, assetBase, allowedAssetOrigins);
            const wirArt = lookupArtifactEntry(modRef.wir);
            if (!wirArt || typeof wirArt.sha256 !== 'string' || !SHA256_HEX_RE.test(wirArt.sha256)) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing or invalid wir sha256 in manifest.artifacts for ${modRef.actor_name}`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            if (wirArt.bytes !== undefined && wirArt.bytes !== null) {
              if (!Number.isInteger(wirArt.bytes) || wirArt.bytes <= 0) {
                const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: invalid wir byte length in manifest.artifacts for ${modRef.actor_name}`);
                err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
                throw err;
              }
              modWirBytes = wirArt.bytes;
            }
            modWirSha = wirArt.sha256;
            const overrideWir = resolvePerActorOverride(hostEnv.actorWir, modRef, modRef.wir, false);
            if (overrideWir !== undefined && overrideWir !== null) {
              if (typeof overrideWir === 'string') {
                modWirSrc = resolveResourceUrl(overrideWir, assetBase, allowedAssetOrigins);
                modWirKey = `url:${modWirSrc}#sha256:${modWirSha}`;
              } else if (overrideWir instanceof Uint8Array || overrideWir instanceof ArrayBuffer) {
                modWirSrc = overrideWir;
                modWirKey = `inline:${inlineObjId(overrideWir)}#sha256:${modWirSha}`;
              } else {
                const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid hostEnv.actorWir entry for actor ${modRef.actor_name}`);
                err.code = 'ACTOR_ISOLATION_MISMATCH';
                throw err;
              }
            } else {
              modWirSrc = defaultWirUrl;
              modWirKey = `url:${defaultWirUrl}#sha256:${modWirSha}`;
            }
          } else {
            if (hostEnv.wir !== undefined && hostEnv.wir !== null && runtimeRefs.actor_modules.length > 1) {
              const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.wir cannot replace per-actor WIR slices; use hostEnv.actorWir');
              err.code = 'ACTOR_ISOLATION_MISMATCH';
              throw err;
            }
            usesSharedWir = true;
          }
        }
        if (typeof modWirSrc === 'string' && modWirSha) {
          const prevWirPin = wirUrlExpectedPin.get(modWirSrc);
          if (
            prevWirPin
            && (prevWirPin.sha256 !== modWirSha
              || (prevWirPin.bytes !== null && modWirBytes !== null && prevWirPin.bytes !== modWirBytes))
          ) {
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting expected sha256/size for WIR slice URL ${modWirSrc}`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          wirUrlExpectedPin.set(modWirSrc, { sha256: modWirSha, bytes: modWirBytes });
        }
        validatedActorSpecs.push({
          modRef,
          requiredCapabilities: modRequiredCaps,
          artSha,
          artBytes,
          modWasmUrl,
          modWirSrc,
          modWirKey,
          modWirSha,
          modWirBytes,
          usesSharedWir,
        });
        if (!primaryActorModRef) {
          primaryActorModRef = modRef;
          primaryActorArtifactSha256 = artSha;
        }
      }
      if (seenActorIdxs.size !== declaredActorCount) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_modules count (${seenActorIdxs.size}) must match manifest.actor_count (${declaredActorCount})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      validatedActorSpecs.sort((a, b) => a.modRef.actor_idx - b.modRef.actor_idx);
      actorModuleRefs = validatedActorSpecs.map((s) => s.modRef);
    }
  }
  const isPerActor = Boolean(actorModuleRefs && actorModuleRefs.length > 0);
  const brokerManifestRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';
  const brokerPin = resolveRuntimePin(brokerManifestRef, 'broker', declaredIsolation != null);
  const brokerSrc = resolveResourceUrl(snapHostBrokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm', assetBase, allowedAssetOrigins);
  if (brokerPin.sha256 && brokerSrc instanceof WebAssembly.Module) {
    const err = new Error('BROKER_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'BROKER_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  const artifactBytesHint = (ref) => {
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return 0;
    const cleaned = ref.replace(/^\.\//, '');
    const direct = Object.prototype.hasOwnProperty.call(config.artifacts, cleaned) ? config.artifacts[cleaned] : null;
    if (direct && Number.isFinite(Number(direct.bytes))) return Number(direct.bytes);
    const baseName = cleaned.split('/').pop();
    const byName = baseName && Object.prototype.hasOwnProperty.call(config.artifacts, baseName) ? config.artifacts[baseName] : null;
    return byName && Number.isFinite(Number(byName.bytes)) ? Number(byName.bytes) : 0;
  };
  const wirCacheMode = baseFetch === snapshottedFetch ? 'default' : 'no-store';

  let wirBytes = null;
  let sharedHasWirRef = false;
  let actorLoaded = null;
  let brokerLoaded = null;
  let aMem = null;
  let bMem = null;
  let actorEx = null;
  let brokerEx = null;
  let totalActorWasmBytes = 0;
  let totalWirBytes = 0;
  const actorSlots = [];
  const startEarlyBroker = (bLoadPromise, actorCountHint) => bLoadPromise.then(async (bRes) => {
    if (!confirmReplay && !mountAborted && rootEl && rootEl.dataset && rootEl.dataset.wodgetSsr === 'true') {
      const inst = await WebAssembly.instantiate(bRes.mod, makeWasiImports(() => bMem, null));
      const ex = inst && inst.exports ? inst.exports : null;
      if (!mountAborted && ex) {
        brokerEx = ex;
        bMem = ex.memory || null;
        try {
          if (typeof registerEarlyBrokerSwapAdmitter === 'function') {
            registerEarlyBrokerSwapAdmitter(rootEl, brokerEx, config, declaredIsolation, actorCountHint);
          }
        } catch {}
      }
    }
    return bRes;
  });

  if (isPerActor) {
    const needsSharedWir = validatedActorSpecs.some((s) => s.usesSharedWir);
    const sharedWirSrc = needsSharedWir
      ? resolveResourceUrl(hostEnv.wir || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)
      : null;
    const compiledModuleByUrl = new Map();
    const hostActorWasmIsMap = Boolean(
      snapHostActorWasm
      && typeof snapHostActorWasm === 'object'
      && !(snapHostActorWasm instanceof Uint8Array)
      && !(snapHostActorWasm instanceof ArrayBuffer)
      && !(snapHostActorWasm instanceof WebAssembly.Module)
    );
    const resolvedWasmUrlPins = new Map();
    if (typeof brokerSrc === 'string' && brokerPin.sha256) {
      resolvedWasmUrlPins.set(brokerSrc, { sha256: brokerPin.sha256, bytes: brokerPin.bytes });
    }
    const resolvedWasmPlans = new Map();
    for (const spec of validatedActorSpecs) {
      let wasmSrc = spec.modWasmUrl;
      let wasmKey = `url:${spec.modWasmUrl}#sha256:${spec.modRef.sha256}`;
      if (snapHostActorWasm !== undefined && snapHostActorWasm !== null) {
        const overrideWasm = hostActorWasmIsMap
          ? resolvePerActorOverride(snapHostActorWasm, spec.modRef, spec.modRef.wasm, true)
          : snapHostActorWasm;
        if (overrideWasm !== undefined && overrideWasm !== null) {
          if (overrideWasm instanceof WebAssembly.Module) {
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for ${spec.modRef.actor_name} cannot be sha256-verified in per_actor mode; pass URL or Uint8Array bytes`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          if (typeof overrideWasm === 'string') {
            wasmSrc = resolveResourceUrl(overrideWasm, assetBase, allowedAssetOrigins);
            wasmKey = `url:${wasmSrc}#sha256:${spec.modRef.sha256}`;
          } else if (overrideWasm instanceof Uint8Array || overrideWasm instanceof ArrayBuffer) {
            wasmSrc = overrideWasm;
            wasmKey = `bytes:${inlineObjId(overrideWasm)}#sha256:${spec.modRef.sha256}`;
          } else {
            const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid hostEnv.actorWasm entry for actor ${spec.modRef.actor_name}`);
            err.code = 'ACTOR_ISOLATION_MISMATCH';
            throw err;
          }
        }
      }
      if (typeof wasmSrc === 'string') {
        const prevWasmPin = resolvedWasmUrlPins.get(wasmSrc);
        if (
          prevWasmPin
          && (prevWasmPin.sha256 !== spec.modRef.sha256
            || (prevWasmPin.bytes !== null && spec.artBytes !== null && prevWasmPin.bytes !== spec.artBytes))
        ) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting expected sha256/size for WASM module URL ${wasmSrc}`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        resolvedWasmUrlPins.set(wasmSrc, { sha256: spec.modRef.sha256, bytes: spec.artBytes });
      }
      resolvedWasmPlans.set(spec, { wasmSrc, wasmKey });
    }
    const sliceFetchConcurrency = (
      Number.isInteger(hostEnv.sliceFetchConcurrency)
      && hostEnv.sliceFetchConcurrency >= 1
      && hostEnv.sliceFetchConcurrency <= 32
    ) ? hostEnv.sliceFetchConcurrency : 8;
    const wirWorkItems = [];
    const seenWirKeys = new Set();
    for (const spec of validatedActorSpecs) {
      const plan = resolvedWasmPlans.get(spec);
      if (!compiledModuleByUrl.has(plan.wasmKey)) {
        compiledModuleByUrl.set(
          plan.wasmKey,
          loadVerifiedWasmModule(plan.wasmSrc, baseFetch, spec.modRef.sha256, spec.artSha, spec.artBytes, 'actor'),
        );
      }
      if (spec.modWirSrc != null && spec.modWirKey && !seenWirKeys.has(spec.modWirKey)) {
        seenWirKeys.add(spec.modWirKey);
        wirWorkItems.push([spec.modWirKey, spec.modWirSrc, spec.modWirSha, spec.modWirBytes]);
      }
    }
    const brokerLoadPromise = brokerPin.sha256
      ? loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')
      : loadWasmModule(brokerSrc, baseFetch, artifactBytesHint(brokerManifestRef));
    const [sharedWirLoaded, brokerRes, distinctMods, distinctWirs] = await Promise.all([
      sharedWirSrc != null ? loadBinaryResource(sharedWirSrc, baseFetch, wirCacheMode) : Promise.resolve(null),
      startEarlyBroker(brokerLoadPromise, validatedActorSpecs.length),
      Promise.all(Array.from(compiledModuleByUrl.entries()).map(async ([k, p]) => [k, await p])),
      runBoundedWork(wirWorkItems, sliceFetchConcurrency, async ([k, src, sha, expBytes]) => [
        k,
        await loadVerifiedBinaryResource(src, baseFetch, sha, wirCacheMode, expBytes),
      ]),
    ]);
    brokerLoaded = brokerRes;
    wirBytes = sharedWirLoaded;
    if (wirBytes) {
      validateWirBytes(wirBytes);
      totalWirBytes += wirBytes.length;
    }
    const modByKey = new Map(distinctMods);
    const wirByKey = new Map(distinctWirs);
    for (const m of modByKey.values()) totalActorWasmBytes += m.bytesLen;
    for (const wb of wirByKey.values()) {
      validateWirBytes(wb);
      totalWirBytes += wb.length;
    }
    for (const spec of validatedActorSpecs) {
      const loadedMod = modByKey.get(resolvedWasmPlans.get(spec).wasmKey);
      const slotWir = spec.modWirKey ? wirByKey.get(spec.modWirKey) : (spec.usesSharedWir ? wirBytes : null);
      actorSlots.push({
        idx: spec.modRef.actor_idx,
        actorId: spec.modRef.actor_idx + 1,
        name: spec.modRef.actor_name,
        mod: loadedMod.mod,
        wirBytes: slotWir,
        usesSharedWir: spec.usesSharedWir,
        needsWir: Boolean(spec.modRef.needs_wir),
        requiredCapabilities: spec.requiredCapabilities,
        headless: Boolean(spec.modRef.headless),
        ex: null,
        mem: null,
        capFlags: 1,
        nodes: new Map(),
        nodeChildren: new Map(),
        nodeParent: new Map(),
        listeners: new Map(),
        nodeListeners: new Map(),
        hostViews: new Map(),
        localToShellEffect: new Map(),
        storeRelaySeqOffset: 0,
        faulted: false,
        hydrating: false,
      });
    }
    actorLoaded = { mod: actorSlots[0].mod, bytesLen: totalActorWasmBytes };
  } else {
    const hasWirRef = hostEnv.wir !== undefined
      ? hostEnv.wir != null
      : runtimeRefs.wir != null;
    sharedHasWirRef = hasWirRef;
    const wirSrc = hasWirRef
      ? resolveResourceUrl(hostEnv.wir || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)
      : null;
    const actorManifestRef = runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
    const actorPin = resolveRuntimePin(actorManifestRef, 'actor', declaredIsolation === 'shared');
    const actorWasmRef = snapHostActorWasm || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
    const actorSrc = resolveResourceUrl(actorWasmRef, assetBase, allowedAssetOrigins);
    if (actorPin.sha256 && actorSrc instanceof WebAssembly.Module) {
      const err = new Error('ACTOR_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for actorWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
      err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
      throw err;
    }
    if (
      typeof actorSrc === 'string'
      && typeof brokerSrc === 'string'
      && actorSrc === brokerSrc
      && actorPin.sha256
      && brokerPin.sha256
      && (actorPin.sha256 !== brokerPin.sha256 || (actorPin.bytes !== null && brokerPin.bytes !== null && actorPin.bytes !== brokerPin.bytes))
    ) {
      const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting expected sha256/size for WASM module URL ${actorSrc}`);
      err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
      throw err;
    }
    const actorLoadPromise = actorPin.sha256
      ? loadVerifiedWasmModule(actorSrc, baseFetch, actorPin.sha256, actorPin.sha256, actorPin.bytes, 'actor')
      : loadWasmModule(actorSrc, baseFetch, artifactBytesHint(actorManifestRef));
    const brokerLoadPromise = brokerPin.sha256
      ? loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')
      : loadWasmModule(brokerSrc, baseFetch, artifactBytesHint(brokerManifestRef));
    const [wirRes, actorRes, brokerRes] = await Promise.all([
      wirSrc != null ? loadBinaryResource(wirSrc, baseFetch, wirCacheMode) : Promise.resolve(null),
      actorLoadPromise,
      startEarlyBroker(brokerLoadPromise, config.actor_count),
    ]);
    wirBytes = wirRes;
    actorLoaded = actorRes;
    brokerLoaded = brokerRes;
    totalActorWasmBytes = actorLoaded.bytesLen;
    totalWirBytes = wirBytes ? wirBytes.length : 0;
    validateWirBytes(wirBytes);
  }

  snapHostBrokerWasm = undefined;
  snapHostActorWasm = undefined;
  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = ambientFetchDisabled;
  }

  let capFlags = 1;
  {
    const requestedActorCount = isPerActor
      ? actorSlots.length
      : (declaredIsolation === 'not_applicable' ? 0 : 1);
    let instantiatedActors = 0;
    const disposePartialPerActor = () => {
      mountAborted = true;
      try {
        if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
          globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
        }
      } catch {}
      if (isPerActor) {
        for (let i = 0; i < actorSlots.length; i++) {
          const slot = actorSlots[i];
          if (!slot) continue;
          const ex = slot.ex;
          slot.ex = null;
          slot.mem = null;
          slot.mod = null;
          slot.wirBytes = null;
          slot.nodes.clear();
          slot.nodeChildren.clear();
          slot.nodeParent.clear();
          slot.listeners.clear();
          slot.nodeListeners.clear();
          slot.hostViews.clear();
          slot.localToShellEffect.clear();
          if (ex && typeof ex.actor_dispose === 'function') {
            try { ex.actor_dispose(); } catch {}
          }
        }
        actorSlots.length = 0;
        actorEx = null;
        aMem = null;
      } else {
        const ex = actorEx;
        actorEx = null;
        aMem = null;
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
      }
      const bEx = brokerEx;
      brokerEx = null;
      bMem = null;
      if (bEx && typeof bEx.broker_step === 'function') {
        try {
          const dw = new BW(16);
          dw.owner({ k: 0 });
          dw.u8(7);
          callWasm(bEx, 'broker', 'broker_step', dw.out());
        } catch {}
      }
      actorLoaded = null;
      brokerLoaded = null;
      wirBytes = null;
    };
    disposeOnMountError = disposePartialPerActor;
    const abortAndClassify = (err, role) => {
      mountAborted = true;
      return isWasmMemoryAllocationError(err)
        ? makeWasmAllocationError(err, role, requestedActorCount, instantiatedActors)
        : err;
    };
    const instBroker = async () => {
      if (mountAborted || brokerEx) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(brokerLoaded.mod, makeWasiImports(() => bMem, null));
      } catch (err) {
        throw abortAndClassify(err, 'broker');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.broker_step === 'function') {
          try {
            const dw = new BW(16);
            dw.owner({ k: 0 });
            dw.u8(7);
            callWasm(ex, 'broker', 'broker_step', dw.out());
          } catch {}
        }
        return null;
      }
      brokerEx = ex;
      bMem = ex ? ex.memory : null;
      return null;
    };
    if (isPerActor) {
      const instConcurrency = (
        Number.isInteger(hostEnv.instantiateConcurrency)
        && hostEnv.instantiateConcurrency >= 1
        && hostEnv.instantiateConcurrency <= 64
      ) ? hostEnv.instantiateConcurrency : 8;
      const instSlot = async (slot) => {
        if (mountAborted) return null;
        let inst;
        try {
          inst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
        } catch (err) {
          throw abortAndClassify(err, 'actor');
        }
        const ex = inst && inst.exports ? inst.exports : null;
        if (mountAborted) {
          if (ex && typeof ex.actor_dispose === 'function') {
            try { ex.actor_dispose(); } catch {}
          }
          return null;
        }
        instantiatedActors += 1;
        slot.ex = ex;
        slot.mem = ex ? ex.memory : null;
        return null;
      };
      let settled = await Promise.allSettled([
        runBoundedWork(actorSlots, instConcurrency, instSlot),
        instBroker(),
      ]);
      let firstReject = null;
      for (const s of settled) {
        if (s.status === 'rejected') {
          if (isWasmMemoryAllocationError(s.reason)) {
            firstReject = s.reason;
            break;
          }
          if (firstReject === null) firstReject = s.reason;
        }
      }
      settled = null;
      if (firstReject !== null) throw firstReject;
      const hasLegacyRelays = Boolean(
        config.relays
        && typeof config.relays === 'object'
        && ((Array.isArray(config.relays.declared_writes) && config.relays.declared_writes.length > 0)
          || (Array.isArray(config.relays.declared_invalidations) && config.relays.declared_invalidations.length > 0))
      );
      validateBrokerInstanceExports(brokerEx, declaredIsolation != null, config);
      if (explicitPerActor || hasLegacyRelays) {
        validateIsolatedBrokerExports(brokerEx);
      }
      for (let i = 0; i < actorSlots.length; i++) {
        const slot = actorSlots[i];
        slot.capFlags = validateActorInstanceExports(slot.ex, {
          label: slot.name,
          requiredCapabilities: slot.requiredCapabilities,
          needsWir: slot.needsWir,
          requireHydration: declaredIsolation != null && requireHydrationSurface,
          requireIsolated: explicitPerActor,
          validateIsolated: validateIsolatedActorExports,
          requireCapsExport: declaredIsolation != null,
        });
        if (!explicitPerActor && actorSlots.length > 1 && (slot.capFlags & CAP_NEEDS_WIR) !== 0) {
          const hasIsolatedExport = slot.usesSharedWir
            ? typeof slot.ex.actor_load_program_for_actor === 'function'
            : (typeof slot.ex.actor_bind_isolated_actor === 'function' || typeof slot.ex.actor_set_isolated_actor === 'function');
          if (!hasIsolatedExport) {
            const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: actor runtime lacks isolated per-actor exports');
            err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
            throw err;
          }
        }
      }
      actorEx = actorSlots[0].ex;
      aMem = actorSlots[0].mem;
      capFlags = actorSlots.reduce((acc, s) => (acc & s.capFlags) >>> 0, 0xffffffff);
      if (actorSlots.length === 0 || !actorSlots.every((s) => typeof s.ex.actor_hydrate === 'function')) {
        capFlags &= ~CAP_HYDRATE;
      }
    } else {
      const instActor = async () => {
        if (mountAborted) return null;
        let inst;
        try {
          inst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
        } catch (err) {
          throw abortAndClassify(err, 'actor');
        }
        const ex = inst && inst.exports ? inst.exports : null;
        if (mountAborted) {
          if (ex && typeof ex.actor_dispose === 'function') {
            try { ex.actor_dispose(); } catch {}
          }
          return null;
        }
        instantiatedActors = 1;
        actorEx = ex;
        aMem = ex ? ex.memory : null;
        return null;
      };
      let settled = await Promise.allSettled([instActor(), instBroker()]);
      let firstReject = null;
      for (const s of settled) {
        if (s.status === 'rejected') {
          if (isWasmMemoryAllocationError(s.reason)) {
            firstReject = s.reason;
            break;
          }
          if (firstReject === null) firstReject = s.reason;
        }
      }
      settled = null;
      if (firstReject !== null) throw firstReject;
      validateBrokerInstanceExports(brokerEx, declaredIsolation != null, config);
      capFlags = validateActorInstanceExports(actorEx, {
        label: 'actor',
        requiredCapabilities: sharedRequiredCaps,
        needsWir: declaredIsolation !== 'not_applicable' && sharedHasWirRef,
        requireHydration: declaredIsolation != null && declaredIsolation !== 'not_applicable' && requireHydrationSurface,
        requireIsolated: false,
        validateIsolated: validateIsolatedActorExports,
        requireCapsExport: declaredIsolation != null,
      });
    }
  }
"#;

pub(super) const MOUNT_OPEN_STATS_PREFIX: &str = r#"
  const stats = {
    ready: false,
    disposed: false,
    hydrated: false,
    hydrationFallback: false,
    staleContext: false,
"#;

pub(super) const MOUNT_OPEN_STATS_PER_ACTOR_FIELDS: &str = r#"    perActorIsolation: isPerActor,
    actorInstanceCount: declaredIsolation === 'not_applicable' ? 0 : (isPerActor ? actorSlots.length : 1),
    relayStoreWrites: 0,
    relayInvalidations: 0,
    relaySlotLookups: 0,
    relayQueueOps: 0,
    isolatedActorFaults: 0,
"#;

pub(super) const MOUNT_OPEN_STATS_LEGACY_FIELDS: &str = r#"    perActorIsolation: false,
    actorInstanceCount: declaredIsolation === 'not_applicable' ? 0 : 1,
    relayStoreWrites: 0,
    relayInvalidations: 0,
    relaySlotLookups: 0,
    relayQueueOps: 0,
    isolatedActorFaults: 0,
"#;

pub(super) const MOUNT_OPEN_STATS_SUFFIX: &str = r#"    error: null,
    actorWasmBytes: totalActorWasmBytes,
    brokerWasmBytes: brokerLoaded.bytesLen,
    wirBytes: totalWirBytes,
    eventCount: 0,
    syncPreventCount: 0,
    controlledInputWrites: 0,
    patchTotal: 0,
    frameApplyCount: 0,
    domCommitCount: 0,
    reconcileCount: 0,
    brokerSteps: 0,
    dispatches: 0,
    blockedAttacks: 0,
    wasmCapCalls: 0,
    jsCapCalls: 0,
    directBrokerCalls: 0,
    streamItems: 0,
    digestRejections: 0,
    importRejections: 0,
    dataOnlyRejections: 0,
    wasmCapPreloaded: 0,
    brokerCancelledCount: 0,
    brokerDisposed: false,
    wfrmValidatedFrames: 0,
    wfrmRejectedFrames: 0,
    adoptedSubtrees: 0,
    brokerAdmittedHostOps: 0,
    brokerValidatedCredentials: 0,
    brokerAdmittedCapPins: 0,
    brokerAdmittedReplayEntries: 0,
    inFlight: 0,
    telemetry: [0, 0, 0, 0, 0, 0, 0],
    lastErrors: [],
  };

  const actorTelemetryByIdx = new Map();
  const onFrameCommitHook = typeof hostEnv.onFrameCommit === 'function' ? hostEnv.onFrameCommit : null;
  const actorApiSlots = new Map();
  let brokerDisposed = false;
  let domSlotsInitialized = false;
  const liveBrokerCalls = new Map();
  let lastDisp = null;
  let activeNativeEvent = null;

  const nodes = new Map();
  const nodeChildren = new Map();
  const nodeParent = new Map();
  const actorRoots = new Map();
  const layoutSlots = new Map();
  const hostSurfaceSlots = new Map();
  const hostSurfaceElements = new Set();
  const slotOwners = new Map();
  const listeners = new Map();
  const nodeListeners = new Map();
  const pendingListeners = new Map();
  const pendingCompositionEls = new Map();
  const pendingAuxBindings = new Map();
  const inFlightCtrl = new Map();
  const timers = new Map();
  const hostViews = new Map();
  const shellDomAbort = new AbortController();
  let strictHydrationHold = false;
  let hydrationGateActive = false;
  let hydrationGateHold = false;
  const MAX_PENDING_STRICT_EVENTS = 256;
  const MAX_PENDING_STRICT_BYTES = 65536;
  const MAX_PENDING_DEFERRED_NODES = 16384;
  const deferredHostViewSyncs = [];
  const deferredImgNotifies = [];
  const pendingDeferredDomOps = [];
  const pendingDomActivations = [];
  const pendingDeferredInserts = new Map();
  const pendingChildrenByParent = new Map();
  const pendingLogicalOrder = new Map();
  const pendingDeferredNodes = new Set();
  let nextDeferredInsertToken = 1;
  const pendingStrictEvents = [];
  let pendingStrictBytes = 0;
  let pendingStrictOverflowReason = null;
  let pendingStrictHistoryNotify = false;
  const strictHydrateCommentSwaps = [];
  const strictSwapRollbacks = [];
  let preserveDomOnUnmount = false;
"#;

pub(super) const MOUNT_LEGACY_ACTOR_SHIMS: &str = r#"
  function actorNodesMap() { return nodes; }
  function actorNodeChildrenMap() { return nodeChildren; }
  function actorNodeParentMap() { return nodeParent; }
  function actorListenersMap() { return listeners; }
  function actorNodeListenersMap() { return nodeListeners; }
  function actorHostViewsMap() { return hostViews; }
  function getActorExports() { return actorEx; }
  function isActorFaulted() { return false; }
  function markShellEffectPersistent() {}
  function releaseShellEffect() {}
  function resolveEffectTarget(id) {
    return { actorIdx: null, localId: id, ex: actorEx, faulted: false, meta: null };
  }
  function isolateActorFault() {}
  function getAllListeners() { return listeners; }
"#;

pub(super) const MOUNT_PER_ACTOR_STATE_AND_HELPERS: &str = r#"
  let nextShellEffectId = 0;
  const shellEffectMeta = new Map();
  const liveStoreSnapshots = new Map();
  const relayQueue = [];
  let relayQueueHead = 0;
  const relayTxBuckets = new Map();
  const pendingNonRelayEffects = [];
  let pendingNonRelayHead = 0;
  const pendingNonRelayById = new Map();
  let relayPumpActive = false;
  let suppressOutboundRelaysDepth = 0;
  let relaySessionReady = false;
  const relayCfg = (isPerActor && config.relays && typeof config.relays === 'object') ? config.relays : null;
  const relayQueryIdToName = new Map();
  const relayStoreIdToName = new Map();
  const approvedReaderStores = new Map();
  const declaredWriteSlotMap = new Map();
  const approvedWriteSlotMap = new Map();
  if (relayCfg) {
    if (relayCfg.query_ids && typeof relayCfg.query_ids === 'object') {
      for (const [qName, qId] of Object.entries(relayCfg.query_ids)) {
        relayQueryIdToName.set(Number(qId), qName);
      }
    }
    if (relayCfg.store_ids && typeof relayCfg.store_ids === 'object') {
      for (const [sName, sId] of Object.entries(relayCfg.store_ids)) {
        relayStoreIdToName.set(Number(sId), sName);
      }
    }
    if (Array.isArray(relayCfg.approved_reads)) {
      for (const g of relayCfg.approved_reads) {
        const sName = relayStoreIdToName.get(Number(g.store_id));
        if (!sName) continue;
        let set = approvedReaderStores.get(Number(g.reader_actor));
        if (!set) {
          set = new Set();
          approvedReaderStores.set(Number(g.reader_actor), set);
        }
        set.add(sName);
      }
    }
    if (Array.isArray(relayCfg.declared_writes)) {
      for (let d = 0; d < relayCfg.declared_writes.length; d++) {
        const g = relayCfg.declared_writes[d];
        if (!g || typeof g !== 'object') continue;
        const k = `${g.writer_actor}|${g.cap_id}|${g.store_id}|${g.field_id}`;
        if (!declaredWriteSlotMap.has(k)) {
          declaredWriteSlotMap.set(k, { slot: d, grant: g });
        }
      }
    }
    if (Array.isArray(relayCfg.approved_writes)) {
      for (let a = 0; a < relayCfg.approved_writes.length; a++) {
        const ag = relayCfg.approved_writes[a];
        if (!ag || typeof ag !== 'object') continue;
        const k = `${ag.writer_actor}|${ag.cap_id}|${ag.store_id}|${ag.field_id}`;
        if (!approvedWriteSlotMap.has(k)) {
          approvedWriteSlotMap.set(k, a);
        }
      }
    }
  }
  function resetRelayQueue() {
    relayQueue.length = 0;
    relayQueueHead = 0;
    relayTxBuckets.clear();
  }

  function actorNodesMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodes
      : nodes;
  }

  function actorNodeChildrenMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeChildren
      : nodeChildren;
  }

  function actorNodeParentMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeParent
      : nodeParent;
  }

  function actorListenersMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].listeners
      : listeners;
  }

  function actorNodeListenersMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].nodeListeners
      : nodeListeners;
  }

  function actorHostViewsMap(actorIdx) {
    return (isPerActor && actorIdx !== null && actorIdx !== undefined && actorSlots[actorIdx])
      ? actorSlots[actorIdx].hostViews
      : hostViews;
  }

  function getActorExports(actorIdx) {
    if (isPerActor) {
      const slot = (actorIdx !== null && actorIdx !== undefined) ? actorSlots[actorIdx] : null;
      return (slot && !slot.faulted) ? slot.ex : null;
    }
    return actorEx;
  }

  function isActorFaulted(actorIdx) {
    if (!isPerActor) return false;
    const slot = (actorIdx !== null && actorIdx !== undefined) ? actorSlots[actorIdx] : null;
    return !slot || slot.faulted;
  }

  function allocShellEffectId(actorIdx, localId, isStream = false) {
    if (!isPerActor) return localId;
    const slot = actorSlots[actorIdx];
    const shellId = ++nextShellEffectId;
    if (slot) slot.localToShellEffect.set(localId, shellId);
    shellEffectMeta.set(shellId, { actorIdx, localId, stream: Boolean(isStream), persistent: false });
    return shellId;
  }

  function lookupShellEffectForCancel(actorIdx, localId) {
    if (!isPerActor) return localId;
    const slot = actorSlots[actorIdx];
    if (!slot) return -1;
    const shellId = slot.localToShellEffect.get(localId);
    return shellId !== undefined ? shellId : -1;
  }

  function markShellEffectPersistent(id) {
    const m = shellEffectMeta.get(id);
    if (m) m.persistent = true;
  }

  function releaseShellEffect(id) {
    if (!isPerActor) return;
    const m = shellEffectMeta.get(id);
    if (!m) return;
    shellEffectMeta.delete(id);
    const slot = actorSlots[m.actorIdx];
    if (slot && slot.localToShellEffect.get(m.localId) === id) {
      slot.localToShellEffect.delete(m.localId);
    }
  }

  function resolveEffectTarget(id) {
    if (!isPerActor) {
      return { actorIdx: null, localId: id, ex: actorEx, faulted: false, meta: null };
    }
    const meta = shellEffectMeta.get(id);
    if (!meta) return null;
    const slot = actorSlots[meta.actorIdx];
    if (!slot || slot.faulted) return null;
    return { actorIdx: meta.actorIdx, localId: meta.localId, ex: slot.ex, faulted: slot.faulted, meta };
  }

  function clearActorEffects(actorIdx) {
    if (!isPerActor) return;
    if (typeof clearActorHistoryWatchers === 'function') {
      try { clearActorHistoryWatchers(actorIdx); } catch {}
    }
    const slot = actorSlots[actorIdx];
    for (const [shellId, meta] of Array.from(shellEffectMeta.entries())) {
      if (meta.actorIdx !== actorIdx) continue;
      cancelBrokerEffect(shellId);
      const c = inFlightCtrl.get(shellId);
      if (c) { try { c.abort(); } catch {} inFlightCtrl.delete(shellId); }
      const t = timers.get(shellId);
      if (t) { try { clearTimeout(t); } catch {} timers.delete(shellId); }
      shellEffectMeta.delete(shellId);
    }
    if (slot) slot.localToShellEffect.clear();
  }

  function brokerRetireActor(actorIdx) {
    if (brokerDisposed || !brokerEx || typeof brokerEx.broker_retire_actor !== 'function') {
      return 0;
    }
    return brokerEx.broker_retire_actor(actorIdx >>> 0);
  }

  function isolateActorFault(actorIdx, code, message) {
    recordError(code, message);
    if (!isPerActor) return;
    const slot = actorSlots[actorIdx];
    if (!slot || slot.faulted) return;
    slot.faulted = true;
    stats.isolatedActorFaults += 1;
    try { clearPendingListenersForActor(actorIdx); } catch {}
    try { clearPendingDeferredForActor(actorIdx); } catch {}
    try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
    slot.listeners.clear();
    slot.nodeListeners.clear();
    slot.nodeChildren.clear();
    slot.nodeParent.clear();
    try { brokerRetireActor(actorIdx); } catch {}
    try { brokerResetActorDom(actorIdx); } catch {}
    for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    slot.hostViews.clear();
    if (typeof dragSession !== 'undefined' && dragSession && dragSession.sourceActor === actorIdx && typeof cancelDragSession === 'function') {
      try { cancelDragSession(); } catch {}
    }
    clearActorEffects(actorIdx);
  }

  function isStoreApprovedForActor(actorIdx, storeName) {
    if (!relayCfg) return false;
    const set = approvedReaderStores.get(actorIdx);
    return Boolean(set && set.has(storeName));
  }

  function getAllListeners() {
    if (!isPerActor) return listeners;
    return (el, ev) => {
      if (!el || el._wid === undefined) return false;
      const ownerActor = nodeActorIdx(el);
      if (ownerActor < 0) return false;
      return actorListenersMap(ownerActor).has(`${el._wid}:${ev}`);
    };
  }
"#;

pub(super) const MOUNT_BROKER_HELPERS_AND_INIT_OPEN: &str = r#"
  function recordError(code, message) {
    stats.lastErrors.push({ code, message });
    if (stats.lastErrors.length > 32) stats.lastErrors.shift();
  }

  function brokerStep(w) {
    if (brokerDisposed) return { obs: { t: 0 }, us: 0 };
    const r = callWasm(brokerEx, 'broker', 'broker_step', w.out());
    if (r.rc < 0) throw new Error(`broker_step rc=${r.rc}`);
    stats.brokerSteps += 1;
    return { obs: new BR(r.out).obs(), us: r.us };
  }

  function ensureActorEntered(actorId) {
    if (actorApiSlots.has(actorId)) return actorApiSlots.get(actorId);
    const ew = new BW(32);
    ew.owner({ k: 1, actor: actorId, inst: 1, gen: 0 });
    ew.u8(0);
    const enter = brokerStep(ew);
    if (enter.obs.t !== 2) throw new Error(`broker Enter failed for actor ${actorId}`);
    actorApiSlots.set(actorId, enter.obs.slot);
    return enter.obs.slot;
  }

  function brokerOpenCall(actorId, routeOrEntry) {
    const resolvedActorId = Number(actorId) || ACTOR_ID;
    const isGrantEntry = routeOrEntry && typeof routeOrEntry.declared_slot === 'number';
    const grant = routeOrEntry ? routeOrEntry.grant : null;
    if (!grant) return { ok: false, obs: { t: 0 }, us: 0 };
    const declaredSlot = isGrantEntry ? routeOrEntry.declared_slot : routeOrEntry.slot;
    const approvedSlot = isGrantEntry ? routeOrEntry.approved_slot : routeOrEntry.slot;
    const routeSlot = isGrantEntry ? routeOrEntry.route_slot : routeOrEntry.slot;
    const apiSlot = ensureActorEntered(resolvedActorId);
    const cw = new BW(64);
    cw.owner({ k: 1, actor: resolvedActorId, inst: 1, gen: 0 });
    cw.u8(1);
    cw.u32(apiSlot);
    cw.grant(grant);
    cw.u32(declaredSlot);
    cw.u32(approvedSlot);
    cw.atoms([{ tag: 0 }]);
    const opened = brokerStep(cw);
    if (opened.obs.t !== 3) return { ok: false, obs: opened.obs, us: opened.us };
    const call = opened.obs.call;
    const handle = opened.obs.slot;
    const adapter = { k: 2, grant: call.grant, inst: call.inst, gen: call.gen, inv: call.inv };
    return { ok: true, call, handle, adapter, slot: routeSlot, declaredSlot, approvedSlot, us: opened.us };
  }

  function brokerIssue(opened, wireReq) {
    const iw = new BW(256);
    iw.owner(opened.adapter);
    iw.u8(2);
    iw.u32(opened.handle);
    iw.u32(opened.call.inv);
    iw.u32(opened.declaredSlot);
    iw.u32(opened.approvedSlot);
    iw.req(wireReq);
    const issued = brokerStep(iw);
    if (issued.obs.t !== 4) {
      return { ok: false, obs: issued.obs, us: issued.us };
    }
    return { ok: true, obs: issued.obs, us: issued.us, wireReq };
  }

  function brokerDeliver(opened, atoms = [{ tag: 0 }]) {
    const dw = new BW(48 + atoms.length * 2);
    dw.owner(opened.adapter);
    dw.u8(4);
    dw.u32(opened.call.inv);
    dw.atoms(atoms);
    return brokerStep(dw);
  }

  function brokerReturn(opened, atoms = [{ tag: 0 }]) {
    const rw = new BW(48 + atoms.length * 2);
    rw.owner(opened.adapter);
    rw.u8(3);
    rw.u32(opened.call.inv);
    rw.atoms(atoms);
    return brokerStep(rw);
  }

  function brokerCancel(opened) {
    if (brokerDisposed || !opened || !opened.call) return { obs: { t: 0 }, us: 0 };
    const kw = new BW(32);
    kw.owner({ k: 0 });
    kw.u8(6);
    kw.u32(opened.call.inv);
    return brokerStep(kw);
  }

  function brokerDispose() {
    if (brokerDisposed) return { obs: { t: 8 }, us: 0 };
    const dw = new BW(16);
    dw.owner({ k: 0 });
    dw.u8(7);
    const res = brokerStep(dw);
    brokerDisposed = true;
    stats.brokerDisposed = true;
    return res;
  }

  function cancelBrokerEffect(effectId) {
    const entry = liveBrokerCalls.get(effectId);
    if (!entry) return false;
    liveBrokerCalls.delete(effectId);
    if (entry.cancelled) return false;
    entry.cancelled = true;
    if (!brokerDisposed) {
      try {
        const res = brokerCancel(entry.opened);
        if (res && res.obs && res.obs.t === 7) stats.brokerCancelledCount += 1;
      } catch {}
    }
    return true;
  }

  function brokerHydrationState() {
    if (!brokerEx || typeof brokerEx.broker_hydration_state !== 'function') return 4;
    return brokerEx.broker_hydration_state() >>> 0;
  }

  function brokerHydrationIsLive() {
    if (!brokerEx || typeof brokerEx.broker_hydration_is_live !== 'function') return false;
    return brokerEx.broker_hydration_is_live() === 1;
  }

  function isHydrationGateBlocked() {
    if (strictHydrationHold || hydrationGateHold) return true;
    if (hydrationGateActive && !brokerHydrationIsLive()) return true;
    return false;
  }

  function isOwnLiveRegionEl(el) {
    if (!el || el.nodeType !== 1) return false;
    const live = el.getAttribute('aria-live');
    if (live !== null) {
      const mode = String(live).trim().toLowerCase();
      return mode === 'polite' || mode === 'assertive';
    }
    const role = el.getAttribute('role');
    if (role !== null) {
      const r = String(role).trim().toLowerCase();
      return r === 'status' || r === 'alert' || r === 'log';
    }
    return false;
  }

  function isLiveRegionEl(el) {
    if (!el || el.nodeType !== 1 || typeof el.closest !== 'function') return false;
    const region = el.closest('[aria-live],[role="status"],[role="alert"],[role="log"]');
    if (!region) return false;
    const live = region.getAttribute('aria-live');
    if (live !== null) {
      const mode = String(live).trim().toLowerCase();
      return mode === 'polite' || mode === 'assertive';
    }
    return true;
  }

  function subtreeHasLiveRegion(root) {
    if (!root || root.nodeType !== 1) return false;
    if (isOwnLiveRegionEl(root)) return true;
    if (typeof root.querySelectorAll !== 'function') return false;
    const matches = root.querySelectorAll('[aria-live],[role="status"],[role="alert"],[role="log"]');
    for (let i = 0; i < matches.length; i++) {
      if (isOwnLiveRegionEl(matches[i])) return true;
    }
    return false;
  }

  function callBrokerWfrm(fn, actorIdx, payload) {
    if (!brokerEx || typeof brokerEx.broker_wfrm_input_ptr !== 'function' || typeof brokerEx[fn] !== 'function') {
      const err = new Error(`BROKER_MISSING: ${fn} export unavailable`);
      err.code = 'BROKER_MISSING';
      throw err;
    }
    const len = payload ? payload.length : 0;
    if (len > 0) {
      const p = brokerEx.broker_wfrm_input_ptr(len) >>> 0;
      if (p === 0) {
        const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: broker_wfrm_input_ptr(${len}) failed`);
        err.code = 'budget';
        throw err;
      }
      new Uint8Array(brokerEx.memory.buffer, p, len).set(payload);
    } else {
      brokerEx.broker_wfrm_input_ptr(0);
    }
    const rc = brokerEx[fn](actorIdx >>> 0, len >>> 0);
    const op = brokerEx.broker_output_ptr() >>> 0;
    const ol = brokerEx.broker_output_len() >>> 0;
    const out = new Uint8Array(ol);
    if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
    return { rc, out };
  }

  const SYNTH_ADOPT_ID_MIN = 0x80000000;
  const SYNTH_ADOPT_ID_MAX = 0xffffffff;
  const ERR_DOM_HYDRATION_MISMATCH = -21;
  const adoptSynthIdCounters = new Map();

  function resetAdoptSynthIdCounter(actorIdx) {
    const ns = actorIdx >>> 0;
    if (ns === SHARED_MULTI_ACTOR_SENTINEL) {
      adoptSynthIdCounters.clear();
    } else {
      adoptSynthIdCounters.delete(ns);
    }
  }

  function resolveDomBrokerNamespace(expectedActorIdx) {
    if (expectedActorIdx !== null && expectedActorIdx !== undefined) return expectedActorIdx;
    return isPerActor ? 0 : ((Number(config.actor_count) || 1) > 1 ? SHARED_MULTI_ACTOR_SENTINEL : 0);
  }

  function brokerResetActorDom(actorIdx) {
    resetAdoptSynthIdCounter(actorIdx);
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_reset_actor_dom !== 'function') return;
    try { brokerEx.broker_reset_actor_dom(actorIdx >>> 0); } catch {}
  }

  const hostOpNameToId = new Map();
  const hostOpDeclaredGrants = [];
  const hostOpApprovedGrants = [];
  const hostOpMetaList = [];
  const hostOpGrantSlotMap = new Map();
  if (config.host_ops && typeof config.host_ops === 'object') {
    const sortedOpNames = Object.keys(config.host_ops).sort();
    for (let i = 0; i < sortedOpNames.length; i++) {
      const opName = sortedOpNames[i];
      const opId = i + 1;
      hostOpNameToId.set(opName, opId);
      const spec = config.host_ops[opName];
      const adapter = spec && typeof spec === 'object' ? spec.adapter : '';
      const replayClass = typeof classifyReplayHostAdapter === 'function' ? classifyReplayHostAdapter(adapter) : 0;
      hostOpMetaList.push({ opKind: opId, replayClass, opName });
    }
  }
  if (Array.isArray(config.actor_host_ops)) {
    for (let aIdx = 0; aIdx < config.actor_host_ops.length; aIdx++) {
      const ops = config.actor_host_ops[aIdx];
      if (!Array.isArray(ops)) continue;
      for (const opName of ops) {
        const opId = hostOpNameToId.get(opName);
        if (opId === undefined) continue;
        const key = `${aIdx}:${opName}`;
        if (hostOpGrantSlotMap.has(key)) continue;
        const slot = hostOpDeclaredGrants.length;
        const g = { actorId: aIdx, opKind: opId, targetId: 0 };
        hostOpDeclaredGrants.push(g);
        hostOpApprovedGrants.push(g);
        hostOpGrantSlotMap.set(key, { slot, grant: g });
      }
    }
  }

  function brokerAdmitHostOp(actorIdx, opName) {
    if (!brokerEx || typeof brokerEx.broker_admit_host_op_cached !== 'function') return false;
    if (!Number.isInteger(actorIdx) || actorIdx < 0) return false;
    if (stats.disposed || isActorFaulted(actorIdx)) return false;
    const opId = hostOpNameToId.get(opName);
    if (opId === undefined) return false;
    const rc = brokerEx.broker_admit_host_op_cached(actorIdx >>> 0, opId >>> 0, 0);
    if (rc === 1) {
      stats.brokerAdmittedHostOps += 1;
      return true;
    }
    return false;
  }

  function isEffectLive(efId, ctrl) {
    return !stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !(ctrl && ctrl.signal && ctrl.signal.aborted) && liveBrokerCalls.has(efId);
  }

  // Initialize Verus-verified O(1) fetch_broker_wasm.wasm with independent
  // declared & approved grant tables keyed by actual actor_id = actor_idx + 1.
  const routes = Array.isArray(config.routes) ? config.routes : [];
  const originToId = new Map();
  const idToOrigin = new Map();
  if (config.origins && typeof config.origins === 'object') {
    for (const [origUrl, origId] of Object.entries(config.origins)) {
      const idNum = Number(origId);
      if (typeof origUrl === 'string' && Number.isInteger(idNum) && idNum >= 2) {
        originToId.set(origUrl, idNum);
        idToOrigin.set(idNum, origUrl);
      }
    }
  }
  function resolveOriginId(originStr, route = null) {
    if (route && route.origin) {
      if (originStr === route.origin) {
        const expected = Number(route.plan && route.plan.origin);
        return Number.isInteger(expected) && expected >= 1 ? expected : ORIGIN_NONE;
      }
      if (originToId.has(originStr)) return originToId.get(originStr);
      if (originStr === location.origin) return ORIGIN_SAME;
      return ORIGIN_NONE;
    }
    if (originStr === location.origin) return ORIGIN_SAME;
    if (originToId.has(originStr)) return originToId.get(originStr);
    return ORIGIN_NONE;
  }
  const hasExplicitGrants = Array.isArray(config.actor_grants)
    || Array.isArray(config.broker_declared)
    || Array.isArray(config.broker_approved)
    || Number(config.schema_version) >= 2;
  const actorGrantsList = Array.isArray(config.actor_grants) ? config.actor_grants : [];
  const actorGrantMap = new Map();
  for (const ag of actorGrantsList) {
    actorGrantMap.set(`${ag.actor}:${ag.operation}`, ag);
  }
  function findActorGrant(actorId, opName, routeFallback) {
    if (hasExplicitGrants) {
      return actorGrantMap.get(`${actorId}:${opName}`) || null;
    }
    if (!routeFallback) return null;
    return {
      actor: routeFallback.grant.actor,
      operation: opName,
      route_slot: routeFallback.slot,
      declared_slot: routeFallback.slot,
      approved_slot: routeFallback.slot,
      grant: routeFallback.grant,
    };
  }
  {
    const declaredGrants = hasExplicitGrants
      ? (Array.isArray(config.broker_declared) ? config.broker_declared : [])
      : routes.map((r) => r.grant);
    const approvedGrants = hasExplicitGrants
      ? (Array.isArray(config.broker_approved) ? config.broker_approved : [])
      : routes.map((r) => r.grant);
    const iw = new BW(1024);
    iw.u32(1);
    iw.u32(0);
    iw.u32(WORK_LIMIT);
    iw.u32(declaredGrants.length);
    for (const g of declaredGrants) iw.grant(g);
    iw.u32(approvedGrants.length);
    for (const g of approvedGrants) iw.grant(g);
    iw.u32(routes.length);
    for (const r of routes) {
      iw.u32(r.plan.origin);
      iw.u8(r.plan.method);
      iw.u8(r.plan.credentials);
      iw.u32(r.plan.request_bytes);
      iw.u32(r.plan.fields.length);
      for (const f of r.plan.fields) {
        iw.u32(f.name);
        iw.u8(f.channel);
        iw.u32(f.max_bytes);
        if (f.fixed != null) { iw.u8(1); iw.bytes(enc.encode(f.fixed)); }
        else iw.u8(0);
      }
    }
    if (callWasm(brokerEx, 'broker', 'broker_init', iw.out()).rc !== 0) {
      throw new Error('broker_init failed');
    }
    const planEffects = hasExplicitGrants
      ? actorGrantsList.map((ag) => ({ grant: ag.grant, d: ag.declared_slot, a: ag.approved_slot }))
      : routes.map((r) => ({ grant: r.grant, d: r.slot, a: r.slot }));
    const pw = new BW(256);
    pw.u32(planEffects.length + 16);
    pw.u32(planEffects.length);
    for (const pe of planEffects) {
      pw.u8(1);
      pw.grant(pe.grant);
      pw.u32(pe.d);
      pw.u32(pe.a);
    }
    if (callWasm(brokerEx, 'broker', 'broker_check_plan', pw.out()).rc !== 0) {
      throw new Error('broker_check_plan rejected');
    }
    const actorCount = Math.max(1, Number(config.actor_count) || 1);
    for (let aid = 1; aid <= actorCount; aid++) {
      ensureActorEntered(aid);
    }
    {
      const hgw = new BW(32 + (hostOpDeclaredGrants.length + hostOpApprovedGrants.length) * 12 + hostOpMetaList.length * 32);
      hgw.u32(actorCount);
      hgw.u32(hostOpDeclaredGrants.length);
      for (const g of hostOpDeclaredGrants) {
        hgw.u32(g.actorId); hgw.u32(g.opKind); hgw.u32(g.targetId);
      }
      hgw.u32(hostOpApprovedGrants.length);
      for (const g of hostOpApprovedGrants) {
        hgw.u32(g.actorId); hgw.u32(g.opKind); hgw.u32(g.targetId);
      }
      hgw.u32(hostOpMetaList.length);
      for (const m of hostOpMetaList) {
        hgw.u32(m.opKind);
        hgw.u8(m.replayClass);
        hgw.str(m.opName);
      }
      if (callWasm(brokerEx, 'broker', 'broker_init_host_grants', hgw.out()).rc !== 1) {
        const err = new Error('HOST_GRANTS_INIT_FAILED: broker_init_host_grants rejected');
        err.code = 'HOST_GRANTS_INIT_FAILED';
        throw err;
      }
    }
    {
      const replayOpBindings = [];
      const seenGrantKeys = new Set();
      const pushBinding = (grant, opName) => {
        if (!grant || typeof opName !== 'string' || !opName) return;
        const gk = `${grant.actor}|${grant.capability}|${grant.binding}|${grant.export}|${grant.plan}|${opName}`;
        if (seenGrantKeys.has(gk)) return;
        seenGrantKeys.add(gk);
        replayOpBindings.push({ grant, opName });
      };
      if (hasExplicitGrants) {
        for (const ag of actorGrantsList) {
          if (ag && ag.grant && typeof ag.operation === 'string' && ag.operation) {
            pushBinding(ag.grant, ag.operation);
          }
        }
      } else if (config.op_to_slot && typeof config.op_to_slot === 'object') {
        for (const [opName, slotIdx] of Object.entries(config.op_to_slot)) {
          const r = routes[slotIdx];
          if (r && r.grant) pushBinding(r.grant, opName);
        }
      }
      const row = new BW(16 + replayOpBindings.length * 48);
      row.u32(replayOpBindings.length);
      for (const b of replayOpBindings) {
        row.grant(b.grant);
        row.str(b.opName);
      }
      if (callWasm(brokerEx, 'broker', 'broker_init_replay_ops', row.out()).rc !== 1) {
        const err = new Error('REPLAY_OPS_INIT_FAILED: broker_init_replay_ops rejected');
        err.code = 'REPLAY_OPS_INIT_FAILED';
        throw err;
      }
    }
"#;

pub(super) const MOUNT_BROKER_INIT_RELAYS: &str = r#"    function initBrokerRelays() {
      if (typeof brokerEx.broker_init_relays === 'function') {
        const declaredWrites = Array.isArray(relayCfg.declared_writes) ? relayCfg.declared_writes : [];
        const approvedWrites = Array.isArray(relayCfg.approved_writes) ? relayCfg.approved_writes : [];
        const approvedReads = Array.isArray(relayCfg.approved_reads) ? relayCfg.approved_reads : [];
        const declaredInvs = Array.isArray(relayCfg.declared_invalidations) ? relayCfg.declared_invalidations : [];
        const approvedInvs = Array.isArray(relayCfg.approved_invalidations) ? relayCfg.approved_invalidations : [];
        const flowRelays = Array.isArray(relayCfg.flow_graph_relays) ? relayCfg.flow_graph_relays : [];
        const maxPasses = (Number.isInteger(relayCfg.max_relay_passes) && relayCfg.max_relay_passes >= 0)
          ? relayCfg.max_relay_passes
          : 32;
        const rw = new BW(256);
        rw.u32(actorSlots.length);
        rw.u32(maxPasses);
        rw.u32(declaredWrites.length);
        for (const g of declaredWrites) {
          rw.u32(g.writer_actor); rw.u32(g.cap_id); rw.u32(g.store_id); rw.u32(g.field_id);
        }
        rw.u32(approvedWrites.length);
        for (const g of approvedWrites) {
          rw.u32(g.writer_actor); rw.u32(g.cap_id); rw.u32(g.store_id); rw.u32(g.field_id);
        }
        rw.u32(approvedReads.length);
        for (const g of approvedReads) {
          rw.u32(g.reader_actor); rw.u32(g.store_id);
        }
        rw.u32(declaredInvs.length);
        for (const e of declaredInvs) {
          rw.u32(e.writer_actor); rw.u32(e.op_id); rw.u32(e.when_tag);
          rw.u32(e.reader_actor); rw.u32(e.query_id); rw.u8(e.late_allowed ? 1 : 0);
        }
        rw.u32(approvedInvs.length);
        for (const e of approvedInvs) {
          rw.u32(e.writer_actor); rw.u32(e.op_id); rw.u32(e.when_tag);
          rw.u32(e.reader_actor); rw.u32(e.query_id); rw.u8(e.late_allowed ? 1 : 0);
        }
        rw.u32(flowRelays.length);
        for (const e of flowRelays) {
          rw.u8(e.kind); rw.u32(e.writer_actor); rw.u32(e.reader_actor);
          rw.u32(e.channel_id); rw.u32(e.sub_id);
        }
        const relayInitRes = callWasm(brokerEx, 'broker', 'broker_init_relays', rw.out());
        if (relayInitRes.rc !== 1) {
          const err = new Error(`AI-06: broker_init_relays failed closed (rc=${relayInitRes.rc})`);
          err.code = 'AI_06_RELAY_INIT_FAILED';
          throw err;
        }
        relaySessionReady = true;
      } else {
        const hasRelays = (Array.isArray(relayCfg.declared_writes) && relayCfg.declared_writes.length > 0)
          || (Array.isArray(relayCfg.declared_invalidations) && relayCfg.declared_invalidations.length > 0);
        if (hasRelays) {
          const err = new Error('AI-06: broker_init_relays export required for per-actor relay tables');
          err.code = 'AI_06_RELAY_INIT_FAILED';
          throw err;
        }
      }
    }
    if (isPerActor && relayCfg) {
      initBrokerRelays();
    }
"#;

pub(super) const MOUNT_BROKER_INIT_CLOSE_AND_DELIVER: &str = r#"    disposeOnMountError = () => {
      preserveDomOnUnmount = Boolean(confirmReplay);
      unmount();
    };
  }

  function measureStrictEventBytes(item) {
    if (!item || typeof item !== 'object') return 16;
    if (item.kind === 'encoded') {
      return item.payload && typeof item.payload.byteLength === 'number'
        ? Math.max(16, item.payload.byteLength)
        : 16;
    }
    if (item.kind === 'json') {
      try {
        return Math.max(16, enc.encode(JSON.stringify(item.json ?? null)).byteLength);
      } catch {
        return 64;
      }
    }
    if (item.kind === 'journal_edit') {
      const e = item.entry;
      if (!e || typeof e !== 'object') return 16;
      if (e.kind === 'text' && typeof e.value === 'string') {
        return Math.max(16, enc.encode(e.value).byteLength);
      }
      if (e.kind === 'select' && Array.isArray(e.values)) {
        let total = 16;
        for (const v of e.values) total += enc.encode(String(v)).byteLength;
        return total;
      }
      return 32;
    }
    return 16;
  }

  function queueStrictEvent(item, prepend = false) {
    if (stats.disposed || !strictHydrationHold) return false;
    const itemBytes = measureStrictEventBytes(item);
    if (pendingStrictEvents.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    if (pendingStrictBytes + itemBytes > MAX_PENDING_STRICT_BYTES) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    pendingStrictBytes += itemBytes;
    if (prepend) pendingStrictEvents.unshift(item);
    else pendingStrictEvents.push(item);
    return true;
  }

  function assertStrictQueueWithinBounds() {
    if (!pendingStrictOverflowReason && strictHydrationHold) {
      const peeked = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.peekEdits === 'function'
        ? preHydrateJournal.peekEdits(rootEl)
        : [];
      if (peeked.length > 0) {
        if (pendingStrictEvents.length + peeked.length > MAX_PENDING_STRICT_EVENTS) {
          pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
          recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
        } else {
          let extraBytes = 0;
          for (let i = 0; i < peeked.length; i++) {
            extraBytes += measureStrictEventBytes({ kind: 'journal_edit', entry: peeked[i] });
            if (pendingStrictBytes + extraBytes > MAX_PENDING_STRICT_BYTES) {
              pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
              recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
              break;
            }
          }
        }
      }
    }
    if (pendingStrictOverflowReason) {
      const err = new Error(pendingStrictOverflowReason);
      err.code = 'STRICT_HYDRATION_QUEUE_OVERFLOW';
      throw err;
    }
  }

  function ingestPreHydrateJournalIntoStrictQueue() {
    if (!strictHydrationHold) return;
    const preEdits = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.takeEdits === 'function'
      ? preHydrateJournal.takeEdits(rootEl)
      : [];
    for (let i = preEdits.length - 1; i >= 0; i--) {
      queueStrictEvent({ kind: 'journal_edit', entry: preEdits[i] }, true);
    }
    if (rootEl) rootEl._wodgetStrictBound = true;
  }

  function attachCompositionListeners(el) {
    if (!el || el._compBound) return;
    el._compBound = true;
    const onStart = () => { if (!isHydrationGateBlocked()) el._comp = true; };
    const onEnd = () => { if (!isHydrationGateBlocked()) el._comp = false; };
    el._compStartFn = onStart;
    el._compEndFn = onEnd;
    el.addEventListener('compositionstart', onStart, { signal: shellDomAbort.signal });
    el.addEventListener('compositionend', onEnd, { signal: shellDomAbort.signal });
  }

  function detachCompositionListeners(el) {
    if (!el || !el._compBound) return;
    try {
      if (el._compStartFn) el.removeEventListener('compositionstart', el._compStartFn);
      if (el._compEndFn) el.removeEventListener('compositionend', el._compEndFn);
    } catch {}
    delete el._compStartFn;
    delete el._compEndFn;
    delete el._compBound;
    delete el._comp;
  }

  function stageOrAttachComposition(actorIdx, id, el) {
    if (!el) return;
    if (isHydrationGateBlocked()) {
      const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
      pendingCompositionEls.set(`${ak}:${id}`, { actorIdx, id, el });
      return;
    }
    attachCompositionListeners(el);
  }

  function stageAuxBinding(kind, actorIdx, id, el, bindFn) {
    if (!el || typeof bindFn !== 'function') return;
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const nid = (id !== null && id !== undefined) ? id : 0;
    pendingAuxBindings.set(`${kind}:${ak}:${nid}`, { actorIdx, id: nid, el, bindFn });
  }

  function clearPendingListenersForNode(actorIdx, id) {
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const nodePrefix = `${ak}:${id}:`;
    for (const k of Array.from(pendingListeners.keys())) {
      if (k.startsWith(nodePrefix)) pendingListeners.delete(k);
    }
    pendingCompositionEls.delete(`${ak}:${id}`);
    for (const [k, rec] of Array.from(pendingAuxBindings.entries())) {
      if (rec.id === id && ((rec.actorIdx ?? -1) === ak || ak === -1)) {
        pendingAuxBindings.delete(k);
      }
    }
  }

  function clearPendingListenersForActor(actorIdx) {
    const ak = (actorIdx !== null && actorIdx !== undefined) ? actorIdx : -1;
    const actorPrefix = `${ak}:`;
    for (const k of Array.from(pendingListeners.keys())) {
      if (k.startsWith(actorPrefix)) pendingListeners.delete(k);
    }
    for (const k of Array.from(pendingCompositionEls.keys())) {
      if (k.startsWith(actorPrefix)) pendingCompositionEls.delete(k);
    }
    for (const [k, rec] of Array.from(pendingAuxBindings.entries())) {
      if ((rec.actorIdx ?? -1) === ak) pendingAuxBindings.delete(k);
    }
  }

  function discardAllPendingListeners() {
    pendingListeners.clear();
    pendingCompositionEls.clear();
    pendingAuxBindings.clear();
  }

  function removeDomListenerEntry(el, ev, rec) {
    if (!el || !rec || rec.synthetic) return;
    try {
      if (rec.actFn) el.removeEventListener('click', rec.actFn);
      else if (ev === 'focuswithin') {
        if (rec.inFn) el.removeEventListener('focusin', rec.inFn);
        if (rec.outFn) el.removeEventListener('focusout', rec.outFn);
      } else if (typeof rec === 'function') {
        el.removeEventListener(ev, rec);
      }
    } catch {}
  }

  function recordNodeListenerKey(nodeListenerMap, id, key) {
    let set = nodeListenerMap.get(id);
    if (!set) {
      set = new Set();
      nodeListenerMap.set(id, set);
    }
    set.add(key);
  }

  function installDomListener(ownerActor, id, ev, lid, flags, el) {
    if (!el || !lid) return;
    const activeListeners = actorListenersMap(ownerActor);
    const activeNodeListeners = actorNodeListenersMap(ownerActor);
    const key = `${id}:${ev}`;
    if (activeListeners.has(key)) {
      removeDomListenerEntry(el, ev, activeListeners.get(key));
      activeListeners.delete(key);
      const prevSet = activeNodeListeners.get(id);
      if (prevSet) {
        prevSet.delete(key);
        if (prevSet.size === 0) activeNodeListeners.delete(id);
      }
    }
    if ((el.tagName === 'IMG' && (ev === 'load' || ev === 'error')) || ev === 'invalid' || ev === 'valuerejected') {
      activeListeners.set(key, { lid, synthetic: true });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else if (ev === 'activation' || (flags & 32)) {
      const actFn = (e) => {
        if (e.defaultPrevented || el.disabled || stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        const slotEx = getActorExports(ownerActor);
        if (!slotEx) return;
        const w = new BW(16);
        const mods = (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
        w.u8(0); w.u32(lid); w.u8(0); w.u8(mods);
        const prevEvent = activeNativeEvent;
        activeNativeEvent = e;
        try {
          const res = callWasm(slotEx, 'actor', 'actor_dispatch_event', w.out());
          stats.eventCount += 1;
          if (res.rc >= 0) applyFrame(res.out, e, false, ownerActor);
        } catch (err) {
          if (isPerActor && ownerActor !== null) {
            isolateActorFault(ownerActor, 'actor_dispatch_event', String(err && err.message || err));
          } else {
            throw err;
          }
        } finally {
          activeNativeEvent = prevEvent;
        }
      };
      el.addEventListener('click', actFn, { signal: shellDomAbort.signal });
      activeListeners.set(key, { lid, actFn });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else if (ev === 'focuswithin') {
      const inFn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if (!el._fw) { el._fw = true; dispatchJsonEventForActor(ownerActor, lid, { within: true }); }
      };
      const outFn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if (el._fw && (!e.relatedTarget || !el.contains(e.relatedTarget))) { el._fw = false; dispatchJsonEventForActor(ownerActor, lid, { within: false }); }
      };
      el.addEventListener('focusin', inFn, { signal: shellDomAbort.signal });
      el.addEventListener('focusout', outFn, { signal: shellDomAbort.signal });
      activeListeners.set(key, { inFn, outFn });
      recordNodeListenerKey(activeNodeListeners, id, key);
    } else {
      const fn = (e) => {
        if (stats.disposed || isActorFaulted(ownerActor)) return;
        if (isHydrationGateBlocked()) return;
        if ((flags & 1) || (flags & 8)) { e.preventDefault(); stats.syncPreventCount += 1; }
        if (flags & 2) e.stopPropagation();
        if (ev === 'input' && el._comp) return;
        const slotEx = getActorExports(ownerActor);
        if (!slotEx) return;
        if (ev === 'submit' && el.tagName === 'FORM' && config.profile === 'web-uix-1') {
          const summary = nativeFormValidation(el);
          if (summary.issues.length > 0) {
            if (summary.first && summary.first.focus) summary.first.focus();
            const invRec = activeListeners.get(`${id}:invalid`);
            if (invRec && invRec.lid) dispatchJsonEventForActor(ownerActor, invRec.lid, { issues: summary.issues });
            return;
          }
        }
        if ((ev === 'input' || ev === 'change') && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') && config.profile === 'web-uix-1') {
          if (!checkControlValidity(el)) {
            el._invalidDraft = true;
            const vrRec = activeListeners.get(`${id}:valuerejected`);
            if (vrRec && vrRec.lid) dispatchJsonEventForActor(ownerActor, vrRec.lid, { issues: [{ index: 0, code: 'value_rejected' }] });
            return;
          }
          el._invalidDraft = false;
        }
        const prevEvent = activeNativeEvent;
        if (ev === 'click') activeNativeEvent = e;
        try {
          const res = callWasm(slotEx, 'actor', 'actor_dispatch_event', encodeDomEvent(lid, ev, flags, e));
          if (res.rc >= 0) {
            if ((res.rc & 1) && !e.defaultPrevented) { e.preventDefault(); stats.syncPreventCount += 1; }
            if (res.rc & 2) e.stopPropagation();
          }
          stats.eventCount += 1;
          if (res.rc >= 0) applyFrame(res.out, ev === 'click' ? e : null, false, ownerActor);
        } catch (err) {
          if (isPerActor && ownerActor !== null) {
            isolateActorFault(ownerActor, 'actor_dispatch_event', String(err && err.message || err));
          } else {
            throw err;
          }
        } finally {
          activeNativeEvent = prevEvent;
        }
      };
      el.addEventListener(ev, fn, { signal: shellDomAbort.signal });
      activeListeners.set(key, fn);
      recordNodeListenerKey(activeNodeListeners, id, key);
    }
  }

  function flushPendingListeners() {
    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    if (pendingListeners.size > 0) {
      const staged = Array.from(pendingListeners.values());
      pendingListeners.clear();
      for (const rec of staged) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        installDomListener(rec.actorIdx, rec.id, rec.ev, rec.lid, rec.flags, rec.el);
      }
    }
    if (pendingCompositionEls.size > 0) {
      const compList = Array.from(pendingCompositionEls.values());
      pendingCompositionEls.clear();
      for (const rec of compList) {
        if (stats.disposed) break;
        if (isActorFaulted(rec.actorIdx)) continue;
        if (actorNodesMap(rec.actorIdx).get(rec.id) !== rec.el) continue;
        attachCompositionListeners(rec.el);
      }
    }
    if (pendingAuxBindings.size > 0) {
      const auxList = Array.from(pendingAuxBindings.values());
      pendingAuxBindings.clear();
      for (const rec of auxList) {
        if (stats.disposed) break;
        if (rec.actorIdx !== null && rec.actorIdx >= 0 && isActorFaulted(rec.actorIdx)) continue;
        if (!rec.el || !rec.el.isConnected) continue;
        try { rec.bindFn(rec.el); } catch {}
      }
    }
  }

  function pendingInsertKey(actorIdx, cid) {
    return `${actorIdx === null ? -1 : actorIdx}:${cid}`;
  }

  function isPendingInsertInto(actorIdx, cid, pid) {
    const rec = pendingDeferredInserts.get(pendingInsertKey(actorIdx, cid));
    return Boolean(rec && rec.pid === pid);
  }

  function removeNodeFromLogicalOrder(pKey, node) {
    const order = pendingLogicalOrder.get(pKey);
    if (!order) return;
    const idx = order.indexOf(node);
    if (idx >= 0) order.splice(idx, 1);
    const pSet = pendingChildrenByParent.get(pKey);
    if (!pSet || pSet.size === 0) {
      pendingLogicalOrder.delete(pKey);
      if (pSet) pendingChildrenByParent.delete(pKey);
    }
  }

  function cancelPendingDeferredInsert(actorIdx, cid) {
    if (pendingDeferredInserts.size === 0) return;
    const cKey = pendingInsertKey(actorIdx, cid);
    const rec = pendingDeferredInserts.get(cKey);
    if (!rec) return;
    pendingDeferredInserts.delete(cKey);
    pendingDeferredNodes.delete(rec.node);
    const pSet = pendingChildrenByParent.get(rec.pKey);
    if (pSet) {
      pSet.delete(cKey);
      if (pSet.size === 0) pendingChildrenByParent.delete(rec.pKey);
    }
    removeNodeFromLogicalOrder(rec.pKey, rec.node);
  }

  function clearAllPendingDeferredState() {
    pendingDeferredDomOps.length = 0;
    pendingDeferredInserts.clear();
    pendingChildrenByParent.clear();
    pendingLogicalOrder.clear();
    pendingDeferredNodes.clear();
  }

  function clearPendingDeferredForActor(actorIdx) {
    for (let i = pendingDeferredDomOps.length - 1; i >= 0; i--) {
      const entry = pendingDeferredDomOps[i];
      if (entry && entry.actorIdx === actorIdx) {
        pendingDeferredDomOps.splice(i, 1);
      }
    }
    if (pendingDeferredInserts.size === 0 && pendingLogicalOrder.size === 0) return;
    const prefix = `${actorIdx === null ? -1 : actorIdx}:`;
    for (const [k, rec] of Array.from(pendingDeferredInserts.entries())) {
      if (rec.actorIdx === actorIdx) {
        pendingDeferredInserts.delete(k);
        pendingDeferredNodes.delete(rec.node);
      }
    }
    for (const pKey of Array.from(pendingChildrenByParent.keys())) {
      if (pKey.startsWith(prefix)) pendingChildrenByParent.delete(pKey);
    }
    for (const pKey of Array.from(pendingLogicalOrder.keys())) {
      if (pKey.startsWith(prefix)) pendingLogicalOrder.delete(pKey);
    }
  }

  function queueDeferredDomOp(actorIdx, runFn) {
    if (stats.disposed) return false;
    if (pendingDeferredDomOps.length >= MAX_PENDING_DEFERRED_NODES) {
      recordError('budget', `PENDING_DEFERRED_DOM_OPS_OVERFLOW: exceeded ${MAX_PENDING_DEFERRED_NODES} entries`);
      return false;
    }
    if (strictHydrationHold && pendingStrictEvents.length + pendingDeferredDomOps.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    pendingDeferredDomOps.push({ actorIdx, run: runFn });
    return true;
  }

  function flushPendingDeferredDomOps() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || pendingDeferredDomOps.length === 0) return;
    const list = pendingDeferredDomOps.splice(0, pendingDeferredDomOps.length);
    for (const entry of list) {
      if (stats.disposed) break;
      if (entry.actorIdx !== null && entry.actorIdx >= 0 && isActorFaulted(entry.actorIdx)) continue;
      try { entry.run(); } catch {}
    }
    if (pendingDeferredInserts.size === 0) {
      pendingChildrenByParent.clear();
      pendingLogicalOrder.clear();
      pendingDeferredNodes.clear();
    }
  }

  function discardStrictHydrationHold() {
    strictHydrationHold = false;
    hydrationGateHold = false;
    discardAllPendingListeners();
    deferredHostViewSyncs.length = 0;
    deferredImgNotifies.length = 0;
    pendingDomActivations.length = 0;
    clearAllPendingDeferredState();
    pendingStrictEvents.length = 0;
    pendingStrictBytes = 0;
    pendingStrictOverflowReason = null;
    pendingStrictHistoryNotify = false;
    if (rootEl) {
      try { delete rootEl._wodgetStrictBound; } catch {}
    }
  }

  function flushDeferredHostViews() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredHostViewSyncs.length === 0) return;
    const list = deferredHostViewSyncs.splice(0, deferredHostViewSyncs.length);
    for (const [hid, hop, hlid, harg, hActor] of list) {
      if (stats.disposed) break;
      syncHostView(hid, hop, hlid, harg, hActor);
    }
  }

  function flushDeferredImgNotifies() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || deferredImgNotifies.length === 0) return;
    const list = deferredImgNotifies.splice(0, deferredImgNotifies.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingDomActivations() {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked() || pendingDomActivations.length === 0) return;
    const list = pendingDomActivations.splice(0, pendingDomActivations.length);
    for (const entry of list) {
      if (stats.disposed) break;
      try { (typeof entry === 'function' ? entry : entry.run)(); } catch {}
    }
  }

  function flushPendingStrictEvents(savedFocus = undefined) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (pendingStrictEvents.length > 0) {
      const queued = pendingStrictEvents.splice(0, pendingStrictEvents.length);
      pendingStrictBytes = 0;
      pendingStrictOverflowReason = null;
      for (const item of queued) {
        if (stats.disposed) break;
        if (item.kind === 'journal_edit') {
          if (typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.replaySingleEdit === 'function') {
            preHydrateJournal.replaySingleEdit(rootEl, item.entry, getAllListeners());
          }
          continue;
        }
        if (item.kind === 'dom_activation') {
          item.run();
          continue;
        }
        if (isActorFaulted(item.actorIdx)) continue;
        if (item.kind === 'json') {
          dispatchJsonEventForActor(item.actorIdx, item.lid, item.json, true);
        } else if (item.kind === 'focuswithin') {
          const targetEl = actorNodesMap(item.actorIdx).get(item.nodeId);
          if (!targetEl || !targetEl.isConnected) continue;
          if (item.within) {
            if (!targetEl._fw) {
              targetEl._fw = true;
              dispatchJsonEventForActor(item.actorIdx, item.lid, { within: true });
            }
          } else if (targetEl._fw) {
            targetEl._fw = false;
            dispatchJsonEventForActor(item.actorIdx, item.lid, { within: false });
          }
        } else if (item.kind === 'encoded') {
          const slotEx = getActorExports(item.actorIdx);
          if (!slotEx) continue;
          try {
            const res = callWasm(slotEx, 'actor', 'actor_dispatch_event', item.payload);
            stats.eventCount += 1;
            if (res.rc >= 0) applyFrame(res.out, null, false, item.actorIdx);
          } catch (err) {
            if (isPerActor && item.actorIdx !== null && item.actorIdx !== undefined) {
              isolateActorFault(item.actorIdx, 'actor_dispatch_event', String(err && err.message || err));
            } else {
              throw err;
            }
          }
        }
      }
    }
    if (
      savedFocus !== undefined
      && !stats.disposed
      && typeof preHydrateJournal !== 'undefined'
      && typeof preHydrateJournal.finishStrictReplay === 'function'
    ) {
      preHydrateJournal.finishStrictReplay(rootEl, savedFocus);
    }
    if (pendingStrictHistoryNotify && !stats.disposed) {
      pendingStrictHistoryNotify = false;
      if (typeof notifyHistoryWatchers === 'function') notifyHistoryWatchers();
    }
  }

  function removeAllDomListeners(nodeMap, listenerMap) {
    for (const [key, rec] of listenerMap.entries()) {
      const sep = key.indexOf(':');
      if (sep <= 0) continue;
      const id = Number(key.slice(0, sep));
      const ev = key.slice(sep + 1);
      const el = nodeMap.get(id);
      if (!el || !rec || rec.synthetic) continue;
      try {
        if (rec.actFn) el.removeEventListener('click', rec.actFn);
        else if (ev === 'focuswithin') {
          if (rec.inFn) el.removeEventListener('focusin', rec.inFn);
          if (rec.outFn) el.removeEventListener('focusout', rec.outFn);
        } else if (typeof rec === 'function') {
          el.removeEventListener(ev, rec);
        }
      } catch {}
    }
  }

  function clearNodeShellProps(nodeMap) {
    for (const n of nodeMap.values()) {
      if (!n || typeof n !== 'object') continue;
      try {
        detachCompositionListeners(n);
        if (n._routeClickFn) n.removeEventListener('click', n._routeClickFn);
        if (n._externalClickFn) n.removeEventListener('click', n._externalClickFn);
        delete n._wid;
        delete n._actorIdx;
        delete n._isActorRoot;
        delete n._slotId;
        delete n._fw;
        delete n._comp;
        delete n._dragBound;
        delete n._routeClickBound;
        delete n._routeClickFn;
        delete n._externalClickBound;
        delete n._externalClickFn;
        delete n._pureActor;
      } catch {}
    }
  }

  function deliverJson(id, val) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) return false;
    const text = typeof val === 'string' ? val : JSON.stringify(val);
    const dw = new BW(text.length + 16);
    dw.u32(target.localId);
    dw.str(text);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_response', dw.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_response', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    const shouldRelease = isPerActor && target.meta && !target.meta.persistent && !target.meta.stream && !liveBrokerCalls.has(id);
    if (res.rc === 0) {
      if (shouldRelease) releaseShellEffect(id);
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_response', `actor_deliver_response rc=${res.rc} for effect ${id}`);
    if (res.out && res.out.length >= 8) {
      if (shouldRelease) releaseShellEffect(id);
      try { applyFrame(res.out, null, false, target.actorIdx); } catch (e) { recordError('apply_frame', String(e && e.message || e)); }
    } else if (res.rc !== ERR_RUNTIME) {
      deliverError(id, 'protocol', `actor_deliver_response failed (rc=${res.rc})`);
    } else if (shouldRelease) {
      releaseShellEffect(id);
    }
    return false;
  }

  function deliverTaggedJson(id, variant, rawJson) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) return false;
    const tagStr = String(variant ?? '');
    const text = typeof rawJson === 'string' ? rawJson : JSON.stringify(rawJson);
    const dw = new BW(tagStr.length + text.length + 24);
    dw.u32(target.localId);
    dw.str(tagStr);
    dw.str(text);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_tagged_response', dw.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_tagged_response', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    const shouldRelease = isPerActor && target.meta && !target.meta.persistent && !target.meta.stream && !liveBrokerCalls.has(id);
    if (res.rc === 0) {
      if (shouldRelease) releaseShellEffect(id);
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_tagged_response', `actor_deliver_tagged_response rc=${res.rc} for effect ${id}`);
    if (res.out && res.out.length >= 8) {
      if (shouldRelease) releaseShellEffect(id);
      try { applyFrame(res.out, null, false, target.actorIdx); } catch (e) { recordError('apply_frame', String(e && e.message || e)); }
    } else if (res.rc !== ERR_RUNTIME) {
      deliverError(id, 'protocol', `actor_deliver_tagged_response failed (rc=${res.rc})`);
    } else if (shouldRelease) {
      releaseShellEffect(id);
    }
    return false;
  }

  function deliverError(id, code, msg) {
    if (stats.disposed || strictHydrationHold) return false;
    if (isHydrationGateBlocked()) return false;
    recordError(code, msg);
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) {
      releaseShellEffect(id);
      return false;
    }
    const w = new BW(64);
    w.u32(target.localId);
    w.str(code);
    w.str(msg);
    let res;
    try {
      res = callWasm(target.ex, 'actor', 'actor_deliver_error', w.out());
    } catch (err) {
      if (isPerActor && target.actorIdx !== null) {
        isolateActorFault(target.actorIdx, 'actor_deliver_error', String(err && err.message || err));
        return false;
      }
      throw err;
    }
    releaseShellEffect(id);
    if (res.rc === 0) {
      applyFrame(res.out, null, false, target.actorIdx);
      return true;
    }
    recordError('actor_deliver_error', `actor_deliver_error rc=${res.rc} for effect ${id}`);
    return false;
  }

  function dispatchJsonEventForActor(actorIdx, lid, obj, preSerialized = false) {
    if (!lid || stats.disposed) return;
    if (strictHydrationHold || isHydrationGateBlocked()) return;
    const ex = getActorExports(actorIdx);
    if (!ex) return;
    const w = new BW(128);
    w.u8(0);
    w.u32(lid);
    w.u8(6);
    w.str(preSerialized ? String(obj) : JSON.stringify(obj));
    try {
      const r = callWasm(ex, 'actor', 'actor_dispatch_event', w.out());
      stats.eventCount += 1;
      if (r.rc >= 0) applyFrame(r.out, null, false, isPerActor ? actorIdx : null);
    } catch (err) {
      if (isPerActor && actorIdx !== null && actorIdx !== undefined) {
        isolateActorFault(actorIdx, 'actor_dispatch_event', String(err && err.message || err));
      } else {
        throw err;
      }
    }
  }

  function dispatchJsonEvent(lid, obj) {
    dispatchJsonEventForActor(null, lid, obj);
  }
"#;

pub(super) const MOUNT_DOM_HELPERS: &str = r#"
  let activePendingDomSync = null;

  function nodeActorIdx(el) {
    let cur = el;
    while (cur && cur !== rootEl) {
      if (typeof cur._actorIdx === 'number') return cur._actorIdx;
      cur = cur.parentNode;
    }
    return -1;
  }

  function actorAllowedHostOps(actorIdx) {
    if (Array.isArray(config.actor_host_ops)) {
      if (Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_host_ops.length && Array.isArray(config.actor_host_ops[actorIdx])) {
        return config.actor_host_ops[actorIdx];
      }
      return [];
    }
    return [];
  }

  function subtreeHasForeignActor(node, targetActor) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number' && node._actorIdx !== targetActor) return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasForeignActor(ch, targetActor)) return true;
      }
    }
    return false;
  }

  function subtreeHasAnyActor(node) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number') return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasAnyActor(ch)) return true;
      }
    }
    return false;
  }

  function stampSubtreeActor(node, actorIdx) {
    if (!node || !Number.isInteger(actorIdx) || actorIdx < 0) return;
    node._actorIdx = actorIdx;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        stampSubtreeActor(ch, actorIdx);
      }
    }
  }

  function isActiveActorRoot(r) {
    if (!r) return false;
    if (rootEl.contains(r)) return true;
    return hostSurfaceElements.has(r) && (!rootEl.isConnected || r.isConnected);
  }

  function addActorRoot(actorIdx, el) {
    let set = actorRoots.get(actorIdx);
    if (!set) {
      set = new Set();
      actorRoots.set(actorIdx, set);
    }
    set.add(el);
  }

  function hasActorRoot(actorIdx, el = null) {
    const set = actorRoots.get(actorIdx);
    if (!set || set.size === 0) return false;
    return el === null ? true : set.has(el);
  }

  function findContainingActorRoot(actorIdx, el) {
    if (!el) return null;
    const set = actorRoots.get(actorIdx);
    if (!set) return null;
    for (const r of set) {
      if (isActiveActorRoot(r) && r.contains(el)) return r;
    }
    return null;
  }

  function isWithinActorRoots(actorIdx, el) {
    return findContainingActorRoot(actorIdx, el) !== null;
  }

  function isWithinAnyMountedRoot(el) {
    if (!el) return false;
    if (rootEl.contains(el)) return true;
    for (const r of hostSurfaceElements) {
      if (isActiveActorRoot(r) && r.contains(el)) return true;
    }
    return false;
  }

  function hasSlotAncestorWithin(el, root) {
    let cur = el ? el.parentNode : null;
    while (cur && cur !== root) {
      if (cur.nodeType === 1 && cur.hasAttribute && cur.hasAttribute('data-wodget-slot')) {
        return true;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function actorNameMatchesManifest(actorIdx, name) {
    if (!Array.isArray(config.actor_names)) return true;
    return Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_names.length && config.actor_names[actorIdx] === name;
  }

  function clearHostSurfaceElements(releaseMounted = false, preserveChildren = false) {
    for (const sEl of hostSurfaceElements) {
      try {
        if (!preserveChildren) sEl.replaceChildren();
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
      } catch {}
      if (releaseMounted) {
        mountedRoots.delete(sEl);
      }
    }
  }

  function nestsWithAnyActorRoot(candidateEl) {
    if (!candidateEl) return false;
    for (const set of actorRoots.values()) {
      for (const existingRoot of set) {
        if (existingRoot === candidateEl || existingRoot.contains(candidateEl) || candidateEl.contains(existingRoot)) {
          return true;
        }
      }
    }
    return false;
  }

  function buildLayoutSkeleton(layoutTree) {
    layoutSlots.clear();
    if (!Array.isArray(layoutTree)) {
      throw new Error('LAYOUT_INVALID: layout_tree must be an array');
    }
    let nodeCount = 0;
    const buildNodes = (list, depth) => {
      if (depth > MAX_LAYOUT_DEPTH) {
        throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
      }
      if (!Array.isArray(list)) {
        throw new Error('LAYOUT_INVALID: layout_tree children must be an array');
      }
      const frag = document.createDocumentFragment();
      for (const node of list) {
        if (!node || typeof node !== 'object') {
          throw new Error('LAYOUT_INVALID: layout_tree node must be an object');
        }
        nodeCount += 1;
        if (nodeCount > MAX_LAYOUT_NODES) {
          throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum node count (${MAX_LAYOUT_NODES})`);
        }
        if (node.kind === 'text') {
          if (typeof node.text !== 'string') {
            throw new Error('LAYOUT_INVALID: layout text node must have string text');
          }
          frag.appendChild(document.createTextNode(node.text));
        } else if (node.kind === 'slot') {
          const slotId = typeof node.slot_id === 'string' ? node.slot_id : '';
          if (!SLOT_ID_RE.test(slotId)) {
            throw new Error(`LAYOUT_INVALID: invalid layout slot_id "${slotId}"`);
          }
          if (layoutSlots.has(slotId)) {
            throw new Error(`LAYOUT_INVALID: duplicate layout slot_id "${slotId}"`);
          }
          if (layoutSlots.size >= MAX_LAYOUT_SLOTS) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum slot count (${MAX_LAYOUT_SLOTS})`);
          }
          const slotEl = document.createElement('div');
          slotEl.setAttribute('data-wodget-slot', slotId);
          layoutSlots.set(slotId, slotEl);
          frag.appendChild(slotEl);
        } else if (node.kind === 'element') {
          const tag = typeof node.tag === 'string' ? node.tag.toLowerCase() : '';
          if (!ALLOWED_LAYOUT_TAGS.has(tag)) {
            throw new Error(`LAYOUT_INVALID: disallowed layout tag "${String(node.tag ?? '')}"`);
          }
          if (depth + 1 > MAX_LAYOUT_DEPTH) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
          }
          const el = document.createElement(tag);
          if (node.attrs !== undefined) {
            if (!Array.isArray(node.attrs)) {
              throw new Error(`LAYOUT_INVALID: layout attrs for <${tag}> must be an array`);
            }
            for (const pair of node.attrs) {
              if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== 'string' || typeof pair[1] !== 'string') {
                throw new Error(`LAYOUT_INVALID: invalid layout attribute pair on <${tag}>`);
              }
              const k = pair[0];
              if (!isAllowedLayoutAttr(k)) {
                throw new Error(`LAYOUT_INVALID: disallowed layout attribute "${pair[0]}" on <${tag}>`);
              }
              el.setAttribute(k, pair[1]);
            }
          }
          if (node.children !== undefined) {
            if (!Array.isArray(node.children)) {
              throw new Error(`LAYOUT_INVALID: layout children for <${tag}> must be an array`);
            }
            if (node.children.length > 0) {
              el.appendChild(buildNodes(node.children, depth + 1));
            }
          }
          frag.appendChild(el);
        } else {
          throw new Error(`LAYOUT_INVALID: unknown layout node kind "${String(node.kind ?? '')}"`);
        }
      }
      return frag;
    };
    return buildNodes(layoutTree, 0);
  }

  function initDeclaredSurfaces() {
    slotOwners.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    if (config.surfaces !== undefined && config.surfaces !== null && !Array.isArray(config.surfaces)) {
      const err = new Error('SURFACE_INVALID: manifest.surfaces must be an array');
      err.code = 'SURFACE_INVALID';
      throw err;
    }
    const declaredSurfaces = Array.isArray(config.surfaces) ? config.surfaces : [];
    if (declaredSurfaces.length > MAX_TOTAL_SURFACES) {
      const err = new Error(`SURFACE_INVALID: manifest.surfaces exceeds maximum total surface count (${MAX_TOTAL_SURFACES})`);
      err.code = 'SURFACE_INVALID';
      throw err;
    }
    const declaredActorCount = Number.isInteger(Number(config.actor_count)) && Number(config.actor_count) > 0
      ? Number(config.actor_count)
      : null;
    const actorSurfaceCounts = new Map();
    for (const s of declaredSurfaces) {
      if (!s || typeof s !== 'object' || Array.isArray(s)) {
        const err = new Error('SURFACE_INVALID: manifest.surfaces entry must be an object');
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      if (typeof s.slot_id !== 'string' || !SLOT_ID_RE.test(s.slot_id)) {
        const err = new Error(`SURFACE_INVALID: invalid declared surface slot_id "${String(s.slot_id ?? '')}"`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      if (!Number.isInteger(s.actor_idx) || s.actor_idx < 0 || (declaredActorCount !== null && s.actor_idx >= declaredActorCount)) {
        const err = new Error(`SURFACE_INVALID: invalid actor_idx for declared surface "${s.slot_id}"`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      if (Array.isArray(config.actor_names) && s.actor_name !== undefined && !actorNameMatchesManifest(s.actor_idx, s.actor_name)) {
        const err = new Error(`SURFACE_INVALID: actor_name mismatch for declared surface "${s.slot_id}"`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      if (slotOwners.has(s.slot_id)) {
        const err = new Error(`SURFACE_CONFLICT: duplicate declared surface slot "${s.slot_id}"`);
        err.code = 'SURFACE_CONFLICT';
        throw err;
      }
      const nextActorCount = (actorSurfaceCounts.get(s.actor_idx) || 0) + 1;
      if (nextActorCount > MAX_SURFACES_PER_ACTOR) {
        const err = new Error(`SURFACE_INVALID: actor_idx ${s.actor_idx} exceeds maximum surface count (${MAX_SURFACES_PER_ACTOR})`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      actorSurfaceCounts.set(s.actor_idx, nextActorCount);
      slotOwners.set(s.slot_id, s.actor_idx);
    }
    const registerBrokerDomSlots = (nestedPairs) => {
      const effectiveActorCount = declaredIsolation === 'not_applicable'
        ? 0
        : Math.max(1, isPerActor ? actorSlots.length : (declaredActorCount || 1));
      if (effectiveActorCount <= 0) return;
      const brokerSlots = [];
      const seenNames = new Set();
      let nextSlotNum = 1;
      for (const s of declaredSurfaces) {
        brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: s.actor_idx, slotName: s.slot_id });
        seenNames.add(s.slot_id);
      }
      for (let a = 0; a < effectiveActorCount; a++) {
        const defName = `a${a}`;
        if (!seenNames.has(defName) && brokerSlots.length < MAX_TOTAL_SURFACES) {
          brokerSlots.push({ slotIdNum: nextSlotNum++, actorIdx: a, slotName: defName });
          seenNames.add(defName);
        }
      }
      if (!brokerEx || typeof brokerEx.broker_validate_slot_table !== 'function' || typeof brokerEx.broker_init_dom_slots !== 'function') {
        const err = new Error('BROKER_MISSING: broker_validate_slot_table / broker_init_dom_slots export required');
        err.code = 'BROKER_MISSING';
        throw err;
      }
      const stw = new BW(16 + brokerSlots.length * 16 + nestedPairs.length * 8);
      stw.u32(effectiveActorCount);
      stw.u32(brokerSlots.length);
      for (const s of brokerSlots) {
        stw.u32(s.slotIdNum);
        stw.u32(s.actorIdx);
        stw.u8(0);
      }
      stw.u32(nestedPairs.length);
      for (const [na, nb] of nestedPairs) {
        stw.u32(na); stw.u32(nb);
      }
      const stRes = callWasm(brokerEx, 'broker', 'broker_validate_slot_table', stw.out());
      if (stRes.rc !== 1) {
        const err = new Error(`SURFACE_INVALID: broker_validate_slot_table rejected slot table (rc=${stRes.rc})`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      const idw = new BW(64 + brokerSlots.length * 32 + nestedPairs.length * 8);
      idw.u32(effectiveActorCount);
      idw.u32(brokerSlots.length);
      for (const s of brokerSlots) {
        idw.u32(s.slotIdNum);
        idw.u32(s.actorIdx);
        idw.u8(0);
        idw.str(s.slotName);
      }
      idw.u32(nestedPairs.length);
      for (const [na, nb] of nestedPairs) {
        idw.u32(na); idw.u32(nb);
      }
      const dsRes = callWasm(brokerEx, 'broker', 'broker_init_dom_slots', idw.out());
      if (dsRes.rc !== 1) {
        const err = new Error(`SURFACE_INVALID: broker_init_dom_slots rejected slot table (rc=${dsRes.rc})`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      domSlotsInitialized = true;
    };
    if (hostEnv.surfaces === undefined || hostEnv.surfaces === null) {
      registerBrokerDomSlots([]);
      return;
    }
    if (typeof hostEnv.surfaces !== 'object' || Array.isArray(hostEnv.surfaces)) {
      const err = new Error('SURFACE_MISSING: hostEnv.surfaces must be an object mapping slot IDs to DOM elements');
      err.code = 'SURFACE_MISSING';
      throw err;
    }
    const bound = [];
    const seenEls = new Set();
    for (const s of declaredSurfaces) {
      const slotId = s.slot_id;
      if (!Object.prototype.hasOwnProperty.call(hostEnv.surfaces, slotId)) {
        const err = new Error(`SURFACE_MISSING: missing hostEnv.surfaces entry for slot "${slotId}"`);
        err.code = 'SURFACE_MISSING';
        throw err;
      }
      const el = hostEnv.surfaces[slotId];
      const isDomEl = Boolean(el && typeof el === 'object' && el.nodeType === 1 && typeof el.contains === 'function' && typeof el.setAttribute === 'function');
      if (!isDomEl) {
        const err = new Error(`SURFACE_MISSING: hostEnv.surfaces["${slotId}"] is not a valid DOM Element`);
        err.code = 'SURFACE_MISSING';
        throw err;
      }
      if (
        el === rootEl
        || el.contains(rootEl)
        || (typeof document !== 'undefined' && (el === document.documentElement || el === document.body))
      ) {
        const err = new Error(`SURFACE_CONFLICT: hostEnv.surfaces["${slotId}"] must not alias or contain rootEl, documentElement, or body`);
        err.code = 'SURFACE_CONFLICT';
        throw err;
      }
      if (mountedRoots.has(el) || el._isActorRoot || typeof el._actorIdx === 'number') {
        const err = new Error(`SURFACE_CONFLICT: hostEnv.surfaces["${slotId}"] is already mounted as a root or actor root`);
        err.code = 'SURFACE_CONFLICT';
        throw err;
      }
      if (rootEl.isConnected && !el.isConnected) {
        const err = new Error(`SURFACE_INVALID: hostEnv.surfaces["${slotId}"] is detached while rootEl is connected`);
        err.code = 'SURFACE_INVALID';
        throw err;
      }
      if (seenEls.has(el)) {
        const err = new Error(`SURFACE_CONFLICT: duplicate DOM element supplied for slot "${slotId}"`);
        err.code = 'SURFACE_CONFLICT';
        throw err;
      }
      seenEls.add(el);
      bound.push({ slotId, actorIdx: s.actor_idx, el });
    }
    for (let i = 0; i < bound.length; i++) {
      for (let j = i + 1; j < bound.length; j++) {
        const a = bound[i];
        const b = bound[j];
        if (a.el === b.el) {
          const err = new Error(`SURFACE_CONFLICT: slots "${a.slotId}" and "${b.slotId}" share the same DOM element`);
          err.code = 'SURFACE_CONFLICT';
          throw err;
        }
        if (a.el.contains(b.el) || b.el.contains(a.el)) {
          const err = new Error(`SURFACE_NESTED: surfaces "${a.slotId}" (actor ${a.actorIdx}) and "${b.slotId}" (actor ${b.actorIdx}) must not nest`);
          err.code = 'SURFACE_NESTED';
          throw err;
        }
      }
    }
    for (const item of bound) {
      hostSurfaceSlots.set(item.slotId, item.el);
      hostSurfaceElements.add(item.el);
      mountedRoots.add(item.el);
    }
    registerBrokerDomSlots([]);
  }

  function clearPureAncestors(node) {
    let cur = node;
    while (cur && cur._pureActor !== undefined) {
      delete cur._pureActor;
      cur = cur.parentNode;
    }
  }

  function canMutateActorNode(el, expectedActor = null) {
    if (!el) return false;
    const ownerActor = nodeActorIdx(el);
    if (ownerActor < 0) return false;
    if (expectedActor !== null && ownerActor !== expectedActor) return false;
    if (typeof el._actorIdx === 'number' && el._actorIdx !== ownerActor) return false;
    const roots = actorRoots.get(ownerActor);
    if (!roots || roots.size === 0) return false;
    // Single upward walk from `el` to an active actor root, verifying no
    // foreign `_actorIdx` sits along the ancestor chain.
    let cur = el;
    while (cur) {
      if (roots.has(cur)) {
        return isActiveActorRoot(cur);
      }
      if (cur !== el && typeof cur._actorIdx === 'number' && cur._actorIdx !== ownerActor) {
        return false;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function canMutatePatchNode(el, expectedActor = null) {
    if (!el || el._isActorRoot) return false;
    // Fast path for private newly constructed detached subtrees (Recovery Plan §3.4):
    // avoids redundant `rootEl.contains` + `subtreeHasForeignActor` walks on
    // freshly created nodes while preserving full checks on connected, moved,
    // hydrated, or externally accessible nodes.
    if (rootEl.isConnected && !el.isConnected && el._pureActor !== undefined) {
      return expectedActor !== null ? el._pureActor === expectedActor : el._pureActor === -2;
    }
    if (isWithinAnyMountedRoot(el)) {
      return canMutateActorNode(el, expectedActor);
    }
    if (el.isConnected) return false;
    const ownerActor = nodeActorIdx(el);
    if (expectedActor !== null) {
      return ownerActor === expectedActor && !subtreeHasForeignActor(el, expectedActor);
    }
    if (ownerActor >= 0) {
      return canMutateActorNode(el, expectedActor);
    }
    return true;
  }

  function canInsertIntoParent(p, expectedActor = null) {
    if (!p) return false;
    if (p._isActorRoot) {
      return Boolean((!rootEl.isConnected || p.isConnected) && canMutateActorNode(p, expectedActor));
    }
    return canMutatePatchNode(p, expectedActor);
  }

  function findActorElementById(actorIdx, id) {
    if (typeof id !== 'string' || !id || !Number.isInteger(actorIdx) || actorIdx < 0) return null;
    const roots = actorRoots.get(actorIdx);
    if (!roots || roots.size === 0) return null;
    const fast = typeof document !== 'undefined' && typeof document.getElementById === 'function'
      ? document.getElementById(id)
      : null;
    if (fast && isWithinActorRoots(actorIdx, fast) && nodeActorIdx(fast) === actorIdx) return fast;
    for (const actorRoot of roots) {
      if (!isActiveActorRoot(actorRoot)) continue;
      if (typeof actorRoot.querySelectorAll === 'function') {
        for (const cand of actorRoot.querySelectorAll('[id]')) {
          if (cand.id === id && nodeActorIdx(cand) === actorIdx) return cand;
        }
      }
    }
    return null;
  }

  function resolveActorTargetElement(actorIdx, t) {
    if (!Number.isInteger(actorIdx) || actorIdx < 0) return null;
    if (!hasActorRoot(actorIdx)) return null;
    if (typeof t === 'number') {
      const el = actorNodesMap(actorIdx).get(t);
      return (el && isWithinActorRoots(actorIdx, el) && nodeActorIdx(el) === actorIdx) ? el : null;
    }
    const id = typeof t === 'string' ? t : (t && typeof t.id === 'string' ? t.id : null);
    if (!id) return null;
    return findActorElementById(actorIdx, id);
  }

  function resolveAssetUrl(symbol) {
    if (typeof symbol !== 'string' || !symbol) return null;
    const entry = config.assets && Object.prototype.hasOwnProperty.call(config.assets, symbol)
      ? config.assets[symbol]
      : null;
    if (!entry || !entry.path || hasUnsafeBasePath(entry.path)) return null;
    try {
      const resolved = new URL(entry.path, assetBase);
      if (resolved.protocol !== 'http:' && resolved.protocol !== 'https:') return null;
      if (resolved.username || resolved.password) return null;
      if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;
      return resolved.href;
    } catch {
      return null;
    }
  }

  function applyInlineStyle(el, cssText) {
    const prev = el._styleProps || new Set();
    const next = new Set();
    for (const decl of String(cssText || '').split(';')) {
      const idx = decl.indexOf(':');
      if (idx <= 0) continue;
      const prop = decl.slice(0, idx).trim();
      const val = decl.slice(idx + 1).trim();
      if (!prop) continue;
      el.style.setProperty(prop, val);
      next.add(prop);
    }
    for (const oldProp of prev) {
      if (!next.has(oldProp)) el.style.removeProperty(oldProp);
    }
    el._styleProps = next;
  }

  function clearInlineStyle(el) {
    if (el._styleProps) {
      for (const oldProp of el._styleProps) el.style.removeProperty(oldProp);
      el._styleProps.clear();
    }
  }

  function syncImgSrc(el, raw) {
    const url = resolveAssetUrl(raw);
    if (!url) {
      if (el._imgApplied !== null && el._imgApplied !== undefined) {
        el._imgRev = (el._imgRev || 0) + 1;
        el._imgApplied = null;
        el.removeAttribute('src');
      }
      return;
    }
    if (el._imgApplied === raw) return;
    const rev = (el._imgRev = (el._imgRev || 0) + 1);
    el._imgApplied = raw;
    if (el.getAttribute('src') !== url && el.src !== url) {
      el.src = url;
    }
    const notify = (loaded) => {
      if (stats.disposed || el._imgRev !== rev || !el.isConnected) return;
      if (isHydrationGateBlocked()) {
        deferredImgNotifies.push({ actorIdx: nodeActorIdx(el), run: () => notify(loaded) });
        return;
      }
      const evName = loaded ? 'load' : 'error';
      const ownerActor = nodeActorIdx(el);
      const rec = actorListenersMap(ownerActor).get(`${el._wid}:${evName}`);
      if (rec && rec.lid) dispatchJsonEventForActor(ownerActor, rec.lid, { loaded });
    };
    if (typeof el.decode === 'function') {
      el.decode().then(() => notify(true), () => notify(false));
    } else if (el.complete) {
      Promise.resolve().then(() => notify(el.naturalWidth > 0));
    } else {
      el.addEventListener('load', () => notify(true), { once: true, signal: shellDomAbort.signal });
      el.addEventListener('error', () => notify(false), { once: true, signal: shellDomAbort.signal });
    }
  }

  function syncSelectValue(el, rawVal) {
    el._pv = rawVal;
    const opts = Array.from(el.options || []);
    if (el.multiple) {
      let keys = [];
      if (typeof rawVal === 'string' && rawVal.length > 0) {
        if (rawVal.startsWith('[')) {
          try { const parsed = JSON.parse(rawVal); if (Array.isArray(parsed)) keys = parsed.map(String); } catch { keys = rawVal.split(','); }
        } else {
          keys = rawVal.split(',');
        }
      }
      const selectedSet = new Set(keys);
      const presentKeys = new Set();
      for (const opt of opts) {
        const k = opt._optKey !== undefined ? opt._optKey : opt.value;
        presentKeys.add(k);
        opt.selected = selectedSet.has(k);
      }
      const missing = keys.some((k) => !presentKeys.has(k));
      el.dataset.selectionMissing = String(missing);
      if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
      return;
    }
    let matched = false;
    for (const opt of opts) {
      const k = opt._optKey !== undefined ? opt._optKey : opt.value;
      if (!matched && k === rawVal) {
        opt.selected = true;
        matched = true;
      } else {
        opt.selected = false;
      }
    }
    if (!matched) el.selectedIndex = -1;
    const missing = rawVal !== '' && !matched;
    el.dataset.selectionMissing = String(missing);
    if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
  }

  function nativeFormValidation(form) {
    const issues = [];
    let first = null;
    const elems = Array.from(form.elements || []);
    for (let index = 0; index < elems.length; index++) {
      const el = elems[index];
      if (!el.isConnected || !form.contains(el) || el.form !== form || (el.matches && el.matches(':disabled'))) continue;
      const validity = el.validity;
      const tooShort = el.willValidate && typeof el.value === 'string' && el.value.length > 0 && el.minLength >= 0 && el.value.length < el.minLength;
      let code = null;
      if (el._comp) code = 'composing';
      else if (el._invalidDraft) code = 'invalid_draft';
      else if (tooShort) code = 'tooShort';
      else if (el.willValidate && validity && !validity.valid) {
        code = ['valueMissing', 'typeMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'].find((k) => validity[k]) || 'invalid';
      }
      if (code) {
        issues.push({ index, code });
        if (!first && typeof el.focus === 'function') first = el;
      }
    }
    return { issues, first };
  }

  function checkControlValidity(el) {
    if (!el || (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA')) return true;
    const val = String(el.value ?? '');
    if (el.maxLength >= 0 && val.length > el.maxLength) return false;
    if (enc.encode(val).length > 65536) return false;
    if (el.type === 'number' && ((el.validity && el.validity.badInput) || (val !== '' && !Number.isFinite(el.valueAsNumber)))) return false;
    if (['date', 'time', 'datetime-local', 'month', 'week'].includes(el.type) && !nativeDateValid(el.type, val)) return false;
    return true;
  }
"#;

pub(super) const MOUNT_HOST_VIEW_OPEN: &str = r#"
  // ---- Closed Host View Adapters (`OP_SYNC_HOST`) ----
  function mountHostView(el, nodeId, adapter, cfg, getLid, hostActorIdx = null) {
    const dispatchJsonEvent = (lid, obj) => dispatchJsonEventForActor(hostActorIdx, lid, obj);
"#;

pub(super) const MOUNT_HOST_VIEW_CLOSE: &str = r#"
    return { update() {}, dispose() {} };
  }

  function syncHostView(nodeId, op, lid, argJson, expectedActorIdx = null) {
    const activeNodes = actorNodesMap(expectedActorIdx);
    const activeHostViews = actorHostViewsMap(expectedActorIdx);
    const el = activeNodes.get(nodeId);
    if (!el) return;
    if (el._isActorRoot) {
      stats.blockedAttacks += 1;
      recordError('denied', 'cross-actor SyncHost denied');
      return;
    }
    const actorIdx = nodeActorIdx(el);
    if (actorIdx < 0) {
      if (expectedActorIdx !== null) {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
        return;
      }
      if (activePendingDomSync) {
        activePendingDomSync.set(el, () => syncHostView(nodeId, op, lid, argJson, expectedActorIdx));
      } else {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
      }
      return;
    }
    if (!canMutateActorNode(el, expectedActorIdx)) {
      if (!isWithinAnyMountedRoot(el) && !el.isConnected && activePendingDomSync && (expectedActorIdx === null || actorIdx === expectedActorIdx)) {
        activePendingDomSync.set(el, () => syncHostView(nodeId, op, lid, argJson, expectedActorIdx));
        return;
      }
      stats.blockedAttacks += 1;
      recordError('denied', 'cross-actor SyncHost denied');
      return;
    }
    const authActorIdx = expectedActorIdx !== null ? expectedActorIdx : actorIdx;
    const opAllowed = brokerAdmitHostOp(authActorIdx, op);
    const hostOp = opAllowed && config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, op)
      ? config.host_ops[op]
      : null;
    if (!hostOp) {
      const existing = activeHostViews.get(nodeId);
      if (existing) {
        existing.inst.dispose();
        activeHostViews.delete(nodeId);
      }
      stats.blockedAttacks += 1;
      recordError('denied', 'host view operation denied for actor');
      return;
    }
    const adapter = hostOp.adapter;
    const cfg = hostOp.configuration ?? null;
    let entry = activeHostViews.get(nodeId);
    if (!entry || entry.op !== op) {
      if (entry) entry.inst.dispose();
      entry = { op, lid, inst: null };
      entry.inst = mountHostView(el, nodeId, adapter, cfg, () => entry.lid, authActorIdx);
      activeHostViews.set(nodeId, entry);
    }
    entry.lid = lid;
    try { entry.inst.update(JSON.parse(argJson || '{}')); } catch {}
  }
"#;

pub(super) const MOUNT_EVENT_AND_APPLY_PREFIX: &str = r#"
  function encodeDomEvent(lid, ev, flags, e) {
    const w = new BW(128), t = e.target;
    const mods = (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
    w.u8(0); w.u32(lid);
    if ((flags & 4) || ev === 'input' || ev === 'change') {
      if (t && t.tagName === 'SELECT') {
        const selectedKeys = Array.from(t.selectedOptions || [])
          .filter((o) => !o.disabled && !(o.closest && o.closest('optgroup[disabled]')))
          .map((o) => (o._optKey !== undefined ? o._optKey : o.value));
        if ((flags & 4) && t.multiple) {
          w.u8(6); w.str(JSON.stringify(selectedKeys));
          return w.out();
        }
        const singleKey = selectedKeys.length ? String(selectedKeys[0]) : '';
        w.u8(1); w.str(singleKey); w.u8(0); w.u8(0);
        return w.out();
      }
      if (t && t.type === 'range') {
        const snapped = snapRangeValue(t, t.value);
        if (Number.isFinite(snapped)) {
          if (String(t.value) !== String(snapped)) t.value = String(snapped);
          if (flags & 4) {
            w.u8(6); w.str(JSON.stringify(snapped));
            return w.out();
          }
          w.u8(1); w.str(String(snapped)); w.u8(0); w.u8(1); w.f64(snapped);
          return w.out();
        }
      }
      const val = t && 'value' in t ? String(t.value ?? '') : '';
      const num = t && t.type === 'number' ? Number(val) : NaN;
      if ((flags & 4) && t && t.type === 'number' && val !== '' && Number.isFinite(num)) {
        w.u8(6); w.str(JSON.stringify(num));
        return w.out();
      }
      w.u8(1); w.str(val); w.u8(t && t.checked ? 1 : 0);
      w.u8(Number.isFinite(num) ? 1 : 0);
      if (Number.isFinite(num)) w.f64(num);
    } else if (ev === 'keydown' || ev === 'keyup') {
      w.u8(2); w.str(e.key || ''); w.str(e.code || ''); w.u8(mods);
      w.u8(e.repeat ? 1 : 0); w.u8(e.isComposing ? 1 : 0);
      w.str(t && 'value' in t ? t.value : ''); w.f64(e.timeStamp || 0);
    } else if (ev.startsWith('pointer') || ev === 'click') {
      w.u8(3); w.u8(mods); w.f64(e.clientX || 0); w.f64(e.clientY || 0);
      w.i32(e.button || 0); w.u32(e.buttons || 0); w.i32(e.pointerId || 0);
    } else if (ev === 'toggle') {
      const open = e.newState ? e.newState === 'open' : Boolean(t && (t.open || (t.matches && t.matches(':popover-open'))));
      w.u8(4); w.u8(open ? 1 : 0);
    } else if (ev === 'cancel') {
      w.u8(5); w.str(e && e.detail && e.detail.reason ? String(e.detail.reason) : 'escape');
    } else {
      w.u8(0); w.u8(mods);
    }
    return w.out();
  }

  const openPopovers = new Set();
  let popoverDismissCtrl = null;

  function syncPopoverDismissListeners() {
    if (openPopovers.size > 0 && !popoverDismissCtrl) {
      popoverDismissCtrl = new AbortController();
      const sig = { signal: popoverDismissCtrl.signal };
      document.addEventListener('keydown', (e) => {
        if (e.key !== 'Escape' || e.defaultPrevented || e.isComposing) return;
        const top = Array.from(openPopovers).at(-1);
        if (!top || !top.isConnected || !top.matches(':popover-open')) return;
        e.preventDefault();
        e.stopPropagation();
        top.dispatchEvent(new CustomEvent('cancel', { detail: { reason: 'escape' } }));
      }, { capture: true, signal: popoverDismissCtrl.signal });
      document.addEventListener('pointerdown', (e) => {
        const top = Array.from(openPopovers).at(-1);
        if (!top || !top.isConnected || !top.matches(':popover-open')) return;
        if (top.contains(e.target)) return;
        const ownerActor = nodeActorIdx(top);
        const aid = top.dataset.anchor;
        if (aid && ownerActor >= 0) {
          const anchor = findActorElementById(ownerActor, aid);
          if (anchor && nodeActorIdx(anchor) === ownerActor && anchor.contains(e.target)) return;
        }
        top.dispatchEvent(new CustomEvent('cancel', { detail: { reason: 'backdrop' } }));
      }, sig);
    } else if (openPopovers.size === 0 && popoverDismissCtrl) {
      popoverDismissCtrl.abort();
      popoverDismissCtrl = null;
    }
  }

  function positionAnchoredPopover(el) {
    const aid = el.dataset.anchor;
    if (!aid) return;
    const ownerActor = nodeActorIdx(el);
    if (ownerActor < 0) return;
    const anchor = findActorElementById(ownerActor, aid);
    if (!anchor || nodeActorIdx(anchor) !== ownerActor) return;
    let rect = null;
    if (el.dataset.anchorSpec && typeof anchor._hostAnchor === 'function') {
      try { rect = anchor._hostAnchor(JSON.parse(el.dataset.anchorSpec)); } catch {}
    }
    if (!rect) rect = anchor.getBoundingClientRect();
    el.style.position = 'fixed';
    el.style.margin = '0';
    el.style.left = `${Math.max(8, Math.min(window.innerWidth - 220, Math.round(rect.left)))}px`;
    el.style.top = `${Math.max(8, Math.min(window.innerHeight - 80, Math.round(rect.bottom + 4)))}px`;
  }
"#;

pub(super) const MOUNT_DISPATCH_LEGACY: &str = r#"
  function dispatchEffects(effects, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    for (const ef of effects) {
      Promise.resolve(runEffect(ef, triggerEvent)).catch((err) => {
        const msg = String(err && err.message || err);
        recordError('unhandled_effect', msg);
        if (ef.k === 1) {
          deliverError(ef.id, ef.opKind === 1 ? 'unknown_completion' : 'unavailable', msg);
        }
      });
    }
  }
"#;

pub(super) const MOUNT_DISPATCH_AND_RELAYS_PER_ACTOR: &str = r#"
  function runNonRelayEffect(ef, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (isPerActor && ef.actor !== null && ef.actor !== undefined && isActorFaulted(ef.actor)) {
      if (ef.k === 1 || ef.k === 3) releaseShellEffect(ef.id);
      return;
    }
    Promise.resolve(runEffect(ef, triggerEvent)).catch((err) => {
      const msg = String(err && err.message || err);
      recordError('unhandled_effect', msg);
      if (ef.k === 1) {
        deliverError(ef.id, ef.opKind === 1 ? 'unknown_completion' : 'unavailable', msg);
      }
    });
  }

  function enqueueDeferredNonRelay(ef, triggerEvent = null) {
    if (ef.k === 2 && ef.id !== null && ef.id !== undefined && ef.id >= 0) {
      const queuedSlot = pendingNonRelayById.get(ef.id);
      if (queuedSlot) {
        pendingNonRelayById.delete(ef.id);
        queuedSlot.cancelled = true;
        releaseShellEffect(ef.id);
        return;
      }
    }
    const slot = { ef, triggerEvent, cancelled: false };
    pendingNonRelayEffects.push(slot);
    if ((ef.k === 1 || ef.k === 3) && ef.id !== null && ef.id !== undefined && ef.id >= 0) {
      pendingNonRelayById.set(ef.id, slot);
    }
  }

  function flushDeferredNonRelays() {
    while (pendingNonRelayHead < pendingNonRelayEffects.length && !stats.disposed && !strictHydrationHold && !isHydrationGateBlocked()) {
      const next = pendingNonRelayEffects[pendingNonRelayHead];
      pendingNonRelayEffects[pendingNonRelayHead] = null;
      pendingNonRelayHead += 1;
      if (pendingNonRelayHead === pendingNonRelayEffects.length) {
        pendingNonRelayEffects.length = 0;
        pendingNonRelayHead = 0;
      } else if (pendingNonRelayHead >= 64 && pendingNonRelayHead * 2 >= pendingNonRelayEffects.length) {
        pendingNonRelayEffects.splice(0, pendingNonRelayHead);
        pendingNonRelayHead = 0;
      }
      if (!next || next.cancelled) continue;
      if ((next.ef.k === 1 || next.ef.k === 3) && pendingNonRelayById.get(next.ef.id) === next) {
        pendingNonRelayById.delete(next.ef.id);
      }
      runNonRelayEffect(next.ef, next.triggerEvent);
    }
    if (stats.disposed || pendingNonRelayHead >= pendingNonRelayEffects.length) {
      pendingNonRelayEffects.length = 0;
      pendingNonRelayHead = 0;
      pendingNonRelayById.clear();
    }
  }

  function dispatchEffects(effects, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const nonRelays = [];
    for (const ef of effects) {
      if (ef.k === 4 || ef.k === 5) {
        enqueueRelayIntent(ef);
      } else {
        nonRelays.push(ef);
      }
    }
    if (isPerActor && (relayPumpActive || (relayQueueHead < relayQueue.length && suppressOutboundRelaysDepth === 0))) {
      for (const ef of nonRelays) {
        enqueueDeferredNonRelay(ef, triggerEvent);
      }
      if (!relayPumpActive && relayQueueHead < relayQueue.length && suppressOutboundRelaysDepth === 0) {
        drainRelayQueue();
      }
      return;
    }
    for (const ef of nonRelays) {
      runNonRelayEffect(ef, triggerEvent);
    }
  }

  function findStoreWriteSlots(writerIdx, capId, storeId, fieldId) {
    stats.relaySlotLookups += 1;
    if (!relayCfg) return null;
    const key = `${writerIdx}|${capId}|${storeId}|${fieldId}`;
    const decl = declaredWriteSlotMap.get(key);
    if (!decl) return null;
    const approvedSlot = approvedWriteSlotMap.get(key);
    if (approvedSlot === undefined) return null;
    return { declaredSlot: decl.slot, approvedSlot, grant: decl.grant };
  }

  function enqueueRelayIntent(ef) {
    if (!isPerActor || suppressOutboundRelaysDepth > 0 || stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    stats.relayQueueOps += 1;
    if (ef.k === 4) {
      const txId = (typeof ef.txId === 'number' && Number.isInteger(ef.txId) && ef.txId > 0)
        ? (ef.txId >>> 0)
        : 0;
      if (txId > 0) {
        const txKey = `${ef.actor}:${txId}`;
        const existing = relayTxBuckets.get(txKey);
        if (existing) {
          existing.writes.push(ef);
          return;
        }
        const entry = { kind: 'store_tx', actor: ef.actor, txId, txKey, writes: [ef] };
        relayTxBuckets.set(txKey, entry);
        relayQueue.push(entry);
        return;
      }
      const tail = relayQueueHead < relayQueue.length ? relayQueue[relayQueue.length - 1] : null;
      if (tail && tail.kind === 'store_tx' && tail.txId === 0 && tail.actor === ef.actor) {
        tail.writes.push(ef);
      } else {
        relayQueue.push({ kind: 'store_tx', actor: ef.actor, txId: 0, txKey: null, writes: [ef] });
      }
      return;
    }
    if (ef.k === 5) {
      relayQueue.push({ kind: 'invalidation', ef });
    }
  }

  function drainRelayQueue() {
    if (!isPerActor || relayPumpActive || stats.disposed || brokerDisposed || strictHydrationHold || isHydrationGateBlocked()) return;
    const maxPasses = (relayCfg && Number.isInteger(relayCfg.max_relay_passes) && relayCfg.max_relay_passes >= 0)
      ? relayCfg.max_relay_passes
      : 32;
    relayPumpActive = true;
    let passes = 0;
    try {
      if (typeof brokerEx.broker_begin_relay_drain === 'function') {
        brokerEx.broker_begin_relay_drain();
      }
      while (relayQueueHead < relayQueue.length && !stats.disposed && !brokerDisposed) {
        const entry = relayQueue[relayQueueHead];
        relayQueue[relayQueueHead] = null;
        relayQueueHead += 1;
        stats.relayQueueOps += 1;
        if (entry && entry.kind === 'store_tx' && entry.txKey !== null && relayTxBuckets.get(entry.txKey) === entry) {
          relayTxBuckets.delete(entry.txKey);
        }
        if (relayQueueHead === relayQueue.length) {
          relayQueue.length = 0;
          relayQueueHead = 0;
        } else if (relayQueueHead >= 64 && relayQueueHead * 2 >= relayQueue.length) {
          relayQueue.splice(0, relayQueueHead);
          relayQueueHead = 0;
        }
        if (!entry) continue;
        if (entry.kind === 'store_tx') {
          const writerIdx = entry.actor;
          const txId = entry.txId >>> 0;
          const writes = entry.writes;
          if (!Array.isArray(writes) || writes.length === 0) continue;
          if (!relaySessionReady || !relayCfg || isActorFaulted(writerIdx)) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', `relay store tx ${txId} denied (uninitialized or retired actor ${writerIdx})`);
            continue;
          }
          const hasBatchExport = typeof brokerEx.broker_route_store_write_batch === 'function';
          if (!hasBatchExport) {
            if (writes.length > 1 || typeof brokerEx.broker_route_store_write !== 'function') {
              stats.blockedAttacks += 1;
              isolateActorFault(writerIdx, 'relay_tx_denied', `broker_route_store_write_batch unavailable for tx ${txId} (${writes.length} writes)`);
              continue;
            }
          }
          const matchedWrites = [];
          let missingGrantMsg = null;
          for (const item of writes) {
            if (item.actor !== writerIdx) {
              missingGrantMsg = `mixed writer actors in relay tx ${txId}`;
              break;
            }
            const capId = relayCfg.cap_ids && Object.prototype.hasOwnProperty.call(relayCfg.cap_ids, item.capability)
              ? relayCfg.cap_ids[item.capability]
              : undefined;
            const storeId = relayCfg.store_ids && Object.prototype.hasOwnProperty.call(relayCfg.store_ids, item.store)
              ? relayCfg.store_ids[item.store]
              : undefined;
            const fieldMap = relayCfg.field_ids && Object.prototype.hasOwnProperty.call(relayCfg.field_ids, item.store)
              ? relayCfg.field_ids[item.store]
              : null;
            const fieldId = fieldMap && Object.prototype.hasOwnProperty.call(fieldMap, item.field)
              ? fieldMap[item.field]
              : undefined;
            const matched = (capId !== undefined && storeId !== undefined && fieldId !== undefined)
              ? findStoreWriteSlots(writerIdx, capId, storeId, fieldId)
              : null;
            if (!matched) {
              missingGrantMsg = `relay store write denied for ${item.store}.${item.field} in tx ${txId}`;
              break;
            }
            matchedWrites.push({ item, matched });
          }
          if (missingGrantMsg) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', missingGrantMsg);
            continue;
          }
          let routedEntries = null;
          let denyReason = null;
          if (hasBatchExport) {
            const bw = new BW(8 + matchedWrites.length * 24);
            bw.u32(txId);
            bw.u32(matchedWrites.length);
            for (const mw of matchedWrites) {
              bw.u32(mw.matched.grant.writer_actor);
              bw.u32(mw.matched.grant.cap_id);
              bw.u32(mw.matched.grant.store_id);
              bw.u32(mw.matched.grant.field_id);
              bw.u32(mw.matched.declaredSlot);
              bw.u32(mw.matched.approvedSlot);
            }
            let routed = null;
            try {
              routed = callWasm(brokerEx, 'broker', 'broker_route_store_write_batch', bw.out());
            } catch (err) {
              denyReason = `broker_route_store_write_batch error for tx ${txId}: ${String(err && err.message || err)}`;
            }
            if (!denyReason) {
              if (!routed || routed.rc !== 1) {
                denyReason = `broker_route_store_write_batch denied tx ${txId} (rc=${routed ? routed.rc : 'null'})`;
              } else {
                try {
                  const br = new BR(routed.out);
                  const admitted = br.u8v();
                  const outTxId = br.u32();
                  const outCount = br.u32();
                  if (admitted !== 1 || outTxId !== txId || outCount !== matchedWrites.length) {
                    denyReason = `broker_route_store_write_batch malformed output for tx ${txId}`;
                  } else {
                    const parsed = [];
                    for (let i = 0; i < outCount; i++) {
                      const relaySeq = br.u32();
                      const rCount = br.u32();
                      const recipients = [];
                      for (let j = 0; j < rCount; j++) recipients.push(br.u32());
                      parsed.push({ item: matchedWrites[i].item, relaySeq, recipients });
                    }
                    if (br.o !== routed.out.length) {
                      denyReason = `broker_route_store_write_batch trailing bytes for tx ${txId}`;
                    } else {
                      routedEntries = parsed;
                    }
                  }
                } catch (err) {
                  denyReason = `broker_route_store_write_batch decode error for tx ${txId}: ${String(err && err.message || err)}`;
                }
              }
            }
          } else {
            const mw = matchedWrites[0];
            if (passes >= maxPasses) {
              denyReason = `relay pump exceeded max_relay_passes (${maxPasses}) for tx ${txId}`;
            } else {
              const rw = new BW(24);
              rw.u32(mw.matched.grant.writer_actor);
              rw.u32(mw.matched.grant.cap_id);
              rw.u32(mw.matched.grant.store_id);
              rw.u32(mw.matched.grant.field_id);
              rw.u32(mw.matched.declaredSlot);
              rw.u32(mw.matched.approvedSlot);
              let routed = null;
              try {
                routed = callWasm(brokerEx, 'broker', 'broker_route_store_write', rw.out());
              } catch (err) {
                denyReason = `broker_route_store_write error for tx ${txId}: ${String(err && err.message || err)}`;
              }
              if (!denyReason) {
                if (!routed || routed.rc !== 1) {
                  denyReason = `broker_route_store_write denied tx ${txId} (rc=${routed ? routed.rc : 'null'})`;
                } else {
                  try {
                    const br = new BR(routed.out);
                    if (br.u8v() !== 1) {
                      denyReason = `broker_route_store_write denied output for tx ${txId}`;
                    } else {
                      const relaySeq = br.u32();
                      const count = br.u32();
                      const recipients = [];
                      for (let i = 0; i < count; i++) recipients.push(br.u32());
                      if (br.o !== routed.out.length) {
                        denyReason = `broker_route_store_write trailing bytes for tx ${txId}`;
                      } else {
                        routedEntries = [{ item: mw.item, relaySeq, recipients }];
                      }
                    }
                  } catch (err) {
                    denyReason = `broker_route_store_write decode error for tx ${txId}: ${String(err && err.message || err)}`;
                  }
                }
              }
            }
          }
          if (denyReason || !routedEntries) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', denyReason || `relay tx ${txId} denied`);
            continue;
          }
          passes += routedEntries.length;
          const recipientBatches = new Map();
          for (const re of routedEntries) {
            const { item, relaySeq, recipients } = re;
            liveStoreSnapshots.set(`${item.store}.${item.field}`, {
              store: item.store,
              field: item.field,
              relaySeq,
              valueJson: item.valueJson,
            });
            stats.relayStoreWrites += 1;
            for (const recipientIdx of recipients) {
              if (recipientIdx === writerIdx) continue;
              const slot = actorSlots[recipientIdx];
              if (!slot || slot.faulted) continue;
              const effSeq = relaySeq > 0 ? ((relaySeq + (slot.storeRelaySeqOffset || 0)) >>> 0) : 0;
              let list = recipientBatches.get(recipientIdx);
              if (!list) {
                list = [];
                recipientBatches.set(recipientIdx, list);
              }
              list.push({ store: item.store, field: item.field, effSeq, valueJson: item.valueJson });
            }
          }
          const sortedRecipients = Array.from(recipientBatches.keys()).sort((a, b) => a - b);
          for (const recipientIdx of sortedRecipients) {
            if (stats.disposed || brokerDisposed) break;
            const slot = actorSlots[recipientIdx];
            if (!slot || slot.faulted) continue;
            const batch = recipientBatches.get(recipientIdx);
            if (!batch || batch.length === 0) continue;
            if (typeof slot.ex.actor_deliver_store_update_batch === 'function') {
              let estBytes = 4;
              for (const u of batch) {
                estBytes += u.store.length + u.field.length + u.valueJson.length + 24;
              }
              const bw = new BW(estBytes);
              bw.u32(batch.length);
              for (const u of batch) {
                bw.str(u.store);
                bw.str(u.field);
                bw.u32(u.effSeq);
                bw.str(u.valueJson);
              }
              try {
                const dr = callWasm(slot.ex, 'actor', 'actor_deliver_store_update_batch', bw.out());
                if (dr.rc < 0) {
                  isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', `actor_deliver_store_update_batch rc=${dr.rc}`);
                } else if (dr.out && dr.out.length >= 8) {
                  applyFrameForActor(recipientIdx, dr.out, null, false, false);
                }
              } catch (err) {
                isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', String(err && err.message || err));
              }
            } else if (batch.length === 1 && typeof slot.ex.actor_deliver_store_update === 'function') {
              const u = batch[0];
              const uw = new BW(u.store.length + u.field.length + u.valueJson.length + 24);
              uw.str(u.store);
              uw.str(u.field);
              uw.u32(u.effSeq);
              uw.str(u.valueJson);
              try {
                const dr = callWasm(slot.ex, 'actor', 'actor_deliver_store_update', uw.out());
                if (dr.rc < 0) {
                  isolateActorFault(recipientIdx, 'actor_deliver_store_update', `actor_deliver_store_update rc=${dr.rc}`);
                } else if (dr.out && dr.out.length >= 8) {
                  applyFrameForActor(recipientIdx, dr.out, null, false, false);
                }
              } catch (err) {
                isolateActorFault(recipientIdx, 'actor_deliver_store_update', String(err && err.message || err));
              }
            } else {
              isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', `actor_deliver_store_update_batch unavailable for ${batch.length} updates`);
            }
          }
          continue;
        }
        if (entry.kind === 'invalidation') {
          const item = entry.ef;
          if (passes >= maxPasses) {
            stats.blockedAttacks += 1;
            recordError('relay_pass_limit', `relay pump exceeded max_relay_passes (${maxPasses})`);
            continue;
          }
          const writerIdx = item.actor;
          if (!relaySessionReady || !relayCfg || isActorFaulted(writerIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'relay intent denied (uninitialized or retired actor)');
            continue;
          }
          if (typeof brokerEx.broker_route_invalidation !== 'function') {
            stats.blockedAttacks += 1;
            recordError('denied', 'broker_route_invalidation unavailable');
            continue;
          }
          const opId = relayCfg.op_ids && Object.prototype.hasOwnProperty.call(relayCfg.op_ids, item.op)
            ? relayCfg.op_ids[item.op]
            : undefined;
          const whenTagId = (!item.hasWhen || item.whenTag === null || item.whenTag === '')
            ? 0
            : (relayCfg.when_tag_ids && Object.prototype.hasOwnProperty.call(relayCfg.when_tag_ids, item.whenTag)
              ? relayCfg.when_tag_ids[item.whenTag]
              : undefined);
          if (opId === undefined || whenTagId === undefined) {
            stats.blockedAttacks += 1;
            recordError('denied', `relay invalidation denied for ${item.op}`);
            continue;
          }
          const isLate = Boolean(item.isLate);
          const rw = new BW(16);
          rw.u32(writerIdx);
          rw.u32(opId);
          rw.u32(whenTagId);
          rw.u8(isLate ? 1 : 0);
          const routed = callWasm(brokerEx, 'broker', 'broker_route_invalidation', rw.out());
          if (routed.rc !== 1) {
            stats.blockedAttacks += 1;
            recordError('denied', `broker_route_invalidation denied (rc=${routed.rc})`);
            continue;
          }
          const br = new BR(routed.out);
          if (br.u8v() !== 1) {
            stats.blockedAttacks += 1;
            continue;
          }
          passes += 1;
          const relaySeq = br.u32();
          const count = br.u32();
          const targets = [];
          for (let i = 0; i < count; i++) {
            targets.push([br.u32(), br.u32()]);
          }
          stats.relayInvalidations += 1;
          for (const [recipientIdx, queryId] of targets) {
            if (recipientIdx === writerIdx) continue;
            const queryOp = relayQueryIdToName.get(queryId);
            if (!queryOp) continue;
            const slot = actorSlots[recipientIdx];
            if (!slot || slot.faulted) continue;
            const iw = new BW(queryOp.length + 12);
            iw.str(queryOp);
            iw.u32(relaySeq);
            iw.u8(isLate ? 1 : 0);
            try {
              const dr = callWasm(slot.ex, 'actor', 'actor_deliver_invalidation', iw.out());
              if (dr.rc < 0) {
                isolateActorFault(recipientIdx, 'actor_deliver_invalidation', `actor_deliver_invalidation rc=${dr.rc}`);
              } else if (dr.out && dr.out.length >= 8) {
                applyFrameForActor(recipientIdx, dr.out, null, false, false);
              }
            } catch (err) {
              isolateActorFault(recipientIdx, 'actor_deliver_invalidation', String(err && err.message || err));
            }
          }
        }
      }
    } finally {
      if (stats.disposed || brokerDisposed || relayQueueHead >= relayQueue.length) {
        resetRelayQueue();
      }
      relayPumpActive = false;
    }
    flushDeferredNonRelays();
  }

  function applyFrameForActor(actorIdx, bytes, triggerEvent = null, deferEffects = false, suppressOutboundRelays = false, isHydrateFrame = false) {
    if (suppressOutboundRelays) suppressOutboundRelaysDepth += 1;
    try {
      return applyFrame(bytes, triggerEvent, deferEffects, actorIdx, isHydrateFrame);
    } finally {
      if (suppressOutboundRelays) suppressOutboundRelaysDepth -= 1;
    }
  }
"#;

pub(super) const MOUNT_APPLY_FRAME_OPEN_HEAD: &str = r#"
  function applyFrame(bytes, triggerEvent = null, deferEffects = false, expectedActorIdx = null, isHydrateFrame = false) {
    const frameActorIdx = resolveDomBrokerNamespace(expectedActorIdx);
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_validate_frame !== 'function') {
      stats.blockedAttacks += 1;
      stats.wfrmRejectedFrames += 1;
      const err = new Error('WFRM_BROKER_REJECTED: broker_validate_frame unavailable');
      err.code = 'WFRM_BROKER_REJECTED';
      recordError('wfrm_rejected', err.message);
      throw err;
    }
    const vfRes = callBrokerWfrm('broker_validate_frame', frameActorIdx, bytes);
    if (vfRes.rc !== 1) {
      let failIdx = 0;
      if (vfRes.out && vfRes.out.length >= 9) {
        const dv = new DataView(vfRes.out.buffer, vfRes.out.byteOffset, vfRes.out.byteLength);
        failIdx = dv.getUint32(5, true);
      }
"#;

pub(super) const MOUNT_APPLY_FRAME_HYDRATE_MISMATCH: &str = r#"      if (
        vfRes.rc === ERR_DOM_HYDRATION_MISMATCH
        && isHydrateFrame
        && hydrationGateActive
        && hydrationGateHold
        && typeof HydrationMismatchError === 'function'
      ) {
        const mismatchErr = new HydrationMismatchError(`SSR_HYDRATION_MISMATCH: structural DOM mismatch during hydration for actor ${frameActorIdx} (rc=${vfRes.rc}, opIdx=${failIdx})`);
        mismatchErr.brokerStatus = vfRes.rc;
        mismatchErr.failingIndex = failIdx;
        throw mismatchErr;
      }
"#;

pub(super) const MOUNT_APPLY_FRAME_OPEN: &str = r#"      stats.blockedAttacks += 1;
      stats.wfrmRejectedFrames += 1;
      const err = new Error(`WFRM_BROKER_REJECTED: broker_validate_frame denied frame for actor ${frameActorIdx} (rc=${vfRes.rc}, opIdx=${failIdx})`);
      err.code = 'WFRM_BROKER_REJECTED';
      err.brokerStatus = vfRes.rc;
      err.failingIndex = failIdx;
      recordError('wfrm_rejected', err.message);
      throw err;
    }
    stats.wfrmValidatedFrames += 1;
    const nodes = actorNodesMap(expectedActorIdx);
    const nodeChildren = actorNodeChildrenMap(expectedActorIdx);
    const nodeParent = actorNodeParentMap(expectedActorIdx);
    const listeners = actorListenersMap(expectedActorIdx);
    const nodeListeners = actorNodeListenersMap(expectedActorIdx);
    const hostViews = actorHostViewsMap(expectedActorIdx);
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    stats.patchTotal += pCount;
    const pendingDomSync = new Map();
    const pendingHostViews = [];
    const pendingActorOps = [];
    const prevPendingDomSync = activePendingDomSync;
    activePendingDomSync = pendingDomSync;
    try {
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 0) {
        const rid = r.u32(); const actorIdx = r.u32(); const name = r.str();
        const existingNode = nodes.get(rid);
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountRoot denied');
        } else if (!nodes.has(rid) && !hasActorRoot(actorIdx)) {
          const d = document.createElement('div');
          d._actorIdx = actorIdx;
          d._isActorRoot = true;
          d.dataset.actorRoot = name;
          d.dataset.compartment = name;
          if (config.profile === 'web-uix-1') d.dataset.ifcActor = name;
          rootEl.appendChild(d);
          nodes.set(rid, d);
          addActorRoot(actorIdx, d);
        } else if (!(existingNode && hasActorRoot(actorIdx, existingNode))) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountRoot denied');
        }
      } else if (op === 1) {
        const id = r.u32(), tag = r.str(), svg = r.u8v();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'duplicate node id in CreateElement');
        } else {
          const el = svg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
          if (!svg && tag === 'button') el.type = 'button';
          if (!svg && tag === 'form' && config.profile === 'web-uix-1') el.noValidate = true;
          el._wid = id;
          if (expectedActorIdx !== null) {
            el._actorIdx = expectedActorIdx;
            el._pureActor = expectedActorIdx;
          } else {
            el._pureActor = -2;
          }
          if (!svg && (tag === 'input' || tag === 'textarea')) {
            stageOrAttachComposition(expectedActorIdx, id, el);
          }
          nodes.set(id, el);
        }
      } else if (op === 2) {
        const id = r.u32(), txt = r.str();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'duplicate node id in CreateText');
        } else {
          const tn = document.createTextNode(txt);
          if (expectedActorIdx !== null) {
            tn._actorIdx = expectedActorIdx;
            tn._pureActor = expectedActorIdx;
          } else {
            tn._pureActor = -2;
          }
          nodes.set(id, tn);
        }
      } else if (op === 3) {
        const id = r.u32(), n = nodes.get(id), t = r.str();
        if (n) {
          if (!canMutatePatchNode(n, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor SetText denied');
          } else {
            const gateBlocked = strictHydrationHold || isHydrationGateBlocked();
            if (gateBlocked && n.isConnected && isLiveRegionEl(n.parentElement)) {
              const applyLiveText = () => {
                if (!stats.disposed && nodes.get(id) === n && canMutatePatchNode(n, expectedActorIdx)) {
                  n.nodeValue = t;
                }
              };
              queueDeferredDomOp(expectedActorIdx, applyLiveText);
            } else {
              n.nodeValue = t;
            }
          }
        }
      } else if (op === 4) {
        const id = r.u32(), k = r.str(), v = r.str(), el = nodes.get(id);
        if (el) {
          if (!canMutatePatchNode(el, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor SetAttr denied');
          } else if (isReservedShellAttr(k, true)) {
            stats.blockedAttacks += 1;
            recordError('denied', `reserved attribute SetAttr denied: ${k}`);
          } else if (k === 'native:range') {
            el._rangePlan = parseRangePlan(v);
          } else if (k.startsWith('native:')) {
            // Compiler-only native metadata.
          } else if (k === 'style') {
            applyInlineStyle(el, v);
          } else if (el.tagName === 'IMG' && k === 'src' && config.assets && Object.prototype.hasOwnProperty.call(config.assets, v)) {
            syncImgSrc(el, v);
          } else if (k === 'indeterminate') {
            el.indeterminate = (v === 'true');
          } else if (k === 'multiple') {
            el.multiple = (v === '' || v === 'true' || v === 'multiple');
            if (el.multiple) el.setAttribute('multiple', '');
            else el.removeAttribute('multiple');
          } else if ((strictHydrationHold || isHydrationGateBlocked()) && (k === 'aria-live' || k === 'role') && el.isConnected) {
            const applyLiveAttr = () => {
              if (!stats.disposed && nodes.get(id) === el && canMutatePatchNode(el, expectedActorIdx)) {
                el.setAttribute(k, v);
              }
            };
            queueDeferredDomOp(expectedActorIdx, applyLiveAttr);
"#;

pub(super) const MOUNT_APPLY_SET_ATTR_ELSE: &str = r#"          } else {
            if (el.tagName === 'OPTION' && k === 'value') el._optKey = v;
            el.setAttribute(k, v);
"#;

pub(super) const MOUNT_APPLY_REMOVE_ATTR_PREFIX: &str = r#"          }
        }
      } else if (op === 5) {
        const id = r.u32(), el = nodes.get(id), k = r.str();
        if (el) {
          if (!canMutatePatchNode(el, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor RemoveAttr denied');
          } else if (k === 'style') clearInlineStyle(el);
          else if (k === 'native:range') el._rangePlan = null;
          else if (k === 'multiple') { el.multiple = false; el.removeAttribute('multiple'); }
          else if (el.tagName === 'IMG' && k === 'src') syncImgSrc(el, null);
          else if ((strictHydrationHold || isHydrationGateBlocked()) && (k === 'aria-live' || k === 'role') && el.isConnected) {
            const applyLiveRemoveAttr = () => {
              if (!stats.disposed && nodes.get(id) === el && canMutatePatchNode(el, expectedActorIdx)) {
                el.removeAttribute(k);
              }
            };
            queueDeferredDomOp(expectedActorIdx, applyLiveRemoveAttr);
          }
"#;

pub(super) const MOUNT_APPLY_BEFORE_BIND_OPS: &str = r#"          else el.removeAttribute(k);
        }
      } else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) {
          const v = r.str();
          if (el) {
            if (!canMutatePatchNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SetProp denied');
            } else if (el.tagName === 'SELECT') {
              syncSelectValue(el, v);
            } else if (!el._comp && el.value !== v) {
              el.value = v;
              el._invalidDraft = false;
              stats.controlledInputWrites += 1;
            }
          }
        } else {
          const b = !!r.u8v();
          if (el) {
            if (!canMutatePatchNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SetProp denied');
            } else if (BOOL_PROPS[pk]) {
              el[BOOL_PROPS[pk]] = b;
            }
          }
        }
      } else if (op === 7) {
        const id = r.u32(), ev = r.str(), lid = r.u32(), flags = r.u8v(), el = nodes.get(id), key = `${id}:${ev}`;
        if (el && !canMutatePatchNode(el, expectedActorIdx)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor SetEventListener denied');
        } else {
        const ak = expectedActorIdx !== null ? expectedActorIdx : -1;
        const stagedKey = `${ak}:${id}:${ev}`;
        pendingListeners.delete(stagedKey);
        if (el && listeners.has(key)) {
          removeDomListenerEntry(el, ev, listeners.get(key));
          listeners.delete(key);
          const nSet = nodeListeners.get(id);
          if (nSet) {
            nSet.delete(key);
            if (nSet.size === 0) nodeListeners.delete(id);
          }
        }
        if (el && lid !== 0) {
          if (isHydrationGateBlocked()) {
            pendingListeners.set(stagedKey, { actorIdx: expectedActorIdx, id, ev, lid, flags, el, key });
          } else {
            installDomListener(expectedActorIdx, id, ev, lid, flags, el);
          }
        }
        }
      } else if (op === 8) {
        const pid = r.u32(), cid = r.u32(), b = r.u32();
        const p = nodes.get(pid), c = nodes.get(cid);
        if (p && c) {
          const gateBlocked = strictHydrationHold || isHydrationGateBlocked();
          const pActor = nodeActorIdx(p);
          const cActor = nodeActorIdx(c);
          const beforeNode = b ? (nodes.get(b) || null) : null;
          const bActor = beforeNode ? nodeActorIdx(beforeNode) : -1;
          const beforeInParent = !beforeNode
            || beforeNode.parentNode === p
            || (gateBlocked && pendingDeferredInserts.size > 0 && isPendingInsertInto(expectedActorIdx, b, pid));
          const isPureFreshChild = !c._isActorRoot && c.parentNode === null && c._pureActor !== undefined;
          let crossActor = false;
          let skipStamp = false;
          if (c._isActorRoot) {
            crossActor = true;
          } else if (!canInsertIntoParent(p, expectedActorIdx)) {
            crossActor = true;
          } else if (expectedActorIdx !== null && (pActor !== expectedActorIdx || cActor !== expectedActorIdx || (beforeNode && bActor !== expectedActorIdx))) {
            crossActor = true;
          } else if (pActor >= 0) {
            if (isPureFreshChild && c._pureActor === pActor) {
              skipStamp = true;
              if (beforeNode && (bActor !== pActor || !beforeInParent)) {
                crossActor = true;
              }
            } else if (isPureFreshChild && c._pureActor === -2) {
              if (beforeNode && (bActor !== pActor || !beforeInParent)) {
                crossActor = true;
              }
            } else if ((cActor >= 0 && cActor !== pActor) || subtreeHasForeignActor(c, pActor)) {
              crossActor = true;
            } else if (beforeNode && (bActor !== pActor || !beforeInParent)) {
              crossActor = true;
            }
          } else if (isPureFreshChild && c._pureActor === -2) {
            if (beforeNode && (bActor >= 0 || !beforeInParent)) {
              crossActor = true;
            }
          } else if (cActor >= 0 || subtreeHasAnyActor(c)) {
            crossActor = true;
          } else if (beforeNode && (bActor >= 0 || !beforeInParent)) {
            crossActor = true;
          }
          if (crossActor) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor InsertChild denied');
          } else {
            const beforeIsPending = Boolean(
              gateBlocked && beforeNode && beforeNode.parentNode !== p && pendingDeferredInserts.size > 0 && isPendingInsertInto(expectedActorIdx, b, pid)
            );
            const insertIntoLive = gateBlocked && p.isConnected && (
              beforeIsPending
              || isLiveRegionEl(p)
              || (c.nodeType === 1 && subtreeHasLiveRegion(c))
            );
            if (!insertIntoLive) {
              if (pendingDeferredInserts.size > 0) {
                cancelPendingDeferredInsert(expectedActorIdx, cid);
              }
              const prevPid = nodeParent.get(cid);
              if (prevPid !== undefined && prevPid !== pid) {
                const prevSiblings = nodeChildren.get(prevPid);
                if (prevSiblings) {
                  prevSiblings.delete(cid);
                  if (prevSiblings.size === 0) nodeChildren.delete(prevPid);
                }
                if (pendingLogicalOrder.size > 0) {
                  removeNodeFromLogicalOrder(pendingInsertKey(expectedActorIdx, prevPid), c);
                }
              }
              nodeParent.set(cid, pid);
              let childSet = nodeChildren.get(pid);
              if (!childSet) {
                childSet = new Set();
                nodeChildren.set(pid, childSet);
              }
              childSet.add(cid);
              p.insertBefore(c, beforeNode);
              if (pendingLogicalOrder.size > 0) {
                const immPKey = pendingInsertKey(expectedActorIdx, pid);
                const immOrder = pendingLogicalOrder.get(immPKey);
                if (immOrder) {
                  const oldIdx = immOrder.indexOf(c);
                  if (oldIdx >= 0) immOrder.splice(oldIdx, 1);
                  const bIdx = beforeNode ? immOrder.indexOf(beforeNode) : -1;
                  if (bIdx >= 0) immOrder.splice(bIdx, 0, c);
                  else immOrder.push(c);
                }
              }
              if (pActor >= 0) {
                if (!skipStamp) {
                  stampSubtreeActor(c, pActor);
                  if (isPureFreshChild && !p.isConnected) c._pureActor = pActor;
                }
              }
              if (!isPureFreshChild) {
                clearPureAncestors(p);
              } else if (p.isConnected || p._pureActor === undefined || p._pureActor !== c._pureActor) {
                delete c._pureActor;
              }
              if (p.tagName === 'SELECT' && p._pv !== undefined) syncSelectValue(p, p._pv);
            } else {
              const pKey = pendingInsertKey(expectedActorIdx, pid);
              const cKey = pendingInsertKey(expectedActorIdx, cid);
              const prevRec = pendingDeferredInserts.get(cKey);
              const wasDetached = prevRec ? prevRec.wasDetached : (c.parentNode === null);
              let order = pendingLogicalOrder.get(pKey);
              if (!order) {
                const curPhys = Array.from(p.childNodes);
                if (curPhys.length + 1 > MAX_PENDING_DEFERRED_NODES) {
                  recordError('budget', `PENDING_DEFERRED_INSERT_LIMIT: parent exceeds ${MAX_PENDING_DEFERRED_NODES} children`);
                  continue;
                }
                order = curPhys;
              } else if (!order.includes(c) && order.length + 1 > MAX_PENDING_DEFERRED_NODES) {
                recordError('budget', `PENDING_DEFERRED_INSERT_LIMIT: parent exceeds ${MAX_PENDING_DEFERRED_NODES} children`);
                continue;
              }
              if (beforeNode && !order.includes(beforeNode)) {
                recordError('denied', 'InsertChild deferred anchor missing from logical parent order');
                continue;
              }
              const token = nextDeferredInsertToken++;
              const commitDeferredInsert = () => {
                const rec = pendingDeferredInserts.get(cKey);
                if (!rec || rec.token !== token) return;
                pendingDeferredInserts.delete(cKey);
                pendingDeferredNodes.delete(c);
                const pSet = pendingChildrenByParent.get(pKey);
                if (pSet) {
                  pSet.delete(cKey);
                  if (pSet.size === 0) pendingChildrenByParent.delete(pKey);
                }
                const liveOrder = pendingLogicalOrder.get(pKey);
                if (stats.disposed || nodes.get(pid) !== p || nodes.get(cid) !== c) {
                  if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
                  return;
                }
                if (c._isActorRoot || !canInsertIntoParent(p, expectedActorIdx)) {
                  if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
                  return;
                }
                const curPActor = nodeActorIdx(p);
                const curCActor = nodeActorIdx(c);
                if (expectedActorIdx !== null && (curPActor !== expectedActorIdx || curCActor !== expectedActorIdx)) {
                  if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
                  return;
                }
                if (curPActor >= 0) {
                  if ((curCActor >= 0 && curCActor !== curPActor) || subtreeHasForeignActor(c, curPActor)) {
                    if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
                    return;
                  }
                } else if (curCActor >= 0 || subtreeHasAnyActor(c)) {
                  if (liveOrder) removeNodeFromLogicalOrder(pKey, c);
                  return;
                }
                let resolvedBefore = null;
                if (liveOrder) {
                  const pos = liveOrder.indexOf(c);
                  if (pos >= 0) {
                    for (let j = pos + 1; j < liveOrder.length; j++) {
                      const cand = liveOrder[j];
                      if (cand && cand.parentNode === p && !pendingDeferredNodes.has(cand)) {
                        const candActor = nodeActorIdx(cand);
                        const candOk = (expectedActorIdx === null || candActor === expectedActorIdx)
                          && (curPActor >= 0 ? candActor === curPActor : candActor < 0);
                        if (candOk) {
                          resolvedBefore = cand;
                          break;
                        }
                      }
                    }
                  }
                }
                const prevPid = nodeParent.get(cid);
                if (prevPid !== undefined && prevPid !== pid) {
                  const prevSiblings = nodeChildren.get(prevPid);
                  if (prevSiblings) {
                    prevSiblings.delete(cid);
                    if (prevSiblings.size === 0) nodeChildren.delete(prevPid);
                  }
                }
                nodeParent.set(cid, pid);
                let childSet = nodeChildren.get(pid);
                if (!childSet) {
                  childSet = new Set();
                  nodeChildren.set(pid, childSet);
                }
                childSet.add(cid);
                p.insertBefore(c, resolvedBefore);
                if (curPActor >= 0) {
                  stampSubtreeActor(c, curPActor);
                }
                clearPureAncestors(p);
                delete c._pureActor;
                if (p.tagName === 'SELECT' && p._pv !== undefined) syncSelectValue(p, p._pv);
                if (!pendingChildrenByParent.has(pKey)) {
                  pendingLogicalOrder.delete(pKey);
                }
              };
              if (queueDeferredDomOp(expectedActorIdx, commitDeferredInsert)) {
                if (prevRec) {
                  const oldPSet = pendingChildrenByParent.get(prevRec.pKey);
                  if (oldPSet) {
                    oldPSet.delete(cKey);
                    if (oldPSet.size === 0) pendingChildrenByParent.delete(prevRec.pKey);
                  }
                  if (prevRec.pKey !== pKey) {
                    removeNodeFromLogicalOrder(prevRec.pKey, c);
                  }
                }
                pendingLogicalOrder.set(pKey, order);
                const oldIdx = order.indexOf(c);
                if (oldIdx >= 0) order.splice(oldIdx, 1);
                if (beforeNode) {
                  const bIdx = order.indexOf(beforeNode);
                  order.splice(bIdx >= 0 ? bIdx : order.length, 0, c);
                } else {
                  order.push(c);
                }
                let pSet = pendingChildrenByParent.get(pKey);
                if (!pSet) {
                  pSet = new Set();
                  pendingChildrenByParent.set(pKey, pSet);
                }
                pSet.add(cKey);
                pendingDeferredNodes.add(c);
                pendingDeferredInserts.set(cKey, {
                  actorIdx: expectedActorIdx,
                  pid,
                  pKey,
                  cid,
                  cKey,
                  node: c,
                  parent: p,
                  wasDetached,
                  token,
                });
              }
            }
          }
        }
      } else if (op === 9) {
        const id = r.u32(), n = nodes.get(id);
        if (n) {
          const nActor = nodeActorIdx(n);
          const pActor = n.parentNode ? nodeActorIdx(n.parentNode) : -1;
          const crossActor = Boolean(
            n._isActorRoot
            || (expectedActorIdx !== null && nActor !== expectedActorIdx)
            || (n.parentNode && ((expectedActorIdx !== null && pActor !== expectedActorIdx) || (nActor >= 0 && pActor >= 0 && nActor !== pActor)))
            || (n.isConnected
              ? (n.parentNode && (!isWithinAnyMountedRoot(n) || (nActor >= 0 && !isWithinActorRoots(nActor, n))))
              : !canMutatePatchNode(n, expectedActorIdx))
          );
          if (crossActor) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor RemoveNode denied');
          } else {
            const parentId = nodeParent.get(id);
            if (parentId !== undefined) {
              const siblings = nodeChildren.get(parentId);
              if (siblings) {
                siblings.delete(id);
                if (siblings.size === 0) nodeChildren.delete(parentId);
              }
              nodeParent.delete(id);
              if (pendingLogicalOrder.size > 0) {
                removeNodeFromLogicalOrder(pendingInsertKey(expectedActorIdx, parentId), n);
              }
            }
            if (n.parentNode) n.parentNode.removeChild(n);
            let removedPopover = false;
            const visitedRemove = new Set();
            const stack = [id];
            while (stack.length > 0) {
              const curId = stack.pop();
              if (visitedRemove.has(curId)) continue;
              visitedRemove.add(curId);
              if (pendingDeferredInserts.size > 0 || pendingChildrenByParent.size > 0) {
                cancelPendingDeferredInsert(expectedActorIdx, curId);
                const curParentKey = pendingInsertKey(expectedActorIdx, curId);
                const pendKids = pendingChildrenByParent.get(curParentKey);
                if (pendKids) {
                  const kidKeys = Array.from(pendKids);
                  pendingChildrenByParent.delete(curParentKey);
                  pendingLogicalOrder.delete(curParentKey);
                  for (let ki = 0; ki < kidKeys.length; ki++) {
                    const childKey = kidKeys[ki];
                    const childRec = pendingDeferredInserts.get(childKey);
                    if (!childRec) continue;
                    pendingDeferredInserts.delete(childKey);
                    pendingDeferredNodes.delete(childRec.node);
                    // Newly created detached children awaiting insertion into this removed
                    // parent are recursively torn down; existing mounted children awaiting
                    // relocation simply have their pending move cancelled, staying intact in
                    // their original parent with consistent nodeParent/nodeChildren.
                    if (childRec.wasDetached) {
                      stack.push(childRec.cid);
                    }
                  }
                }
              }
              const childrenSet = nodeChildren.get(curId);
              if (childrenSet) {
                for (const childId of childrenSet) stack.push(childId);
                nodeChildren.delete(curId);
              }
              nodeParent.delete(curId);
              const curNode = nodes.get(curId);
              const hv = hostViews.get(curId);
              if (hv) {
                try { hv.inst.dispose(); } catch {}
                hostViews.delete(curId);
              }
              if (deferredHostViewSyncs.length > 0) {
                for (let di = deferredHostViewSyncs.length - 1; di >= 0; di--) {
                  const dhv = deferredHostViewSyncs[di];
                  if (dhv[0] === curId && (expectedActorIdx === null || dhv[4] === expectedActorIdx)) {
                    deferredHostViewSyncs.splice(di, 1);
                  }
                }
              }
              const nListenerKeys = nodeListeners.get(curId);
              if (nListenerKeys) {
                for (const lKey of nListenerKeys) {
                  const sep = lKey.indexOf(':');
                  const evName = sep > 0 ? lKey.slice(sep + 1) : '';
                  const rec = listeners.get(lKey);
                  if (curNode && rec) removeDomListenerEntry(curNode, evName, rec);
                  listeners.delete(lKey);
                }
                nodeListeners.delete(curId);
              }
              if (pendingListeners.size > 0 || pendingCompositionEls.size > 0 || pendingAuxBindings.size > 0) {
                clearPendingListenersForNode(expectedActorIdx, curId);
              }
              if (curNode) {
                detachCompositionListeners(curNode);
                if (curNode._routeClickFn) {
                  try { curNode.removeEventListener('click', curNode._routeClickFn); } catch {}
                  delete curNode._routeClickFn;
                  delete curNode._routeClickBound;
                }
                if (curNode._externalClickFn) {
                  try { curNode.removeEventListener('click', curNode._externalClickFn); } catch {}
                  delete curNode._externalClickFn;
                  delete curNode._externalClickBound;
                }
                if (openPopovers.delete(curNode)) removedPopover = true;
              }
              nodes.delete(curId);
            }
            if (removedPopover) syncPopoverDismissListeners();
          }
        }
      } else if (op === 10) {
        const el = nodes.get(r.u32()), open = !!r.u8v(), modal = !!r.u8v();
        if (el && el.tagName === 'DIALOG') {
          const applyDialog = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SyncDialog denied');
              return;
            }
            if (el.open !== open) {
              if (open) {
                if (modal && document.activeElement && document.activeElement !== document.body && !el.contains(document.activeElement)) {
                  el._returnFocus = document.activeElement;
                }
                try { modal ? el.showModal() : el.show(); } catch {}
              } else {
                const hadFocus = el.contains(document.activeElement);
                const returnTarget = el._returnFocus || null;
                el._returnFocus = null;
                try { el.close(); } catch {}
                if (hadFocus && returnTarget && returnTarget.isConnected && typeof returnTarget.focus === 'function' && canMutateActorNode(returnTarget, expectedActorIdx)) {
                  try { returnTarget.focus({ preventScroll: true }); } catch {}
                }
              }
            }
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyDialog });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyDialog });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyDialog);
          else applyDialog();
        }
      } else if (op === 11) {
        const el = nodes.get(r.u32()), open = !!r.u8v();
        if (el && el.showPopover) {
          const applyPopover = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SyncPopover denied');
              return;
            }
            const ownerActor = nodeActorIdx(el);
            try {
              if (!el.hasAttribute('popover')) el.setAttribute('popover', 'manual');
              if (open) {
                el.style.removeProperty('display');
                if (!el.matches(':popover-open')) el.showPopover();
                positionAnchoredPopover(el);
                openPopovers.delete(el);
                openPopovers.add(el);
                syncPopoverDismissListeners();
              } else {
                const hadFocus = el.contains(document.activeElement);
                openPopovers.delete(el);
                syncPopoverDismissListeners();
                if (el.matches(':popover-open')) el.hidePopover();
                el.style.display = 'none';
                if (hadFocus && el.dataset.focusFallback) {
                  const fb = findActorElementById(ownerActor, el.dataset.focusFallback);
                  if (fb && nodeActorIdx(fb) === ownerActor && fb.focus) fb.focus({ preventScroll: true });
                }
              }
            } catch {}
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyPopover });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyPopover });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyPopover);
          else applyPopover();
        }
      } else if (op === 12) {
        const el = nodes.get(r.u32()), ps = !!r.u8v();
        if (el && el.focus) {
          const applyFocus = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor FocusNode denied');
              return;
            }
            el.focus({ preventScroll: ps });
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyFocus });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyFocus });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyFocus);
          else applyFocus();
        }
      } else if (op === 13) {
        pendingHostViews.push([r.u32(), r.str(), r.u32(), r.str()]);
      } else if (op === 16) {
        const rid = r.u32(), actorIdx = r.u32(), slotId = r.str(), name = r.str();
        const existingNode = nodes.get(rid);
        if (
          (expectedActorIdx !== null && actorIdx !== expectedActorIdx)
          || !SLOT_ID_RE.test(slotId)
          || slotOwners.get(slotId) !== actorIdx
          || !actorNameMatchesManifest(actorIdx, name)
        ) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountSlotRoot denied');
        } else if (existingNode) {
          if (!(hasActorRoot(actorIdx, existingNode) && existingNode._slotId === slotId)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor MountSlotRoot denied');
          }
        } else {
          let slotEl = hostSurfaceSlots.get(slotId) || layoutSlots.get(slotId) || null;
          if (!slotEl) {
            if (hostSurfaceSlots.size > 0) {
              stats.blockedAttacks += 1;
              recordError('denied', `SURFACE_MISSING: undeclared slot ${slotId}`);
            } else {
              slotEl = document.createElement('div');
              slotEl.setAttribute('data-wodget-slot', slotId);
              rootEl.appendChild(slotEl);
              layoutSlots.set(slotId, slotEl);
            }
          }
          if (slotEl) {
            if (
              slotEl._isActorRoot
              || (typeof slotEl._actorIdx === 'number' && slotEl._actorIdx !== actorIdx)
              || nestsWithAnyActorRoot(slotEl)
            ) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor MountSlotRoot denied');
            } else {
              slotEl._actorIdx = actorIdx;
              slotEl._isActorRoot = true;
              slotEl._slotId = slotId;
              slotEl.dataset.actorRoot = name;
              slotEl.dataset.compartment = name;
              slotEl.setAttribute('data-wodget-slot', slotId);
              if (config.profile === 'web-uix-1') slotEl.dataset.ifcActor = name;
              nodes.set(rid, slotEl);
              addActorRoot(actorIdx, slotEl);
            }
          }
        }
"#;

pub(super) const MOUNT_APPLY_AFTER_BIND_OPS_PREFIX: &str = r#"      }
    }
    } finally {
      activePendingDomSync = prevPendingDomSync;
    }
    for (const [el, fn] of pendingDomSync) {
      if (nodeActorIdx(el) >= 0) fn(el);
    }
    for (const [hid, hop, hlid, harg] of pendingHostViews) {
      const hEl = nodes.get(hid);
      const gateHolding = strictHydrationHold || isHydrationGateBlocked();
      const canSync = !hEl
        ? true
        : (!hEl._isActorRoot && (gateHolding ? canMutatePatchNode(hEl, expectedActorIdx) : canMutateActorNode(hEl, expectedActorIdx)));
      if (!canSync) {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
        continue;
      }
      const hActor = expectedActorIdx !== null ? expectedActorIdx : (hEl ? nodeActorIdx(hEl) : -1);
      if (gateHolding) {
        deferredHostViewSyncs.push([hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx]);
      } else {
        syncHostView(hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx);
      }
    }
    for (const runOp of pendingActorOps) {
      runOp();
    }
    const eCount = r.u32();
    const effects = [];
"#;

pub(super) const MOUNT_APPLY_EFFECTS_PER_ACTOR: &str = r#"    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        const ownerActor = (isPerActor && expectedActorIdx !== null) ? expectedActorIdx : rawActor;
        const id = isPerActor ? allocShellEffectId(ownerActor, rawId, opKind === 2) : rawId;
        effects.push({ k: 1, id, localId: rawId, actor: ownerActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        const id = (isPerActor && expectedActorIdx !== null) ? lookupShellEffectForCancel(expectedActorIdx, rawId) : rawId;
        effects.push({ k: 2, id, localId: rawId, actor: expectedActorIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        const id = (isPerActor && expectedActorIdx !== null) ? allocShellEffectId(expectedActorIdx, rawId, false) : rawId;
        effects.push({ k: 3, id, localId: rawId, actor: expectedActorIdx, ms });
      } else if (ek === 4) {
        const rawActor = r.u32(), capability = r.str(), store = r.str(), field = r.str(), valueJson = r.str();
        const ownerActor = (isPerActor && expectedActorIdx !== null) ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 4, actor: ownerActor, txId: 0, capability, store, field, valueJson });
        }
      } else if (ek === 5) {
        const rawActor = r.u32(), op = r.str(), hasWhen = r.u8v(), whenTag = hasWhen ? r.str() : null;
        const ownerActor = (isPerActor && expectedActorIdx !== null) ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 5, actor: ownerActor, op, hasWhen: Boolean(hasWhen), whenTag, isLate: false });
        }
      } else if (ek === 6) {
        const rawActor = r.u32(), txId = r.u32(), capability = r.str(), store = r.str(), field = r.str(), valueJson = r.str();
        const ownerActor = (isPerActor && expectedActorIdx !== null) ? expectedActorIdx : rawActor;
        if (suppressOutboundRelaysDepth === 0) {
          effects.push({ k: 4, actor: ownerActor, txId, capability, store, field, valueJson });
        }
      }
    }
"#;

pub(super) const MOUNT_APPLY_EFFECTS_LEGACY: &str = r#"    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: expectedActorIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: expectedActorIdx, ms });
      }
    }
"#;

pub(super) const MOUNT_APPLY_TELEMETRY_AND_DISPATCH: &str = r#"    const telKey = expectedActorIdx !== null ? expectedActorIdx : 0;
    const prevTel = actorTelemetryByIdx.get(telKey) || [0, 0, 0, 0, 0, 0, 0];
    const nextTel = [0, 0, 0, 0, 0, 0, 0];
    for (let i = 0; i < 7; i++) {
      nextTel[i] = r.u32();
      stats.telemetry[i] = nextTel[i];
    }
    actorTelemetryByIdx.set(telKey, nextTel);
    const renderDelta = nextTel[5] >= prevTel[5] ? (nextTel[5] - prevTel[5]) : nextTel[5];
    const commitDelta = nextTel[6] >= prevTel[6] ? (nextTel[6] - prevTel[6]) : nextTel[6];
    stats.frameApplyCount += 1;
    if (pCount > 0) stats.domCommitCount += 1;
    if (pCount > 0 || eCount > 0 || renderDelta > 0 || commitDelta > 0) stats.reconcileCount += 1;
    if (onFrameCommitHook) {
      try {
        onFrameCommitHook({
          actorIdx: expectedActorIdx,
          patchCount: pCount,
          effectCount: eCount,
          renderDelta,
          commitDelta,
          frameApplyCount: stats.frameApplyCount,
          domCommitCount: stats.domCommitCount,
          reconcileCount: stats.reconcileCount,
        });
      } catch {}
    }
    if (!deferEffects) {
      dispatchEffects(effects, triggerEvent);
    }
"#;

pub(super) const MOUNT_APPLY_RETURN_AND_WIRE: &str = r#"    return effects;
  }

  function buildCanonicalFetchRequest(urlStr, methodInput, hasBody, bodyBytes, headersObj, credentialsCode = 0, signal = undefined, route = null) {
    const rawInput = String(urlStr ?? '');
    const baseHref = (route && route.origin) ? route.origin : location.href;
    const methodCode = typeof methodInput === 'number'
      ? (Number.isInteger(methodInput) && methodInput >= 0 && methodInput <= 4 ? methodInput : 99)
      : (METHODS[String(methodInput || 'GET').toUpperCase()] ?? 99);
    const method = METHOD_NAMES[methodCode] || 'GET';
    const body = hasBody ? (bodyBytes || new Uint8Array(0)) : new Uint8Array(0);

    let invalidReason = null;
    const noFragQuery = rawInput.split('#')[0].split('?')[0];
    if (!rawInput || /[\u0000-\u001f\u007f\\]/.test(rawInput)) {
      invalidReason = 'invalid control character or backslash in URL';
    } else if (noFragQuery.startsWith('//')) {
      invalidReason = 'scheme-relative URL rejected';
    }

    let rawPath = noFragQuery;
    if (!invalidReason) {
      const schemeMatch = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.exec(noFragQuery);
      if (schemeMatch) {
        const pathStart = noFragQuery.indexOf('/', schemeMatch[0].length);
        const rawAuthority = pathStart === -1
          ? noFragQuery.slice(schemeMatch[0].length)
          : noFragQuery.slice(schemeMatch[0].length, pathStart);
        if (rawAuthority.includes('@')) {
          invalidReason = 'userinfo not permitted in fetch URL';
        }
        rawPath = pathStart === -1 ? '/' : noFragQuery.slice(pathStart);
      }
    }

    let parsed = null;
    if (!invalidReason) {
      try { parsed = new URL(rawInput, baseHref); } catch {
        invalidReason = 'malformed URL';
      }
    }
    if (!invalidReason && parsed && parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      invalidReason = 'disallowed URL protocol';
    }
    if (!invalidReason && parsed && (parsed.username || parsed.password)) {
      invalidReason = 'userinfo not permitted in fetch URL';
    }

    let segs = [];
    if (!invalidReason) {
      if (rawPath === '' || rawPath === '/') {
        segs = [];
      } else {
        const trimmed = rawPath.startsWith('/') ? rawPath.slice(1) : rawPath;
        segs = trimmed.split('/');
        for (const s of segs) {
          if (s === '' || s === '.' || s === '..' || s.includes('\\') || s.includes('%')) {
            invalidReason = 'empty, dot, percent, or backslash path segment rejected';
            break;
          }
        }
      }
    }
    if (!invalidReason && parsed) {
      const parsedSegs = parsed.pathname === '/' ? [] : parsed.pathname.slice(1).split('/');
      if (
        parsedSegs.length !== segs.length
        || parsedSegs.some((s, i) => !s || s === '.' || s === '..' || s !== segs[i])
      ) {
        invalidReason = 'normalized URL path diverged from raw path segments';
      }
    }

    const fields = [];
    let idx = 0;
    for (const s of segs) {
      fields.push({ name: idx++, channel: 0, value: enc.encode(s) });
    }
    if (parsed) {
      for (const [qk, qv] of parsed.searchParams.entries()) {
        fields.push({ name: idx++, channel: 1, value: enc.encode(qk) });
        fields.push({ name: idx++, channel: 1, value: enc.encode(qv) });
      }
    }
    const headers = Object.create(null);
    if (headersObj) {
      const entries = headersObj instanceof Headers
        ? Array.from(headersObj.entries())
        : (Array.isArray(headersObj) ? headersObj : Object.entries(headersObj));
      for (const [hk, hv] of entries) {
        const lk = String(hk).toLowerCase();
        const sv = String(hv);
        fields.push({ name: idx++, channel: 2, value: enc.encode(lk) });
        fields.push({ name: idx++, channel: 2, value: enc.encode(sv) });
        headers[lk] = sv;
      }
    }

    const approvedOrigin = (route && route.origin) ? route.origin : location.origin;
    let originId = (!invalidReason && parsed) ? resolveOriginId(parsed.origin, route) : ORIGIN_NONE;
    if (!invalidReason && parsed && route && route.origin && parsed.origin !== approvedOrigin) {
      originId = ORIGIN_NONE;
      invalidReason = `origin ${parsed.origin} does not match approved origin ${approvedOrigin}`;
    }

    const wireReq = {
      origin: invalidReason ? ORIGIN_NONE : originId,
      method: methodCode,
      credentials: Number(credentialsCode) & 0xff,
      fields,
      hasBody: Boolean(hasBody),
      body,
    };
    const canonicalUrl = parsed ? parsed.href : '';
    const init = {
      method,
      headers,
      body: wireReq.hasBody ? wireReq.body : undefined,
      credentials: wireReq.credentials === 1 ? 'same-origin' : 'omit',
      redirect: 'error',
      signal,
    };
    return { wireReq, url: canonicalUrl, init, invalidReason };
  }

  function buildWireReq(urlStr, methodStr, hasBody, bodyBytes, headersObj) {
    return buildCanonicalFetchRequest(urlStr, methodStr, hasBody, bodyBytes, headersObj).wireReq;
  }
"#;

pub(super) const MOUNT_HOST_OP_OPEN: &str = r#"
  // ---- Built-In Browser Host Operations ----
  async function runHostOp(ef, hostOp, triggerEvent = null) {
    const adapter = hostOp.adapter;
    const cfg = hostOp.configuration || {};
    let arg = null;
    try { arg = JSON.parse(ef.body || 'null'); } catch {}
    if (adapter === 'focus') {
      const t = arg && arg.target;
      const el = resolveActorTargetElement(ef.actor, t);
      if (el && nodeActorIdx(el) === ef.actor && el.focus) {
        el.focus({ preventScroll: Boolean(arg && arg.prevent_scroll) });
        deliverJson(ef.id, { tag: 'Ok', value: 'focused' });
      } else {
        deliverJson(ef.id, { tag: 'Ok', value: 'not_mounted' });
      }
      return;
    }
    if (adapter === 'scroll_to') {
      const t = arg && arg.target;
      const el = resolveActorTargetElement(ef.actor, t);
      const behavior = arg && arg.behavior === 'smooth' ? 'smooth' : 'auto';
      const block = arg && ['start', 'center', 'end', 'nearest'].includes(arg.block) ? arg.block : 'nearest';
      const canScroll = Boolean(el && nodeActorIdx(el) === ef.actor && el.scrollIntoView);
      if (canScroll) el.scrollIntoView({ behavior, block });
      deliverJson(ef.id, { tag: 'Ok', value: canScroll ? 'applied' : 'not_mounted' });
      return;
    }
"#;

pub(super) const MOUNT_HOST_OP_CLOSE: &str = r#"
    deliverError(ef.id, 'unsupported', `unknown host adapter ${adapter}`);
  }
"#;

pub(super) const MOUNT_RUN_EFFECT_OPEN: &str = r#"
  async function runEffect(ef, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (ef.k === 2) {
"#;

pub(super) const MOUNT_RUN_EFFECT_MID: &str = r#"      cancelBrokerEffect(ef.id);
      const c = inFlightCtrl.get(ef.id); if (c) { c.abort(); inFlightCtrl.delete(ef.id); }
      const t = timers.get(ef.id); if (t) { clearTimeout(t); timers.delete(ef.id); }
      releaseShellEffect(ef.id);
      return;
    }
    if (ef.k === 3) {
      timers.set(ef.id, setTimeout(() => { timers.delete(ef.id); deliverJson(ef.id, 'null'); }, ef.ms));
      return;
    }
"#;

pub(super) const MOUNT_RUN_EFFECT_RELAY_DISPATCH: &str = r#"    if (ef.k === 4 || ef.k === 5) {
      enqueueRelayIntent(ef);
      drainRelayQueue();
      return;
    }
"#;

pub(super) const MOUNT_RUN_EFFECT_HOST_OP: &str = r#"    const hostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    if (hostOp) {
      const hostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
      if (!hostOpAllowed) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'host operation denied for actor');
        return;
      }
      await runHostOp(ef, hostOp, triggerEvent);
      return;
    }
"#;

pub(super) const MOUNT_RUN_EFFECT_CLOSE: &str = r#"  }
"#;

pub(super) const MOUNT_PROBES: &str = r#"
  function runAmbient() {
    const w = new BW(32);
    w.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 });
    w.u8(9);
    const r = brokerStep(w);
    const denied = r.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }

  function testUnauthorizedFetch(path = '/admin/secret') {
    const entry = hasExplicitGrants ? actorGrantsList[0] : (actorGrantsList[0] || routes[0]);
    if (!entry) return { ...runAmbient(), path };
    const actorId = entry.grant ? entry.grant.actor : ACTOR_ID;
    const opened = brokerOpenCall(actorId, entry);
    if (!opened.ok) { stats.blockedAttacks += 1; return { denied: true, path, observation: 'Denied', brokerUs: opened.us }; }
    const issued = brokerIssue(opened, buildWireReq(path, 'GET', false, new Uint8Array(0), {}));
    brokerCancel(opened);
    const denied = !issued.ok && issued.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, path, observation: denied ? 'Denied' : 'Other', brokerUs: issued.us };
  }

  function testCrossActorCall(actorId, opName) {
    const target = actorGrantsList.find((g) => g.operation === opName && g.actor !== actorId);
    if (!target) return { denied: true, observation: 'Denied', brokerUs: 0 };
    const opened = brokerOpenCall(actorId, target);
    if (opened.ok) { try { brokerCancel(opened); } catch {} }
    const denied = !opened.ok && opened.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: opened.us };
  }

  function testReplayAttack() {
    if (!lastDisp) return runAmbient();
    const w = new BW(256);
    w.owner(lastDisp.adapter);
    w.u8(2);
    w.u32(lastDisp.handle);
    w.u32(lastDisp.inv);
    w.u32(lastDisp.declaredSlot);
    w.u32(lastDisp.approvedSlot);
    w.req(lastDisp.wireReq);
    const r = brokerStep(w);
    const denied = r.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }
"#;

pub(super) const MOUNT_BOOT_HELPERS_PER_ACTOR: &str = r#"
  function loadActorSlotProgram(slot) {
    if ((slot.capFlags & CAP_NEEDS_WIR) !== 0) {
      if (!slot.wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (slot.usesSharedWir) {
        if (typeof slot.ex.actor_load_program_for_actor !== 'function') {
          const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: actor_load_program_for_actor export unavailable');
          err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
          throw err;
        }
        if (callWasmWithArg(slot.ex, 'actor', 'actor_load_program_for_actor', slot.wirBytes, slot.idx).rc < 0) {
          throw new Error('actor_load_program_for_actor failed');
        }
      } else {
        if (callWasm(slot.ex, 'actor', 'actor_load_program', slot.wirBytes).rc < 0) {
          throw new Error('actor_load_program failed');
        }
        if (typeof slot.ex.actor_bind_isolated_actor === 'function') {
          const nameBytes = enc.encode(String(slot.name ?? ''));
          const p = slot.ex.actor_input_ptr(nameBytes.length) >>> 0;
          if (nameBytes.length > 0 && p === 0) {
            const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: actor_input_ptr(${nameBytes.length}) failed`);
            err.code = 'budget';
            throw err;
          }
          if (nameBytes.length > 0) {
            new Uint8Array(slot.ex.memory.buffer, p, nameBytes.length).set(nameBytes);
          }
          const bindRc = slot.ex.actor_bind_isolated_actor(slot.idx >>> 0, nameBytes.length >>> 0);
          if (bindRc !== 0) {
            const err = new Error(`ACTOR_SLICE_BINDING_MISMATCH: actor_bind_isolated_actor failed for actor ${slot.idx} (${slot.name}) with rc=${bindRc}`);
            err.code = 'ACTOR_SLICE_BINDING_MISMATCH';
            throw err;
          }
        } else if (explicitPerActor) {
          const err = new Error(`RUNTIME_INCOMPATIBLE: actor_bind_isolated_actor export required in per_actor isolation for actor ${slot.name}`);
          err.code = 'RUNTIME_INCOMPATIBLE';
          throw err;
        } else if (typeof slot.ex.actor_set_isolated_actor === 'function') {
          if (slot.ex.actor_set_isolated_actor(slot.idx >>> 0) < 0) {
            throw new Error('actor_set_isolated_actor failed');
          }
        } else if (actorSlots.length > 1) {
          const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: actor_set_isolated_actor export unavailable');
          err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
          throw err;
        }
      }
    }
  }

  function loadActorProgramIfNeeded() {
    if (isPerActor) {
      for (const slot of actorSlots) loadActorSlotProgram(slot);
      return;
    }
    if ((capFlags & 1) !== 0) {
      if (!wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (callWasm(actorEx, 'actor', 'actor_load_program', wirBytes).rc < 0) {
        throw new Error('actor_load_program failed');
      }
    }
  }

  function resolveDomPrefix(preferredPrefix) {
    return (typeof preferredPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(preferredPrefix))
      ? preferredPrefix
      : (typeof hostEnv.domPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(hostEnv.domPrefix))
        ? hostEnv.domPrefix
        : (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

  function setActorSlotDomPrefix(slot, domPrefix) {
    const prefixBytes = enc.encode(domPrefix);
    if (typeof slot.ex.actor_set_dom_prefix === 'function') {
      if (callWasm(slot.ex, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
  }

  function setActorDomPrefix(preferredPrefix) {
    const domPrefix = resolveDomPrefix(preferredPrefix);
    if (isPerActor) {
      for (const slot of actorSlots) setActorSlotDomPrefix(slot, domPrefix);
      return domPrefix;
    }
    const prefixBytes = enc.encode(domPrefix);
    if (typeof actorEx.actor_set_dom_prefix === 'function') {
      if (callWasm(actorEx, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
    return domPrefix;
  }

  function mountLayoutSkeletonIfNeeded() {
    if (!hostSurfaceSlots.size && Array.isArray(config.layout_tree) && config.layout_tree.length > 0) {
      rootEl.replaceChildren(buildLayoutSkeleton(config.layout_tree));
    }
  }

  function mountCsrFresh() {
    mountLayoutSkeletonIfNeeded();
    if (declaredIsolation === 'not_applicable') {
      wirBytes = null;
      return;
    }
    loadActorProgramIfNeeded();
    setActorDomPrefix(null);
    if (isPerActor) {
      for (const slot of actorSlots) {
        const mountRes = callWasm(slot.ex, 'actor', 'actor_mount', null);
        if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc} for actor ${slot.name}`);
        applyFrameForActor(slot.idx, mountRes.out, null, false, false);
        slot.wirBytes = null;
      }
      wirBytes = null;
      return;
    }
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc}`);
    applyFrame(mountRes.out, null, false, (actorModuleRefs && actorModuleRefs.length === 1) ? primaryActorModRef.actor_idx : null);
    wirBytes = null;
  }

  initDeclaredSurfaces();
"#;

pub(super) const MOUNT_BOOT_HELPERS_LEGACY: &str = r#"
  function loadActorProgramIfNeeded() {
    if ((capFlags & 1) !== 0) {
      if (!wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (callWasm(actorEx, 'actor', 'actor_load_program', wirBytes).rc < 0) {
        throw new Error('actor_load_program failed');
      }
    }
  }

  function resolveDomPrefix(preferredPrefix) {
    return (typeof preferredPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(preferredPrefix))
      ? preferredPrefix
      : (typeof hostEnv.domPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(hostEnv.domPrefix))
        ? hostEnv.domPrefix
        : (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

  function setActorDomPrefix(preferredPrefix) {
    const domPrefix = resolveDomPrefix(preferredPrefix);
    const prefixBytes = enc.encode(domPrefix);
    if (typeof actorEx.actor_set_dom_prefix === 'function') {
      if (callWasm(actorEx, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
    return domPrefix;
  }

  function mountLayoutSkeletonIfNeeded() {
    if (!hostSurfaceSlots.size && Array.isArray(config.layout_tree) && config.layout_tree.length > 0) {
      rootEl.replaceChildren(buildLayoutSkeleton(config.layout_tree));
    }
  }

  function mountCsrFresh() {
    mountLayoutSkeletonIfNeeded();
    if (declaredIsolation === 'not_applicable') {
      wirBytes = null;
      return;
    }
    loadActorProgramIfNeeded();
    setActorDomPrefix(null);
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc}`);
    applyFrame(mountRes.out, null, false, (actorModuleRefs && actorModuleRefs.length === 1) ? primaryActorModRef.actor_idx : null);
    wirBytes = null;
  }

  initDeclaredSurfaces();
"#;

pub(super) const MOUNT_READY_AND_UNMOUNT_OPEN_PER_ACTOR: &str = r#"  stats.ready = true;

  function clearMountReferences() {
    for (let i = 0; i < actorSlots.length; i++) {
      const slot = actorSlots[i];
      if (!slot) continue;
      slot.ex = null;
      slot.mem = null;
      slot.mod = null;
      slot.wirBytes = null;
      slot.nodes.clear();
      slot.nodeChildren.clear();
      slot.nodeParent.clear();
      slot.listeners.clear();
      slot.nodeListeners.clear();
      slot.hostViews.clear();
      slot.localToShellEffect.clear();
    }
    actorSlots.length = 0;
    actorEx = null;
    aMem = null;
    brokerEx = null;
    bMem = null;
    actorLoaded = null;
    brokerLoaded = null;
    wirBytes = null;
    lastDisp = null;
    activeNativeEvent = null;
    disposeOnMountError = null;
    actorTelemetryByIdx.clear();
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
    relayQueryIdToName.clear();
    relayStoreIdToName.clear();
    approvedReaderStores.clear();
  }

  function unmount() {
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try { discardStrictHydrationHold(); } catch {}
    try {
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }
    } catch {}
    try { shellDomAbort.abort(); } catch {}
    for (const effectId of Array.from(liveBrokerCalls.keys())) { try { cancelBrokerEffect(effectId); } catch {} }
    liveBrokerCalls.clear();
    if (isPerActor) {
      for (const slot of actorSlots) {
        for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
        slot.hostViews.clear();
      }
    }
    for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    hostViews.clear();
    if (isPerActor) {
      for (const slot of actorSlots) {
        try { removeAllDomListeners(slot.nodes, slot.listeners); } catch {}
        if (preserveDomOnUnmount) { try { clearNodeShellProps(slot.nodes); } catch {} }
        if (slot.ex && typeof slot.ex.actor_dispose === 'function') try { slot.ex.actor_dispose(); } catch {}
        try { brokerResetActorDom(slot.idx); } catch {}
        try { brokerRetireActor(slot.idx); } catch {}
        slot.nodes.clear();
        slot.nodeChildren.clear();
        slot.nodeParent.clear();
        slot.listeners.clear();
        slot.nodeListeners.clear();
        slot.localToShellEffect.clear();
        slot.wirBytes = null;
      }
      wirBytes = null;
      shellEffectMeta.clear();
      resetRelayQueue();
      pendingNonRelayEffects.length = 0;
      pendingNonRelayHead = 0;
      pendingNonRelayById.clear();
      declaredWriteSlotMap.clear();
      approvedWriteSlotMap.clear();
      liveStoreSnapshots.clear();
    } else {
      wirBytes = null;
      if (actorEx && typeof actorEx.actor_dispose === 'function') try { actorEx.actor_dispose(); } catch {}
      try { brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL); } catch {}
    }
    try { brokerDispose(); } catch {}
    actorApiSlots.clear();
"#;

pub(super) const MOUNT_READY_AND_UNMOUNT_OPEN_LEGACY: &str = r#"  stats.ready = true;

  function clearMountReferences() {
    actorEx = null;
    aMem = null;
    brokerEx = null;
    bMem = null;
    actorLoaded = null;
    brokerLoaded = null;
    wirBytes = null;
    lastDisp = null;
    activeNativeEvent = null;
    disposeOnMountError = null;
    actorTelemetryByIdx.clear();
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
  }

  function unmount() {
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try { discardStrictHydrationHold(); } catch {}
    try {
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }
    } catch {}
    try { shellDomAbort.abort(); } catch {}
    for (const effectId of Array.from(liveBrokerCalls.keys())) { try { cancelBrokerEffect(effectId); } catch {} }
    liveBrokerCalls.clear();
    for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    hostViews.clear();
    if (actorEx && typeof actorEx.actor_dispose === 'function') try { actorEx.actor_dispose(); } catch {}
    try { brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL); } catch {}
    wirBytes = null;
    try { brokerDispose(); } catch {}
    actorApiSlots.clear();
"#;

pub(super) const MOUNT_UNMOUNT_CLOSE_PREFIX: &str = r#"    for (const c of inFlightCtrl.values()) { try { c.abort(); } catch {} }
    inFlightCtrl.clear();
    stats.inFlight = 0;
    for (const t of timers.values()) { try { clearTimeout(t); } catch {} }
    timers.clear();
    openPopovers.clear();
    syncPopoverDismissListeners();
    try { removeAllDomListeners(nodes, listeners); } catch {}
    if (preserveDomOnUnmount) {
      try { clearNodeShellProps(nodes); } catch {}
      for (let i = strictHydrateCommentSwaps.length - 1; i >= 0; i--) {
        const swap = strictHydrateCommentSwaps[i];
        try {
          if (swap && swap.tn && swap.tn.parentNode === swap.parent) {
            swap.parent.replaceChild(swap.comment, swap.tn);
          }
        } catch {}
      }
      for (let i = strictSwapRollbacks.length - 1; i >= 0; i--) {
        const sb = strictSwapRollbacks[i];
        try {
          if (sb && sb.slot && Array.isArray(sb.prevNodes)) {
            sb.slot.replaceChildren(...sb.prevNodes);
          }
          if (sb && sb.tplClone && sb.tplParent) {
            if (sb.tplNext && sb.tplNext.parentNode === sb.tplParent) {
              sb.tplParent.insertBefore(sb.tplClone, sb.tplNext);
            } else {
              sb.tplParent.appendChild(sb.tplClone);
            }
          }
          if (sb && sb.meta && sb.metaParent) {
            if (sb.metaNext && sb.metaNext.parentNode === sb.metaParent) {
              sb.metaParent.insertBefore(sb.meta, sb.metaNext);
            } else {
              sb.metaParent.appendChild(sb.meta);
            }
          }
        } catch {}
      }
    }
    strictHydrateCommentSwaps.length = 0;
    strictSwapRollbacks.length = 0;
    if (!preserveDomOnUnmount) {
      try { rootEl.replaceChildren(); } catch {}
    }
    try { clearHostSurfaceElements(true, preserveDomOnUnmount); } catch {}
    nodes.clear();
    nodeChildren.clear();
    nodeParent.clear();
    actorRoots.clear();
    layoutSlots.clear();
    hostSurfaceSlots.clear();
    hostSurfaceElements.clear();
    slotOwners.clear();
    listeners.clear();
    nodeListeners.clear();
    discardAllPendingListeners();
    mountedRoots.delete(rootEl);
    try {
      finalDisposedStats = cloneDetachedStats(buildStatsSnapshot(true));
    } catch {
      finalDisposedStats = cloneDetachedStats(null);
    }
    clearMountReferences();
  }

  function buildStatsSnapshot(isDisposedSnapshot = false) {
    return {
      ...stats,
      compiledActorJsBytes: 0,
      sesJsBytes: 0,
"#;

pub(super) const MOUNT_GET_STATS_ACTOR_MEM_PER_ACTOR: &str = r#"      actorMemoryBytes: isDisposedSnapshot
        ? 0
        : (isPerActor
          ? actorSlots.reduce((sum, s) => sum + (s.mem ? s.mem.buffer.byteLength : 0), 0)
          : (aMem ? aMem.buffer.byteLength : 0)),
      ...(() => {
        let vdomLive = 0, actSum = 0, renSum = 0, comSum = 0;
        if (actorTelemetryByIdx.size > 0) {
          for (const t of actorTelemetryByIdx.values()) {
            vdomLive += t[0];
            actSum += t[4];
            renSum += t[5];
            comSum += t[6];
          }
        } else {
          vdomLive = stats.telemetry[0];
          actSum = stats.telemetry[4];
          renSum = stats.telemetry[5];
          comSum = stats.telemetry[6];
        }
        let localToShellTotal = 0;
        let persistentEffectMappings = 0;
        let terminalEffectMappings = 0;
        let orphanedLocalMappings = 0;
        if (!isDisposedSnapshot) {
          if (isPerActor) {
            for (const [sid, meta] of shellEffectMeta.entries()) {
              const isPersistentOrLive = Boolean(
                (meta && (meta.persistent || meta.stream))
                || liveBrokerCalls.has(sid)
                || inFlightCtrl.has(sid)
                || timers.has(sid)
                || (typeof historyWatchers !== 'undefined' && historyWatchers.has(sid))
              );
              if (isPersistentOrLive) persistentEffectMappings += 1;
              else terminalEffectMappings += 1;
            }
            for (const s of actorSlots) {
              localToShellTotal += s.localToShellEffect.size;
              for (const sid of s.localToShellEffect.values()) {
                if (!shellEffectMeta.has(sid)) {
                  orphanedLocalMappings += 1;
                  terminalEffectMappings += 1;
                }
              }
            }
          } else {
            persistentEffectMappings = liveBrokerCalls.size + inFlightCtrl.size + timers.size;
          }
        }
        return {
          vdomNodesLive: isDisposedSnapshot ? 0 : vdomLive,
          actionsTotal: actSum,
          rendersTotal: renSum,
          stateCommitsTotal: comSum,
          trackedNodes: isDisposedSnapshot ? 0 : (isPerActor ? actorSlots.reduce((sum, s) => sum + s.nodes.size, 0) : nodes.size),
          trackedListeners: isDisposedSnapshot ? 0 : (isPerActor ? actorSlots.reduce((sum, s) => sum + s.listeners.size, 0) : listeners.size),
          trackedHostViews: isDisposedSnapshot ? 0 : (isPerActor ? actorSlots.reduce((sum, s) => sum + s.hostViews.size, 0) : hostViews.size),
          activeEffectMappings: isDisposedSnapshot ? 0 : (isPerActor ? shellEffectMeta.size : persistentEffectMappings),
          localToShellMappings: localToShellTotal,
          persistentEffectMappings,
          terminalEffectMappings,
          orphanedLocalMappings,
        };
      })(),
"#;

pub(super) const MOUNT_GET_STATS_ACTOR_MEM_LEGACY: &str = r#"      actorMemoryBytes: isDisposedSnapshot ? 0 : (aMem ? aMem.buffer.byteLength : 0),
      vdomNodesLive: isDisposedSnapshot ? 0 : stats.telemetry[0],
      actionsTotal: stats.telemetry[4],
      rendersTotal: stats.telemetry[5],
      stateCommitsTotal: stats.telemetry[6],
      trackedNodes: isDisposedSnapshot ? 0 : nodes.size,
      trackedListeners: isDisposedSnapshot ? 0 : listeners.size,
      trackedHostViews: isDisposedSnapshot ? 0 : hostViews.size,
      activeEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      localToShellMappings: 0,
      persistentEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      terminalEffectMappings: 0,
      orphanedLocalMappings: 0,
"#;

pub(super) const MOUNT_UNMOUNT_CLOSE_SUFFIX: &str = r#"      brokerMemoryBytes: isDisposedSnapshot ? 0 : (bMem ? bMem.buffer.byteLength : 0),
      liveBrokerCalls: isDisposedSnapshot ? 0 : liveBrokerCalls.size,
      inFlightRequests: isDisposedSnapshot ? 0 : inFlightCtrl.size,
      activeTimers: isDisposedSnapshot ? 0 : timers.size,
      stagedListeners: isDisposedSnapshot ? 0 : (pendingListeners.size + pendingCompositionEls.size + pendingAuxBindings.size),
      strictPendingEvents: isDisposedSnapshot ? 0 : pendingStrictEvents.length,
      strictPendingBytes: isDisposedSnapshot ? 0 : pendingStrictBytes,
    };
  }

  preserveDomOnUnmount = false;
  mountCommitted = true;
  disposeOnMountError = null;
  return createDetachedAppHandle({
    dispose: unmount,
    snapshotDisposedStats: () => finalDisposedStats || cloneDetachedStats(buildStatsSnapshot(true)),
    getStats: () => buildStatsSnapshot(false),
    testUnauthorizedFetch,
    testCrossActorCall,
    testReplayAttack,
    testAmbientAttack: runAmbient,
  });
  } catch (mountErr) {
    mountAborted = true;
    if (!mountCommitted) {
      if (disposeOnMountError) {
        try { disposeOnMountError(); } catch {}
      }
      disposeOnMountError = null;
      mountedRoots.delete(rootEl);
    }
    throw mountErr;
  }
}

// Standalone auto-boot when loaded by index.html with data-wodget-autostart="true".
if (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset.wodgetAutostart === 'true') {
  const manifestUrl = document.documentElement.dataset.wodgetManifest || './manifest.json';
  const root = document.getElementById('app');
  if (root) {
    mount(root, { config: manifestUrl, disableAmbientFetch: true })
      .then((handle) => {
        document.documentElement.dataset.ready = 'true';
        globalThis.__WODGET_WASM__ = handle;
      })
      .catch((err) => {
        document.documentElement.dataset.ready = 'false';
        root.textContent = `Wodget WASM mount error: ${String(err && err.message || err)}`;
      });
  }
}
"#;

// Wodget First-Class WebAssembly Target — Ultra-Thin DOM Shell (ES Module).
// ZERO compiled actor JS, ZERO ses.js, ZERO eval/Function/innerHTML.

const snapshottedFetch = globalThis.fetch.bind(globalThis);
const enc = new TextEncoder();
const dec = new TextDecoder();
const decFatal = new TextDecoder('utf-8', { fatal: true });
const mountedRoots = new WeakSet();

// Keep public diagnostics stable across immediate, staged and shared mounts.
function shellFailure(code, detail) {
  const err = new Error(code + ': ' + detail);
  err.code = code;
  throw err;
}
function rejectIsolation(detail) { shellFailure('ACTOR_ISOLATION_MISMATCH', detail); }
function incompatibleRuntime(detail) { shellFailure('RUNTIME_INCOMPATIBLE', detail); }
function invalidActorModule(detail) { shellFailure('INVALID_ACTOR_MODULES', detail); }
function actorDigestMismatch(detail) { shellFailure('ACTOR_MODULE_DIGEST_MISMATCH', detail); }
function invalidSurface(detail) { shellFailure('SURFACE_INVALID', detail); }
function conflictingSurface(detail) { shellFailure('SURFACE_CONFLICT', detail); }
function missingSurface(detail) { shellFailure('SURFACE_MISSING', detail); }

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
const TRANSPORT_ABI_VERSION = 1;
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
  bytes() { const n = this.u32(); const b = this.u8.slice(this.o, this.o + n); this.o += n; return b; }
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
  // TypedArray.set needs a view. ArrayBuffer itself has no indexed elements.
  copy.set(rawBytes instanceof ArrayBuffer ? new Uint8Array(rawBytes) : rawBytes);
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


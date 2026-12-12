//! Ultra-thin ES module DOM shell (`dom-shell.mjs`) for Wodget's first-class
//! WebAssembly target.
//!
//! Exports `mount(rootEl, hostEnv)` supporting intermixed:
//! 1. Injected WASM capabilities (`kind: "wasm"`, State-Machine ABI v1, verified
//!    SHA-256 digest + `WebAssembly.Module.imports` whitelist + fresh per-invocation
//!    instantiation + `fetch_broker_wasm.wasm` mediation)
//! 2. Injected JS capabilities (`kind: "js"`, frozen data-only args + one-shot
//!    broker-mediated `ctx.transport.fetch` + `broker_check_data` data-only return
//!    verification)
//! 3. Built-in direct brokered fetch for standalone fixture apps.
//!
//! Contains ZERO `app.js`, ZERO `ses.js`, ZERO `eval`/`Function`/`innerHTML`.

/// Returns the deterministic ES module source for `dom-shell.mjs`.
pub fn emit() -> String {
    DOM_SHELL_MJS.to_owned()
}

pub const DOM_SHELL_MJS: &str = r#"// Wodget First-Class WebAssembly Target — Ultra-Thin DOM Shell (ES Module).
// ZERO compiled actor JS, ZERO ses.js, ZERO eval/Function/innerHTML.

const snapshottedFetch = globalThis.fetch.bind(globalThis);
const enc = new TextEncoder();
const dec = new TextDecoder();

const WFRM = 0x5746524d;
const SVG_NS = 'http://www.w3.org/2000/svg';
const ORIGIN_SAME = 1;
const ORIGIN_OTHER = 2;
const ACTOR_ID = 1;
const WORK_LIMIT = 500_000;
const DATA_CHECK_LIMIT = 4096;
const METHODS = Object.freeze({ GET: 0, POST: 1, PUT: 2, PATCH: 3, DELETE: 4 });
const METHOD_NAMES = Object.freeze(['GET', 'POST', 'PUT', 'PATCH', 'DELETE']);
const BOOL_PROPS = Object.freeze(['', 'checked', 'disabled', 'hidden', 'inert', 'readOnly', 'required', 'open']);
const DEFAULT_WASM_CAP_IMPORTS = Object.freeze([
  'wasi_snapshot_preview1.environ_get',
  'wasi_snapshot_preview1.environ_sizes_get',
  'wasi_snapshot_preview1.fd_write',
  'wasi_snapshot_preview1.proc_exit',
  'wasi_snapshot_preview1.fd_close',
  'wasi_snapshot_preview1.fd_seek',
]);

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

function toHex(buf) {
  const bytes = new Uint8Array(buf);
  let out = '';
  for (let i = 0; i < bytes.length; i++) out += bytes[i].toString(16).padStart(2, '0');
  return out;
}

// Pure-JS SHA-256 fallback used only if SubtleCrypto is unavailable.
function sha256Fallback(data) {
  const K = new Uint32Array([
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
  ]);
  const H = new Uint32Array([0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19]);
  const l = data.length, bitHi = Math.floor((l * 8) / 0x100000000), bitLo = (l * 8) >>> 0;
  const padLen = ((l + 9 + 63) >> 6) << 6;
  const msg = new Uint8Array(padLen); msg.set(data); msg[l] = 0x80;
  const dv = new DataView(msg.buffer);
  dv.setUint32(padLen - 8, bitHi, false); dv.setUint32(padLen - 4, bitLo, false);
  const W = new Uint32Array(64);
  for (let o = 0; o < padLen; o += 64) {
    for (let i = 0; i < 16; i++) W[i] = dv.getUint32(o + i * 4, false);
    for (let i = 16; i < 64; i++) {
      const s0 = ((W[i-15]>>>7)|(W[i-15]<<25)) ^ ((W[i-15]>>>18)|(W[i-15]<<14)) ^ (W[i-15]>>>3);
      const s1 = ((W[i-2]>>>17)|(W[i-2]<<15)) ^ ((W[i-2]>>>19)|(W[i-2]<<13)) ^ (W[i-2]>>>10);
      W[i] = (W[i-16] + s0 + W[i-7] + s1) >>> 0;
    }
    let [a,b,c,d,e,f,g,h] = H;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e>>>6)|(e<<26)) ^ ((e>>>11)|(e<<21)) ^ ((e>>>25)|(e<<7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + K[i] + W[i]) >>> 0;
      const S0 = ((a>>>2)|(a<<30)) ^ ((a>>>13)|(a<<19)) ^ ((a>>>22)|(a<<10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    H[0]=(H[0]+a)>>>0; H[1]=(H[1]+b)>>>0; H[2]=(H[2]+c)>>>0; H[3]=(H[3]+d)>>>0;
    H[4]=(H[4]+e)>>>0; H[5]=(H[5]+f)>>>0; H[6]=(H[6]+g)>>>0; H[7]=(H[7]+h)>>>0;
  }
  const out = new Uint8Array(32), odv = new DataView(out.buffer);
  for (let i = 0; i < 8; i++) odv.setUint32(i * 4, H[i], false);
  return toHex(out);
}

async function sha256Hex(bytes) {
  const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  if (globalThis.crypto && globalThis.crypto.subtle) {
    const digest = await globalThis.crypto.subtle.digest('SHA-256', u8);
    return toHex(digest);
  }
  return sha256Fallback(u8);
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
    if (p === 0) throw new Error(`${pre}_input_ptr(${payload.length}) failed`);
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

function callCapWasm2(ex, fn, a, payload) {
  const t0 = performance.now();
  const len = payload ? payload.length : 0;
  if (len) {
    const p = ex.cap_input_ptr(len) >>> 0;
    if (p === 0) throw new Error(`cap_input_ptr(${len}) failed`);
    new Uint8Array(ex.memory.buffer, p, len).set(payload);
  } else {
    ex.cap_input_ptr(0);
  }
  const rc = ex[fn](a >>> 0, len >>> 0);
  const op = ex.cap_output_ptr() >>> 0;
  const ol = ex.cap_output_len() >>> 0;
  const out = new Uint8Array(ol);
  if (ol) out.set(new Uint8Array(ex.memory.buffer, op, ol));
  return { rc, out, us: (performance.now() - t0) * 1000 };
}

function callCapChunk(ex, payload, isEof) {
  const t0 = performance.now();
  const len = payload ? payload.length : 0;
  if (len) {
    const p = ex.cap_input_ptr(len) >>> 0;
    if (p === 0) throw new Error(`cap_input_ptr(${len}) failed`);
    new Uint8Array(ex.memory.buffer, p, len).set(payload);
  } else {
    ex.cap_input_ptr(0);
  }
  const rc = ex.cap_on_chunk(len >>> 0, isEof ? 1 : 0);
  const op = ex.cap_output_ptr() >>> 0;
  const ol = ex.cap_output_len() >>> 0;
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

function validateExternalUrl(cfg, value) {
  if (typeof value !== 'string' || enc.encode(value).length > 65536 || /[\u0000-\u0020\u007f\\]/.test(value)) {
    return null;
  }
  let url;
  try { url = new URL(value); } catch { return null; }
  const hosts = Array.isArray(cfg && cfg.hosts) ? cfg.hosts : [];
  if (url.protocol !== 'https:' || url.username || url.password || url.port || !hosts.includes(url.hostname)) {
    return null;
  }
  return url.href;
}

function makeServiceOk(value) {
  return { tag: 'Ok', value };
}

function makeServiceError(code, message, retry = 'never') {
  return { tag: 'Error', value: { code, retry, message } };
}

function deepFreeze(value, seen = new Set()) {
  if (value === null || typeof value !== 'object') return value;
  if (seen.has(value)) return value;
  seen.add(value);
  for (const key of Object.keys(value)) deepFreeze(value[key], seen);
  return Object.freeze(value);
}

// Walks a JS value and emits broker Atom descriptors:
// tag 0 = Atom::Data, tag 1 = Atom::Callable(HANDLE_BROWSER_GLOBAL).
function collectDataOnlyAtoms(value) {
  const atoms = [];
  const seen = new Set();
  const MAX_DEPTH = 64;
  const MAX_ATOMS = 2048;

  function walk(v, depth) {
    if (atoms.length >= MAX_ATOMS || depth > MAX_DEPTH) {
      atoms.push({ tag: 1, handle: 3 });
      return;
    }
    if (v === null || v === undefined || typeof v === 'boolean' || typeof v === 'string') {
      atoms.push({ tag: 0 });
      return;
    }
    if (typeof v === 'number') {
      if (!Number.isFinite(v)) { atoms.push({ tag: 1, handle: 3 }); return; }
      atoms.push({ tag: 0 });
      return;
    }
    if (typeof v === 'function' || typeof v === 'symbol' || typeof v === 'bigint') {
      atoms.push({ tag: 1, handle: 3 });
      return;
    }
    if (typeof v === 'object') {
      if (seen.has(v)) { atoms.push({ tag: 1, handle: 3 }); return; }
      const proto = Object.getPrototypeOf(v);
      const isPlain = proto === Object.prototype || proto === null || Array.isArray(v);
      if (!isPlain) { atoms.push({ tag: 1, handle: 3 }); return; }
      seen.add(v);
      if (Array.isArray(v)) {
        atoms.push({ tag: 0 });
        for (let i = 0; i < v.length; i++) walk(v[i], depth + 1);
      } else {
        if (Object.getOwnPropertySymbols(v).length > 0) {
          atoms.push({ tag: 1, handle: 3 });
          return;
        }
        atoms.push({ tag: 0 });
        for (const k of Object.keys(v)) {
          const desc = Object.getOwnPropertyDescriptor(v, k);
          if (!desc || desc.get || desc.set) { atoms.push({ tag: 1, handle: 3 }); return; }
          walk(desc.value, depth + 1);
        }
      }
      seen.delete(v);
      return;
    }
    atoms.push({ tag: 1, handle: 3 });
  }

  walk(value, 0);
  if (atoms.length === 0) atoms.push({ tag: 0 });
  return atoms;
}

function normalizeAllowedImports(allowedImports) {
  const list = Array.isArray(allowedImports) ? allowedImports : DEFAULT_WASM_CAP_IMPORTS;
  const set = new Set();
  for (const item of list) {
    const s = String(item);
    set.add(s);
    if (s.includes(':')) set.add(s.replace(':', '.'));
    if (s.includes('.')) set.add(s.replace('.', ':'));
  }
  return set;
}

/**
 * Verifies a WASM capability's SHA-256 digest and compiled import table BEFORE
 * instantiation. Rejects tampered bytes and any undeclared/forbidden import.
 */
export async function verifyWasmCapability(spec) {
  if (!spec || spec.kind !== 'wasm') throw new Error('CAP_INVALID_SPEC: expected wasm capability');
  const bytes = spec.bytes instanceof Uint8Array
    ? spec.bytes
    : (spec.bytes instanceof ArrayBuffer ? new Uint8Array(spec.bytes) : null);
  if (!bytes || bytes.length < 8) throw new Error('CAP_INVALID_BYTES: missing wasm bytes');

  if (spec.expectedDigest) {
    const actual = await sha256Hex(bytes);
    const expected = String(spec.expectedDigest).toLowerCase();
    if (actual !== expected) {
      throw new Error(`CAP_DIGEST_MISMATCH: expected ${expected}, got ${actual}`);
    }
  }

  const mod = await WebAssembly.compile(bytes);
  const allowedSet = normalizeAllowedImports(spec.allowedImports);
  const imports = WebAssembly.Module.imports(mod);
  for (const imp of imports) {
    const keyDot = `${imp.module}.${imp.name}`;
    const keyColon = `${imp.module}:${imp.name}`;
    if (!allowedSet.has(keyDot) && !allowedSet.has(keyColon)) {
      throw new Error(`CAP_FORBIDDEN_IMPORT: ${keyDot}`);
    }
  }
  return { mod, allowedSet };
}

async function loadBinaryResource(src, fetcher) {
  if (src instanceof Uint8Array) return src;
  if (src instanceof ArrayBuffer) return new Uint8Array(src);
  if (typeof src === 'string') {
    const resp = await fetcher(src, { cache: 'no-store' });
    if (!resp.ok) throw new Error(`failed to fetch ${src}: HTTP ${resp.status}`);
    return new Uint8Array(await resp.arrayBuffer());
  }
  throw new Error('invalid binary resource input');
}

async function loadWasmModule(src, fetcher) {
  if (src instanceof WebAssembly.Module) return { mod: src, bytesLen: 0 };
  const bytes = await loadBinaryResource(src, fetcher);
  const mod = await WebAssembly.compile(bytes);
  return { mod, bytesLen: bytes.length };
}

async function loadConfig(src, fetcher) {
  if (src && typeof src === 'object') return src;
  if (typeof src === 'string') {
    const resp = await fetcher(src, { cache: 'no-store' });
    if (!resp.ok) throw new Error(`failed to fetch config ${src}: HTTP ${resp.status}`);
    return resp.json();
  }
  throw new Error('missing manifest/config for mount()');
}

function encodePlanBytes(plan) {
  if (plan instanceof Uint8Array) return plan;
  if (plan instanceof ArrayBuffer) return new Uint8Array(plan);
  if (typeof plan === 'string') return enc.encode(plan);
  if (plan && typeof plan === 'object') return enc.encode(JSON.stringify(plan));
  return null;
}

/**
 * Mounts a Wodget WebAssembly actor bundle into `rootEl` with optional injected
 * WASM capabilities, injected JS capabilities, transport, session, and history.
 */
export async function mount(rootEl, hostEnv = {}) {
  if (!rootEl) throw new Error('mount() requires a target DOM root element');

  const baseFetch = (hostEnv.transport && typeof hostEnv.transport.fetch === 'function')
    ? hostEnv.transport.fetch.bind(hostEnv.transport)
    : snapshottedFetch;

  const config = await loadConfig(hostEnv.config || hostEnv.manifest, baseFetch);
  const assetBase = hostEnv.assetBase
    ? new URL(hostEnv.assetBase, location.href)
    : (typeof (hostEnv.config || hostEnv.manifest) === 'string'
      ? new URL('.', new URL(hostEnv.config || hostEnv.manifest, location.href))
      : new URL('.', import.meta.url));
  const runtimeRefs = config.runtime || {};
  const wirSrc = hostEnv.wir || runtimeRefs.wir || './app.wir';
  const actorSrc = hostEnv.actorWasm || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
  const brokerSrc = hostEnv.brokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';

  const [wirBytes, actorLoaded, brokerLoaded] = await Promise.all([
    loadBinaryResource(wirSrc, baseFetch),
    loadWasmModule(actorSrc, baseFetch),
    loadWasmModule(brokerSrc, baseFetch),
  ]);

  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = () => Promise.reject(new Error('WASM_BROKER_DENIED: ambient fetch disabled'));
  }

  let aMem = null;
  let bMem = null;
  const [aInst, bInst] = await Promise.all([
    WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null)),
    WebAssembly.instantiate(brokerLoaded.mod, makeWasiImports(() => bMem, null)),
  ]);
  const actorEx = aInst.exports;
  aMem = actorEx.memory;
  const brokerEx = bInst.exports;
  bMem = brokerEx.memory;

  if ((actorEx.actor_abi_version() >>> 0) !== 1 || (brokerEx.broker_abi_version() >>> 0) !== 1) {
    throw new Error('WASM actor/broker ABI version mismatch');
  }

  const stats = {
    ready: false,
    disposed: false,
    error: null,
    actorWasmBytes: actorLoaded.bytesLen,
    brokerWasmBytes: brokerLoaded.bytesLen,
    wirBytes: wirBytes.length,
    eventCount: 0,
    syncPreventCount: 0,
    controlledInputWrites: 0,
    patchTotal: 0,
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
    inFlight: 0,
    telemetry: [0, 0, 0, 0, 0, 0, 0],
    lastErrors: [],
  };

  let apiSlot = 0;
  let lastDisp = null;
  let dragSession = null;
  let guardSeq = 0;
  let activeNativeEvent = null;

  const nodes = new Map();
  const listeners = new Map();
  const inFlightCtrl = new Map();
  const timers = new Map();
  const hostViews = new Map();
  const historyWatchers = new Map();
  const navGuards = new Set();
  const capabilities = hostEnv.capabilities || {};
  const compiledWasmCaps = new Map();

  function recordError(code, message) {
    stats.lastErrors.push({ code, message });
    if (stats.lastErrors.length > 32) stats.lastErrors.shift();
  }

  function brokerStep(w) {
    const r = callWasm(brokerEx, 'broker', 'broker_step', w.out());
    if (r.rc < 0) throw new Error(`broker_step rc=${r.rc}`);
    stats.brokerSteps += 1;
    return { obs: new BR(r.out).obs(), us: r.us };
  }

  function brokerCheckData(atoms) {
    const w = new BW(64 + atoms.length * 2);
    w.u32(DATA_CHECK_LIMIT);
    w.atoms(atoms);
    const r = callWasm(brokerEx, 'broker', 'broker_check_data', w.out());
    return r.rc === 1;
  }

  function brokerOpenCall(route) {
    const cw = new BW(64);
    cw.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 });
    cw.u8(1);
    cw.u32(apiSlot);
    cw.grant(route.grant);
    cw.u32(route.slot);
    cw.u32(route.slot);
    cw.atoms([{ tag: 0 }]);
    const opened = brokerStep(cw);
    if (opened.obs.t !== 3) return { ok: false, obs: opened.obs, us: opened.us };
    const call = opened.obs.call;
    const handle = opened.obs.slot;
    const adapter = { k: 2, grant: call.grant, inst: call.inst, gen: call.gen, inv: call.inv };
    return { ok: true, call, handle, adapter, slot: route.slot, us: opened.us };
  }

  function brokerIssue(opened, wireReq) {
    const iw = new BW(256);
    iw.owner(opened.adapter);
    iw.u8(2);
    iw.u32(opened.handle);
    iw.u32(opened.call.inv);
    iw.u32(opened.slot);
    iw.u32(opened.slot);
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
    const kw = new BW(32);
    kw.owner({ k: 0 });
    kw.u8(6);
    kw.u32(opened.call.inv);
    return brokerStep(kw);
  }

  // Initialize Verus-verified O(1) fetch_broker_wasm.wasm.
  const routes = Array.isArray(config.routes) ? config.routes : [];
  {
    const iw = new BW(1024);
    iw.u32(1);
    iw.u32(0);
    iw.u32(WORK_LIMIT);
    for (let k = 0; k < 2; k++) {
      iw.u32(routes.length);
      for (const r of routes) iw.grant(r.grant);
    }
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
    const pw = new BW(256);
    pw.u32(routes.length + 16);
    pw.u32(routes.length);
    for (const r of routes) {
      pw.u8(1);
      pw.grant(r.grant);
      pw.u32(r.slot);
      pw.u32(r.slot);
    }
    if (callWasm(brokerEx, 'broker', 'broker_check_plan', pw.out()).rc !== 0) {
      throw new Error('broker_check_plan rejected');
    }
    const ew = new BW(32);
    ew.owner({ k: 1, actor: ACTOR_ID, inst: 1, gen: 0 });
    ew.u8(0);
    const enter = brokerStep(ew);
    if (enter.obs.t !== 2) throw new Error('broker Enter failed');
    apiSlot = enter.obs.slot;
  }

  function deliverJson(id, val) {
    if (stats.disposed) return;
    const text = typeof val === 'string' ? val : JSON.stringify(val);
    const dw = new BW(text.length + 16);
    dw.u32(id);
    dw.str(text);
    const res = callWasm(actorEx, 'actor', 'actor_deliver_response', dw.out());
    if (res.rc === 0) applyFrame(res.out);
  }

  function completeStream(id) {
    if (stats.disposed) return;
    if (typeof actorEx.actor_stream_complete === 'function') {
      const rc = actorEx.actor_stream_complete(id >>> 0);
      if (rc === 0) {
        const op = actorEx.actor_output_ptr() >>> 0;
        const ol = actorEx.actor_output_len() >>> 0;
        if (ol > 0) {
          const out = new Uint8Array(ol);
          out.set(new Uint8Array(actorEx.memory.buffer, op, ol));
          applyFrame(out);
        }
      }
    }
  }

  function nodeActorIdx(el) {
    let cur = el;
    while (cur && cur !== rootEl) {
      if (typeof cur._actorIdx === 'number') return cur._actorIdx;
      cur = cur.parentNode;
    }
    return 0;
  }

  function callDocEngine(req) {
    if (typeof actorEx.actor_doc_call !== 'function') {
      throw new Error('actor_doc_call export unavailable');
    }
    const res = callWasm(actorEx, 'actor', 'actor_doc_call', enc.encode(JSON.stringify(req)));
    if (res.rc !== 0) throw new Error(`actor_doc_call rc=${res.rc}`);
    return JSON.parse(dec.decode(res.out));
  }

  function buildLinkPolicy() {
    const external_hosts = [];
    const routesList = [];
    for (const [opName, hOp] of Object.entries(config.host_ops || {})) {
      if (hOp.adapter === 'external_open' && hOp.configuration && Array.isArray(hOp.configuration.hosts)) {
        for (const h of hOp.configuration.hosts) {
          if (!external_hosts.includes(h)) external_hosts.push(h);
        }
      } else if ((hOp.adapter === 'history_push' || hOp.adapter === 'history_replace') && hOp.configuration && hOp.configuration.routes) {
        for (const [tag, spec] of Object.entries(hOp.configuration.routes)) {
          routesList.push({ tag, path: spec.path, query: spec.query || {}, op: opName });
        }
      }
    }
    return { external_hosts, routes: routesList };
  }

  function resolveDocumentLink(target) {
    if (!target || typeof target !== 'object') return null;
    if (target.tag === 'External' && target.value && typeof target.value.href === 'string') {
      for (const hOp of Object.values(config.host_ops || {})) {
        if (hOp.adapter === 'external_open') {
          const href = validateExternalUrl(hOp.configuration, target.value.href);
          if (href) {
            return {
              href,
              navigate: async () => {
                if (!(await allowNavigation())) return;
                if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(href);
                else window.open(href, '_blank', 'noopener,noreferrer');
              },
            };
          }
        }
      }
      return null;
    }
    if (target.tag === 'Route' && target.value && typeof target.value.name === 'string') {
      const params = {};
      for (const p of (target.value.parameters || [])) params[p.name] = p.value;
      const routeObj = { tag: target.value.name, value: Object.keys(params).length ? params : null };
      for (const hOp of Object.values(config.host_ops || {})) {
        if ((hOp.adapter === 'history_push' || hOp.adapter === 'history_replace') && hOp.configuration && hOp.configuration.routes && hOp.configuration.routes[target.value.name]) {
          const href = formatRouteUrl(hOp.configuration, routeObj);
          return {
            href,
            navigate: async () => {
              if (!(await allowNavigation())) return;
              if (hOp.adapter === 'history_replace') historyApi.replaceState(href);
              else historyApi.pushState(href);
              notifyHistoryWatchers();
            },
          };
        }
      }
      return null;
    }
    return null;
  }

  function documentScalarOffset(text, offset) {
    if (!Number.isInteger(offset) || offset < 0 || offset > text.length) throw new Error('selection');
    if (offset > 0 && offset < text.length && /[\uD800-\uDBFF]/.test(text[offset - 1]) && /[\uDC00-\uDFFF]/.test(text[offset])) {
      throw new Error('selection');
    }
    return Array.from(text.slice(0, offset)).length;
  }

  function documentDomOffset(text, offset) {
    const scalars = Array.from(text);
    if (!Number.isInteger(offset) || offset < 0 || offset > scalars.length) throw new Error('selection');
    return scalars.slice(0, offset).join('').length;
  }

  function deliverError(id, code, msg) {
    if (stats.disposed) return;
    recordError(code, msg);
    const w = new BW(64);
    w.u32(id);
    w.str(code);
    w.str(msg);
    const res = callWasm(actorEx, 'actor', 'actor_deliver_error', w.out());
    if (res.rc === 0) applyFrame(res.out);
  }

  function dispatchJsonEvent(lid, obj) {
    if (!lid || stats.disposed) return;
    const w = new BW(128);
    w.u8(0);
    w.u32(lid);
    w.u8(6);
    w.str(JSON.stringify(obj));
    const r = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out());
    stats.eventCount += 1;
    if (r.rc >= 0) applyFrame(r.out);
  }

  // ---- Route URL parsing & formatting for history_* ----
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
    const base = config.base_path || '/';
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    let rel = pathname.startsWith(trimBase) ? pathname.slice(trimBase.length) : pathname;
    if (!rel || rel === '/index.html') rel = '/';
    if (!rel.startsWith('/')) rel = '/' + rel;
    if (rel.length > 1 && rel.endsWith('/')) rel = rel.slice(0, -1);
    const parts = rel === '/' ? [] : rel.slice(1).split('/').map((p) => { try { return decodeURIComponent(p); } catch { return p; } });
    const params = new URLSearchParams(search || '');
    for (const { tag, spec, segs } of routeSpecs(cfg)) {
      if (segs.length !== parts.length) continue;
      const payload = {};
      let ok = true;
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
    const base = config.base_path || '/';
    const trimBase = base.endsWith('/') ? base.slice(0, -1) : base;
    const spec = cfg && cfg.routes && route && cfg.routes[route.tag];
    if (!spec) return base;
    const val = (route && route.value) || {};
    const path = spec.path === '/'
      ? '/'
      : '/' + spec.path.slice(1).split('/').map((s) => s.startsWith(':') ? encodeURIComponent(String(val[s.slice(1)] ?? '')) : s).join('/');
    const q = new URLSearchParams();
    for (const [qk, field] of Object.entries(spec.query || {})) {
      if (val[field] !== null && val[field] !== undefined && val[field] !== '') q.set(qk, String(val[field]));
    }
    const qs = q.toString();
    return trimBase + path + (qs ? `?${qs}` : '');
  }

  const historyApi = hostEnv.history || {
    location: () => ({ pathname: location.pathname, search: location.search }),
    pushState: (url) => history.pushState(null, '', url),
    replaceState: (url) => history.replaceState(null, '', url),
  };

  function notifyHistoryWatchers() {
    const loc = historyApi.location();
    for (const [id, watcher] of Array.from(historyWatchers.entries())) {
      deliverJson(id, parseRouteUrl(watcher.cfg, loc.pathname, loc.search));
    }
  }

  async function allowNavigation() {
    for (const g of Array.from(navGuards)) {
      if (!(await g.ask())) return false;
    }
    return true;
  }

  function resolveAssetUrl(symbol) {
    if (typeof symbol !== 'string' || !symbol) return null;
    const entry = config.assets && Object.prototype.hasOwnProperty.call(config.assets, symbol)
      ? config.assets[symbol]
      : null;
    if (!entry || !entry.path) return null;
    return new URL(entry.path, assetBase).href;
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
    el.src = url;
    const notify = (loaded) => {
      if (stats.disposed || el._imgRev !== rev || !el.isConnected) return;
      const evName = loaded ? 'load' : 'error';
      const rec = listeners.get(`${el._wid}:${evName}`);
      if (rec && rec.lid) dispatchJsonEvent(rec.lid, { loaded });
    };
    if (typeof el.decode === 'function') {
      el.decode().then(() => notify(true), () => notify(false));
    } else {
      el.addEventListener('load', () => notify(true), { once: true });
      el.addEventListener('error', () => notify(false), { once: true });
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

  function runActivationService(adapter, arg, nativeEvent) {
    if (adapter === 'print_page' && config.target === 'wasm-embed') {
      return Promise.resolve(makeServiceError('denied', 'print_page is not allowed in embedded shared-document mode.'));
    }
    const isTrusted = Boolean(nativeEvent && nativeEvent.isTrusted);
    const isActive = Boolean(navigator.userActivation && navigator.userActivation.isActive);
    if (!isTrusted || !isActive) {
      return Promise.resolve(makeServiceError('activation_required', 'A new native user activation is required.'));
    }
    const isClipboard = adapter === 'clipboard_write';
    const hasHook = isClipboard
      ? Boolean(hostEnv.clipboard && typeof hostEnv.clipboard.writeText === 'function')
      : Boolean(hostEnv.print && typeof hostEnv.print === 'function');
    const hasNative = isClipboard
      ? Boolean(navigator.clipboard && typeof navigator.clipboard.writeText === 'function')
      : typeof window.print === 'function';
    if (!hasHook && !hasNative) {
      return Promise.resolve(makeServiceError('unsupported', 'This browser service is unavailable.'));
    }
    const mapError = (err) => {
      if (err && (err.name === 'NotAllowedError' || err.name === 'SecurityError')) {
        return makeServiceError('denied', 'The browser refused this operation.');
      }
      return makeServiceError('io_failure', String((err && err.message) || err || 'service error'));
    };
    try {
      const res = isClipboard
        ? (hasHook ? hostEnv.clipboard.writeText(String((arg && arg.text) ?? '')) : navigator.clipboard.writeText(String((arg && arg.text) ?? '')))
        : (hasHook ? hostEnv.print() : window.print());
      return Promise.resolve(res).then(() => makeServiceOk(isClipboard ? 'copied' : 'requested'), mapError);
    } catch (err) {
      return Promise.resolve(mapError(err));
    }
  }

  function syncExternalLink(el) {
    if (el._externalClickBound) return;
    el._externalClickBound = true;
    el.addEventListener('click', (e) => {
      if (listeners.has(`${el._wid}:click`)) return;
      e.preventDefault();
      stats.syncPreventCount += 1;
      const op = el.dataset.externalOp;
      const hOp = op && config.host_ops && config.host_ops[op];
      if (!hOp || hOp.adapter !== 'external_open') return;
      const href = el.getAttribute('href') || '';
      const validHref = validateExternalUrl(hOp.configuration, href);
      if (!validHref) { stats.blockedAttacks += 1; recordError('denied', 'EXTERNAL_URL'); return; }
      void (async () => {
        if (!(await allowNavigation())) return;
        if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(validHref);
        else window.open(validHref, '_blank', 'noopener,noreferrer');
      })();
    });
  }

  function syncRouteHref(el) {
    const op = el.dataset.routeOp;
    const arg = el.dataset.routeArg;
    const hostOp = op && config.host_ops && config.host_ops[op];
    if (hostOp && arg) {
      try { el.setAttribute('href', formatRouteUrl(hostOp.configuration, JSON.parse(arg))); } catch {}
    }
    if (!el._routeClickBound && op) {
      el._routeClickBound = true;
      el.addEventListener('click', (e) => {
        if (listeners.has(`${el._wid}:click`)) return;
        e.preventDefault();
        stats.syncPreventCount += 1;
        const hOp = config.host_ops && config.host_ops[el.dataset.routeOp];
        if (!hOp || !el.dataset.routeArg) return;
        void (async () => {
          if (!(await allowNavigation())) return;
          const url = formatRouteUrl(hOp.configuration, JSON.parse(el.dataset.routeArg));
          if (hOp.adapter === 'history_replace') historyApi.replaceState(url);
          else historyApi.pushState(url);
          notifyHistoryWatchers();
        })();
      });
    }
  }

  // ---- Classic-Parity Pointer & Keyboard Drag & Drop (Preview + Column Highlight) ----
  function dragStyle(el, values) {
    for (const [name, value] of Object.entries(values)) el.style.setProperty(name, value, 'important');
  }

  function makeDragOverlayRoot() {
    const host = document.createElement('div');
    host.className = 'lab-drag-layer';
    host.setAttribute('aria-hidden', 'false');
    dragStyle(host, { all: 'initial', display: 'contents', visibility: 'visible', opacity: '1', 'pointer-events': 'none' });
    const shadow = host.attachShadow({ mode: 'open' });
    document.body.appendChild(host);
    return { host, shadow };
  }

  function makeSafeDragClone(sourceEl) {
    const origin = (sourceEl.closest && sourceEl.closest('[data-drag-preview]')) || sourceEl;
    if (origin.matches('canvas,video,audio,iframe,object') || origin.querySelector('canvas,video,audio,iframe,object')) {
      const fb = document.createElement('div');
      fb.textContent = sourceEl.getAttribute('aria-label') || sourceEl.textContent || 'Item';
      fb.className = 'lab-drag-fallback';
      dragStyle(fb, { background: '#fff', color: '#222', padding: '8px', border: '1px solid #888' });
      fb.inert = true;
      fb.setAttribute('aria-hidden', 'true');
      return fb;
    }
    const clone = origin.cloneNode(true);
    const originals = [origin, ...origin.querySelectorAll('*')];
    const cloned = [clone, ...clone.querySelectorAll('*')];
    clone.inert = true;
    for (let i = 0; i < cloned.length; i++) {
      const el = cloned[i], orig = originals[i];
      if (!orig) continue;
      const cs = getComputedStyle(orig);
      for (const name of cs) el.style.setProperty(name, cs.getPropertyValue(name));
      el.style.animation = 'none';
      el.style.transition = 'none';
      el.style.setProperty('pointer-events', 'none', 'important');
      for (const a of Array.from(el.attributes)) {
        if (a.name === 'id' || a.name === 'for' || a.name.startsWith('aria-') || a.name.startsWith('data-') || a.name.startsWith('on') || a.name === 'autofocus') {
          el.removeAttribute(a.name);
        }
      }
      if (el.matches('input,textarea,select,button')) el.disabled = true;
      el.setAttribute('tabindex', '-1');
    }
    clone.setAttribute('aria-hidden', 'true');
    return clone;
  }

  function clearDragVisuals() {
    for (const n of nodes.values()) {
      if (n.nodeType === 1) {
        n.removeAttribute('data-dragging');
        n.removeAttribute('data-drag-over');
      }
    }
  }

  function setDragTargetOver(session, targetEl) {
    if (session.targetEl === targetEl) return;
    if (session.targetEl) session.targetEl.removeAttribute('data-drag-over');
    session.targetEl = targetEl || null;
    if (session.targetEl) {
      session.targetEl.setAttribute('data-drag-over', 'true');
      if (session.statusEl) {
        const label = session.targetEl.getAttribute('aria-label') || session.targetEl.dataset.dragLabel || 'destination';
        session.statusEl.textContent = `Move to ${label}. Drop to apply; Escape to cancel.`;
      }
    }
  }

  function hitTestDragTarget(session, clientX, clientY) {
    const surface = session.surfaceEl || rootEl;
    const sourceCol = session.sourceEl.closest('[data-drag-target]');
    const isEligible = (el) => {
      if (!el || !el.hasAttribute || !el.hasAttribute('data-drag-target')) return false;
      if (el === sourceCol) return false;
      if (el.getAttribute('data-drag-disabled') === 'true') return false;
      return true;
    };
    // 1. Primary hit-test via document.elementFromPoint (exact Classic JS behavior).
    let cur = document.elementFromPoint(clientX, clientY);
    while (cur && surface.contains(cur)) {
      if (isEligible(cur)) return cur;
      cur = cur.parentElement;
    }
    // 2. Bounding-rect fallback across surface targets (handles margins/gaps cleanly).
    const candidates = surface.querySelectorAll('[data-drag-target]');
    for (const el of candidates) {
      if (!isEligible(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0 && clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) {
        return el;
      }
    }
    return null;
  }

  function cancelDragSession() {
    if (!dragSession) return;
    const s = dragSession;
    dragSession = null;
    if (s.abort) s.abort.abort();
    if (s.previewEl) s.previewEl.remove();
    if (s.overlayHost) s.overlayHost.remove();
    clearDragVisuals();
  }

  function dispatchDragDrop(srcId, tgtId) {
    cancelDragSession();
    const w = new BW(16);
    w.u8(1); w.u32(srcId); w.u32(tgtId);
    const r = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out());
    stats.eventCount += 1;
    if (r.rc >= 0) applyFrame(r.out);
  }

  function activateDragVisuals(session) {
    if (session.active) return;
    session.active = true;
    session.sourceEl.setAttribute('data-dragging', 'true');
    const overlay = makeDragOverlayRoot();
    session.overlayHost = overlay.host;
    const statusEl = document.createElement('div');
    statusEl.className = 'lab-drag-status';
    dragStyle(statusEl, { position: 'fixed', width: '1px', height: '1px', overflow: 'hidden', 'clip-path': 'inset(50%)' });
    statusEl.setAttribute('role', 'status');
    statusEl.setAttribute('aria-live', 'polite');
    statusEl.textContent = 'Picked up item. Drag to a destination column or use arrow keys.';
    overlay.shadow.appendChild(statusEl);
    session.statusEl = statusEl;
    if (!session.keyboard) {
      const origin = (session.sourceEl.closest && session.sourceEl.closest('[data-drag-preview]')) || session.sourceEl;
      const clone = makeSafeDragClone(session.sourceEl);
      clone.classList.add('lab-drag-overlay');
      dragStyle(clone, {
        position: 'fixed',
        'z-index': '2147483647',
        'pointer-events': 'none',
        opacity: '.9',
        'box-shadow': '0 8px 24px #0003',
        margin: '0',
      });
      clone.style.width = `${origin.getBoundingClientRect().width}px`;
      clone.style.left = `${session.x + 12}px`;
      clone.style.top = `${session.y + 12}px`;
      overlay.shadow.appendChild(clone);
      session.previewEl = clone;
    }
  }

  function bindDrag(el, id) {
    if (el._dragBound) return;
    el._dragBound = true;

    // Prevent native HTML5 dragstart on pointer-driven sources (Classic JS parity).
    el.addEventListener('dragstart', (e) => {
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      e.preventDefault();
    });

    // Pointer-driven drag with capture, 5px activation threshold, floating preview clone,
    // and live column highlight (`data-drag-over="true"`).
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || !e.isPrimary) return;
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      const surfaceEl = el.closest('[data-drag-surface]') || rootEl;
      if (surfaceEl.getAttribute('data-drag-disabled') === 'true') return;
      cancelDragSession();
      const abort = new AbortController();
      const session = {
        srcId: id,
        sourceEl: el,
        surfaceEl,
        keyboard: false,
        active: false,
        pointerId: e.pointerId,
        startX: e.clientX,
        startY: e.clientY,
        x: e.clientX,
        y: e.clientY,
        targetEl: null,
        targets: [],
        targetIdx: -1,
        previewEl: null,
        overlayHost: null,
        statusEl: null,
        abort,
      };
      dragSession = session;
      try { el.setPointerCapture(e.pointerId); } catch {}
      const sig = { signal: abort.signal };
      window.addEventListener('blur', () => { if (dragSession === session) cancelDragSession(); }, sig);
      el.addEventListener('pointermove', (mv) => {
        if (dragSession !== session || mv.pointerId !== session.pointerId) return;
        session.x = mv.clientX;
        session.y = mv.clientY;
        if (!session.active && Math.hypot(session.x - session.startX, session.y - session.startY) >= 5) {
          activateDragVisuals(session);
        }
        if (session.active) {
          mv.preventDefault();
          if (session.previewEl) {
            session.previewEl.style.left = `${session.x + 12}px`;
            session.previewEl.style.top = `${session.y + 12}px`;
          }
          const hit = hitTestDragTarget(session, session.x, session.y);
          setDragTargetOver(session, hit);
        }
      }, sig);
      el.addEventListener('pointerup', (up) => {
        if (dragSession !== session || up.pointerId !== session.pointerId) return;
        if (!session.active) { cancelDragSession(); return; }
        const hit = hitTestDragTarget(session, up.clientX, up.clientY) || session.targetEl;
        if (hit && hit._wid) dispatchDragDrop(session.srcId, hit._wid);
        else cancelDragSession();
      }, sig);
      el.addEventListener('pointercancel', (ce) => {
        if (dragSession === session && ce.pointerId === session.pointerId) cancelDragSession();
      }, sig);
      el.addEventListener('lostpointercapture', (le) => {
        if (dragSession === session && le.pointerId === session.pointerId) cancelDragSession();
      }, sig);
    });

    // Keyboard drag-and-drop with identical `data-dragging="true"` + `data-drag-over="true"` highlight.
    el.addEventListener('keydown', (e) => {
      if (!el.hasAttribute('data-drag-source') || el.disabled) return;
      if ((e.key === ' ' || e.code === 'Space') && !dragSession) {
        const surfaceEl = el.closest('[data-drag-surface]') || rootEl;
        if (surfaceEl.getAttribute('data-drag-disabled') === 'true') return;
        e.preventDefault();
        stats.syncPreventCount += 1;
        const sourceCol = el.closest('[data-drag-target]');
        const allTargets = Array.from(surfaceEl.querySelectorAll('[data-drag-target]')).filter((n) => n._wid && n !== sourceCol);
        if (!allTargets.length) return;
        const abort = new AbortController();
        const session = {
          srcId: id,
          sourceEl: el,
          surfaceEl,
          keyboard: true,
          active: false,
          pointerId: -1,
          startX: 0,
          startY: 0,
          x: 0,
          y: 0,
          targetEl: null,
          targets: allTargets,
          targetIdx: 0,
          previewEl: null,
          overlayHost: null,
          statusEl: null,
          abort,
        };
        dragSession = session;
        activateDragVisuals(session);
        setDragTargetOver(session, allTargets[0]);
      } else if (dragSession && dragSession.keyboard && dragSession.srcId === id && /^(Arrow(Down|Right|Up|Left)|Enter| |Escape)$/.test(e.key)) {
        e.preventDefault();
        stats.syncPreventCount += 1;
        if (e.key === 'Escape') {
          cancelDragSession();
        } else if (e.key === 'Enter' || e.key === ' ') {
          const tgt = dragSession.targetEl;
          if (tgt && tgt._wid) dispatchDragDrop(dragSession.srcId, tgt._wid);
          else cancelDragSession();
        } else if (dragSession.targets.length) {
          const delta = (e.key === 'ArrowDown' || e.key === 'ArrowRight') ? 1 : -1;
          dragSession.targetIdx = (dragSession.targetIdx + delta + dragSession.targets.length) % dragSession.targets.length;
          setDragTargetOver(dragSession, dragSession.targets[dragSession.targetIdx]);
        }
      }
    });
  }

  // ---- Closed Host View Adapters (`OP_SYNC_HOST`) ----
  function mountHostView(el, nodeId, adapter, cfg, getLid) {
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
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { e.preventDefault(); stats.syncPreventCount += 1; choose(active + (e.key === 'ArrowRight' ? 1 : -1)); }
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
          e.preventDefault(); stats.syncPreventCount += 1; dispatchJsonEvent(getLid(), {});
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
    if (adapter === 'visibility') {
      let live = true, current = null, observer = null, last = null;
      const restart = () => {
        if (observer) { observer.disconnect(); observer = null; }
        last = null;
        if (!live || !current || !current.enabled) return;
        const threshold = Number(current.threshold);
        if (!Number.isFinite(threshold) || threshold < 0 || threshold > 1) return;
        observer = new IntersectionObserver((entries) => {
          if (!live || !current || !current.enabled) return;
          for (const e of entries) {
            const visible = Boolean(e.isIntersecting && e.intersectionRatio >= threshold);
            if (visible !== last) {
              last = visible;
              dispatchJsonEvent(getLid(), { visible });
            }
          }
        }, { threshold });
        observer.observe(el);
      };
      return {
        update(v) {
          const next = v || { enabled: false, threshold: 0 };
          const changed = !current || current.enabled !== next.enabled || current.threshold !== next.threshold;
          current = next;
          if (changed) restart();
        },
        dispose() { live = false; if (observer) { observer.disconnect(); observer = null; } },
      };
    }
    if (adapter === 'document_reader' || adapter === 'document_reader_v2') {
      const isV2 = adapter === 'document_reader_v2';
      let live = true, current = null, prep = null, lastRev = null, lastDigest = null, lastScrollKey = null, lastSelectionSig = null;
      let maps = null, domAbort = new AbortController(), images = [];
      const events = new AbortController();

      const buildLeafIndex = (wire) => {
        const nodeMap = new Map((wire.nodes || []).map((n) => [n.id, n.content]));
        const leaves = [];
        const offsets = new Map();
        let pos = 0;
        const walk = (id) => {
          const content = nodeMap.get(id);
          if (!content) return;
          const tag = content.tag, p = content.value;
          if (tag === 'text') {
            const len = Array.from(p.text || '').length;
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: len, text: p.text || '', atomic: false });
            pos += len;
          } else if (tag === 'code_block') {
            const len = Array.from(p.text || '').length;
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: len, text: p.text || '', atomic: false });
            pos += len;
          } else if (tag === 'image' || tag === 'reference' || tag === 'hard_break' || tag === 'horizontal_rule') {
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: 1, text: '', atomic: true });
            pos += 1;
          } else if (p && Array.isArray(p.children)) {
            if ((tag === 'paragraph' || tag === 'heading') && p.children.length === 0) {
              offsets.set(id, pos);
              leaves.push({ id, start: pos, length: 0, text: '', atomic: false });
            }
            for (const c of p.children) walk(c);
          }
        };
        walk(wire.root);
        return { nodeMap, leaves, offsets };
      };

      const decorateDom = (targetMaps, wireIdx, decList, interactive) => {
        if (!targetMaps || !wireIdx) return;
        const resolvedDecs = [];
        for (const d of (decList || [])) {
          let s = typeof d.start === 'number' ? d.start : null;
          let e = typeof d.end === 'number' ? d.end : null;
          if ((s === null || e === null) && d.range && d.range.start && d.range.end) {
            const sb = wireIdx.offsets.get(d.range.start.node);
            const eb = wireIdx.offsets.get(d.range.end.node);
            if (sb !== undefined && eb !== undefined) {
              s = sb + Number(d.range.start.offset || 0);
              e = eb + Number(d.range.end.offset || 0);
            }
          }
          if (s !== null && e !== null && e > s) {
            resolvedDecs.push({ key: d.key, class: d.class || '', range: d.range, start: s, end: e });
          }
        }
        const boundaries = [];
        resolvedDecs.forEach((d, i) => {
          boundaries.push({ at: d.start, i, on: true }, { at: d.end, i, on: false });
        });
        boundaries.sort((a, b) => a.at - b.at || Number(a.on) - Number(b.on) || a.i - b.i);
        let cursor = 0, firstRange = null;
        const activeRanges = new Set();
        const change = (b) => {
          if (b.on) { activeRanges.add(b.i); if (firstRange === null || b.i < firstRange) firstRange = b.i; }
          else { activeRanges.delete(b.i); if (firstRange === b.i) firstRange = activeRanges.size ? Math.min(...activeRanges) : null; }
        };
        targetMaps.keySpans.clear();
        for (const leaf of wireIdx.leaves) {
          const owner = targetMaps.textOwners.get(leaf.id);
          while (cursor < boundaries.length && boundaries[cursor].at <= leaf.start) change(boundaries[cursor++]);
          if (!owner) continue;
          let at = leaf.start;
          const runs = [];
          while (at < leaf.start + leaf.length) {
            const end = Math.min(leaf.start + leaf.length, cursor < boundaries.length ? boundaries[cursor].at : Infinity);
            const first = firstRange;
            if (end > at) runs.push({ start: at - leaf.start, end: end - leaf.start, first });
            at = end;
            while (cursor < boundaries.length && boundaries[cursor].at === at) change(boundaries[cursor++]);
          }
          const chars = Array.from(leaf.text || '');
          const frag = document.createDocumentFragment();
          const segments = [];
          for (const run of runs) {
            const tn = document.createTextNode(chars.slice(run.start, run.end).join(''));
            targetMaps.positions.set(tn, { id: leaf.id, start: run.start });
            segments.push({ node: tn, start: run.start });
            if (run.first !== null) {
              const decItem = resolvedDecs[run.first];
              const span = document.createElement('span');
              if (decItem.class) span.className = decItem.class;
              span.dataset.decorationKey = decItem.key;
              if (!targetMaps.keySpans.has(decItem.key)) targetMaps.keySpans.set(decItem.key, span);
              if (interactive && !(owner.closest && owner.closest('a,button'))) {
                targetMaps.decorationKeys.set(span, decItem);
              }
              span.appendChild(tn);
              frag.appendChild(span);
            } else {
              frag.appendChild(tn);
            }
          }
          if (!runs.length) {
            const tn = document.createTextNode('');
            targetMaps.positions.set(tn, { id: leaf.id, start: 0 });
            segments.push({ node: tn, start: 0 });
            frag.appendChild(tn);
          }
          owner.replaceChildren(frag);
          targetMaps.segments.set(leaf.id, segments);
        }
        const reps = new Set();
        for (const [key, span] of targetMaps.keySpans.entries()) {
          if (interactive && targetMaps.decorationKeys.has(span) && !reps.has(key)) {
            reps.add(key);
            span.tabIndex = 0;
            span.setAttribute('role', 'button');
          }
        }
      };

      const edgePos = (node, last) => {
        const pt = maps && maps.positions.get(node);
        if (pt) return { node: pt.id, offset: pt.empty ? 0 : pt.atomic ? (last ? 1 : 0) : pt.start + (last ? Array.from(node.data).length : 0) };
        const kids = Array.from(node.childNodes || []);
        if (last) kids.reverse();
        for (const k of kids) { const f = edgePos(k, last); if (f) return f; }
        return null;
      };

      const resolveDomPos = (node, offset) => {
        if (!maps || (node !== el && !el.contains(node))) throw new Error('selection');
        if (node.nodeType === Node.TEXT_NODE) {
          const p = maps.positions.get(node);
          if (p) return { node: p.id, offset: p.start + documentScalarOffset(node.data, offset) };
          for (let cur = node.parentNode; cur && cur !== el; cur = cur.parentNode) {
            const atom = maps.positions.get(cur);
            if (atom && atom.atomic) return { node: atom.id, offset: offset === 0 ? 0 : 1 };
          }
          throw new Error('selection');
        }
        const own = maps.positions.get(node);
        if (own && (own.atomic || own.empty)) return { node: own.id, offset: own.empty ? 0 : (offset ? 1 : 0) };
        const kids = node.childNodes;
        const found = offset < kids.length ? edgePos(kids[offset], false) : (offset > 0 ? edgePos(kids[offset - 1], true) : null);
        if (!found) throw new Error('selection');
        return found;
      };

      const emitSelectionV2 = () => {
        if (!live || !isV2 || !current || !current.interactive || !maps || !prep) return;
        const sel = document.getSelection();
        if (!sel || !sel.anchorNode || !sel.focusNode || !el.contains(sel.anchorNode) || !el.contains(sel.focusNode)) {
          if (lastSelectionSig !== null) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionCleared', value: { revision: current.revision } });
          }
          return;
        }
        if (sel.isCollapsed) {
          if (lastSelectionSig !== null) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionCleared', value: { revision: current.revision } });
          }
          return;
        }
        try {
          const a = resolveDomPos(sel.anchorNode, sel.anchorOffset);
          const f = resolveDomPos(sel.focusNode, sel.focusOffset);
          const check = callDocEngine({
            op: 'reader_range_text',
            actor_idx: nodeActorIdx(el),
            document: current.document,
            revision: current.revision,
            start: a,
            end: f,
          });
          if (!check || !check.ok || !check.valid) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionRejected', value: { revision: current.revision, reason: 'unsupported_position' } });
            return;
          }
          const range = check.range || { revision: current.revision, start: a, end: f };
          const text = check.text !== undefined ? check.text : null;
          const sig = JSON.stringify([range, text]);
          if (sig === lastSelectionSig) return;
          lastSelectionSig = sig;
          dispatchJsonEvent(getLid(), { tag: 'SelectionChanged', value: { range, text } });
        } catch {
          lastSelectionSig = null;
          dispatchJsonEvent(getLid(), { tag: 'SelectionRejected', value: { revision: current.revision, reason: 'unsupported_position' } });
        }
      };

      if (isV2) {
        const onSelTask = () => queueMicrotask(emitSelectionV2);
        el.addEventListener('mouseup', onSelTask, { signal: events.signal });
        el.addEventListener('keyup', onSelTask, { signal: events.signal });
        document.addEventListener('selectionchange', () => {
          if (!live || !current || !current.interactive) return;
          const sel = document.getSelection();
          if (sel && sel.anchorNode && el.contains(sel.anchorNode) && !sel.isCollapsed) onSelTask();
          else if (lastSelectionSig !== null && (!sel || sel.isCollapsed || !el.contains(sel.anchorNode))) onSelTask();
        }, { signal: events.signal });
        const onActivateDec = (e) => {
          if (!live || !current || !current.interactive || !maps) return;
          if (e.type === 'keydown' && e.key !== 'Enter' && e.key !== ' ') return;
          let cur = e.target;
          while (cur && cur !== el) {
            const decItem = maps.decorationKeys.get(cur);
            if (decItem) {
              if (e.type === 'keydown') e.preventDefault();
              dispatchJsonEvent(getLid(), { tag: 'DecorationActivated', value: { key: decItem.key, range: decItem.range } });
              return;
            }
            cur = cur.parentNode;
          }
        };
        el.addEventListener('click', onActivateDec, { signal: events.signal });
        el.addEventListener('keydown', onActivateDec, { signal: events.signal });
      }

      el._hostAnchor = (spec) => {
        if (!maps || !spec) return null;
        if (spec.kind === 'key_anchor' && spec.key) {
          const span = maps.keySpans.get(String(spec.key));
          return span && span.isConnected ? span.getBoundingClientRect() : null;
        }
        if (spec.kind === 'range_anchor' && spec.range && spec.range.start && spec.range.end) {
          const findPoint = (p) => {
            const segs = maps.segments.get(p.node);
            if (segs) {
              for (const seg of segs) {
                const len = Array.from(seg.node.data).length;
                if (p.offset >= seg.start && p.offset <= seg.start + len) {
                  return [seg.node, documentDomOffset(seg.node.data, p.offset - seg.start)];
                }
              }
            }
            const targetEl = maps.elements.get(p.node);
            if (targetEl) return [targetEl, 0];
            return null;
          };
          const s = findPoint(spec.range.start);
          const e = findPoint(spec.range.end);
          if (s && e) {
            try {
              const range = document.createRange();
              range.setStart(s[0], s[1]);
              range.setEnd(e[0], e[1]);
              const rect = range.getBoundingClientRect();
              if (rect && (rect.width > 0 || rect.height > 0)) return rect;
            } catch {}
          }
        }
        return null;
      };

      const doScroll = () => {
        if (!isV2 || !live || !current || !current.scroll || !maps) return;
        const sk = JSON.stringify([current.revision, current.scroll.request]);
        if (sk === lastScrollKey) return;
        const target = maps.elements.get(current.scroll.node);
        if (target && target.isConnected) {
          lastScrollKey = sk;
          if (el.scrollHeight > el.clientHeight) {
            const box = el.getBoundingClientRect();
            const rect = target.getBoundingClientRect();
            el.scrollTo({ top: Math.max(0, rect.top - box.top + el.scrollTop), behavior: 'instant' });
          } else if (typeof target.scrollIntoView === 'function') {
            target.scrollIntoView({ behavior: 'auto', block: 'nearest' });
          }
        }
      };

      return {
        update(v) {
          if (!live || !v || !v.document) return;
          current = v;
          const nextPrep = callDocEngine({
            op: 'reader_prepare',
            actor_idx: nodeActorIdx(el),
            document: v.document,
            revision: isV2 ? v.revision : undefined,
            decorations: isV2 ? (v.decorations || []) : [],
            scroll: isV2 ? (v.scroll || null) : null,
            link_policy: buildLinkPolicy(),
          });
          if (!nextPrep || !nextPrep.ok || !nextPrep.wire) return;
          prep = nextPrep;
          const wireIdx = buildLeafIndex(nextPrep.wire);
          const style = v.style || {};
          const imageMap = new Map((v.images || []).map((x) => [x.key, x.image]));
          const refMap = new Map((v.references || []).map((x) => [x.key, x]));
          const docChanged = nextPrep.digest !== lastDigest || (isV2 && v.revision !== lastRev);

          if (docChanged || !maps) {
            domAbort.abort();
            domAbort = new AbortController();
            for (const [img] of images) img.removeAttribute('src');
            images = [];
            const nextMaps = {
              elements: new Map(),
              textOwners: new Map(),
              positions: new WeakMap(),
              segments: new Map(),
              decorationKeys: new WeakMap(),
              keySpans: new Map(),
            };
            const part = (tag, styleKey) => {
              const node = document.createElement(tag);
              if (style[styleKey]) node.className = style[styleKey];
              return node;
            };
            const renderNode = (id) => {
              const content = wireIdx.nodeMap.get(id);
              if (!content) return document.createTextNode('');
              const tag = content.tag, p = content.value || {};
              let out;
              if (tag === 'text') {
                const tn = document.createTextNode(p.text || '');
                const owner = document.createElement('span');
                owner.appendChild(tn);
                nextMaps.textOwners.set(id, owner);
                nextMaps.positions.set(tn, { id, start: 0 });
                nextMaps.segments.set(id, [{ node: tn, start: 0 }]);
                let wrapped = owner;
                for (const mark of [...(p.marks || [])].reverse()) {
                  if (mark.tag === 'link') {
                    const resolved = resolveDocumentLink(mark.value);
                    const anchor = part(v.interactive && resolved ? 'a' : 'span', 'selection');
                    anchor.appendChild(wrapped);
                    if (v.interactive && resolved) {
                      anchor.href = resolved.href;
                      anchor.addEventListener('click', (e) => {
                        e.preventDefault();
                        dispatchJsonEvent(getLid(), { tag: 'LinkActivated', value: { href: resolved.href } });
                        void resolved.navigate();
                      }, { signal: domAbort.signal });
                    }
                    wrapped = anchor;
                  } else {
                    const mTag = ({ strong: 'strong', emphasis: 'em', strike: 's', code: 'code' })[mark.tag] || 'span';
                    const wrapper = part(mTag, mark.tag === 'code' ? 'code' : 'selection');
                    wrapper.appendChild(wrapped);
                    wrapped = wrapper;
                  }
                }
                nextMaps.elements.set(id, wrapped);
                return wrapped;
              }
              if (tag === 'hard_break') { out = document.createElement('br'); nextMaps.positions.set(out, { id, atomic: true }); nextMaps.elements.set(id, out); return out; }
              if (tag === 'horizontal_rule') { out = document.createElement('hr'); nextMaps.positions.set(out, { id, atomic: true }); nextMaps.elements.set(id, out); return out; }
              if (tag === 'code_block') {
                out = part('pre', 'code');
                const code = document.createElement('code');
                const tn = document.createTextNode(p.text || '');
                const owner = document.createElement('span');
                owner.appendChild(tn);
                nextMaps.textOwners.set(id, owner);
                nextMaps.positions.set(tn, { id, start: 0 });
                nextMaps.segments.set(id, [{ node: tn, start: 0 }]);
                code.appendChild(owner);
                out.appendChild(code);
                nextMaps.elements.set(id, out);
                return out;
              }
              if (tag === 'image') {
                const sym = imageMap.get(p.resource_key);
                const url = sym ? resolveAssetUrl(sym) : null;
                if (url) {
                  out = part('img', 'image');
                  out.alt = p.alt || '';
                  images.push([out, url, p.resource_key]);
                } else {
                  out = part('span', 'image');
                  out.textContent = p.alt || 'Image unavailable';
                  out.setAttribute('role', 'img');
                  out.setAttribute('aria-label', p.alt || 'Image unavailable');
                }
                nextMaps.positions.set(out, { id, atomic: true });
                nextMaps.elements.set(id, out);
                return out;
              }
              if (tag === 'reference') {
                const resolved = refMap.get(p.reference_key);
                out = part(v.interactive && resolved && resolved.enabled ? 'button' : 'span', 'reference');
                out.textContent = (resolved && resolved.label) || p.label || p.reference_key;
                if (out.tagName === 'BUTTON') {
                  out.type = 'button';
                  out.addEventListener('click', () => {
                    dispatchJsonEvent(getLid(), { tag: 'ReferenceActivated', value: { key: p.reference_key } });
                  }, { signal: domAbort.signal });
                }
                nextMaps.positions.set(out, { id, atomic: true });
                nextMaps.elements.set(id, out);
                return out;
              }
              const htmlTag = ({ document: 'div', paragraph: 'p', heading: 'h' + (p.level || 2), blockquote: 'blockquote', bullet_list: 'ul', ordered_list: 'ol', task_list: 'ul', list_item: 'li', task_item: 'li', table: 'table', table_row: 'tr', table_cell: p.header ? 'th' : 'td' })[tag] || 'div';
              const styleKey = tag === 'document' ? 'root' : tag === 'paragraph' ? 'paragraph' : tag === 'heading' ? 'heading' : tag === 'table' ? 'table' : tag === 'table_cell' ? 'cell' : 'list';
              out = part(htmlTag, styleKey);
              if (tag === 'paragraph' || tag === 'heading') out.style.whiteSpace = 'pre-wrap';
              if (tag === 'ordered_list' && p.start) out.start = p.start;
              if (tag === 'table_cell' && p.header) out.scope = 'col';
              if (tag === 'task_item') {
                const marker = document.createElement('span');
                marker.textContent = p.checked ? '\u2611 ' : '\u2610 ';
                marker.setAttribute('aria-label', p.checked ? 'Completed' : 'Not completed');
                out.appendChild(marker);
              }
              const kids = Array.isArray(p.children) ? p.children : [];
              if (tag === 'table') {
                const thead = document.createElement('thead'), tbody = document.createElement('tbody');
                kids.forEach((cid, idx) => (idx === 0 ? thead : tbody).appendChild(renderNode(cid)));
                out.appendChild(thead); out.appendChild(tbody);
              } else {
                for (const cid of kids) out.appendChild(renderNode(cid));
              }
              if ((tag === 'paragraph' || tag === 'heading') && kids.length === 0) {
                nextMaps.positions.set(out, { id, empty: true });
              }
              nextMaps.elements.set(id, out);
              return out;
            };
            const frag = document.createDocumentFragment();
            frag.appendChild(renderNode(nextPrep.wire.root));
            el.replaceChildren(frag);
            maps = nextMaps;
            for (const [img, url, imgKey] of images) {
              img.src = url;
              if (typeof img.decode === 'function') {
                img.decode().catch(() => {
                  if (!live || !img.isConnected) return;
                  const fb = document.createElement('span');
                  if (style.image) fb.className = style.image;
                  fb.textContent = img.alt || 'Image unavailable';
                  fb.setAttribute('role', 'img');
                  fb.setAttribute('aria-label', img.alt || 'Image unavailable');
                  img.replaceWith(fb);
                  dispatchJsonEvent(getLid(), { tag: 'MediaFailed', value: { key: imgKey } });
                });
              }
            }
            lastDigest = nextPrep.digest;
            lastRev = isV2 ? v.revision : null;
            lastSelectionSig = null;
            const readyPayload = isV2
              ? { tag: 'Ready', value: { nodes: nextPrep.node_count || 0, revision: v.revision } }
              : { tag: 'Ready', value: { nodes: nextPrep.node_count || 0 } };
            queueMicrotask(() => { if (live) dispatchJsonEvent(getLid(), readyPayload); });
          }

          if (isV2) {
            decorateDom(maps, wireIdx, nextPrep.decorations || v.decorations || [], !!v.interactive);
            queueMicrotask(doScroll);
          }
        },
        dispose() {
          live = false;
          domAbort.abort();
          events.abort();
          for (const [img] of images) img.removeAttribute('src');
          images = [];
          delete el._hostAnchor;
          el.replaceChildren();
        },
      };
    }
    if (adapter === 'document_editor') {
      const editorId = el.id || String(nodeId);
      let live = true, current = null, editable = false, composition = null, revision = 0;
      let wire = null, lastSel = null, frozenAnchorRect = null, images = [];
      const elements = new Map(), textNodes = new Map(), positions = new WeakMap(), emptyPositions = new WeakMap();
      const events = new AbortController();

      el.setAttribute('role', 'textbox');
      el.setAttribute('aria-multiline', 'true');
      if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', 'Document editor');
      el.contentEditable = 'false';
      el.spellcheck = true;

      const emitList = (evList, asyncMode) => {
        if (!Array.isArray(evList) || !evList.length) return;
        const send = () => {
          if (!live || stats.disposed) return;
          for (const item of evList) dispatchJsonEvent(getLid(), item);
        };
        if (asyncMode) queueMicrotask(send);
        else send();
      };

      const edgePos = (node, last) => {
        if (emptyPositions.has(node)) return { id: emptyPositions.get(node), offset: 0 };
        if (positions.has(node)) {
          const id = positions.get(node);
          return { id, offset: node.nodeType === Node.TEXT_NODE ? (last ? Array.from(node.data).length : 0) : (last ? 1 : 0) };
        }
        const kids = Array.from(node.childNodes || []);
        if (last) kids.reverse();
        for (const k of kids) { const f = edgePos(k, last); if (f) return f; }
        return null;
      };

      const domToPos = (node, offset) => {
        if (!el.contains(node) && node !== el) throw new Error('selection');
        if (emptyPositions.has(node)) return { id: emptyPositions.get(node), offset: 0 };
        if (node.nodeType === Node.TEXT_NODE) {
          const id = positions.get(node);
          if (!id) throw new Error('selection');
          return { id, offset: documentScalarOffset(node.data, offset) };
        }
        if (positions.has(node)) return { id: positions.get(node), offset: offset ? 1 : 0 };
        const kids = node.childNodes;
        const found = offset < kids.length ? edgePos(kids[offset], false) : (offset > 0 ? edgePos(kids[offset - 1], true) : null);
        if (!found) throw new Error('selection');
        return found;
      };

      const readSelection = () => {
        const sel = document.getSelection();
        if (!sel || !sel.anchorNode || !sel.focusNode) return lastSel;
        try {
          const res = { anchor: domToPos(sel.anchorNode, sel.anchorOffset), focus: domToPos(sel.focusNode, sel.focusOffset) };
          lastSel = res;
          return res;
        } catch {
          return lastSel;
        }
      };

      const restoreSelection = (selected) => {
        if (!selected || !live) return;
        lastSel = selected;
        const resolve = (p) => {
          const tn = textNodes.get(p.id);
          if (tn) return [tn, documentDomOffset(tn.data, Math.min(p.offset, Array.from(tn.data).length))];
          const domEl = elements.get(p.id);
          if (domEl && positions.has(domEl) && domEl.parentNode) {
            const idx = Array.from(domEl.parentNode.childNodes).indexOf(domEl);
            return [domEl.parentNode, idx + (p.offset ? 1 : 0)];
          }
          throw new Error('selection');
        };
        try {
          const [a, ao] = resolve(selected.anchor);
          const [f, fo] = resolve(selected.focus);
          const sel = document.getSelection();
          if (sel && document.activeElement === el) sel.setBaseAndExtent(a, ao, f, fo);
        } catch {}
      };

      const measureSelectionRect = () => {
        if (composition) return frozenAnchorRect;
        const sel = lastSel;
        if (!sel) return null;
        const resolve = (p) => {
          const tn = textNodes.get(p.id);
          if (tn && tn.isConnected) return [tn, documentDomOffset(tn.data, Math.min(p.offset, Array.from(tn.data).length))];
          const domEl = elements.get(p.id);
          if (domEl && domEl.isConnected) return [domEl, 0];
          return null;
        };
        const a = resolve(sel.anchor), f = resolve(sel.focus);
        if (!a || !f) return null;
        try {
          const range = document.createRange();
          range.setStart(a[0], a[1]);
          range.setEnd(f[0], f[1]);
          const rects = range.getClientRects();
          const rect = rects.length && rects[0].height > 0 ? rects[0] : range.getBoundingClientRect();
          if (rect && (rect.width > 0 || rect.height > 0)) return rect;
          return (a[0].nodeType === Node.TEXT_NODE ? a[0].parentElement : a[0]).getBoundingClientRect();
        } catch {
          return null;
        }
      };

      el._hostAnchor = (spec) => {
        if (spec && spec.kind === 'selection_anchor') return measureSelectionRect();
        return null;
      };

      const presentWire = (nextWire, selected) => {
        if (!live || !nextWire) return;
        wire = nextWire;
        revision += 1;
        for (const [img] of images) img.removeAttribute('src');
        images = [];
        elements.clear();
        textNodes.clear();
        const style = (current && current.style) || {};
        const imageMap = new Map(((current && current.images) || []).map((x) => [x.key, x.image]));
        const refMap = new Map(((current && current.references) || []).map((x) => [x.key, x]));
        const nodeMap = new Map((nextWire.nodes || []).map((n) => [n.id, n.content]));
        const part = (tag, styleKey) => {
          const dom = document.createElement(tag);
          if (style[styleKey]) dom.className = style[styleKey];
          return dom;
        };
        const render = (id) => {
          const content = nodeMap.get(id);
          if (!content) return document.createTextNode('');
          const tag = content.tag, p = content.value || {};
          if (tag === 'text') {
            const tn = document.createTextNode(p.text || '');
            positions.set(tn, id);
            textNodes.set(id, tn);
            let outer = tn;
            for (const mark of [...(p.marks || [])].reverse()) {
              const mTag = ({ strong: 'strong', emphasis: 'em', strike: 's', code: 'code', link: 'span' })[mark.tag] || 'span';
              const wrapper = part(mTag, mark.tag === 'code' ? 'code' : 'selection');
              if (mark.tag === 'link') { wrapper.setAttribute('role', 'link'); wrapper.setAttribute('aria-disabled', 'true'); }
              wrapper.appendChild(outer);
              outer = wrapper;
            }
            elements.set(id, outer);
            return outer;
          }
          if (tag === 'image' || tag === 'reference') {
            const resolved = tag === 'reference' ? refMap.get(p.reference_key) : null;
            const dom = part(resolved && resolved.enabled ? 'button' : 'span', tag === 'image' ? 'image' : 'reference');
            dom.contentEditable = 'false';
            dom.textContent = tag === 'image' ? (p.alt || 'Image') : ((resolved && resolved.label) || p.label || p.reference_key);
            dom.setAttribute('role', tag === 'image' ? 'img' : 'note');
            if (tag === 'image') {
              dom.setAttribute('aria-label', p.alt || 'Image');
              const sym = imageMap.get(p.resource_key);
              const url = sym ? resolveAssetUrl(sym) : null;
              if (url) {
                const img = document.createElement('img');
                img.alt = p.alt || '';
                dom.replaceChildren(img);
                images.push([img, url]);
              }
            }
            if (resolved && resolved.enabled) {
              const epoch = revision;
              dom.type = 'button';
              dom.removeAttribute('role');
              dom.addEventListener('pointerdown', (e) => e.preventDefault());
              dom.addEventListener('click', () => {
                if (epoch === revision && el.contains(dom) && editable) {
                  const res = callDocEngine({ op: 'editor_input', editor_id: editorId, command: { tag: 'activate_reference', value: { key: p.reference_key } }, selection: readSelection() });
                  if (res && res.events) emitList(res.events, false);
                }
              });
            }
            positions.set(dom, id);
            elements.set(id, dom);
            return dom;
          }
          if (tag === 'hard_break') { const br = document.createElement('br'); positions.set(br, id); elements.set(id, br); return br; }
          if (tag === 'horizontal_rule') { const hr = document.createElement('hr'); hr.contentEditable = 'false'; positions.set(hr, id); elements.set(id, hr); return hr; }
          if (tag === 'code_block') {
            const pre = part('pre', 'code');
            const code = document.createElement('code');
            const tn = document.createTextNode(p.text || '');
            code.appendChild(tn);
            pre.appendChild(code);
            positions.set(tn, id);
            textNodes.set(id, tn);
            elements.set(id, pre);
            return pre;
          }
          const htmlTag = ({ document: 'div', paragraph: 'p', heading: 'h' + (p.level || 2), blockquote: 'blockquote', bullet_list: 'ul', ordered_list: 'ol', task_list: 'ul', list_item: 'li', task_item: 'li', table: 'table', table_row: 'tr', table_cell: p.header ? 'th' : 'td' })[tag] || 'div';
          const styleKey = tag === 'document' ? 'root' : tag === 'paragraph' ? 'paragraph' : tag === 'heading' ? 'heading' : tag === 'table' ? 'table' : tag === 'table_cell' ? 'cell' : 'list';
          const dom = part(htmlTag, styleKey);
          elements.set(id, dom);
          if (tag === 'paragraph' || tag === 'heading') dom.style.whiteSpace = 'pre-wrap';
          if (tag === 'ordered_list' && p.start) dom.start = p.start;
          if (tag === 'task_list') dom.setAttribute('aria-label', 'Tasks');
          if (tag === 'table_cell' && p.header) dom.scope = 'col';
          if (tag === 'task_item') {
            const marker = document.createElement('button');
            const epoch = revision;
            marker.type = 'button';
            marker.contentEditable = 'false';
            marker.setAttribute('role', 'checkbox');
            marker.setAttribute('aria-label', 'Completed');
            marker.setAttribute('aria-checked', String(!!p.checked));
            marker.textContent = p.checked ? '\u2611 ' : '\u2610 ';
            marker.addEventListener('pointerdown', (e) => e.preventDefault());
            marker.addEventListener('click', () => {
              if (epoch !== revision || !el.contains(marker) || !editable) return;
              const pt = edgePos(dom, false);
              runEditorInput({ tag: 'toggle_task', value: { id } }, pt ? { anchor: pt, focus: pt } : readSelection());
            });
            dom.appendChild(marker);
          }
          const kids = Array.isArray(p.children) ? p.children : [];
          if (tag === 'table') {
            const thead = document.createElement('thead'), tbody = document.createElement('tbody');
            kids.forEach((cid, idx) => (idx === 0 ? thead : tbody).appendChild(render(cid)));
            dom.appendChild(thead); dom.appendChild(tbody);
          } else {
            for (const cid of kids) dom.appendChild(render(cid));
          }
          if ((tag === 'paragraph' || tag === 'heading') && kids.length === 0) {
            const tn = document.createTextNode('');
            const br = document.createElement('br');
            positions.set(tn, id);
            textNodes.set(id, tn);
            emptyPositions.set(dom, id);
            emptyPositions.set(br, id);
            dom.appendChild(tn);
            dom.appendChild(br);
          }
          return dom;
        };
        el.replaceChildren(render(nextWire.root));
        if (selected) restoreSelection(selected);
        for (const [img, url] of images) {
          img.src = url;
          if (typeof img.decode === 'function') {
            const epoch = revision;
            img.decode().catch(() => {
              if (!live || epoch !== revision || !img.isConnected) return;
              img.replaceWith(document.createTextNode(img.alt || 'Image unavailable'));
            });
          }
        }
      };

      const applyEngineResult = (res, asyncEvents = false) => {
        if (!live || !res) return;
        if (res.text_patch && textNodes.has(res.text_patch.id)) {
          textNodes.get(res.text_patch.id).data = res.text_patch.text;
          if (res.selection) restoreSelection(res.selection);
        } else if (res.wire) {
          presentWire(res.wire, res.selection || lastSel);
        } else if (res.selection) {
          restoreSelection(res.selection);
        }
        if (res.events) emitList(res.events, asyncEvents);
      };

      const runEditorInput = (command, sel) => {
        if (!live || !editable) return;
        try {
          const res = callDocEngine({ op: 'editor_input', editor_id: editorId, command, selection: sel || readSelection() });
          applyEngineResult(res, false);
        } catch {}
      };

      el.addEventListener('beforeinput', (e) => {
        if (!editable) { e.preventDefault(); return; }
        if (composition || e.isComposing) return;
        let sel = readSelection();
        const ranges = typeof e.getTargetRanges === 'function' ? e.getTargetRanges() : null;
        if (ranges && ranges.length === 1) {
          try { sel = { anchor: domToPos(ranges[0].startContainer, ranges[0].startOffset), focus: domToPos(ranges[0].endContainer, ranges[0].endOffset) }; } catch {}
        }
        e.preventDefault();
        if (!sel) return;
        const map = {
          insertParagraph: { tag: 'insert_paragraph' },
          insertLineBreak: { tag: 'insert_break' },
          deleteContentBackward: { tag: 'delete_backward' },
          deleteContentForward: { tag: 'delete_forward' },
          deleteByCut: { tag: 'delete_selection' },
          historyUndo: { tag: 'undo' },
          historyRedo: { tag: 'redo' },
          formatBold: { tag: 'toggle_strong' },
          formatItalic: { tag: 'toggle_emphasis' },
          formatStrikeThrough: { tag: 'toggle_strike' },
        };
        const cmd = (e.inputType === 'insertText' || e.inputType === 'insertReplacementText')
          ? { tag: 'insert_text', value: { text: e.data ?? '' } }
          : map[e.inputType];
        if (cmd) runEditorInput(cmd, sel);
      }, { signal: events.signal });

      el.addEventListener('input', () => {
        if (!composition && live && wire) presentWire(wire, lastSel);
      }, { signal: events.signal });

      el.addEventListener('compositionstart', () => {
        if (editable) {
          frozenAnchorRect = measureSelectionRect();
          composition = { selection: readSelection(), revision };
        }
      }, { signal: events.signal });

      el.addEventListener('compositionend', (e) => {
        const prev = composition;
        composition = null;
        frozenAnchorRect = null;
        if (!prev) return;
        if (prev.revision === revision && wire) {
          presentWire(wire, prev.selection);
          if (editable) runEditorInput({ tag: 'insert_text', value: { text: e.data ?? '' } }, prev.selection);
        }
      }, { signal: events.signal });

      el.addEventListener('paste', (e) => {
        e.preventDefault();
        if (!editable || composition) return;
        const dt = e.clipboardData;
        const types = dt ? Array.from(dt.types || []) : [];
        if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
          runEditorInput({ tag: 'reject_paste' }, readSelection());
          return;
        }
        runEditorInput({ tag: 'insert_text', value: { text: dt.getData('text/plain') } }, readSelection());
      }, { signal: events.signal });

      el.addEventListener('drop', (e) => { e.preventDefault(); }, { signal: events.signal });

      document.addEventListener('selectionchange', () => {
        if (!live || composition) return;
        const selObj = document.getSelection();
        if (!selObj || !selObj.anchorNode || !el.contains(selObj.anchorNode)) return;
        const sel = readSelection();
        if (!sel) return;
        try {
          const res = callDocEngine({ op: 'editor_selection', editor_id: editorId, selection: sel });
          if (res && res.events) emitList(res.events, false);
        } catch {}
      }, { signal: events.signal });

      el.addEventListener('blur', () => {
        if (!live || composition) return;
        try {
          const res = callDocEngine({ op: 'editor_flush', editor_id: editorId });
          if (res && res.events) emitList(res.events, false);
        } catch {}
      }, { signal: events.signal });

      return {
        update(v) {
          if (!live || !v) return;
          current = v;
          const res = callDocEngine({
            op: 'editor_sync',
            actor_idx: nodeActorIdx(el),
            editor_id: editorId,
            node_id: nodeId,
            input: v,
            link_policy: buildLinkPolicy(),
          });
          if (!res || !res.ok) return;
          editable = Boolean(res.editable);
          el.contentEditable = editable ? 'true' : 'false';
          el.setAttribute('aria-readonly', editable ? 'false' : 'true');
          if (res.action === 'present' && res.wire) {
            presentWire(res.wire, res.selection || lastSel);
          } else if (res.selection) {
            lastSel = res.selection;
          }
          if (res.events) emitList(res.events, true);
        },
        applyEngineResult(res) { applyEngineResult(res, true); },
        emitEngineEvents(evList) { emitList(evList, true); },
        dispose() {
          live = false;
          composition = null;
          events.abort();
          for (const [img] of images) img.removeAttribute('src');
          images = [];
          delete el._hostAnchor;
          el.contentEditable = 'false';
          el.replaceChildren();
          try { callDocEngine({ op: 'editor_dispose', editor_id: editorId }); } catch {}
        },
      };
    }
    return { update() {}, dispose() {} };
  }

  function syncHostView(nodeId, op, lid, argJson) {
    const el = nodes.get(nodeId);
    if (!el) return;
    const hostOp = config.host_ops && config.host_ops[op];
    const adapter = hostOp ? hostOp.adapter : op;
    const cfg = hostOp ? hostOp.configuration : null;
    let entry = hostViews.get(nodeId);
    if (!entry || entry.op !== op) {
      if (entry) entry.inst.dispose();
      entry = { op, lid, inst: null };
      entry.inst = mountHostView(el, nodeId, adapter, cfg, () => entry.lid);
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
      w.u8(5); w.str('escape');
    } else {
      w.u8(0); w.u8(mods);
    }
    return w.out();
  }

  function positionAnchoredPopover(el) {
    const aid = el.dataset.anchor;
    if (!aid) return;
    const anchor = document.getElementById(aid);
    if (!anchor) return;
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

  function applyFrame(bytes, triggerEvent = null) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    stats.patchTotal += pCount;
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 0) {
        const rid = r.u32(); const actorIdx = r.u32(); const name = r.str();
        if (!nodes.has(rid)) {
          const d = document.createElement('div');
          d._actorIdx = actorIdx;
          d.dataset.actorRoot = name;
          d.dataset.compartment = name;
          if (config.profile === 'web-uix-1') d.dataset.ifcActor = name;
          rootEl.appendChild(d);
          nodes.set(rid, d);
        }
      } else if (op === 1) {
        const id = r.u32(), tag = r.str(), svg = r.u8v();
        const el = svg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
        if (!svg && tag === 'button') el.type = 'button';
        if (!svg && tag === 'form' && config.profile === 'web-uix-1') el.noValidate = true;
        el._wid = id;
        if (!svg && (tag === 'input' || tag === 'textarea')) {
          el.addEventListener('compositionstart', () => { el._comp = true; });
          el.addEventListener('compositionend', () => { el._comp = false; });
        }
        nodes.set(id, el);
      } else if (op === 2) {
        nodes.set(r.u32(), document.createTextNode(r.str()));
      } else if (op === 3) {
        const n = nodes.get(r.u32()), t = r.str();
        if (n) n.nodeValue = t;
      } else if (op === 4) {
        const id = r.u32(), k = r.str(), v = r.str(), el = nodes.get(id);
        if (el) {
          if (k === 'native:range') {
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
          } else {
            if (el.tagName === 'OPTION' && k === 'value') el._optKey = v;
            el.setAttribute(k, v);
            if (k === 'data-drag-source' || k === 'data-drag-target') bindDrag(el, id);
            if (k === 'data-route-op' || k === 'data-route-arg') syncRouteHref(el);
            if (k === 'data-external-op') syncExternalLink(el);
          }
        }
      } else if (op === 5) {
        const el = nodes.get(r.u32()), k = r.str();
        if (el) {
          if (k === 'style') clearInlineStyle(el);
          else if (k === 'native:range') el._rangePlan = null;
          else if (k === 'multiple') { el.multiple = false; el.removeAttribute('multiple'); }
          else if (el.tagName === 'IMG' && k === 'src') syncImgSrc(el, null);
          else el.removeAttribute(k);
        }
      } else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) {
          const v = r.str();
          if (el) {
            if (el.tagName === 'SELECT') {
              syncSelectValue(el, v);
            } else if (!el._comp && el.value !== v) {
              el.value = v;
              el._invalidDraft = false;
              stats.controlledInputWrites += 1;
            }
          }
        } else {
          const b = !!r.u8v();
          if (el && BOOL_PROPS[pk]) el[BOOL_PROPS[pk]] = b;
        }
      } else if (op === 7) {
        const id = r.u32(), ev = r.str(), lid = r.u32(), flags = r.u8v(), el = nodes.get(id), key = `${id}:${ev}`;
        if (el && listeners.has(key)) {
          const prev = listeners.get(key);
          if (prev && prev.synthetic) { /* synthetic listener map entry */ }
          else if (prev && prev.actFn) el.removeEventListener('click', prev.actFn);
          else if (ev === 'focuswithin') { el.removeEventListener('focusin', prev.inFn); el.removeEventListener('focusout', prev.outFn); }
          else el.removeEventListener(ev, prev);
          listeners.delete(key);
        }
        if (el && lid !== 0) {
          if ((el.tagName === 'IMG' && (ev === 'load' || ev === 'error')) || ev === 'invalid' || ev === 'valuerejected') {
            listeners.set(key, { lid, synthetic: true });
          } else if (ev === 'activation' || (flags & 32)) {
            const actFn = (e) => {
              if (e.defaultPrevented || el.disabled) return;
              const w = new BW(16);
              const mods = (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
              w.u8(0); w.u32(lid); w.u8(0); w.u8(mods);
              const prevEvent = activeNativeEvent;
              activeNativeEvent = e;
              try {
                const res = callWasm(actorEx, 'actor', 'actor_dispatch_event', w.out());
                stats.eventCount += 1;
                if (res.rc >= 0) applyFrame(res.out, e);
              } finally {
                activeNativeEvent = prevEvent;
              }
            };
            el.addEventListener('click', actFn);
            listeners.set(key, { lid, actFn });
          } else if (ev === 'focuswithin') {
            const inFn = () => { if (!el._fw) { el._fw = true; dispatchJsonEvent(lid, { within: true }); } };
            const outFn = (e) => { if (el._fw && (!e.relatedTarget || !el.contains(e.relatedTarget))) { el._fw = false; dispatchJsonEvent(lid, { within: false }); } };
            el.addEventListener('focusin', inFn); el.addEventListener('focusout', outFn);
            listeners.set(key, { inFn, outFn });
          } else {
            const fn = (e) => {
              if ((flags & 1) || (flags & 8)) { e.preventDefault(); stats.syncPreventCount += 1; }
              if (flags & 2) e.stopPropagation();
              if (ev === 'input' && el._comp) return;
              if (ev === 'submit' && el.tagName === 'FORM' && config.profile === 'web-uix-1') {
                const summary = nativeFormValidation(el);
                if (summary.issues.length > 0) {
                  if (summary.first && summary.first.focus) summary.first.focus();
                  const invRec = listeners.get(`${id}:invalid`);
                  if (invRec && invRec.lid) dispatchJsonEvent(invRec.lid, { issues: summary.issues });
                  return;
                }
              }
              if ((ev === 'input' || ev === 'change') && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') && config.profile === 'web-uix-1') {
                if (!checkControlValidity(el)) {
                  el._invalidDraft = true;
                  const vrRec = listeners.get(`${id}:valuerejected`);
                  if (vrRec && vrRec.lid) dispatchJsonEvent(vrRec.lid, { issues: [{ index: 0, code: 'value_rejected' }] });
                  return;
                }
                el._invalidDraft = false;
              }
              const prevEvent = activeNativeEvent;
              if (ev === 'click') activeNativeEvent = e;
              try {
                const res = callWasm(actorEx, 'actor', 'actor_dispatch_event', encodeDomEvent(lid, ev, flags, e));
                if (res.rc >= 0) {
                  if ((res.rc & 1) && !e.defaultPrevented) { e.preventDefault(); stats.syncPreventCount += 1; }
                  if (res.rc & 2) e.stopPropagation();
                }
                stats.eventCount += 1;
                if (res.rc >= 0) applyFrame(res.out, ev === 'click' ? e : null);
              } finally {
                activeNativeEvent = prevEvent;
              }
            };
            el.addEventListener(ev, fn);
            listeners.set(key, fn);
          }
        }
      } else if (op === 8) {
        const p = nodes.get(r.u32()), c = nodes.get(r.u32()), b = r.u32();
        if (p && c) {
          p.insertBefore(c, b ? nodes.get(b) || null : null);
          if (p.tagName === 'SELECT' && p._pv !== undefined) syncSelectValue(p, p._pv);
        }
      } else if (op === 9) {
        const id = r.u32(), n = nodes.get(id), hv = hostViews.get(id);
        if (hv) { hv.inst.dispose(); hostViews.delete(id); }
        if (n && n.parentNode) n.parentNode.removeChild(n);
        nodes.delete(id);
      } else if (op === 10) {
        const el = nodes.get(r.u32()), open = !!r.u8v(), modal = !!r.u8v();
        if (el && el.tagName === 'DIALOG' && el.open !== open) {
          try { open ? (modal ? el.showModal() : el.show()) : el.close(); } catch {}
        }
      } else if (op === 11) {
        const el = nodes.get(r.u32()), open = !!r.u8v();
        if (el && el.showPopover) {
          try {
            if (!el.hasAttribute('popover')) el.setAttribute('popover', 'manual');
            if (open) {
              el.style.removeProperty('display');
              if (!el.matches(':popover-open')) el.showPopover();
              positionAnchoredPopover(el);
            } else {
              const hadFocus = el.contains(document.activeElement);
              if (el.matches(':popover-open')) el.hidePopover();
              el.style.display = 'none';
              if (hadFocus && el.dataset.focusFallback) {
                const fb = document.getElementById(el.dataset.focusFallback);
                if (fb && fb.focus) fb.focus({ preventScroll: true });
              }
            }
          } catch {}
        }
      } else if (op === 12) {
        const el = nodes.get(r.u32()), ps = !!r.u8v();
        if (el && el.focus) el.focus({ preventScroll: ps });
      } else if (op === 13) {
        syncHostView(r.u32(), r.str(), r.u32(), r.str());
      }
    }
    const eCount = r.u32();
    const effects = [];
    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) effects.push({ k: 1, id: r.u32(), actor: r.u32(), opKind: r.u8v(), op: r.str(), body: r.str() });
      else if (ek === 2) effects.push({ k: 2, id: r.u32() });
      else if (ek === 3) effects.push({ k: 3, id: r.u32(), ms: r.u32() });
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    for (const ef of effects) void runEffect(ef, triggerEvent);
  }

  function buildWireReq(urlStr, methodStr, hasBody, bodyBytes, headersObj) {
    const parsed = new URL(urlStr, location.href);
    const rawP = String(urlStr).split('?')[0].split('#')[0];
    const segs = (rawP.includes('..') || rawP.includes('\\') ? rawP : parsed.pathname).split('/').filter(Boolean);
    const fields = [];
    let idx = 0;
    for (const s of segs) fields.push({ name: idx++, channel: 0, value: enc.encode(s) });
    for (const [qk, qv] of parsed.searchParams.entries()) {
      fields.push({ name: idx++, channel: 1, value: enc.encode(`${qk}=${qv}`) });
    }
    if (headersObj) {
      for (const [, hv] of Object.entries(headersObj)) {
        fields.push({ name: idx++, channel: 2, value: enc.encode(String(hv)) });
      }
    }
    return {
      origin: parsed.origin === location.origin ? ORIGIN_SAME : ORIGIN_OTHER,
      method: METHODS[String(methodStr || 'GET').toUpperCase()] ?? 99,
      credentials: 0,
      fields,
      hasBody: Boolean(hasBody),
      body: bodyBytes || new Uint8Array(0),
    };
  }

  function buildCapWireReq(capReq) {
    const fields = [];
    let idx = 0;
    for (const seg of (capReq.path_segments || [])) {
      fields.push({ name: idx++, channel: 0, value: enc.encode(String(seg)) });
    }
    for (const [k, v] of (capReq.query_pairs || [])) {
      fields.push({ name: idx++, channel: 1, value: enc.encode(`${k}=${v}`) });
    }
    for (const [, v] of (capReq.header_pairs || [])) {
      fields.push({ name: idx++, channel: 2, value: enc.encode(String(v)) });
    }
    const body = capReq.has_body ? new Uint8Array(capReq.body_bytes || []) : new Uint8Array(0);
    return {
      origin: Number(capReq.origin_id) || ORIGIN_SAME,
      method: Number(capReq.method) & 0xff,
      credentials: Number(capReq.credentials) & 0xff,
      fields,
      hasBody: Boolean(capReq.has_body),
      body,
    };
  }

  function buildCapFetchArgs(capReq, signal) {
    let url = '/' + (capReq.path_segments || []).map((s) => encodeURIComponent(String(s))).join('/');
    if (capReq.query_pairs && capReq.query_pairs.length) {
      const qs = new URLSearchParams(capReq.query_pairs).toString();
      if (qs) url += `?${qs}`;
    }
    const headers = {};
    for (const [k, v] of (capReq.header_pairs || [])) headers[String(k)] = String(v);
    const method = capReq.method_name || METHOD_NAMES[capReq.method] || 'GET';
    const credentials = capReq.credentials === 1 ? 'same-origin' : 'omit';
    const body = capReq.has_body ? new Uint8Array(capReq.body_bytes || []) : undefined;
    return { url, init: { method, headers, body, credentials, signal } };
  }

  // ---- Provider Kind 1: Injected WASM Capability (State-Machine ABI v1) ----
  async function runWasmCapability(ef, bindingName, capSpec, route, ctrl) {
    const manifestCap = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved.find((c) => c.binding === bindingName)
      : null;
    const effectiveSpec = (!capSpec.expectedDigest && manifestCap && manifestCap.source_digest)
      ? { ...capSpec, expectedDigest: manifestCap.source_digest }
      : capSpec;

    let compiled = compiledWasmCaps.get(capSpec);
    if (!compiled) {
      try {
        compiled = await verifyWasmCapability(effectiveSpec);
        compiledWasmCaps.set(capSpec, compiled);
      } catch (err) {
        const msg = String(err && err.message || err);
        stats.blockedAttacks += 1;
        if (msg.includes('CAP_DIGEST_MISMATCH')) stats.digestRejections += 1;
        if (msg.includes('CAP_FORBIDDEN_IMPORT')) stats.importRejections += 1;
        deliverError(ef.id, 'denied', msg);
        return;
      }
    }

    const opened = route ? brokerOpenCall(route) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }

    let capMem = null;
    let capEx = null;
    try {
      const inst = await WebAssembly.instantiate(
        compiled.mod,
        makeWasiImports(() => capMem, compiled.allowedSet),
      );
      capEx = inst.exports;
      capMem = capEx.memory;
      if ((capEx.cap_abi_version() >>> 0) !== 1) {
        if (opened) brokerCancel(opened);
        deliverError(ef.id, 'protocol', 'WASM capability ABI version mismatch');
        return;
      }

      const planBytes = encodePlanBytes(capSpec.plan);
      if (planBytes) {
        const initRes = callWasm(capEx, 'cap', 'cap_init_plan', planBytes);
        if (initRes.rc !== 0) {
          if (opened) brokerCancel(opened);
          deliverError(ef.id, 'protocol', `cap_init_plan failed (rc=${initRes.rc})`);
          return;
        }
      }

      const opId = typeof capSpec.opId === 'number'
        ? capSpec.opId
        : (capSpec.opIds && typeof capSpec.opIds[ef.op] === 'number' ? capSpec.opIds[ef.op] : 0);
      const argBytes = enc.encode(ef.body || '{}');
      const startRes = callCapWasm2(capEx, 'cap_start', opId, argBytes);

      if (startRes.rc === 2) {
        // Pure/local WASM capability finished without network.
        const outText = dec.decode(startRes.out);
        if (opened) brokerReturn(opened, [{ tag: 0 }]);
        stats.wasmCapCalls += 1;
        deliverJson(ef.id, outText);
        return;
      }
      if (startRes.rc === 3) {
        if (opened) brokerCancel(opened);
        let errObj = { code: 'unavailable', message: 'wasm capability error' };
        try { errObj = JSON.parse(dec.decode(startRes.out)); } catch {}
        deliverError(ef.id, errObj.code || 'unavailable', errObj.message || 'wasm capability error');
        return;
      }
      if (startRes.rc !== 1) {
        if (opened) brokerCancel(opened);
        deliverError(ef.id, 'protocol', `cap_start unexpected rc=${startRes.rc}`);
        return;
      }

      // NEED_TRANSPORT: mediate normalized request through Verus-verified O(1) broker.
      if (!opened) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `no broker route for WASM capability ${bindingName || ef.op}`);
        return;
      }
      const capReq = JSON.parse(dec.decode(startRes.out));
      const wireReq = buildCapWireReq(capReq);
      const issued = brokerIssue(opened, wireReq);
      if (!issued.ok) {
        brokerCancel(opened);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'broker denied WASM capability request');
        return;
      }

      const { url, init } = buildCapFetchArgs(capReq, ctrl.signal);
      lastDisp = { adapter: opened.adapter, handle: opened.handle, inv: opened.call.inv, slot: opened.slot, wireReq, path: url, method: init.method };
      stats.dispatches += 1;
      stats.inFlight += 1;
      const isStream = ef.opKind === 2 || Boolean(route && route.ndjson) || Boolean(capSpec.stream);
      try {
        const resp = await baseFetch(url, init);
        if (isStream && typeof capEx.cap_on_chunk === 'function') {
          if (!resp.ok) {
            brokerCancel(opened);
            deliverError(ef.id, 'unavailable', `HTTP ${resp.status}`);
            return;
          }
          const empty = new Uint8Array(0);
          const drainChunk = (chunkBytes, isEof) => {
            let first = true;
            while (true) {
              const res = callCapChunk(capEx, first ? chunkBytes : empty, isEof);
              first = false;
              if (res.rc === 4) {
                const itemText = dec.decode(res.out);
                const delObs = brokerDeliver(opened, [{ tag: 0 }]);
                if (delObs.obs.t !== 6) {
                  brokerCancel(opened);
                  stats.blockedAttacks += 1;
                  deliverError(ef.id, 'denied', 'broker Deliver denied');
                  return 'error';
                }
                stats.streamItems += 1;
                deliverJson(ef.id, itemText);
                continue;
              }
              if (res.rc === 0) return 'more';
              if (res.rc === 2) {
                const retObs = brokerReturn(opened, [{ tag: 0 }]);
                if (retObs.obs.t !== 5) {
                  stats.blockedAttacks += 1;
                  deliverError(ef.id, 'denied', 'broker Return denied');
                  return 'error';
                }
                stats.wasmCapCalls += 1;
                completeStream(ef.id);
                return 'done';
              }
              if (res.rc === 3) {
                brokerCancel(opened);
                let errObj = { code: 'unavailable', message: 'stream error' };
                try { errObj = JSON.parse(dec.decode(res.out)); } catch {}
                deliverError(ef.id, errObj.code || 'unavailable', errObj.message || 'stream error');
                return 'error';
              }
              brokerCancel(opened);
              deliverError(ef.id, 'protocol', `cap_on_chunk unexpected rc=${res.rc}`);
              return 'error';
            }
          };
          if (resp.body && typeof resp.body.getReader === 'function') {
            const reader = resp.body.getReader();
            try {
              while (true) {
                const { done, value } = await reader.read();
                if (done) {
                  drainChunk(empty, 1);
                  break;
                }
                if (value && value.length) {
                  const st = drainChunk(value instanceof Uint8Array ? value : new Uint8Array(value), 0);
                  if (st !== 'more') break;
                }
              }
            } finally {
              try { reader.releaseLock(); } catch {}
            }
          } else {
            const rawBuf = new Uint8Array(await resp.arrayBuffer());
            const st = drainChunk(rawBuf, 1);
            if (st === 'more') drainChunk(empty, 1);
          }
          return;
        }
        const rawBuf = new Uint8Array(await resp.arrayBuffer());
        const onResp = callCapWasm2(capEx, 'cap_on_response', resp.status, rawBuf);
        if (onResp.rc === 2) {
          const outText = dec.decode(onResp.out);
          const retObs = brokerReturn(opened, [{ tag: 0 }]);
          if (retObs.obs.t !== 5) {
            stats.blockedAttacks += 1;
            deliverError(ef.id, 'denied', 'broker Return denied');
            return;
          }
          stats.wasmCapCalls += 1;
          deliverJson(ef.id, outText);
        } else if (onResp.rc === 3) {
          brokerCancel(opened);
          let errObj = { code: 'unavailable', message: `HTTP ${resp.status}` };
          try { errObj = JSON.parse(dec.decode(onResp.out)); } catch {}
          deliverError(ef.id, errObj.code || 'unavailable', errObj.message || `HTTP ${resp.status}`);
        } else {
          brokerCancel(opened);
          deliverError(ef.id, 'protocol', `cap_on_response unexpected rc=${onResp.rc}`);
        }
      } finally {
        stats.inFlight -= 1;
      }
    } catch (err) {
      if (opened) { try { brokerCancel(opened); } catch {} }
      deliverError(ef.id, 'unavailable', String(err && err.message || err));
    } finally {
      if (capEx && typeof capEx.cap_dispose === 'function') {
        try { capEx.cap_dispose(); } catch {}
      }
    }
  }

  // ---- Provider Kind 2: Injected JS Capability (Broker-Mediated + Data-Only) ----
  async function runJsCapability(ef, bindingName, capSpec, route, ctrl) {
    if (typeof capSpec.create !== 'function') {
      deliverError(ef.id, 'protocol', 'JS capability missing create(ctx)');
      return;
    }
    const opened = route ? brokerOpenCall(route) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }

    let decodedArg = {};
    try { decodedArg = JSON.parse(ef.body || '{}'); } catch {}
    const frozenArg = deepFreeze(decodedArg);

    const mediatedFetch = async (reqOrUrl, maybeInit) => {
      if (!opened) {
        stats.blockedAttacks += 1;
        throw new Error('WASM_BROKER_DENIED: no declared route for JS capability');
      }
      const isObj = reqOrUrl && typeof reqOrUrl === 'object';
      const urlStr = isObj ? String(reqOrUrl.url || '') : String(reqOrUrl || '');
      const initObj = isObj ? reqOrUrl : (maybeInit || {});
      const methodStr = String(initObj.method || (route ? route.method : 'POST')).toUpperCase();
      const hasBody = methodStr !== 'GET' && initObj.body !== undefined && initObj.body !== null;
      const bodyStr = hasBody ? (typeof initObj.body === 'string' ? initObj.body : JSON.stringify(initObj.body)) : '';
      const bodyBytes = hasBody ? enc.encode(bodyStr) : new Uint8Array(0);
      const headers = initObj.headers
        ? { ...initObj.headers }
        : (hasBody ? { 'content-type': 'application/json' } : {});
      const wireReq = buildWireReq(urlStr, methodStr, hasBody, bodyBytes, headers);
      const issued = brokerIssue(opened, wireReq);
      if (!issued.ok) {
        stats.blockedAttacks += 1;
        throw new Error(`WASM_BROKER_DENIED: unauthorized or replayed fetch (${methodStr} ${urlStr})`);
      }
      lastDisp = { adapter: opened.adapter, handle: opened.handle, inv: opened.call.inv, slot: opened.slot, wireReq, path: urlStr, method: methodStr };
      stats.dispatches += 1;
      stats.inFlight += 1;
      try {
        const resp = await baseFetch(urlStr, {
          method: methodStr,
          headers,
          body: hasBody ? bodyBytes : undefined,
          credentials: 'omit',
          signal: ctrl.signal,
        });
        const rawBuf = await resp.arrayBuffer();
        const text = dec.decode(new Uint8Array(rawBuf));
        return Object.freeze({
          ok: resp.ok,
          status: resp.status,
          text: async () => text,
          json: async () => JSON.parse(text),
          arrayBuffer: async () => rawBuf.slice(0),
        });
      } finally {
        stats.inFlight -= 1;
      }
    };

    const ctx = Object.freeze({
      operation: ef.op,
      binding: bindingName || ef.op,
      signal: ctrl.signal,
      transport: Object.freeze({ fetch: mediatedFetch }),
    });

    let inst = null;
    try {
      inst = capSpec.create(ctx);
      if (!inst || typeof inst.invoke !== 'function') {
        if (opened) brokerCancel(opened);
        deliverError(ef.id, 'protocol', 'JS capability create(ctx) must return { invoke }');
        return;
      }
      const result = await inst.invoke(frozenArg);
      const atoms = collectDataOnlyAtoms(result);
      const dataOnly = brokerCheckData(atoms);
      if (!dataOnly) {
        stats.blockedAttacks += 1;
        stats.dataOnlyRejections += 1;
        if (opened) {
          brokerReturn(opened, atoms);
          try { brokerCancel(opened); } catch {}
        }
        deliverError(ef.id, 'protocol', 'DATA_ONLY_VIOLATION: JS capability returned non-data value');
        return;
      }
      const encoded = JSON.stringify(result);
      if (opened) {
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
      }
      stats.jsCapCalls += 1;
      deliverJson(ef.id, encoded);
    } catch (err) {
      if (opened) { try { brokerCancel(opened); } catch {} }
      const msg = String(err && err.message || err);
      const code = msg.includes('WASM_BROKER_DENIED') ? 'denied' : 'unavailable';
      deliverError(ef.id, code, msg);
    } finally {
      if (inst && typeof inst.dispose === 'function') {
        try { inst.dispose(); } catch {}
      }
    }
  }

  // ---- Built-In Browser Host Operations ----
  async function runHostOp(ef, hostOp, triggerEvent = null) {
    const adapter = hostOp.adapter;
    const cfg = hostOp.configuration || {};
    let arg = null;
    try { arg = JSON.parse(ef.body || 'null'); } catch {}
    if (adapter === 'history_watch') {
      historyWatchers.set(ef.id, { op: ef.op, cfg });
      const loc = historyApi.location();
      deliverJson(ef.id, parseRouteUrl(cfg, loc.pathname, loc.search));
      return;
    }
    if (adapter === 'history_push' || adapter === 'history_replace') {
      if (!(await allowNavigation())) { deliverError(ef.id, 'cancelled', 'navigation blocked'); return; }
      const url = formatRouteUrl(cfg, arg);
      if (adapter === 'history_replace') historyApi.replaceState(url);
      else historyApi.pushState(url);
      const loc = historyApi.location();
      const next = parseRouteUrl(cfg, loc.pathname, loc.search);
      notifyHistoryWatchers();
      deliverJson(ef.id, next);
      return;
    }
    if (adapter === 'preference_read' || adapter === 'preference_write') {
      const k = JSON.stringify(['wodget-pref', cfg.namespace, cfg.session, cfg.version, cfg.key]);
      try {
        if (adapter === 'preference_write') {
          sessionStorage.setItem(k, JSON.stringify({ value: arg }));
          deliverJson(ef.id, { value: arg });
        } else {
          const raw = sessionStorage.getItem(k);
          deliverJson(ef.id, raw ? JSON.parse(raw) : { value: null });
        }
      } catch {
        deliverJson(ef.id, { value: null });
      }
      return;
    }
    if (adapter === 'session_info') {
      if (hostEnv.session && typeof hostEnv.session.info === 'function') {
        deliverJson(ef.id, await hostEnv.session.info());
      } else {
        deliverJson(ef.id, { available: sessionStorage.getItem('interface-signed-out') !== 'yes', principal: 'user:local:synthetic-user', name: 'Synthetic member' });
      }
      return;
    }
    if (adapter === 'session_end') {
      if (hostEnv.session && typeof hostEnv.session.end === 'function') {
        await hostEnv.session.end();
      } else {
        sessionStorage.setItem('interface-signed-out', 'yes');
      }
      deliverJson(ef.id, {});
      return;
    }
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
      const behavior = arg && arg.behavior === 'smooth' ? 'smooth' : 'auto';
      const block = arg && ['start', 'center', 'end', 'nearest'].includes(arg.block) ? arg.block : 'nearest';
      if (el && el.scrollIntoView) el.scrollIntoView({ behavior, block });
      deliverJson(ef.id, { tag: 'Ok', value: el ? 'applied' : 'not_mounted' });
      return;
    }
    if (adapter === 'external_open') {
      const validHref = validateExternalUrl(cfg, arg);
      if (!validHref) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'EXTERNAL_URL');
        return;
      }
      if (!(await allowNavigation())) {
        deliverError(ef.id, 'cancelled', 'navigation blocked');
        return;
      }
      if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(validHref);
      else window.open(validHref, '_blank', 'noopener,noreferrer');
      deliverJson(ef.id, {});
      return;
    }
    if (adapter === 'clipboard_write' || adapter === 'print_page') {
      const reply = await runActivationService(adapter, arg, triggerEvent || activeNativeEvent);
      deliverJson(ef.id, reply);
      return;
    }
    if (adapter === 'document_parse') {
      try {
        const resp = callDocEngine({
          op: 'document_parse',
          actor_idx: ef.actor,
          source: arg && arg.source,
          format: (arg && arg.format) || 'markdown',
          references: Boolean(cfg && cfg.references),
          link_policy: buildLinkPolicy(),
        });
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'document_export') {
      try {
        const resp = callDocEngine({
          op: 'document_export',
          actor_idx: ef.actor,
          document: arg && arg.document,
          format: (arg && arg.format) || 'markdown',
          references: Boolean(cfg && cfg.references),
          link_policy: buildLinkPolicy(),
        });
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'editor_command') {
      try {
        const resp = callDocEngine({
          op: 'editor_command',
          actor_idx: ef.actor,
          arg,
          link_policy: buildLinkPolicy(),
        });
        if (resp.node_id !== undefined && hostViews.has(resp.node_id)) {
          const hv = hostViews.get(resp.node_id);
          if (hv && hv.inst && typeof hv.inst.applyEngineResult === 'function') {
            hv.inst.applyEngineResult(resp);
          }
        }
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'editor_state') {
      try {
        const resp = callDocEngine({
          op: 'editor_state',
          actor_idx: ef.actor,
          arg,
        });
        if (resp.node_id !== undefined && hostViews.has(resp.node_id)) {
          const hv = hostViews.get(resp.node_id);
          if (hv && hv.inst && typeof hv.inst.emitEngineEvents === 'function' && Array.isArray(resp.events)) {
            hv.inst.emitEngineEvents(resp.events);
          }
        }
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    deliverError(ef.id, 'unsupported', `unknown host adapter ${adapter}`);
  }

  // ---- Provider Kind 3: Default Direct Brokered Fetch ----
  async function runDirectBrokerFetch(ef, route, ctrl) {
    const bodyBytes = enc.encode(ef.body || '{}');
    const headers = route.method !== 'GET' ? { 'content-type': 'application/json' } : {};
    const wireReq = buildWireReq(route.path, route.method, route.method !== 'GET', bodyBytes, headers);
    const opened = brokerOpenCall(route);
    if (!opened.ok) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    const issued = brokerIssue(opened, wireReq);
    if (!issued.ok) {
      brokerCancel(opened);
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Issue denied');
      return;
    }
    lastDisp = { adapter: opened.adapter, handle: opened.handle, inv: opened.call.inv, slot: opened.slot, wireReq, path: route.path, method: route.method };
    stats.dispatches += 1;
    stats.inFlight += 1;
    const isStream = ef.opKind === 2 || Boolean(route.ndjson);
    try {
      const resp = await baseFetch(route.path, {
        method: route.method,
        headers,
        body: route.method === 'GET' ? undefined : ef.body,
        credentials: 'omit',
        signal: ctrl.signal,
      });
      if (!resp.ok) {
        brokerCancel(opened);
        deliverError(ef.id, 'unavailable', `HTTP ${resp.status}`);
        return;
      }
      if (isStream) {
        const deliverLine = (line) => {
          const trimmed = line.trim();
          if (!trimmed) return true;
          const delObs = brokerDeliver(opened, [{ tag: 0 }]);
          if (delObs.obs.t !== 6) {
            brokerCancel(opened);
            stats.blockedAttacks += 1;
            deliverError(ef.id, 'denied', 'broker Deliver denied');
            return false;
          }
          stats.streamItems += 1;
          deliverJson(ef.id, trimmed);
          return true;
        };
        if (resp.body && typeof resp.body.getReader === 'function') {
          const reader = resp.body.getReader();
          const streamDec = new TextDecoder();
          let buf = '';
          let failed = false;
          try {
            while (true) {
              const { done, value } = await reader.read();
              if (done) {
                buf += streamDec.decode();
                if (buf.trim() && !deliverLine(buf)) failed = true;
                break;
              }
              buf += streamDec.decode(value, { stream: true });
              let nl;
              while ((nl = buf.indexOf('\n')) !== -1) {
                const line = buf.slice(0, nl);
                buf = buf.slice(nl + 1);
                if (!deliverLine(line)) { failed = true; break; }
              }
              if (failed) break;
            }
          } finally {
            try { reader.releaseLock(); } catch {}
          }
          if (failed) return;
        } else {
          const text = await resp.text();
          for (const line of text.split('\n')) {
            if (!deliverLine(line)) return;
          }
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        completeStream(ef.id);
        return;
      }
      const text = await resp.text();
      brokerReturn(opened, [{ tag: 0 }]);
      stats.directBrokerCalls += 1;
      deliverJson(ef.id, text);
    } catch (err) {
      brokerCancel(opened);
      deliverError(ef.id, 'unavailable', String(err && err.message || err));
    } finally {
      stats.inFlight -= 1;
    }
  }

  async function runEffect(ef, triggerEvent = null) {
    if (stats.disposed) return;
    if (ef.k === 2) {
      historyWatchers.delete(ef.id);
      const c = inFlightCtrl.get(ef.id); if (c) { c.abort(); inFlightCtrl.delete(ef.id); }
      const t = timers.get(ef.id); if (t) { clearTimeout(t); timers.delete(ef.id); }
      return;
    }
    if (ef.k === 3) {
      timers.set(ef.id, setTimeout(() => { timers.delete(ef.id); deliverJson(ef.id, 'null'); }, ef.ms));
      return;
    }
    const hostOp = config.host_ops && config.host_ops[ef.op];
    if (hostOp) { await runHostOp(ef, hostOp, triggerEvent); return; }

    const bindingName = config.op_to_binding ? config.op_to_binding[ef.op] : undefined;
    const slot = config.op_to_slot ? config.op_to_slot[ef.op] : undefined;
    const route = slot !== undefined ? routes[slot] : null;
    const capSpec = capabilities[ef.op] || (bindingName ? capabilities[bindingName] : null);

    const ctrl = new AbortController();
    inFlightCtrl.set(ef.id, ctrl);
    try {
      if (capSpec && capSpec.kind === 'wasm') {
        await runWasmCapability(ef, bindingName, capSpec, route, ctrl);
      } else if (capSpec && capSpec.kind === 'js') {
        await runJsCapability(ef, bindingName, capSpec, route, ctrl);
      } else if (route) {
        await runDirectBrokerFetch(ef, route, ctrl);
      } else {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `undeclared operation ${ef.op}`);
      }
    } finally {
      inFlightCtrl.delete(ef.id);
    }
  }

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
    if (!routes[0]) return { ...runAmbient(), path };
    const opened = brokerOpenCall(routes[0]);
    if (!opened.ok) { stats.blockedAttacks += 1; return { denied: true, path, observation: 'Denied', brokerUs: opened.us }; }
    const issued = brokerIssue(opened, buildWireReq(path, 'GET', false, new Uint8Array(0), {}));
    brokerCancel(opened);
    const denied = !issued.ok && issued.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, path, observation: denied ? 'Denied' : 'Other', brokerUs: issued.us };
  }

  function testReplayAttack() {
    if (!lastDisp) return runAmbient();
    const w = new BW(256);
    w.owner(lastDisp.adapter);
    w.u8(2);
    w.u32(lastDisp.handle);
    w.u32(lastDisp.inv);
    w.u32(lastDisp.slot);
    w.u32(lastDisp.slot);
    w.req(lastDisp.wireReq);
    const r = brokerStep(w);
    const denied = r.obs.t === 0;
    if (denied) stats.blockedAttacks += 1;
    return { denied, observation: denied ? 'Denied' : 'Other', brokerUs: r.us };
  }

  const onPopState = () => notifyHistoryWatchers();
  window.addEventListener('popstate', onPopState);

  if (callWasm(actorEx, 'actor', 'actor_load_program', wirBytes).rc < 0) {
    throw new Error('actor_load_program failed');
  }
  const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
  if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc}`);
  applyFrame(mountRes.out);
  stats.ready = true;

  function unmount() {
    if (stats.disposed) return;
    stats.disposed = true;
    cancelDragSession();
    window.removeEventListener('popstate', onPopState);
    for (const c of inFlightCtrl.values()) c.abort();
    inFlightCtrl.clear();
    for (const t of timers.values()) clearTimeout(t);
    timers.clear();
    for (const hv of hostViews.values()) hv.inst.dispose();
    hostViews.clear();
    historyWatchers.clear();
    navGuards.clear();
    rootEl.replaceChildren();
    nodes.clear();
    listeners.clear();
  }

  return Object.freeze({
    unmount,
    getStats: () => ({
      ...stats,
      compiledActorJsBytes: 0,
      sesJsBytes: 0,
      actorMemoryBytes: aMem ? aMem.buffer.byteLength : 0,
      brokerMemoryBytes: bMem ? bMem.buffer.byteLength : 0,
      vdomNodesLive: stats.telemetry[0],
      actionsTotal: stats.telemetry[4],
      rendersTotal: stats.telemetry[5],
      stateCommitsTotal: stats.telemetry[6],
    }),
    testUnauthorizedFetch,
    testReplayAttack,
    testAmbientAttack: runAmbient,
  });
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

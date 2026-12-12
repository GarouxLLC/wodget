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
      let live = true;
      const emit = () => { if (live) dispatchJsonEvent(getLid(), { visible: document.visibilityState !== 'hidden' }); };
      document.addEventListener('visibilitychange', emit);
      queueMicrotask(emit);
      return { update() {}, dispose() { live = false; document.removeEventListener('visibilitychange', emit); } };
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
      const val = t && 'value' in t ? String(t.value ?? '') : '';
      const num = t && (t.type === 'number' || t.type === 'range') ? Number(val) : NaN;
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
    const rect = anchor.getBoundingClientRect();
    el.style.position = 'fixed';
    el.style.margin = '0';
    el.style.left = `${Math.max(8, Math.min(window.innerWidth - 220, Math.round(rect.left)))}px`;
    el.style.top = `${Math.max(8, Math.min(window.innerHeight - 80, Math.round(rect.bottom + 4)))}px`;
  }

  function applyFrame(bytes) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    stats.patchTotal += pCount;
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 0) {
        const rid = r.u32(); r.u32(); const name = r.str();
        if (!nodes.has(rid)) {
          const d = document.createElement('div');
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
          el.setAttribute(k, v);
          if (k === 'data-drag-source' || k === 'data-drag-target') bindDrag(el, id);
          if (k === 'data-route-op' || k === 'data-route-arg') syncRouteHref(el);
        }
      } else if (op === 5) {
        const el = nodes.get(r.u32()), k = r.str();
        if (el) el.removeAttribute(k);
      } else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) {
          const v = r.str();
          if (el) {
            if (el.tagName === 'SELECT') el._pv = v;
            if (!el._comp && el.value !== v) { el.value = v; stats.controlledInputWrites += 1; }
          }
        } else {
          const b = !!r.u8v();
          if (el && BOOL_PROPS[pk]) el[BOOL_PROPS[pk]] = b;
        }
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
              if ((flags & 1) || (flags & 8)) { e.preventDefault(); stats.syncPreventCount += 1; }
              if (flags & 2) e.stopPropagation();
              if (ev === 'input' && el._comp) return;
              const res = callWasm(actorEx, 'actor', 'actor_dispatch_event', encodeDomEvent(lid, ev, flags, e));
              if (res.rc >= 0) {
                if ((res.rc & 1) && !e.defaultPrevented) { e.preventDefault(); stats.syncPreventCount += 1; }
                if (res.rc & 2) e.stopPropagation();
              }
              stats.eventCount += 1;
              if (res.rc >= 0) applyFrame(res.out);
            };
            el.addEventListener(ev, fn);
            listeners.set(key, fn);
          }
        }
      } else if (op === 8) {
        const p = nodes.get(r.u32()), c = nodes.get(r.u32()), b = r.u32();
        if (p && c) {
          p.insertBefore(c, b ? nodes.get(b) || null : null);
          if (p.tagName === 'SELECT' && p._pv !== undefined && p.value !== p._pv) p.value = p._pv;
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
            if (open) { if (!el.matches(':popover-open')) el.showPopover(); positionAnchoredPopover(el); }
            else {
              const hadFocus = el.contains(document.activeElement);
              if (el.matches(':popover-open')) el.hidePopover();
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
    for (const ef of effects) void runEffect(ef);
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
      try {
        const resp = await baseFetch(url, init);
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
  async function runHostOp(ef, hostOp) {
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
    try {
      const resp = await baseFetch(route.path, {
        method: route.method,
        headers,
        body: route.method === 'GET' ? undefined : ef.body,
        credentials: 'omit',
        signal: ctrl.signal,
      });
      const text = await resp.text();
      brokerReturn(opened, [{ tag: 0 }]);
      if (!resp.ok) { deliverError(ef.id, 'unavailable', `HTTP ${resp.status}`); return; }
      stats.directBrokerCalls += 1;
      deliverJson(ef.id, text);
    } catch (err) {
      brokerCancel(opened);
      deliverError(ef.id, 'unavailable', String(err && err.message || err));
    } finally {
      stats.inFlight -= 1;
    }
  }

  async function runEffect(ef) {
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
    if (hostOp) { await runHostOp(ef, hostOp); return; }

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

//! Injected WASM capability (`has_wasm_caps`), injected JS capability (`has_js_caps`),
//! and direct brokered fetch chunks.

pub(super) const TOP_LEVEL_WASM_CAPS: &str = r#"
const METHOD_NAMES = Object.freeze(['GET', 'POST', 'PUT', 'PATCH', 'DELETE']);
const DEFAULT_WASM_CAP_IMPORTS = Object.freeze([
  'wasi_snapshot_preview1.environ_get',
  'wasi_snapshot_preview1.environ_sizes_get',
  'wasi_snapshot_preview1.fd_write',
  'wasi_snapshot_preview1.proc_exit',
  'wasi_snapshot_preview1.fd_close',
  'wasi_snapshot_preview1.fd_seek',
]);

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

function encodePlanBytes(plan) {
  if (plan instanceof Uint8Array) return plan;
  if (plan instanceof ArrayBuffer) return new Uint8Array(plan);
  if (typeof plan === 'string') return enc.encode(plan);
  if (plan && typeof plan === 'object') return enc.encode(JSON.stringify(plan));
  return null;
}
"#;

pub(super) const TOP_LEVEL_JS_CAPS: &str = r#"
const DATA_CHECK_LIMIT = 4096;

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
"#;

pub(super) const MOUNT_WASM_CAPS: &str = r#"
  const compiledWasmCaps = new Map();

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
"#;

pub(super) const MOUNT_JS_CAPS: &str = r#"
  function brokerCheckData(atoms) {
    const w = new BW(64 + atoms.length * 2);
    w.u32(DATA_CHECK_LIMIT);
    w.atoms(atoms);
    const r = callWasm(brokerEx, 'broker', 'broker_check_data', w.out());
    return r.rc === 1;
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
"#;

pub(super) const MOUNT_DIRECT_BROKER_FETCH: &str = r#"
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
"#;

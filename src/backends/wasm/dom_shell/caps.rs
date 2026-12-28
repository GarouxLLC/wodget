//! Injected WASM capability (`has_wasm_caps`), injected JS capability (`has_js_caps`),
//! and direct brokered fetch chunks.

pub(super) const TOP_LEVEL_SHA256: &str = r#"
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
"#;

pub(super) const TOP_LEVEL_WASM_CAPS: &str = r#"
const DEFAULT_WASM_CAP_IMPORTS = Object.freeze([
  'wasi_snapshot_preview1.environ_get',
  'wasi_snapshot_preview1.environ_sizes_get',
  'wasi_snapshot_preview1.fd_write',
  'wasi_snapshot_preview1.proc_exit',
  'wasi_snapshot_preview1.fd_close',
  'wasi_snapshot_preview1.fd_seek',
]);

function callCapWasm2(ex, fn, a, payload) {
  const t0 = performance.now();
  const len = payload ? payload.length : 0;
  if (len) {
    const p = ex.cap_input_ptr(len) >>> 0;
    if (p === 0) {
      const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: cap_input_ptr(${len}) failed`);
      err.code = 'budget';
      throw err;
    }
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
    if (p === 0) {
      const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: cap_input_ptr(${len}) failed`);
      err.code = 'budget';
      throw err;
    }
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
  const rawBytes = spec.bytes instanceof Uint8Array
    ? spec.bytes
    : (spec.bytes instanceof ArrayBuffer ? new Uint8Array(spec.bytes) : null);
  if (!rawBytes || rawBytes.length < 8) throw new Error('CAP_INVALID_BYTES: missing wasm bytes');
  // Copy caller-owned bytes into an isolated private ArrayBuffer snapshot BEFORE
  // hashing so concurrent mutation during async SHA-256 cannot alter compiled bytes (TOCTOU).
  const snapshot = rawBytes.slice();

  const actualDigest = await sha256Hex(snapshot);
  if (spec.expectedDigest) {
    const expected = String(spec.expectedDigest).toLowerCase();
    if (actualDigest !== expected) {
      throw new Error(`CAP_DIGEST_MISMATCH: expected ${expected}, got ${actualDigest}`);
    }
  }

  const mod = await WebAssembly.compile(snapshot);
  const allowedSet = normalizeAllowedImports(spec.allowedImports);
  const imports = WebAssembly.Module.imports(mod);
  const observedImports = [];
  for (const imp of imports) {
    const keyDot = `${imp.module}.${imp.name}`;
    const keyColon = `${imp.module}:${imp.name}`;
    observedImports.push(keyDot);
    if (!allowedSet.has(keyDot) && !allowedSet.has(keyColon)) {
      throw new Error(`CAP_FORBIDDEN_IMPORT: ${keyDot}`);
    }
  }
  return { mod, allowedSet, actualDigest, observedImports };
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

// Return a snapshot constructed from inspected data properties. Each batch must
// pass the same broker predicate before any value can reach the actor. Only a
// complete buffered neutral response can span the bounded profile's limits.
function checkedDataSnapshot(value, complete, checkBatch) {
  const active = new Set();
  const stack = [];
  const atoms = [];
  let count = 0;

  function flush() {
    if (!atoms.length) return true;
    const ok = checkBatch(atoms);
    atoms.length = 0;
    return ok;
  }

  function visit(v) {
    if (stack.length > 64 || (!complete && count >= 2048)) return undefined;
    count++;
    atoms.push({ tag: 0 });
    if (atoms.length === DATA_CHECK_LIMIT && !flush()) return undefined;
    if (v === null || typeof v === 'string' || typeof v === 'boolean' || Number.isFinite(v)) return v;
    if (typeof v !== 'object' || active.has(v)) return undefined;

    const array = Array.isArray(v);
    const proto = Object.getPrototypeOf(v);
    if (array ? proto !== Array.prototype : proto !== Object.prototype && proto !== null) return undefined;
    const keys = Reflect.ownKeys(v);
    if (array && keys.length !== v.length + 1) return undefined;
    const copy = array ? [] : Object.create(null);
    active.add(v);
    stack.push({ source: v, copy, keys, array, index: 0 });
    return copy;
  }

  const snapshot = visit(value);
  if (snapshot === undefined) return undefined;
  while (stack.length) {
    const frame = stack[stack.length - 1];
    if (frame.index === frame.keys.length) {
      active.delete(frame.source);
      stack.pop();
      continue;
    }
    const index = frame.index++;
    const key = frame.keys[index];
    // Array own keys are ordered indices, then length. Reject holes and extras.
    if (frame.array && key === 'length' && index === frame.source.length) continue;
    if (typeof key !== 'string' || (frame.array && key !== String(index))) return undefined;
    const desc = Object.getOwnPropertyDescriptor(frame.source, key);
    if (!desc || !desc.enumerable || !Object.hasOwn(desc, 'value')) return undefined;
    const child = visit(desc.value);
    if (child === undefined) return undefined;
    frame.copy[key] = child;
  }
  return flush() ? snapshot : undefined;
}
"#;

pub(super) const MOUNT_WASM_CAPS: &str = r#"
  const preloadedWasmCaps = new Map();
  const compiledWasmCaps = new Map();

  function findApprovedManifestCap(bindingName, opName, capKey = null) {
    const approvedCaps = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved
      : [];
    return approvedCaps.find((c) =>
      (bindingName && c.binding === bindingName)
      || (opName && Array.isArray(c.operations) && c.operations.includes(opName))
      || (capKey && (c.binding === capKey || (Array.isArray(c.operations) && c.operations.includes(capKey))))
    ) || null;
  }

  // Builds ONE canonical request object from a WASM capability's normalized JSON.
  // Method is derived strictly from broker-checked numeric `method` (`METHOD_NAMES[wireReq.method]`),
  // never an unchecked `method_name`. Every query parameter binds BOTH name and value via
  // two consecutive channel=1 `Field` entries; every header binds BOTH lowercase name and
  // value via two consecutive channel=2 `Field` entries. URL is ALWAYS one validated
  // absolute `parsed.href` against the route's approved origin (`route.origin || location.origin`).
  function buildCanonicalCapRequest(capReq, route, signal) {
    const rawMethod = Number(capReq.method);
    const methodCode = (Number.isInteger(rawMethod) && rawMethod >= 0 && rawMethod < METHOD_NAMES.length)
      ? rawMethod
      : 99;
    const method = METHOD_NAMES[methodCode] || 'GET';
    const pathSegs = (capReq.path_segments || []).map((s) => String(s));
    const rawQueryPairs = Array.isArray(capReq.query_pairs) ? capReq.query_pairs : [];
    const headerPairs = (capReq.header_pairs || []).map(([k, v]) => [String(k).toLowerCase(), String(v)]);

    const fields = [];
    let idx = 0;
    let invalidReason = null;
    if (route && route.local_only) {
      invalidReason = 'local-only capability has no transport authority';
    }
    for (const seg of pathSegs) {
      if (!isSafeWirePathSegment(seg)) {
        invalidReason = invalidReason || 'unsafe capability path segment';
      }
      fields.push({ name: idx++, channel: 0, value: enc.encode(seg) });
    }
    const routeQueryParams = Array.isArray(route && route.query_params) ? route.query_params : [];
    const canonicalQuery = [];
    if (routeQueryParams.length > 0) {
      if (rawQueryPairs.length !== routeQueryParams.length) {
        invalidReason = invalidReason || 'capability query parameter count mismatch';
      }
      const pairCount = Math.min(rawQueryPairs.length, routeQueryParams.length);
      for (let i = 0; i < pairCount; i++) {
        const qSpec = routeQueryParams[i];
        const pair = rawQueryPairs[i];
        const qk = String(pair && pair[0] !== undefined ? pair[0] : '');
        const qv = pair ? pair[1] : null;
        if (qk !== qSpec.name) {
          invalidReason = invalidReason || `capability query parameter name mismatch: ${qk}`;
        }
        if (qSpec.required) {
          if (qv === null || qv === undefined) {
            invalidReason = invalidReason || `missing required query parameter ${qk}`;
          } else {
            const sv = String(qv);
            canonicalQuery.push({ name: qk, present: true, strVal: sv, fieldValue: enc.encode(sv) });
          }
        } else {
          const encodedOpt = encodeOptionalQueryValue(qv);
          canonicalQuery.push({ name: qk, present: encodedOpt.present, strVal: encodedOpt.strVal, fieldValue: encodedOpt.fieldValue });
        }
      }
    } else {
      for (const pair of rawQueryPairs) {
        const qk = String(pair && pair[0] !== undefined ? pair[0] : '');
        const qv = pair ? pair[1] : null;
        if (qv === null || qv === undefined) {
          invalidReason = invalidReason || `missing required query parameter ${qk}`;
        } else {
          const sv = String(qv);
          canonicalQuery.push({ name: qk, present: true, strVal: sv, fieldValue: enc.encode(sv) });
        }
      }
    }
    const qsParams = new URLSearchParams();
    for (const q of canonicalQuery) {
      fields.push({ name: idx++, channel: 1, value: enc.encode(q.name) });
      fields.push({ name: idx++, channel: 1, value: q.fieldValue });
      if (q.present) qsParams.append(q.name, q.strVal);
    }
    const headers = Object.create(null);
    for (const [k, v] of headerPairs) {
      fields.push({ name: idx++, channel: 2, value: enc.encode(k) });
      fields.push({ name: idx++, channel: 2, value: enc.encode(v) });
      headers[k] = v;
    }

    const hasBody = Boolean(capReq.has_body);
    const body = hasBody ? new Uint8Array(capReq.body_bytes || []) : new Uint8Array(0);
    const credentialsCode = Number(capReq.credentials) & 0xff;
    const rawOriginId = Number(capReq.origin_id);
    const capOriginId = (Number.isInteger(rawOriginId) && rawOriginId >= 0) ? rawOriginId : ORIGIN_NONE;
    const approvedOrigin = (route && route.origin) ? route.origin : location.origin;
    const resolvedOrigin = (capOriginId === ORIGIN_SAME && !(route && route.origin))
      ? location.origin
      : (idToOrigin.has(capOriginId) ? idToOrigin.get(capOriginId) : null);

    if (!invalidReason) {
      if (!resolvedOrigin) {
        invalidReason = `unapproved capability origin_id ${capOriginId}`;
      } else if (resolvedOrigin !== approvedOrigin) {
        invalidReason = `capability origin_id ${capOriginId} (${resolvedOrigin}) does not match approved origin ${approvedOrigin}`;
      } else if (typeof capReq.origin === 'string' && capReq.origin.length > 0 && capReq.origin !== approvedOrigin) {
        invalidReason = `capability origin ${capReq.origin} does not match approved origin ${approvedOrigin}`;
      }
    }

    let relUrl = '/' + pathSegs.map((s) => encodeURIComponent(s)).join('/');
    const qs = qsParams.toString();
    if (qs) relUrl += `?${qs}`;

    let parsed = null;
    if (!invalidReason) {
      try {
        parsed = new URL(relUrl, approvedOrigin);
        if (parsed.origin !== approvedOrigin || resolveOriginId(parsed.origin, route) !== capOriginId) {
          invalidReason = 'constructed capability URL origin mismatch';
        }
      } catch {
        invalidReason = 'malformed canonical capability URL';
      }
    }

    const wireReq = {
      origin: invalidReason ? ORIGIN_NONE : capOriginId,
      method: methodCode,
      credentials: credentialsCode,
      fields,
      hasBody,
      body,
    };
    const init = {
      method,
      headers,
      body: wireReq.hasBody ? wireReq.body : undefined,
      credentials: wireReq.credentials === 1 ? 'same-origin' : 'omit',
      redirect: 'error',
      signal,
    };
    return { wireReq, url: parsed ? parsed.href : '', init, invalidReason };
  }

  // Strictly enforces operator-approved manifest `source_digest` and `allowed_imports`
  // pins synchronously without network I/O. Injection-supplied `expectedDigest` or
  // `allowedImports` can NEVER override or widen manifest pins (fails closed on conflict
  // or missing required pin).
  function resolveAuthoritativeWasmSpec(bindingName, opName, capSpec) {
    const manifestCap = findApprovedManifestCap(bindingName, opName, bindingName || opName);
    const rawBytes = capSpec && capSpec.bytes;
    const inMemoryBytes = (rawBytes instanceof Uint8Array || rawBytes instanceof ArrayBuffer)
      ? rawBytes
      : null;
    const capUrl = (capSpec && (capSpec.url || capSpec.wasmUrl))
      || (typeof rawBytes === 'string' ? rawBytes : null);

    let expectedDigest = capSpec && capSpec.expectedDigest
      ? String(capSpec.expectedDigest).toLowerCase()
      : null;
    if (manifestCap && manifestCap.trust === 'confined_wasm' && !manifestCap.source_digest) {
      throw new Error('CAP_DIGEST_MISMATCH: missing required manifest source_digest pin for confined_wasm');
    }
    if (manifestCap && manifestCap.source_digest) {
      const pinnedDigest = String(manifestCap.source_digest).toLowerCase();
      if (expectedDigest && expectedDigest !== pinnedDigest) {
        throw new Error(`CAP_DIGEST_MISMATCH: injection expectedDigest (${expectedDigest}) conflicts with manifest pin (${pinnedDigest})`);
      }
      expectedDigest = pinnedDigest;
    }

    let allowedImports = capSpec ? capSpec.allowedImports : undefined;
    const hasManifestImportPin = Boolean(
      manifestCap && (
        manifestCap.trust === 'confined_wasm'
        || (Array.isArray(manifestCap.allowed_imports) && manifestCap.allowed_imports.length > 0)
      )
    );
    if (hasManifestImportPin) {
      const manifestImports = Array.isArray(manifestCap.allowed_imports) ? manifestCap.allowed_imports : [];
      const manifestAllowedSet = normalizeAllowedImports(manifestImports);
      if (capSpec && Array.isArray(capSpec.allowedImports)) {
        for (const imp of capSpec.allowedImports) {
          const s = String(imp);
          const dot = s.includes(':') ? s.replace(':', '.') : s;
          const colon = s.includes('.') ? s.replace('.', ':') : s;
          if (!manifestAllowedSet.has(s) && !manifestAllowedSet.has(dot) && !manifestAllowedSet.has(colon)) {
            throw new Error(`CAP_FORBIDDEN_IMPORT: injection allowedImports widens manifest pin (${s})`);
          }
        }
        allowedImports = capSpec.allowedImports;
      } else {
        allowedImports = manifestImports;
      }
    }

    const scopeKey = (manifestCap && manifestCap.binding) || bindingName || opName || '';
    const isConfinedWasm = !manifestCap || manifestCap.trust === 'confined_wasm';
    return {
      expectedDigest,
      allowedImports,
      hasManifestCap: Boolean(manifestCap),
      isConfinedWasm,
      capUrl: typeof capUrl === 'string' && capUrl ? capUrl : null,
      inMemoryBytes,
      cacheKey: `${scopeKey}:${expectedDigest || ''}:${Array.isArray(allowedImports) ? allowedImports.join(',') : 'default'}`,
    };
  }

  // Verified FM-08 capability digest & import-pin admission via fetch-broker-wasm.
  // Fails closed if broker export is missing or denies the pin.
  function brokerAdmitCapabilityPin(resolved, compiled) {
    if (!brokerEx || typeof brokerEx.broker_admit_capability_pin !== 'function') {
      throw new Error('WASM_BROKER_REQUIRED: broker_admit_capability_pin export is missing');
    }
    const expectedDigest = resolved.expectedDigest
      ? String(resolved.expectedDigest).toLowerCase()
      : (resolved.hasManifestCap ? '' : String(compiled.actualDigest || '').toLowerCase());
    const actualDigest = String(compiled.actualDigest || '').toLowerCase();
    const observedImports = Array.isArray(compiled.observedImports) ? compiled.observedImports : [];
    const allowedList = Array.from(compiled.allowedSet || []);
    const w = new BW(256 + observedImports.length * 48 + allowedList.length * 48);
    w.bytes(enc.encode(expectedDigest));
    w.bytes(enc.encode(actualDigest));
    w.u8(resolved.isConfinedWasm ? 1 : 0);
    w.u32(observedImports.length);
    for (const imp of observedImports) {
      w.bytes(enc.encode(String(imp)));
    }
    w.u32(allowedList.length);
    for (const imp of allowedList) {
      w.bytes(enc.encode(String(imp)));
    }
    const r = callWasm(brokerEx, 'broker', 'broker_admit_capability_pin', w.out());
    if (r.rc !== 1 || !r.out || r.out.length !== 1 || r.out[0] !== 1) {
      throw new Error('CAP_PIN_DENIED: fetch-broker rejected WASM capability pin (FM-08)');
    }
    stats.brokerAdmittedCapPins += 1;
  }

  // Preloads, digest-verifies (using private `bytes.slice()` snapshots inside
  // `verifyWasmCapability`), import-checks, and compiles every `kind === 'wasm'`
  // capability in `hostEnv.capabilities` BEFORE `actor_mount` runs. Verification
  // failures are stored as typed rejections without throwing out of `mount()`.
  async function preloadWasmCapabilities() {
    for (const [capKey, capSpec] of Object.entries(capabilities)) {
      if (!capSpec || capSpec.kind !== 'wasm') continue;
      const mappedBinding = (config.op_to_binding && Object.prototype.hasOwnProperty.call(config.op_to_binding, capKey))
        ? config.op_to_binding[capKey]
        : null;
      const rawCapUrl = (capSpec.url || capSpec.wasmUrl)
        || (typeof capSpec.bytes === 'string' ? capSpec.bytes : null);
      const capUrl = typeof rawCapUrl === 'string' && rawCapUrl ? rawCapUrl : null;
      try {
        const resolved = resolveAuthoritativeWasmSpec(mappedBinding || capKey, capKey, capSpec);
        const existing = preloadedWasmCaps.get(capSpec);
        if (existing && existing.ok && existing.cacheKey === resolved.cacheKey && existing.url === resolved.capUrl) {
          continue;
        }
        let bytes = resolved.inMemoryBytes;
        if (!bytes) {
          const capUrl = resolved.capUrl;
          if (!capUrl) {
            throw new Error('CAP_INVALID_BYTES: missing wasm bytes or url');
          }
          bytes = await loadBinaryResource(resolveResourceUrl(capUrl, assetBase, allowedAssetOrigins), baseFetch);
        }
        const compiled = await verifyWasmCapability({
          kind: 'wasm',
          bytes,
          expectedDigest: resolved.expectedDigest,
          allowedImports: resolved.allowedImports,
        });
        brokerAdmitCapabilityPin(resolved, compiled);
        preloadedWasmCaps.set(capSpec, {
          ok: true,
          cacheKey: resolved.cacheKey,
          url: resolved.capUrl,
          compiled,
        });
        compiledWasmCaps.set(capSpec, { cacheKey: resolved.cacheKey, compiled });
        stats.wasmCapPreloaded += 1;
      } catch (err) {
        preloadedWasmCaps.set(capSpec, {
          ok: false,
          cacheKey: null,
          url: capUrl,
          error: String(err && err.message || err),
        });
      }
    }
  }

  function stageCapResponseHeaders(capEx, resp, route = null) {
    if (typeof capEx.cap_set_response_headers !== 'function') return { ok: true };
    const maxHeaders = getRouteMaxResponseHeaders(route);
    const pairs = [];
    if (resp && resp.headers) {
      const normalized = normalizeResponseHeaders(resp.headers, true);
      for (const [k, v] of normalized.entries()) {
        if (pairs.length >= maxHeaders) {
          return {
            ok: false,
            code: 'budget',
            rc: ERR_LIMIT_EXCEEDED,
            reason: `RESPONSE_BUDGET_EXCEEDED: response header count ${pairs.length + 1} exceeded ${maxHeaders}`,
          };
        }
        pairs.push([k, v]);
      }
    }
    const headersJson = JSON.stringify(pairs);
    let hdrRes;
    try {
      hdrRes = callWasm(capEx, 'cap', 'cap_set_response_headers', enc.encode(headersJson));
    } catch (err) {
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('CAP_INPUT_BUDGET_EXCEEDED')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED');
      return {
        ok: false,
        code: isBudget ? 'budget' : 'protocol',
        rc: isBudget ? ERR_LIMIT_EXCEEDED : null,
        reason: msg,
      };
    }
    if (hdrRes.rc < 0) {
      const isBudget = hdrRes.rc === ERR_LIMIT_EXCEEDED;
      return {
        ok: false,
        code: isBudget ? 'budget' : 'protocol',
        rc: hdrRes.rc,
        reason: isBudget
          ? `RESPONSE_BUDGET_EXCEEDED: cap_set_response_headers limit exceeded (rc=${hdrRes.rc})`
          : `cap_set_response_headers failed (rc=${hdrRes.rc})`,
      };
    }
    return { ok: true };
  }

  // ---- Provider Kind 1: Injected WASM Capability (State-Machine ABI v1) ----
  async function runWasmCapability(ef, bindingName, capSpec, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || Boolean(route && route.kind === 'mutation');
    let dispatched = false;
    let refused = false;

    let compiled = null;
    try {
      const preloaded = preloadedWasmCaps.get(capSpec);
      if (preloaded && !preloaded.ok) {
        throw new Error(preloaded.error);
      }
      const resolved = resolveAuthoritativeWasmSpec(bindingName, ef.op, capSpec);
      if (preloaded && preloaded.ok && preloaded.cacheKey === resolved.cacheKey && preloaded.url === resolved.capUrl) {
        compiled = preloaded.compiled;
      } else if (resolved.capUrl) {
        throw new Error(`CAP_NOT_PRELOADED: URL-backed WASM capability for ${bindingName || ef.op} was not preloaded before actor_mount`);
      } else if (resolved.inMemoryBytes) {
        const cached = compiledWasmCaps.get(capSpec);
        if (cached && cached.cacheKey === resolved.cacheKey) {
          compiled = cached.compiled;
        } else {
          compiled = await verifyWasmCapability({
            kind: 'wasm',
            bytes: resolved.inMemoryBytes,
            expectedDigest: resolved.expectedDigest,
            allowedImports: resolved.allowedImports,
          });
          brokerAdmitCapabilityPin(resolved, compiled);
          compiledWasmCaps.set(capSpec, { cacheKey: resolved.cacheKey, compiled });
        }
      } else {
        throw new Error('CAP_INVALID_BYTES: missing wasm bytes');
      }
    } catch (err) {
      const msg = String(err && err.message || err);
      stats.blockedAttacks += 1;
      if (msg.includes('CAP_DIGEST_MISMATCH')) stats.digestRejections += 1;
      if (msg.includes('CAP_FORBIDDEN_IMPORT')) stats.importRejections += 1;
      deliverError(ef.id, 'denied', msg);
      return;
    }

    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked() || brokerDisposed || ctrl.signal.aborted) return;

    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    if (opened && opened.ok) {
      liveBrokerCalls.set(ef.id, { opened, cancelled: false });
    }
    const effectStillLive = () => (opened ? isEffectLive(ef.id, ctrl) : (!stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !ctrl.signal.aborted));

    let capMem = null;
    let capEx = null;
    try {
      const inst = await WebAssembly.instantiate(
        compiled.mod,
        makeWasiImports(() => capMem, compiled.allowedSet),
      );
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      capEx = inst.exports;
      capMem = capEx.memory;
      if ((capEx.cap_abi_version() >>> 0) !== 1) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'WASM capability ABI version mismatch');
        return;
      }
      const isActorStream = ef.opKind === 2;
      const usesStreamTransport = isActorStream
        || Boolean(route && (route.ndjson || route.stream_limits))
        || Boolean(capSpec.stream);
      if (isActorStream && typeof capEx.cap_on_chunk !== 'function') {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'stream operation requires cap_on_chunk export');
        return;
      }
      if (!isActorStream && usesStreamTransport
        && typeof capEx.cap_on_response !== 'function'
        && typeof capEx.cap_on_chunk !== 'function') {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'streaming transport operation requires cap_on_response or cap_on_chunk export');
        return;
      }

      const planBytes = encodePlanBytes(capSpec.plan);
      if (planBytes) {
        const initRes = callWasm(capEx, 'cap', 'cap_init_plan', planBytes);
        if (initRes.rc !== 0) {
          cancelBrokerEffect(ef.id);
          const code = initRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
          deliverError(ef.id, code, `cap_init_plan failed (rc=${initRes.rc})`);
          return;
        }
      }

      const opId = typeof capSpec.opId === 'number'
        ? capSpec.opId
        : (capSpec.opIds && typeof capSpec.opIds[ef.op] === 'number' ? capSpec.opIds[ef.op] : 0);
      const argBytes = enc.encode(ef.body || '{}');
      const startRes = callCapWasm2(capEx, 'cap_start', opId, argBytes);

      if (startRes.rc === 2) {
        const outText = decodeUtf8Strict(startRes.out, 'WASM capability output');
        if (!effectStillLive()) {
          cancelBrokerEffect(ef.id);
          return;
        }
        if (opened) {
          const retObs = brokerReturn(opened, [{ tag: 0 }]);
          liveBrokerCalls.delete(ef.id);
          if (retObs.obs.t !== 5) {
            stats.blockedAttacks += 1;
            deliverError(ef.id, 'denied', 'broker Return denied');
            return;
          }
        }
        stats.wasmCapCalls += 1;
        deliverJson(ef.id, outText);
        return;
      }
      if (startRes.rc === 3) {
        cancelBrokerEffect(ef.id);
        const decoded = decodeStrictCapFailure(startRes.out);
        if (!decoded.ok) {
          deliverError(ef.id, 'protocol', 'malformed capability failure payload');
          return;
        }
        deliverError(ef.id, decoded.code, decoded.message || 'wasm capability error');
        return;
      }
      if (startRes.rc !== 1) {
        cancelBrokerEffect(ef.id);
        const code = startRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol';
        deliverError(ef.id, code, `cap_start unexpected rc=${startRes.rc}`);
        return;
      }

      if (!opened || (route && route.local_only)) {
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(
          ef.id,
          'denied',
          route && route.local_only
            ? `local-only capability ${bindingName || ef.op} has no transport authority`
            : `no broker route for WASM capability ${bindingName || ef.op}`,
        );
        return;
      }
      let capReq;
      try {
        capReq = JSON.parse(decodeUtf8Strict(startRes.out, 'WASM capability request'));
      } catch (parseErr) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          'protocol',
          `malformed WASM capability request JSON: ${String(parseErr && parseErr.message || parseErr)}`,
        );
        return;
      }
      if (!capReq || typeof capReq !== 'object' || Array.isArray(capReq)) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'WASM capability request must be a JSON object');
        return;
      }
      const deadline = withRouteDeadline(route, ctrl);
      const canonical = buildCanonicalCapRequest(capReq, route, deadline.signal);
      if (canonical.invalidReason) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        const errCode = canonical.invalidReason.startsWith('missing required query parameter')
          ? 'protocol'
          : 'denied';
        deliverError(ef.id, errCode, canonical.invalidReason);
        return;
      }
      const credOverride = checkProviderCredentialHeaderOverride(canonical, route);
      if (credOverride) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        if (credOverride.blocked) stats.blockedAttacks += 1;
        deliverError(ef.id, credOverride.code, credOverride.message);
        return;
      }
      if (!checkRequestByteBudget(canonical, route)) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'budget', 'REQUEST_BUDGET_EXCEEDED: WASM capability request exceeds route request_bytes');
        return;
      }
      if (!isEffectLive(ef.id, ctrl)) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        return;
      }
      const issued = brokerIssue(opened, canonical.wireReq);
      if (!issued.ok) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'broker denied WASM capability request');
        return;
      }

      const credInjected = await resolveAndInjectCredentialHeaders(
        ef,
        route,
        canonical,
        deadline.signal,
        () => isEffectLive(ef.id, ctrl),
      );
      if (credInjected.cancelled) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        return;
      }
      if (!credInjected.ok) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        if (credInjected.blocked) stats.blockedAttacks += 1;
        deliverError(ef.id, credInjected.code, credInjected.message);
        return;
      }
      const outboundInit = credInjected.init;

      lastDisp = {
        adapter: opened.adapter,
        handle: opened.handle,
        inv: opened.call.inv,
        slot: opened.slot,
        declaredSlot: opened.declaredSlot,
        approvedSlot: opened.approvedSlot,
        wireReq: canonical.wireReq,
        path: canonical.url,
        method: canonical.init.method,
      };
      stats.dispatches += 1;
      stats.inFlight += 1;
      const neutralEval = hasNeutralEvaluator(route);
      try {
        dispatched = true;
        const resp = await baseFetch(canonical.url, outboundInit);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        if (isActorStream) {
          const streamLimits = route && route.stream_limits ? route.stream_limits : null;
          const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
            ? streamLimits.max_chunks
            : null;
          const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
            ? streamLimits.max_chunk_bytes
            : null;
          const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
            ? streamLimits.staging_bytes
            : null;
          const maxStreamItems = streamLimits && typeof streamLimits.max_items === 'number' && streamLimits.max_items > 0
            ? streamLimits.max_items
            : null;
          const routeRespLimit = getRouteResponseLimit(route);
          const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
            ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
            : routeRespLimit;
          const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
          if (!hdrBudget.ok) {
            try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
            return;
          }
          const remainingBodyBytes = hdrBudget.remainingBodyBytes;

          if (!resp.ok) {
            if (neutralEval) {
              if (typeof capEx.cap_on_response !== 'function') {
                try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
                cancelBrokerEffect(ef.id);
                deliverError(
                  ef.id,
                  isMutation ? 'unknown_completion' : 'protocol',
                  'stream capability missing cap_on_response for non-2xx neutral receipt',
                );
                return;
              }
              const errRead = await readBoundedStreamBytes(
                resp,
                remainingBodyBytes,
                streamLimits,
                () => isEffectLive(ef.id, ctrl),
                maxRespBytes,
              );
              if (errRead.cancelled || !isEffectLive(ef.id, ctrl)) {
                cancelBrokerEffect(ef.id);
                return;
              }
              const errBuf = errRead.bytes;
              let compKind;
              let compPayload;
              let errMessage = `HTTP ${resp.status}`;
              const errHdrStage = stageCapResponseHeaders(capEx, resp, route);
              if (!errHdrStage.ok) {
                cancelBrokerEffect(ef.id);
                deliverError(
                  ef.id,
                  isMutation ? 'unknown_completion' : (errHdrStage.code || 'protocol'),
                  errHdrStage.reason || `cap_set_response_headers failed (rc=${errHdrStage.rc})`,
                );
                return;
              }
              const onErrResp = callCapWasm2(capEx, 'cap_on_response', resp.status, errBuf);
              if (onErrResp.rc === 3) {
                const decoded = decodeStrictCapFailure(onErrResp.out);
                if (!decoded.ok) {
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
                  return;
                }
                compKind = 'failed';
                compPayload = decoded.code;
                errMessage = decoded.message || `HTTP ${resp.status}`;
              } else if (onErrResp.rc === 2) {
                compKind = 'ok';
                compPayload = decodeUtf8Strict(onErrResp.out, 'WASM capability output');
              } else {
                cancelBrokerEffect(ef.id);
                const code = isMutation
                  ? 'unknown_completion'
                  : (onErrResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
                deliverError(ef.id, code, `cap_on_response unexpected rc=${onErrResp.rc}`);
                return;
              }
              const evalRes = await evaluateNeutralResponse(route, resp, errBuf, compKind, compPayload);
              if (!isEffectLive(ef.id, ctrl)) {
                cancelBrokerEffect(ef.id);
                return;
              }
              cancelBrokerEffect(ef.id);
              if (!evalRes.matched) {
                deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
                return;
              }
              const rule = evalRes.rule;
              const evalVerdict = evalRes.verdict || rule.verdict;
              const evalIndeterminate = evalRes.evalTag === 1
                || evalRes.verdict === 'indeterminate'
                || rule.verdict === 'indeterminate';
              if (rule.completion && rule.completion.tag === 'failed') {
                if (evalVerdict === 'applied') {
                  deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'neutral failed completion cannot carry applied verdict');
                  return;
                }
                if (evalIndeterminate) {
                  if (!isMutation) {
                    deliverError(ef.id, rule.completion.code || compPayload || 'unavailable', errMessage);
                    return;
                  }
                  deliverError(ef.id, 'unknown_completion', errMessage);
                  return;
                }
                if (evalVerdict === 'not_applied') {
                  refused = evalRes.settledOutcome !== 2;
                  deliverError(
                    ef.id,
                    (isMutation && (evalRes.settledOutcome === 2 || !compPayload))
                      ? 'unknown_completion'
                      : compPayload,
                    errMessage,
                  );
                  return;
                }
                deliverError(ef.id, 'unknown_completion', errMessage);
                return;
              }
              deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', errMessage);
              return;
            }
            cancelBrokerEffect(ef.id);
            const refusalCode = httpRefusalCode(resp.status);
            refused = Boolean(refusalCode);
            deliverError(ef.id, refusalCode || 'unavailable', `HTTP ${resp.status}`);
            return;
          }
          if (neutralEval) {
            const streamStart = evaluateNeutralStreamStart(route, resp);
            if (!streamStart.matched) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', streamStart.reason);
              return;
            }
          }
          const empty = new Uint8Array(0);
          const needsRawStreamBytes = neutralEval
            && route.neutral_responses.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
          const rawStreamChunks = needsRawStreamBytes ? [] : null;
          let emittedItems = 0;
          let receivedChunks = 0;
          const drainChunk = (chunkBytes, isEof) => {
            let first = true;
            while (true) {
              if (!isEffectLive(ef.id, ctrl)) {
                cancelBrokerEffect(ef.id);
                return 'cancelled';
              }
              const res = callCapChunk(capEx, first ? chunkBytes : empty, isEof);
              first = false;
              if (res.rc === 4) {
                emittedItems += 1;
                if (maxStreamItems !== null && emittedItems > maxStreamItems) {
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
                  return 'error';
                }
                const itemText = decodeUtf8Strict(res.out, 'WASM capability stream item');
                if (!isEffectLive(ef.id, ctrl)) {
                  cancelBrokerEffect(ef.id);
                  return 'cancelled';
                }
                const delObs = brokerDeliver(opened, [{ tag: 0 }]);
                if (delObs.obs.t !== 6) {
                  cancelBrokerEffect(ef.id);
                  stats.blockedAttacks += 1;
                  deliverError(ef.id, 'denied', 'broker Deliver denied');
                  return 'error';
                }
                stats.streamItems += 1;
                deliverJson(ef.id, itemText);
                continue;
              }
              if (res.rc === 0) return 'more';
              if (res.rc === 2) return 'eof';
              if (res.rc === 3) {
                cancelBrokerEffect(ef.id);
                const decoded = decodeStrictCapFailure(res.out);
                if (!decoded.ok) {
                  deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
                  return 'error';
                }
                deliverError(ef.id, isMutation ? 'unknown_completion' : decoded.code, decoded.message || 'stream error');
                return 'error';
              }
              cancelBrokerEffect(ef.id);
              const code = isMutation
                ? 'unknown_completion'
                : (res.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
              deliverError(ef.id, code, `cap_on_chunk unexpected rc=${res.rc}`);
              return 'error';
            }
          };
          let streamBytes = 0;
          let streamOutcome = 'more';
          let readerDone = false;
          if (resp.body && typeof resp.body.getReader === 'function') {
            const reader = resp.body.getReader();
            try {
              while (true) {
                const { done, value } = await reader.read();
                if (!isEffectLive(ef.id, ctrl)) {
                  try { await reader.cancel(); } catch {}
                  cancelBrokerEffect(ef.id);
                  streamOutcome = 'cancelled';
                  break;
                }
                if (done) {
                  readerDone = true;
                  streamOutcome = drainChunk(empty, 1);
                  break;
                }
                if (value !== undefined && value !== null) {
                  const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
                  if (u8.byteLength === 0) {
                    receivedChunks += 1;
                    if (maxChunks !== null && receivedChunks > maxChunks) {
                      try { await reader.cancel(); } catch {}
                      cancelBrokerEffect(ef.id);
                      deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                      streamOutcome = 'error';
                      break;
                    }
                    continue;
                  }
                  if (stagingBytes !== null && u8.byteLength > stagingBytes) {
                    try { await reader.cancel(); } catch {}
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
                    streamOutcome = 'error';
                    break;
                  }
                  streamBytes += u8.byteLength;
                  if (remainingBodyBytes !== null && streamBytes > remainingBodyBytes) {
                    try { await reader.cancel(); } catch {}
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `RESPONSE_BUDGET_EXCEEDED: stream exceeded ${maxRespBytes} bytes`);
                    streamOutcome = 'error';
                    break;
                  }
                  if (rawStreamChunks) rawStreamChunks.push(u8.slice());
                  const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
                  let unreadTrailingBytes = false;
                  for (let off = 0; off < u8.byteLength; off += sliceSize) {
                    receivedChunks += 1;
                    if (maxChunks !== null && receivedChunks > maxChunks) {
                      try { await reader.cancel(); } catch {}
                      cancelBrokerEffect(ef.id);
                      deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                      streamOutcome = 'error';
                      break;
                    }
                    const nextOff = Math.min(off + sliceSize, u8.byteLength);
                    const slice = (off === 0 && nextOff === u8.byteLength)
                      ? u8
                      : u8.subarray(off, nextOff);
                    streamOutcome = drainChunk(slice, 0);
                    if (streamOutcome !== 'more') {
                      if (streamOutcome === 'eof' && nextOff < u8.byteLength) {
                        unreadTrailingBytes = true;
                      }
                      break;
                    }
                  }
                  if (streamOutcome === 'error' || streamOutcome === 'cancelled') {
                    try { await reader.cancel(); } catch {}
                    break;
                  }
                  if (streamOutcome === 'eof') {
                    while (!readerDone && !unreadTrailingBytes) {
                      const tail = await reader.read();
                      if (!isEffectLive(ef.id, ctrl)) {
                        try { await reader.cancel(); } catch {}
                        cancelBrokerEffect(ef.id);
                        streamOutcome = 'cancelled';
                        break;
                      }
                      if (tail.done) {
                        readerDone = true;
                        break;
                      }
                      const tailU8 = tail.value instanceof Uint8Array
                        ? tail.value
                        : (tail.value ? new Uint8Array(tail.value) : empty);
                      if (tailU8.byteLength > 0) {
                        unreadTrailingBytes = true;
                        break;
                      }
                      receivedChunks += 1;
                      if (maxChunks !== null && receivedChunks > maxChunks) {
                        try { await reader.cancel(); } catch {}
                        cancelBrokerEffect(ef.id);
                        deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                        streamOutcome = 'error';
                        break;
                      }
                    }
                    if (streamOutcome === 'error' || streamOutcome === 'cancelled') break;
                    if (unreadTrailingBytes || !readerDone) {
                      try { await reader.cancel(); } catch {}
                      cancelBrokerEffect(ef.id);
                      deliverError(
                        ef.id,
                        isMutation ? 'unknown_completion' : 'protocol',
                        'capability ended stream before browser EOF with unread bytes remaining',
                      );
                      streamOutcome = 'error';
                      break;
                    }
                    break;
                  }
                }
              }
            } finally {
              try { reader.releaseLock(); } catch {}
            }
          } else {
            const rawBuf = await readBoundedResponseBytes(resp, remainingBodyBytes);
            if (!isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              return;
            }
            readerDone = true;
            if (stagingBytes !== null && rawBuf.byteLength > stagingBytes) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${rawBuf.byteLength} exceeded ${stagingBytes} staging_bytes`);
              return;
            }
            streamBytes = rawBuf.byteLength;
            if (rawStreamChunks && rawBuf.byteLength > 0) rawStreamChunks.push(rawBuf);
            if (rawBuf.byteLength === 0) {
              streamOutcome = drainChunk(empty, 1);
            } else {
              const sliceSize = maxChunkBytes !== null ? maxChunkBytes : rawBuf.byteLength;
              for (let off = 0; off < rawBuf.byteLength; off += sliceSize) {
                receivedChunks += 1;
                if (maxChunks !== null && receivedChunks > maxChunks) {
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                  return;
                }
                const nextOff = Math.min(off + sliceSize, rawBuf.byteLength);
                const isLastSlice = nextOff === rawBuf.byteLength;
                const slice = (off === 0 && isLastSlice)
                  ? rawBuf
                  : rawBuf.subarray(off, nextOff);
                streamOutcome = drainChunk(slice, isLastSlice ? 1 : 0);
                if (streamOutcome !== 'more') {
                  if (streamOutcome === 'eof' && !isLastSlice) {
                    cancelBrokerEffect(ef.id);
                    deliverError(
                      ef.id,
                      isMutation ? 'unknown_completion' : 'protocol',
                      'capability ended stream before browser EOF with unread bytes remaining',
                    );
                    return;
                  }
                  break;
                }
              }
              if (streamOutcome === 'more') streamOutcome = drainChunk(empty, 1);
            }
          }
          if (streamOutcome === 'error' || streamOutcome === 'cancelled') return;
          if (!readerDone || streamOutcome !== 'eof') {
            cancelBrokerEffect(ef.id);
            deliverError(
              ef.id,
              isMutation ? 'unknown_completion' : 'protocol',
              !readerDone
                ? 'capability ended stream before browser EOF with unread bytes remaining'
                : 'stream ended without capability completion',
            );
            return;
          }
          if (neutralEval) {
            const allStreamBytes = rawStreamChunks
              ? concatByteChunks(rawStreamChunks, streamBytes)
              : empty;
            const eofEval = await evaluateNeutralResponse(route, resp, allStreamBytes, 'end');
            if (!isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              return;
            }
            const eofIndeterminate = eofEval.matched && (
              eofEval.evalTag === 1
              || eofEval.verdict === 'indeterminate'
              || eofEval.rule.verdict === 'indeterminate'
              || (isMutation && eofEval.settledOutcome === 2)
            );
            if (!eofEval.matched || (isMutation && eofIndeterminate)) {
              cancelBrokerEffect(ef.id);
              deliverError(
                ef.id,
                isMutation ? 'unknown_completion' : 'protocol',
                eofEval.matched ? 'neutral stream evaluator verdict indeterminate' : eofEval.reason,
              );
              return;
            }
          }
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const retObs = brokerReturn(opened, [{ tag: 0 }]);
          liveBrokerCalls.delete(ef.id);
          if (retObs.obs.t !== 5) {
            stats.blockedAttacks += 1;
            deliverError(ef.id, 'denied', 'broker Return denied');
            return;
          }
          stats.wasmCapCalls += 1;
          completeStream(ef.id);
          return;
        }
        let rawBuf;
        if (usesStreamTransport) {
          const streamLimits = route && route.stream_limits ? route.stream_limits : null;
          const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
            ? streamLimits.max_chunk_bytes
            : null;
          const maxStreamItems = streamLimits && typeof streamLimits.max_items === 'number' && streamLimits.max_items > 0
            ? streamLimits.max_items
            : null;
          const routeRespLimit = getRouteResponseLimit(route);
          const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
            ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
            : routeRespLimit;
          const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
          if (!hdrBudget.ok) {
            try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
            return;
          }
          const remainingBodyBytes = hdrBudget.remainingBodyBytes;
          const hasCapOnResponse = typeof capEx.cap_on_response === 'function';
          if (!resp.ok && !hasCapOnResponse) {
            try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
            cancelBrokerEffect(ef.id);
            if (neutralEval) {
              deliverError(
                ef.id,
                isMutation ? 'unknown_completion' : 'protocol',
                'stream capability missing cap_on_response for non-2xx neutral receipt',
              );
              return;
            }
            const refusalCode = httpRefusalCode(resp.status);
            refused = Boolean(refusalCode);
            deliverError(
              ef.id,
              (isMutation && !refused) ? 'unknown_completion' : (refusalCode || 'unavailable'),
              `HTTP ${resp.status}`,
            );
            return;
          }
          const streamRead = await readBoundedStreamBytes(
            resp,
            remainingBodyBytes,
            streamLimits,
            () => isEffectLive(ef.id, ctrl),
            maxRespBytes,
          );
          if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const fullBytes = streamRead.bytes;
          if (!hasCapOnResponse) {
            const empty = new Uint8Array(0);
            const collectedItems = [];
            let chunkCapFailure = null;
            const drainBufferedChunk = (chunkBytes, isEof) => {
              let first = true;
              while (true) {
                if (!isEffectLive(ef.id, ctrl)) {
                  cancelBrokerEffect(ef.id);
                  return 'cancelled';
                }
                const res = callCapChunk(capEx, first ? chunkBytes : empty, isEof);
                first = false;
                if (res.rc === 4) {
                  collectedItems.push(decodeUtf8Strict(res.out, 'WASM capability stream item'));
                  if (maxStreamItems !== null && collectedItems.length > maxStreamItems) {
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
                    return 'error';
                  }
                  continue;
                }
                if (res.rc === 0) return 'more';
                if (res.rc === 2) return 'eof';
                if (res.rc === 3) {
                  const decoded = decodeStrictCapFailure(res.out);
                  if (!decoded.ok) {
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
                    return 'error';
                  }
                  chunkCapFailure = decoded;
                  return 'cap_error';
                }
                cancelBrokerEffect(ef.id);
                const code = isMutation
                  ? 'unknown_completion'
                  : (res.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
                deliverError(ef.id, code, `cap_on_chunk unexpected rc=${res.rc}`);
                return 'error';
              }
            };
            let chunkOutcome = 'more';
            if (fullBytes.byteLength === 0) {
              chunkOutcome = drainBufferedChunk(empty, 1);
            } else {
              const sliceSize = maxChunkBytes !== null ? maxChunkBytes : fullBytes.byteLength;
              for (let off = 0; off < fullBytes.byteLength; off += sliceSize) {
                const nextOff = Math.min(off + sliceSize, fullBytes.byteLength);
                const isLastSlice = nextOff === fullBytes.byteLength;
                const slice = (off === 0 && isLastSlice)
                  ? fullBytes
                  : fullBytes.subarray(off, nextOff);
                chunkOutcome = drainBufferedChunk(slice, 0);
                if (chunkOutcome !== 'more') {
                  if (chunkOutcome === 'eof' && !isLastSlice) {
                    cancelBrokerEffect(ef.id);
                    deliverError(
                      ef.id,
                      isMutation ? 'unknown_completion' : 'protocol',
                      'capability ended stream before browser EOF with unread bytes remaining',
                    );
                    return;
                  }
                  break;
                }
              }
              if (chunkOutcome === 'more') {
                chunkOutcome = drainBufferedChunk(empty, 1);
              }
            }
            if (chunkOutcome === 'error' || chunkOutcome === 'cancelled') return;
            if (chunkOutcome === 'cap_error' && chunkCapFailure) {
              const capCode = chunkCapFailure.code;
              const capMessage = chunkCapFailure.message || `HTTP ${resp.status}`;
              if (neutralEval) {
                const evalRes = await evaluateNeutralResponse(route, resp, fullBytes, 'failed', capCode);
                if (!isEffectLive(ef.id, ctrl)) {
                  cancelBrokerEffect(ef.id);
                  return;
                }
                cancelBrokerEffect(ef.id);
                if (!evalRes.matched) {
                  deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
                  return;
                }
                const matchedNeutralRule = evalRes.rule;
                const evalVerdict = evalRes.verdict || matchedNeutralRule.verdict;
                const evalIndeterminate = evalRes.evalTag === 1
                  || evalRes.verdict === 'indeterminate'
                  || matchedNeutralRule.verdict === 'indeterminate';
                if (evalVerdict === 'applied'
                  && matchedNeutralRule.completion
                  && matchedNeutralRule.completion.tag === 'failed') {
                  deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'neutral failed completion cannot carry applied verdict');
                  return;
                }
                if (evalIndeterminate
                  && matchedNeutralRule.completion
                  && matchedNeutralRule.completion.tag === 'failed') {
                  if (!isMutation) {
                    deliverError(ef.id, matchedNeutralRule.completion.code || capCode, capMessage);
                    return;
                  }
                  deliverError(ef.id, 'unknown_completion', capMessage);
                  return;
                }
                if (evalVerdict === 'not_applied'
                  && matchedNeutralRule.completion
                  && matchedNeutralRule.completion.tag === 'failed') {
                  refused = evalRes.settledOutcome !== 2;
                  deliverError(
                    ef.id,
                    (isMutation && (evalRes.settledOutcome === 2 || !capCode))
                      ? 'unknown_completion'
                      : capCode,
                    capMessage,
                  );
                  return;
                }
                deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', capMessage);
                return;
              }
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation ? 'unknown_completion' : capCode, capMessage);
              return;
            }
            if (chunkOutcome !== 'eof') {
              cancelBrokerEffect(ef.id);
              deliverError(
                ef.id,
                isMutation ? 'unknown_completion' : 'protocol',
                'stream ended without capability completion',
              );
              return;
            }
            if (collectedItems.length !== 1) {
              cancelBrokerEffect(ef.id);
              deliverError(
                ef.id,
                isMutation ? 'unknown_completion' : 'protocol',
                `single-result streaming transport decoded ${collectedItems.length} items (expected 1)`,
              );
              return;
            }
            const singlePayload = collectedItems[0];
            if (neutralEval) {
              const evalRes = await evaluateNeutralResponse(route, resp, fullBytes, 'ok', singlePayload);
              if (!isEffectLive(ef.id, ctrl)) {
                cancelBrokerEffect(ef.id);
                return;
              }
              if (!evalRes.matched) {
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
                return;
              }
              const evalVerdict = evalRes.verdict || evalRes.rule.verdict;
              const evalIndeterminate = evalRes.evalTag === 1
                || evalRes.verdict === 'indeterminate'
                || evalRes.rule.verdict === 'indeterminate';
              if (!evalIndeterminate && evalVerdict === 'not_applied') {
                refused = true;
              }
              if (isMutation && evalIndeterminate) {
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, 'unknown_completion', 'neutral evaluator verdict indeterminate');
                return;
              }
              if (!isValidJsonText(singlePayload)) {
                cancelBrokerEffect(ef.id);
                deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'neutral response completion is not valid JSON');
                return;
              }
            }
            if (!isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              return;
            }
            const retObs = brokerReturn(opened, [{ tag: 0 }]);
            liveBrokerCalls.delete(ef.id);
            if (retObs.obs.t !== 5) {
              stats.blockedAttacks += 1;
              deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
              return;
            }
            stats.wasmCapCalls += 1;
            deliverJson(ef.id, singlePayload);
            return;
          }
          rawBuf = fullBytes;
        } else {
          const maxRespBytes = getRouteResponseLimit(route);
          const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
          if (!hdrBudget.ok) {
            try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
            return;
          }
          rawBuf = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
        }
        // Always run `cap_on_response` FIRST to extract the capability's actual
        // typed completion (`ok` + payload or `failed` + code), then evaluate BOTH
        // HTTP evidence and typed completion against `route.neutral_responses`.
        const hdrStage = stageCapResponseHeaders(capEx, resp, route);
        if (!hdrStage.ok) {
          cancelBrokerEffect(ef.id);
          deliverError(
            ef.id,
            isMutation ? 'unknown_completion' : (hdrStage.code || 'protocol'),
            hdrStage.reason || `cap_set_response_headers failed (rc=${hdrStage.rc})`,
          );
          return;
        }
        const onResp = callCapWasm2(capEx, 'cap_on_response', resp.status, rawBuf);
        if (onResp.rc === 2) {
          const outText = decodeUtf8Strict(onResp.out, 'WASM capability output');
          if (neutralEval) {
            const evalRes = await evaluateNeutralResponse(route, resp, rawBuf, 'ok', outText);
            if (!isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              return;
            }
            if (!evalRes.matched) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
              return;
            }
            const evalVerdict = evalRes.verdict || evalRes.rule.verdict;
            const evalIndeterminate = evalRes.evalTag === 1
              || evalRes.verdict === 'indeterminate'
              || evalRes.rule.verdict === 'indeterminate';
            if (!evalIndeterminate && evalVerdict === 'not_applied') {
              refused = true;
            }
            if (isMutation && evalIndeterminate) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, 'unknown_completion', 'neutral evaluator verdict indeterminate');
              return;
            }
            if (!isValidJsonText(outText)) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'neutral response completion is not valid JSON');
              return;
            }
          }
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const retObs = brokerReturn(opened, [{ tag: 0 }]);
          liveBrokerCalls.delete(ef.id);
          if (retObs.obs.t !== 5) {
            stats.blockedAttacks += 1;
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
            return;
          }
          stats.wasmCapCalls += 1;
          deliverJson(ef.id, outText);
        } else if (onResp.rc === 3) {
          const decoded = decodeStrictCapFailure(onResp.out);
          if (!decoded.ok) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'malformed capability failure payload');
            return;
          }
          const capCode = decoded.code;
          const capMessage = decoded.message || `HTTP ${resp.status}`;
          if (neutralEval) {
            const evalRes = await evaluateNeutralResponse(route, resp, rawBuf, 'failed', capCode);
            if (!isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              return;
            }
            cancelBrokerEffect(ef.id);
            if (!evalRes.matched) {
              deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
              return;
            }
            const matchedNeutralRule = evalRes.rule;
            const evalVerdict = evalRes.verdict || matchedNeutralRule.verdict;
            const evalIndeterminate = evalRes.evalTag === 1
              || evalRes.verdict === 'indeterminate'
              || matchedNeutralRule.verdict === 'indeterminate';
            if (evalVerdict === 'applied'
              && matchedNeutralRule.completion
              && matchedNeutralRule.completion.tag === 'failed') {
              deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'neutral failed completion cannot carry applied verdict');
              return;
            }
            if (evalIndeterminate
              && matchedNeutralRule.completion
              && matchedNeutralRule.completion.tag === 'failed') {
              if (!isMutation) {
                deliverError(ef.id, matchedNeutralRule.completion.code || capCode, capMessage);
                return;
              }
              deliverError(ef.id, 'unknown_completion', capMessage);
              return;
            }
            if (evalVerdict === 'not_applied'
              && matchedNeutralRule.completion
              && matchedNeutralRule.completion.tag === 'failed') {
              refused = evalRes.settledOutcome !== 2;
              deliverError(
                ef.id,
                (isMutation && (evalRes.settledOutcome === 2 || !capCode))
                  ? 'unknown_completion'
                  : capCode,
                capMessage,
              );
              return;
            }
            const code = isMutation ? 'unknown_completion' : 'protocol';
            deliverError(ef.id, code, capMessage);
          } else {
            cancelBrokerEffect(ef.id);
            const refusalCode = httpRefusalCode(resp.status);
            refused = Boolean(refusalCode);
            const code = (isMutation && !refused)
              ? 'unknown_completion'
              : (capCode || refusalCode || 'unavailable');
            deliverError(ef.id, code, capMessage);
          }
        } else {
          cancelBrokerEffect(ef.id);
          const code = isMutation && !refused
            ? 'unknown_completion'
            : (onResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol');
          deliverError(ef.id, code, `cap_on_response unexpected rc=${onResp.rc}`);
        }
      } finally {
        deadline.clear();
        stats.inFlight -= 1;
      }
    } catch (err) {
      const wasLive = effectStillLive();
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('CAP_INPUT_BUDGET_EXCEEDED')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('REQUEST_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      const isProtocol = (err && err.code === 'protocol')
        || msg.includes('INVALID_UTF8_RESPONSE');
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (isBudget ? 'budget' : (isProtocol ? 'protocol' : 'unavailable'));
      deliverError(ef.id, code, msg);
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
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || Boolean(route && route.kind === 'mutation');
    let dispatched = false;
    let refused = false;

    if (typeof capSpec.create !== 'function') {
      deliverError(ef.id, 'protocol', 'JS capability missing create(ctx)');
      return;
    }
    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    if (opened && opened.ok) {
      liveBrokerCalls.set(ef.id, { opened, cancelled: false });
    }
    const effectStillLive = () => (opened ? isEffectLive(ef.id, ctrl) : (!stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !ctrl.signal.aborted));

    let decodedArg = {};
    try { decodedArg = JSON.parse(ef.body || '{}'); } catch {}
    const frozenArg = deepFreeze(decodedArg);

    const neutralEval = hasNeutralEvaluator(route);
    let lastNeutralEval = null;
    let evalFailure = null;
    let budgetFailure = null;
    let credFailure = null;
    let protocolFailure = null;
    let brokerDenied = null;
    let requestBudgetDenied = null;
    const mediatedFetch = async (reqOrUrl, maybeInit) => {
      const priorFailure = brokerDenied
        || requestBudgetDenied
        || credFailure
        || budgetFailure
        || protocolFailure
        || evalFailure;
      if (priorFailure) {
        throw new Error(priorFailure.message);
      }
      if (!opened || (route && route.local_only)) {
        stats.blockedAttacks += 1;
        const msg = route && route.local_only
          ? 'WASM_BROKER_DENIED: local-only capability has no transport authority'
          : 'WASM_BROKER_DENIED: no declared route for JS capability';
        if (!brokerDenied) {
          brokerDenied = { code: 'denied', message: msg };
        }
        throw new Error(msg);
      }
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        throw new Error('EFFECT_CANCELLED');
      }
      const isObj = reqOrUrl && typeof reqOrUrl === 'object';
      const urlStr = isObj ? String(reqOrUrl.url || '') : String(reqOrUrl || '');
      const initObj = isObj ? reqOrUrl : (maybeInit || {});
      const methodStr = String(initObj.method || (route ? METHOD_NAMES[route.plan.method] : 'POST')).toUpperCase();
      const hasBody = methodStr !== 'GET' && initObj.body !== undefined && initObj.body !== null;
      const bodyStr = hasBody ? (typeof initObj.body === 'string' ? initObj.body : JSON.stringify(initObj.body)) : '';
      const bodyBytes = hasBody ? enc.encode(bodyStr) : new Uint8Array(0);
      const rawHeaders = initObj.headers
        ? initObj.headers
        : (hasBody ? { 'content-type': 'application/json' } : {});
      const credentialsCode = route && route.plan ? (Number(route.plan.credentials) & 0xff) : 0;
      const deadline = withRouteDeadline(route, ctrl);
      const canonical = buildCanonicalFetchRequest(urlStr, methodStr, hasBody, bodyBytes, rawHeaders, credentialsCode, deadline.signal, route);
      if (canonical.invalidReason) {
        deadline.clear();
        stats.blockedAttacks += 1;
        const msg = `WASM_BROKER_DENIED: ${canonical.invalidReason}`;
        if (!brokerDenied) {
          brokerDenied = { code: 'denied', message: msg };
        }
        throw new Error(msg);
      }
      const credOverride = checkProviderCredentialHeaderOverride(canonical, route);
      if (credOverride) {
        deadline.clear();
        if (credOverride.blocked) stats.blockedAttacks += 1;
        if (!credFailure) {
          credFailure = { code: credOverride.code, message: credOverride.message };
        }
        throw new Error(credOverride.message);
      }
      if (!checkRequestByteBudget(canonical, route)) {
        deadline.clear();
        stats.blockedAttacks += 1;
        const msg = 'REQUEST_BUDGET_EXCEEDED: JS capability request exceeds route request_bytes';
        if (!requestBudgetDenied) {
          requestBudgetDenied = { code: 'budget', message: msg };
        }
        throw new Error(msg);
      }
      if (!isEffectLive(ef.id, ctrl)) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        throw new Error('EFFECT_CANCELLED');
      }
      const issued = brokerIssue(opened, canonical.wireReq);
      if (!issued.ok) {
        deadline.clear();
        stats.blockedAttacks += 1;
        const msg = `WASM_BROKER_DENIED: unauthorized or replayed fetch (${canonical.init.method} ${canonical.url})`;
        if (!brokerDenied) {
          brokerDenied = { code: 'denied', message: msg };
        }
        throw new Error(msg);
      }
      const credInjected = await resolveAndInjectCredentialHeaders(
        ef,
        route,
        canonical,
        deadline.signal,
        () => isEffectLive(ef.id, ctrl),
      );
      if (credInjected.cancelled) {
        deadline.clear();
        cancelBrokerEffect(ef.id);
        throw new Error('EFFECT_CANCELLED');
      }
      if (!credInjected.ok) {
        deadline.clear();
        if (credInjected.blocked) stats.blockedAttacks += 1;
        if (!credFailure) {
          credFailure = { code: credInjected.code, message: credInjected.message };
        }
        throw new Error(credInjected.message);
      }
      const stickyAfterCred = brokerDenied
        || requestBudgetDenied
        || credFailure
        || budgetFailure
        || protocolFailure
        || evalFailure;
      if (stickyAfterCred) {
        deadline.clear();
        throw new Error(stickyAfterCred.message);
      }
      const outboundInit = credInjected.init;
      lastDisp = {
        adapter: opened.adapter,
        handle: opened.handle,
        inv: opened.call.inv,
        slot: opened.slot,
        declaredSlot: opened.declaredSlot,
        approvedSlot: opened.approvedSlot,
        wireReq: canonical.wireReq,
        path: canonical.url,
        method: canonical.init.method,
      };
      stats.dispatches += 1;
      stats.inFlight += 1;
      const hadPriorNonRefusedDispatch = dispatched && !refused;
      try {
        dispatched = true;
        const resp = await baseFetch(canonical.url, outboundInit);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          throw new Error('EFFECT_CANCELLED');
        }
        const streamLimits = route && route.stream_limits ? route.stream_limits : null;
        const routeRespLimit = getRouteResponseLimit(route);
        const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
          ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
          : routeRespLimit;
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          if (!budgetFailure) {
            budgetFailure = {
              code: isMutation && dispatched && !refused ? 'unknown_completion' : 'budget',
              message: hdrBudget.reason,
            };
          }
          throw new Error(hdrBudget.reason);
        }
        let rawU8;
        try {
          if (streamLimits) {
            const streamRead = await readBoundedStreamBytes(
              resp,
              hdrBudget.remainingBodyBytes,
              streamLimits,
              () => isEffectLive(ef.id, ctrl),
              maxRespBytes,
            );
            if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
              cancelBrokerEffect(ef.id);
              throw new Error('EFFECT_CANCELLED');
            }
            rawU8 = streamRead.bytes;
          } else {
            rawU8 = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
          }
        } catch (readErr) {
          const readMsg = String(readErr && readErr.message || readErr);
          if (readMsg.includes('RESPONSE_BUDGET_EXCEEDED')
            || readMsg.includes('STREAM_STAGING_EXCEEDED')
            || readMsg.includes('STREAM_CHUNKS_EXCEEDED')) {
            if (!budgetFailure) {
              budgetFailure = {
                code: isMutation && dispatched && !refused ? 'unknown_completion' : 'budget',
                message: readMsg,
              };
            }
          }
          throw readErr;
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          throw new Error('EFFECT_CANCELLED');
        }
        if (neutralEval) {
          lastNeutralEval = await evaluateNeutralResponse(route, resp, rawU8);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            throw new Error('EFFECT_CANCELLED');
          }
          if (!lastNeutralEval.matched) {
            refused = false;
            if (!evalFailure) {
              evalFailure = { code: isMutation ? 'unknown_completion' : 'protocol', message: lastNeutralEval.reason };
            }
          } else {
            const evalVerdict = lastNeutralEval.verdict || lastNeutralEval.rule.verdict;
            const evalIndeterminate = lastNeutralEval.evalTag === 1
              || lastNeutralEval.verdict === 'indeterminate'
              || lastNeutralEval.rule.verdict === 'indeterminate';
            if (!evalIndeterminate && evalVerdict === 'not_applied') {
              const isTypedOkRefusal = Boolean(lastNeutralEval.rule.completion && lastNeutralEval.rule.completion.tag === 'ok');
              if (!hadPriorNonRefusedDispatch && (isTypedOkRefusal || lastNeutralEval.settledOutcome !== 2)) {
                refused = true;
              }
            } else {
              refused = false;
            }
            if (isMutation && evalIndeterminate) {
              if (!evalFailure) {
                evalFailure = { code: 'unknown_completion', message: 'neutral evaluator verdict indeterminate' };
              }
            } else if (
              evalVerdict === 'applied'
              && lastNeutralEval.rule.completion
              && lastNeutralEval.rule.completion.tag === 'failed'
            ) {
              if (!evalFailure) {
                evalFailure = {
                  code: isMutation ? 'unknown_completion' : 'protocol',
                  message: 'neutral failed completion cannot carry applied verdict',
                };
              }
            }
          }
        } else if (!resp.ok && httpRefusalCode(resp.status)) {
          if (!hadPriorNonRefusedDispatch) refused = true;
        } else {
          refused = false;
        }
        let decodedText;
        let hasDecodedText = false;
        const decodeTextLazy = () => {
          if (hasDecodedText) return decodedText;
          try {
            decodedText = decodeUtf8Strict(rawU8);
            hasDecodedText = true;
            return decodedText;
          } catch (utf8Err) {
            if (!protocolFailure) {
              protocolFailure = {
                code: isMutation && dispatched && !refused ? 'unknown_completion' : 'protocol',
                message: String(utf8Err && utf8Err.message || 'INVALID_UTF8_RESPONSE: response is not valid UTF-8'),
              };
            }
            throw utf8Err;
          }
        };
        return Object.freeze({
          ok: resp.ok,
          status: resp.status,
          text: async () => decodeTextLazy(),
          json: async () => JSON.parse(decodeTextLazy()),
          arrayBuffer: async () => rawU8.buffer.slice(rawU8.byteOffset, rawU8.byteOffset + rawU8.byteLength),
        });
      } finally {
        deadline.clear();
        stats.inFlight -= 1;
      }
    };

    const ctx = Object.freeze({
      operation: ef.op,
      binding: bindingName || ef.op,
      exportId: route && route.export ? route.export : null,
      planDigest: route && route.plan_digest ? route.plan_digest : null,
      signal: ctrl.signal,
      fetch: mediatedFetch,
      transport: Object.freeze({ fetch: mediatedFetch }),
    });

    function unwrapJsProviderCompletion(snapshot, neutralRule) {
      if (snapshot && typeof snapshot === 'object' && !Array.isArray(snapshot)) {
        const keys = Object.keys(snapshot);
        const expectedVariant = neutralRule && neutralRule.completion && neutralRule.completion.variant;
        if (
          snapshot.tag === 'ok'
          && expectedVariant !== 'ok'
          && keys.length === 2
          && Object.prototype.hasOwnProperty.call(snapshot, 'value')
        ) {
          return { kind: 'ok', value: snapshot.value };
        }
        if (
          snapshot.tag === 'failed'
          && expectedVariant !== 'failed'
          && typeof snapshot.code === 'string'
          && snapshot.code.length > 0
          && keys.every((k) => k === 'tag' || k === 'code' || k === 'message')
        ) {
          return {
            kind: 'failed',
            code: snapshot.code,
            message: typeof snapshot.message === 'string' && snapshot.message.length > 0 ? snapshot.message : snapshot.code,
          };
        }
      }
      return { kind: 'ok', value: snapshot };
    }

    let inst = null;
    try {
      inst = capSpec.create(ctx);
      if (!inst || typeof inst.invoke !== 'function') {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, 'protocol', 'JS capability create(ctx) must return { invoke }');
        return;
      }
      const rawResult = await inst.invoke(frozenArg);
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (brokerDenied) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : brokerDenied.code,
          brokerDenied.message,
        );
        return;
      }
      if (requestBudgetDenied) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : requestBudgetDenied.code,
          requestBudgetDenied.message,
        );
        return;
      }
      if (credFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : credFailure.code,
          credFailure.message,
        );
        return;
      }
      if (budgetFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, budgetFailure.code, budgetFailure.message);
        return;
      }
      if (protocolFailure) {
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, protocolFailure.code, protocolFailure.message);
        return;
      }
      if (neutralEval && dispatched) {
        if (evalFailure) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, evalFailure.code, evalFailure.message);
          return;
        }
      }
      const result = checkedDataSnapshot(rawResult, valueProfile === 'complete' || hasCompleteNeutralResponse(route), brokerCheckData);
      if (result === undefined) {
        stats.blockedAttacks += 1;
        stats.dataOnlyRejections += 1;
        cancelBrokerEffect(ef.id);
        deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'protocol', 'DATA_ONLY_VIOLATION: JS capability returned non-data value');
        return;
      }
      const completion = unwrapJsProviderCompletion(
        result,
        lastNeutralEval && lastNeutralEval.matched ? lastNeutralEval.rule : null,
      );
      if (completion.kind === 'failed') {
        cancelBrokerEffect(ef.id);
        if (neutralEval && dispatched) {
          if (!lastNeutralEval || !lastNeutralEval.matched || !matchesNeutralCompletion(lastNeutralEval.rule, 'failed', completion.code)) {
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'JS capability failure violates approved neutral evaluator rule');
            return;
          }
          const rule = lastNeutralEval.rule;
          const evalVerdict = lastNeutralEval.verdict || rule.verdict;
          const evalIndeterminate = lastNeutralEval.evalTag === 1
            || lastNeutralEval.verdict === 'indeterminate'
            || rule.verdict === 'indeterminate';
          if (evalVerdict === 'applied') {
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'neutral failed completion cannot carry applied verdict');
            return;
          }
          if (evalIndeterminate) {
            if (!isMutation) {
              deliverError(ef.id, rule.completion.code || completion.code, completion.message);
              return;
            }
            deliverError(ef.id, 'unknown_completion', completion.message);
            return;
          }
          if (evalVerdict === 'not_applied') {
            const refusalCode = rule.completion.code || completion.code;
            refused = Boolean(refusalCode) && lastNeutralEval.settledOutcome !== 2;
            deliverError(
              ef.id,
              (isMutation && (lastNeutralEval.settledOutcome === 2 || !refusalCode))
                ? 'unknown_completion'
                : refusalCode,
              completion.message,
            );
            return;
          }
          deliverError(ef.id, 'unknown_completion', completion.message);
          return;
        }
        deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : completion.code, completion.message);
        return;
      }
      if (neutralEval && dispatched) {
        if (!lastNeutralEval || !lastNeutralEval.matched || !matchesNeutralCompletion(lastNeutralEval.rule, 'ok', completion.value)) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'JS capability completion violates approved neutral evaluator rule');
          return;
        }
        const evalVerdict = lastNeutralEval.verdict || lastNeutralEval.rule.verdict;
        const evalIndeterminate = lastNeutralEval.evalTag === 1
          || lastNeutralEval.verdict === 'indeterminate'
          || lastNeutralEval.rule.verdict === 'indeterminate';
        if (!evalIndeterminate && evalVerdict === 'not_applied') {
          refused = true;
        }
        if (isMutation && evalIndeterminate) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, 'unknown_completion', 'neutral evaluator verdict indeterminate');
          return;
        }
      }
      const encoded = JSON.stringify(completion.value);
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (opened) {
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
          return;
        }
      }
      stats.jsCapCalls += 1;
      deliverJson(ef.id, encoded);
    } catch (err) {
      const wasLive = effectStillLive();
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('REQUEST_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      if (brokerDenied) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : brokerDenied.code,
          brokerDenied.message,
        );
        return;
      }
      if (requestBudgetDenied) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : requestBudgetDenied.code,
          requestBudgetDenied.message,
        );
        return;
      }
      if (credFailure) {
        deliverError(
          ef.id,
          isMutation && dispatched && !refused ? 'unknown_completion' : credFailure.code,
          credFailure.message,
        );
        return;
      }
      if (budgetFailure) {
        deliverError(ef.id, budgetFailure.code, budgetFailure.message);
        return;
      }
      if (protocolFailure) {
        deliverError(ef.id, protocolFailure.code, protocolFailure.message);
        return;
      }
      if (neutralEval && dispatched) {
        if (evalFailure) {
          deliverError(ef.id, evalFailure.code, evalFailure.message);
          return;
        }
        const errCode = (err && typeof err.code === 'string' && err.code) ? err.code : null;
        if (lastNeutralEval && lastNeutralEval.matched) {
          const evalVerdict = lastNeutralEval.verdict || lastNeutralEval.rule.verdict;
          const evalIndeterminate = lastNeutralEval.evalTag === 1
            || lastNeutralEval.verdict === 'indeterminate'
            || lastNeutralEval.rule.verdict === 'indeterminate';
          if (evalVerdict === 'applied'
            && lastNeutralEval.rule.completion && lastNeutralEval.rule.completion.tag === 'failed') {
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', 'neutral failed completion cannot carry applied verdict');
            return;
          }
          if (!isMutation && evalIndeterminate
            && lastNeutralEval.rule.completion && lastNeutralEval.rule.completion.tag === 'failed'
            && errCode !== null && matchesNeutralCompletion(lastNeutralEval.rule, 'failed', errCode)) {
            deliverError(ef.id, lastNeutralEval.rule.completion.code || errCode, msg);
            return;
          }
          if (!evalIndeterminate && evalVerdict === 'not_applied'
            && lastNeutralEval.rule.completion && lastNeutralEval.rule.completion.tag === 'failed'
            && errCode !== null && matchesNeutralCompletion(lastNeutralEval.rule, 'failed', errCode)) {
            const refusalCode = lastNeutralEval.rule.completion.code || errCode;
            refused = Boolean(refusalCode) && lastNeutralEval.settledOutcome !== 2;
            deliverError(
              ef.id,
              (isMutation && (lastNeutralEval.settledOutcome === 2 || !refusalCode))
                ? 'unknown_completion'
                : (refusalCode || 'denied'),
              msg,
            );
            return;
          }
        }
        if (lastNeutralEval) {
          if (msg.includes('WASM_BROKER_DENIED')) {
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', msg);
            return;
          }
          if (isBudget) {
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'budget', msg);
            return;
          }
          deliverError(
            ef.id,
            isMutation ? 'unknown_completion' : 'protocol',
            `JS capability threw after neutral HTTP response without matching failed rule: ${msg}`,
          );
          return;
        }
      }
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (msg.includes('WASM_BROKER_DENIED')
          ? 'denied'
          : (isBudget ? 'budget' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      if (inst && typeof inst.dispose === 'function') {
        try { inst.dispose(); } catch {}
      }
    }
  }
"#;

pub(super) const MOUNT_DIRECT_BROKER_FETCH: &str = r#"
  const QUERY_OPT_ABSENT_PREFIX = 0x2d;  // '-' (printable ASCII >= 32 for fetch-boundary-checked)
  const QUERY_OPT_PRESENT_PREFIX = 0x3d; // '=' (printable ASCII >= 32 for fetch-boundary-checked)

  function encodeOptionalQueryValue(rawVal) {
    if (rawVal === null || rawVal === undefined) {
      return { present: false, strVal: '', fieldValue: new Uint8Array([QUERY_OPT_ABSENT_PREFIX]) };
    }
    const sv = String(rawVal);
    const valBytes = enc.encode(sv);
    const tagged = new Uint8Array(1 + valBytes.length);
    tagged[0] = QUERY_OPT_PRESENT_PREFIX;
    tagged.set(valBytes, 1);
    return { present: true, strVal: sv, fieldValue: tagged };
  }

  function withRouteDeadline(route, parentCtrl) {
    const ms = route && typeof route.deadline_ms === 'number' && Number.isFinite(route.deadline_ms) && route.deadline_ms > 0
      ? route.deadline_ms
      : null;
    if (ms === null) {
      return { signal: parentCtrl.signal, clear: () => {}, didTimeout: () => false };
    }
    const localCtrl = new AbortController();
    let timedOut = false;
    const onParentAbort = () => {
      try { localCtrl.abort(parentCtrl.signal.reason); } catch { localCtrl.abort(); }
    };
    if (parentCtrl.signal.aborted) {
      onParentAbort();
    } else {
      parentCtrl.signal.addEventListener('abort', onParentAbort, { once: true });
    }
    const timer = setTimeout(() => {
      timedOut = true;
      try { localCtrl.abort(new Error(`DEADLINE_EXCEEDED: request exceeded ${ms}ms`)); } catch { localCtrl.abort(); }
    }, ms);
    return {
      signal: localCtrl.signal,
      clear: () => {
        clearTimeout(timer);
        parentCtrl.signal.removeEventListener('abort', onParentAbort);
      },
      didTimeout: () => timedOut,
    };
  }

  function hasNeutralEvaluator(route) {
    return Boolean(route && route.transport === 'neutral' && Array.isArray(route.neutral_responses) && route.neutral_responses.length > 0);
  }

  function trimHttpWhitespace(value) {
    return String(value).replace(/^[ \t]+|[ \t]+$/g, '');
  }

  function normalizeResponseHeaders(rawHeaders, excludeSetCookie = false) {
    const map = new Map();
    if (!rawHeaders) return map;
    const entries = Array.isArray(rawHeaders)
      ? rawHeaders
      : (typeof rawHeaders.entries === 'function'
        ? rawHeaders.entries()
        : (typeof rawHeaders[Symbol.iterator] === 'function'
          ? rawHeaders
          : Object.entries(rawHeaders)));
    for (const [rawK, rawV] of entries) {
      const k = String(rawK).toLowerCase();
      if (excludeSetCookie && k === 'set-cookie') continue;
      const v = trimHttpWhitespace(rawV);
      if (map.has(k)) {
        map.set(k, `${map.get(k)}, ${v}`);
      } else {
        map.set(k, v);
      }
    }
    return map;
  }

  function neutralHeadersMatch(ruleHeaders, respHeaders) {
    if (ruleHeaders === undefined || ruleHeaders === null) return true;
    if (typeof ruleHeaders !== 'object' || Array.isArray(ruleHeaders)) return false;
    const entries = Object.entries(ruleHeaders);
    if (entries.length === 0) return true;
    for (const [hk, hv] of entries) {
      if (String(hk).toLowerCase() === 'set-cookie') return false;
      if (typeof hv !== 'string') return false;
    }
    if (!respHeaders) return false;
    if (typeof Headers !== 'undefined' && respHeaders instanceof Headers) {
      for (const [hk, hv] of entries) {
        if (respHeaders.get(hk) !== hv) return false;
      }
      return true;
    }
    const canIterate = Array.isArray(respHeaders)
      || respHeaders instanceof Map
      || typeof respHeaders.entries === 'function'
      || typeof respHeaders[Symbol.iterator] === 'function'
      || typeof respHeaders.get !== 'function';
    if (canIterate) {
      const normalized = normalizeResponseHeaders(respHeaders, true);
      for (const [hk, hv] of entries) {
        const actual = normalized.get(String(hk).toLowerCase());
        if (actual !== hv) return false;
      }
      return true;
    }
    for (const [hk, hv] of entries) {
      const actual = respHeaders.get(hk);
      if (actual === null || actual === undefined || trimHttpWhitespace(actual) !== hv) return false;
    }
    return true;
  }

  function collectObservedNeutralHeaders(respHeaders, referencedHeaders) {
    const out = [];
    if (!respHeaders || referencedHeaders.size === 0) return out;
    if (typeof Headers !== 'undefined' && respHeaders instanceof Headers) {
      for (const [lk] of referencedHeaders) {
        const actual = respHeaders.get(lk);
        if (actual !== null && actual !== undefined) out.push([lk, String(actual)]);
      }
      return out;
    }
    const canIterate = Array.isArray(respHeaders)
      || respHeaders instanceof Map
      || typeof respHeaders.entries === 'function'
      || typeof respHeaders[Symbol.iterator] === 'function'
      || typeof respHeaders.get !== 'function';
    if (canIterate) {
      const normalized = normalizeResponseHeaders(respHeaders, true);
      for (const [lk] of referencedHeaders) {
        if (normalized.has(lk)) out.push([lk, normalized.get(lk)]);
      }
      return out;
    }
    for (const [lk, origKey] of referencedHeaders) {
      let actual = respHeaders.get(origKey);
      if ((actual === null || actual === undefined) && origKey !== lk) {
        actual = respHeaders.get(lk);
      }
      if (actual !== null && actual !== undefined) out.push([lk, trimHttpWhitespace(actual)]);
    }
    return out;
  }

  const MAX_NEUTRAL_BATCH_BYTES = 512 * 1024;
  const MAX_NEUTRAL_BATCH_RULES = 4096;

  function evaluateNeutralResponseViaBroker(route, rules, resp, bodyHash, completionKind, completionPayload) {
    if (
      !brokerEx
      || typeof brokerEx.broker_evaluate_neutral_response !== 'function'
      || typeof brokerEx.broker_input_ptr !== 'function'
    ) {
      return null;
    }
    const verdictMap = { applied: 0, not_applied: 1, indeterminate: 2 };
    const compTagMap = { ok: 0, failed: 1, end: 2 };
    const opKind = (route && route.kind === 'mutation') ? 1 : ((route && route.kind === 'stream') ? 2 : 0);
    const uncertainSettled = opKind === 1 ? 2 : 1;
    const status = Number(resp && resp.status);
    if (!Number.isInteger(status) || status < 0 || status > 65535) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: `neutral response (HTTP ${resp && resp.status}) matched 0 approved evaluator rules`,
      };
    }
    const compPresent = completionKind !== null && completionKind !== undefined;
    if (compPresent && (typeof completionKind !== 'string' || !Object.prototype.hasOwnProperty.call(compTagMap, completionKind))) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: `capability completion (${String(completionKind)}) violates approved neutral evaluator rule`,
      };
    }
    const encodedRules = [];
    const allReferencedHeaders = new Map();
    for (const r of rules) {
      if (!r || !Number.isInteger(r.status) || r.status < 0 || r.status > 65535) continue;
      const verdictValid = typeof r.verdict === 'string' && Object.prototype.hasOwnProperty.call(verdictMap, r.verdict);
      const compObjValid = Boolean(
        r.completion
        && typeof r.completion === 'object'
        && !Array.isArray(r.completion)
        && typeof r.completion.tag === 'string'
        && Object.prototype.hasOwnProperty.call(compTagMap, r.completion.tag)
      );
      const compVariantValid = !compObjValid
        || r.completion.variant === undefined
        || r.completion.variant === null
        || typeof r.completion.variant === 'string';
      const compCodeValid = !compObjValid
        || r.completion.code === undefined
        || r.completion.code === null
        || typeof r.completion.code === 'string';
      const compValid = compObjValid && compVariantValid && compCodeValid;
      const bodyHashValid = r.body_sha256 === undefined || r.body_sha256 === null || typeof r.body_sha256 === 'string';
      let headersValid = true;
      const encodedHdrs = [];
      let hdrsByteLen = 0;
      if (r.headers !== undefined && r.headers !== null) {
        if (typeof r.headers !== 'object' || Array.isArray(r.headers)) {
          headersValid = false;
        } else {
          for (const [hk, hv] of Object.entries(r.headers)) {
            if (typeof hv !== 'string') {
              headersValid = false;
              break;
            }
            const lk = String(hk).toLowerCase();
            if (lk === 'set-cookie') {
              headersValid = false;
              break;
            }
            if (!allReferencedHeaders.has(lk)) {
              allReferencedHeaders.set(lk, String(hk));
            }
            const lkBytes = enc.encode(lk);
            const hvBytes = enc.encode(hv);
            const pairLen = 8 + lkBytes.length + hvBytes.length;
            hdrsByteLen += pairLen;
            encodedHdrs.push({ lk, hv, lkBytes, hvBytes, byteLen: pairLen });
          }
        }
      }
      if (!headersValid) continue;
      const metadataValid = verdictValid && compValid && bodyHashValid;
      const hasRuleHash = typeof r.body_sha256 === 'string';
      const ruleHashLower = hasRuleHash ? r.body_sha256.toLowerCase() : '';
      const ruleHashBytes = hasRuleHash ? enc.encode(ruleHashLower) : new Uint8Array(0);
      const verdictByte = metadataValid ? verdictMap[r.verdict] : verdictMap.not_applied;
      const c = metadataValid ? r.completion : null;
      const compTagByte = c ? compTagMap[c.tag] : compTagMap.end;
      const hasVar = Boolean(c && typeof c.variant === 'string' && c.variant.length > 0);
      const varBytes = hasVar ? enc.encode(c.variant) : new Uint8Array(0);
      const codeBytes = (c && typeof c.code === 'string' && c.code.length > 0) ? enc.encode(c.code) : new Uint8Array(0);
      const byteLen = 24 + ruleHashBytes.length + hdrsByteLen + varBytes.length + codeBytes.length;
      encodedRules.push({
        rule: r,
        headers: encodedHdrs,
        metadataValid,
        hasRuleHash,
        ruleHashLower,
        ruleHashBytes,
        verdictByte,
        compTagByte,
        hasVar,
        varBytes,
        codeBytes,
        byteLen,
      });
    }

    const rawObsHeaders = collectObservedNeutralHeaders(resp && resp.headers, allReferencedHeaders);
    const allObsHeaderMap = new Map();
    for (const [lk, hv] of rawObsHeaders) {
      let maxReqValLen = -1;
      for (const item of encodedRules) {
        for (const h of item.headers) {
          if (h.lk === lk && h.hvBytes.length > maxReqValLen) {
            maxReqValLen = h.hvBytes.length;
          }
        }
      }
      if (maxReqValLen < 0) continue;
      const hvBytes = enc.encode(hv);
      // Guaranteed-unmatchable oversized observed headers (> max rule value len for lk)
      // can never equal any rule header and must not blow the wire frame or read_bytes budget.
      if (hvBytes.length > maxReqValLen) continue;
      const lkBytes = enc.encode(lk);
      allObsHeaderMap.set(lk, { lk, hv, lkBytes, hvBytes, byteLen: 8 + lkBytes.length + hvBytes.length });
    }

    const hasObsHash = bodyHash !== null && bodyHash !== undefined;
    const obsHashLower = hasObsHash ? String(bodyHash).toLowerCase() : '';
    const obsHashBytes = hasObsHash ? enc.encode(obsHashLower) : new Uint8Array(0);

    let obsCompTag = 0;
    let obsVariantOrCode = '';
    if (compPresent) {
      obsCompTag = compTagMap[completionKind];
      if (completionKind === 'ok') {
        let val = completionPayload;
        if (typeof val === 'string') {
          try { val = JSON.parse(val); } catch { val = null; }
        }
        if (val && typeof val === 'object' && typeof val.tag === 'string') {
          obsVariantOrCode = val.tag;
        }
      } else if (completionKind === 'failed') {
        obsVariantOrCode = typeof completionPayload === 'string' ? completionPayload : '';
      }
    }
    const rawObsCompBytes = obsVariantOrCode.length > 0 ? enc.encode(obsVariantOrCode) : new Uint8Array(0);
    const baseWireBytes = 27 + obsHashBytes.length;
    const baseFailureCode = (completionKind === 'failed' && typeof completionPayload === 'string' && completionPayload.length > 0)
      || httpRefusalCode(status) !== null;

    let totalMatches = 0;
    let firstMatch = null;
    let batchStart = 0;
    do {
      let batchEnd = batchStart;
      let batchBytes = baseWireBytes;
      const batchObsHeaderKeys = new Set();
      const batchObsHeaders = [];
      let batchMaxCompBytes = -1;
      while (batchEnd < encodedRules.length && (batchEnd - batchStart) < MAX_NEUTRAL_BATCH_RULES) {
        const item = encodedRules[batchEnd];
        let addedObsBytes = 0;
        let addedObsCount = 0;
        let seenNewKeys = null;
        for (const h of item.headers) {
          const oh = allObsHeaderMap.get(h.lk);
          if (oh && oh.hvBytes.length <= h.hvBytes.length && !batchObsHeaderKeys.has(h.lk)) {
            if (!seenNewKeys) seenNewKeys = new Set();
            if (!seenNewKeys.has(h.lk)) {
              seenNewKeys.add(h.lk);
              addedObsCount += 1;
              addedObsBytes += oh.byteLen;
            }
          }
        }
        let nextMaxCompBytes = batchMaxCompBytes;
        if (compPresent && obsCompTag === 0 && item.compTagByte === 0 && item.hasVar && item.varBytes.length > nextMaxCompBytes) {
          nextMaxCompBytes = item.varBytes.length;
        } else if (compPresent && obsCompTag === 1 && item.compTagByte === 1 && item.codeBytes.length > nextMaxCompBytes) {
          nextMaxCompBytes = item.codeBytes.length;
        }
        const compWireAdd = (rawObsCompBytes.length > 0 && rawObsCompBytes.length <= nextMaxCompBytes)
          ? rawObsCompBytes.length
          : 0;
        const nextBytes = batchBytes + item.byteLen + addedObsBytes;
        const nextObsCount = batchObsHeaders.length + addedObsCount;
        if (batchEnd > batchStart && (nextBytes + compWireAdd > MAX_NEUTRAL_BATCH_BYTES || nextObsCount > MAX_NEUTRAL_BATCH_RULES)) {
          break;
        }
        batchBytes = nextBytes;
        batchMaxCompBytes = nextMaxCompBytes;
        if (seenNewKeys) {
          for (const lk of seenNewKeys) {
            batchObsHeaderKeys.add(lk);
            batchObsHeaders.push(allObsHeaderMap.get(lk));
          }
        }
        batchEnd += 1;
      }
      const batchObsCompBytes = (rawObsCompBytes.length > 0 && rawObsCompBytes.length <= batchMaxCompBytes)
        ? rawObsCompBytes
        : new Uint8Array(0);
      batchBytes += batchObsCompBytes.length;

      const batchLen = batchEnd - batchStart;
      let matchedRuleHasCode = false;
      if (!compPresent) {
        let candCount = 0;
        let candItem = null;
        for (let bi = batchStart; bi < batchEnd; bi += 1) {
          const item = encodedRules[bi];
          const r = item.rule;
          if (r.status !== status) continue;
          if (item.hasRuleHash && (!hasObsHash || obsHashLower !== item.ruleHashLower)) continue;
          let hdrsOk = true;
          for (const h of item.headers) {
            const obsH = allObsHeaderMap.get(h.lk);
            if (!obsH || obsH.hv !== h.hv) {
              hdrsOk = false;
              break;
            }
          }
          if (!hdrsOk) continue;
          candCount += 1;
          candItem = item;
        }
        if (
          candCount === 1
          && candItem
          && candItem.metadataValid
          && candItem.rule.completion
          && typeof candItem.rule.completion.code === 'string'
          && candItem.rule.completion.code.length > 0
        ) {
          matchedRuleHasCode = true;
        }
      }
      const hasFailureCode = baseFailureCode || matchedRuleHasCode;

      const w = new BW(Math.max(256, batchBytes));
      w.u32(batchLen);
      for (let bi = batchStart; bi < batchEnd; bi += 1) {
        const item = encodedRules[bi];
        w.u32(item.rule.status);
        w.u8(item.hasRuleHash ? 1 : 0);
        w.bytes(item.ruleHashBytes);
        w.u32(item.headers.length);
        for (const h of item.headers) {
          w.bytes(h.lkBytes);
          w.bytes(h.hvBytes);
        }
        w.u8(item.verdictByte);
        w.u8(item.compTagByte);
        w.u8(item.hasVar ? 1 : 0);
        w.bytes(item.varBytes);
        w.bytes(item.codeBytes);
      }

      w.u32(status);
      w.u8(hasObsHash ? 1 : 0);
      w.bytes(obsHashBytes);
      w.u32(batchObsHeaders.length);
      for (const oh of batchObsHeaders) {
        w.bytes(oh.lkBytes);
        w.bytes(oh.hvBytes);
      }

      w.u8(compPresent ? 1 : 0);
      w.u8(obsCompTag);
      w.bytes(batchObsCompBytes);

      w.u8(opKind);
      w.u8(1); // dispatched
      w.u8(0); // TransportError::None
      w.u8(hasFailureCode ? 1 : 0);

      let brRes;
      try {
        const batchPayload = w.out();
        if (
          batchPayload.length > 1024 * 1024
          && typeof brokerEx.broker_neutral_input_ptr === 'function'
        ) {
          const ptr = brokerEx.broker_neutral_input_ptr(batchPayload.length) >>> 0;
          if (ptr === 0) {
            const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: broker_neutral_input_ptr(${batchPayload.length}) failed`);
            err.code = 'budget';
            throw err;
          }
          new Uint8Array(brokerEx.memory.buffer, ptr, batchPayload.length).set(batchPayload);
          const rc = brokerEx.broker_evaluate_neutral_response(batchPayload.length);
          const op = brokerEx.broker_output_ptr() >>> 0;
          const ol = brokerEx.broker_output_len() >>> 0;
          const out = new Uint8Array(ol);
          if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
          brRes = { rc, out };
        } else {
          brRes = callWasm(brokerEx, 'broker', 'broker_evaluate_neutral_response', batchPayload);
        }
      } catch (err) {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation failed (${String(err && err.message || err)})`,
        };
      }
      if (brRes.rc < 0 || brRes.out.length !== 7) {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation failed (rc=${brRes.rc})`,
        };
      }
      const br = new BR(brRes.out);
      const evalTag = br.u8v();
      const idxOrCount = br.u32();
      const verdictCode = br.u8v();
      const settledOutcome = br.u8v();
      if ((evalTag === 0 || evalTag === 1) && idxOrCount < batchLen) {
        totalMatches += 1;
        if (totalMatches === 1) {
          firstMatch = {
            globalIdx: batchStart + idxOrCount,
            evalTag,
            verdictCode,
            settledOutcome,
            valid: true,
          };
        } else {
          firstMatch = null;
        }
      } else if (evalTag === 2) {
        if (idxOrCount > 0) {
          totalMatches += idxOrCount;
          firstMatch = null;
        }
      } else {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation returned invalid tag (${evalTag})`,
        };
      }
      batchStart = batchEnd;
    } while (batchStart < encodedRules.length);

    if (totalMatches === 1 && firstMatch && firstMatch.valid && firstMatch.globalIdx < encodedRules.length) {
      const matchedItem = encodedRules[firstMatch.globalIdx];
      if (!matchedItem.metadataValid) {
        return {
          matched: false,
          count: 1,
          rule: matchedItem.rule,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: 'neutral evaluator rule has invalid verdict or completion tag',
        };
      }
      const canonicalVerdict = firstMatch.evalTag === 1
        ? 'indeterminate'
        : (firstMatch.verdictCode === 0
          ? 'applied'
          : (firstMatch.verdictCode === 1
            ? 'not_applied'
            : (firstMatch.verdictCode === 2 ? 'indeterminate' : null)));
      if (!canonicalVerdict || matchedItem.rule.verdict !== canonicalVerdict) {
        return {
          matched: false,
          count: 1,
          rule: matchedItem.rule,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: 'neutral evaluator verdict mismatch with verified broker',
        };
      }
      return {
        matched: true,
        rule: matchedItem.rule,
        verdict: canonicalVerdict,
        evalTag: firstMatch.evalTag,
        verdictCode: firstMatch.verdictCode,
        settledOutcome: firstMatch.settledOutcome,
      };
    }
    return {
      matched: false,
      count: totalMatches,
      evalTag: 2,
      verdictCode: 255,
      settledOutcome: uncertainSettled,
      reason: totalMatches === 0
        ? `neutral response (HTTP ${status}) matched 0 approved evaluator rules`
        : (totalMatches > 1
          ? `neutral response (HTTP ${status}) matched ${totalMatches} ambiguous evaluator rules`
          : (compPresent
            ? `capability completion (${completionKind}) violates approved neutral evaluator rule`
            : 'neutral failed completion cannot carry applied verdict')),
    };
  }

  async function evaluateNeutralResponse(route, resp, rawBytes, completionKind = null, completionPayload = null) {
    const opKind = (route && route.kind === 'mutation') ? 1 : ((route && route.kind === 'stream') ? 2 : 0);
    const uncertainSettled = opKind === 1 ? 2 : 1;
    if (
      !brokerEx
      || typeof brokerEx.broker_evaluate_neutral_response !== 'function'
      || typeof brokerEx.broker_input_ptr !== 'function'
    ) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: 'WASM_BROKER_REQUIRED: broker_evaluate_neutral_response export is missing',
      };
    }
    const rules = Array.isArray(route && route.neutral_responses) ? route.neutral_responses : [];
    const needsBodyHash = rules.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
    const bodyHash = needsBodyHash ? await sha256Hex(rawBytes) : null;
    const delegated = evaluateNeutralResponseViaBroker(
      route,
      rules,
      resp,
      bodyHash,
      completionKind,
      completionPayload,
    );
    if (delegated !== null) return delegated;
    return {
      matched: false,
      count: 0,
      evalTag: 2,
      verdictCode: 255,
      settledOutcome: uncertainSettled,
      reason: 'WASM_BROKER_REQUIRED: broker_evaluate_neutral_response failed closed',
    };
  }

  function evaluateNeutralStreamStart(route, resp) {
    const rules = Array.isArray(route && route.neutral_responses) ? route.neutral_responses : [];
    const matches = [];
    for (const r of rules) {
      if (!r || r.status !== resp.status) continue;
      if (!neutralHeadersMatch(r.headers, resp.headers)) continue;
      if (
        !r.completion
        || typeof r.completion !== 'object'
        || Array.isArray(r.completion)
        || typeof r.completion.tag !== 'string'
        || (r.completion.tag !== 'end' && r.completion.tag !== 'ok')
      ) continue;
      matches.push(r);
    }
    const hasHashRules = matches.some((r) => typeof r.body_sha256 === 'string');
    if (matches.length === 0 || (matches.length > 1 && !hasHashRules)) {
      return {
        matched: false,
        reason: `neutral stream response (HTTP ${resp.status}) matched ${matches.length} approved evaluator rules`,
      };
    }
    return { matched: true, rule: matches[0], hasHashRules };
  }

  function matchesNeutralCompletion(rule, kind, payloadOrCode) {
    if (typeof kind !== 'string') return false;
    if (!rule || !rule.completion || typeof rule.completion !== 'object' || Array.isArray(rule.completion)) return false;
    const c = rule.completion;
    if (typeof c.tag !== 'string' || c.tag !== kind) return false;
    if (kind === 'end') return true;
    if (kind === 'failed') {
      return typeof c.code === 'string' && c.code.length > 0 && typeof payloadOrCode === 'string' && c.code === payloadOrCode;
    }
    if (kind === 'ok') {
      if (c.variant === undefined || c.variant === null) return true;
      if (typeof c.variant !== 'string') return false;
      if (c.variant.length === 0) return true;
      let val = payloadOrCode;
      if (typeof val === 'string') {
        try { val = JSON.parse(val); } catch { return false; }
      }
      return Boolean(val && typeof val === 'object' && typeof val.tag === 'string' && val.tag === c.variant);
    }
    return false;
  }

  function isValidJsonText(text) {
    try {
      JSON.parse(text);
      return true;
    } catch {
      return false;
    }
  }

  function httpRefusalCode(status) {
    if (status === 401) return 'auth_required';
    if (status === 403) return 'forbidden';
    if (status === 404) return 'not_found';
    if (status === 409) return 'conflict';
    if ([400, 405, 412, 413, 415, 422, 429].includes(status)) return 'denied';
    return null;
  }

  function completeStream(id) {
    if (stats.disposed) return;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) {
      releaseShellEffect(id);
      return;
    }
    if (typeof target.ex.actor_stream_complete === 'function') {
      try {
        const rc = target.ex.actor_stream_complete(target.localId >>> 0);
        if (rc === 0) {
          const op = target.ex.actor_output_ptr() >>> 0;
          const ol = target.ex.actor_output_len() >>> 0;
          if (ol > 0) {
            const out = new Uint8Array(ol);
            out.set(new Uint8Array(target.ex.memory.buffer, op, ol));
            applyFrame(out, null, false, target.actorIdx);
          }
        } else {
          recordError('actor_stream_complete', `actor_stream_complete rc=${rc} for effect ${id}`);
        }
      } catch (err) {
        if (isPerActor && target.actorIdx !== null) {
          isolateActorFault(target.actorIdx, 'actor_stream_complete', String(err && err.message || err));
        } else {
          throw err;
        }
      }
    }
    releaseShellEffect(id);
  }

  function isSafeWirePathSegment(s) {
    if (!s || s === '.' || s === '..') return false;
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c < 32 || c === 127 || c === 47 || c === 92 || c === 37) return false;
    }
    return true;
  }

  const DEFAULT_MAX_RESPONSE_HEADERS = 1024;
  const NEUTRAL_MAX_TRANSPORT_URL_BYTES = 65536;
  const WIRE_MAX_ROUTE_URL_BYTES = 8192;

  function concatByteChunks(chunks, totalBytes) {
    const out = new Uint8Array(totalBytes);
    let offset = 0;
    for (const c of chunks) {
      out.set(c, offset);
      offset += c.byteLength;
    }
    return out;
  }

  function hasCompleteNeutralResponse(route) {
    return route && route.transport === 'neutral' && !route.local_only && !route.stream_limits && route.response_bytes === 0;
  }

  function getRouteResponseLimit(route) {
    if (hasCompleteNeutralResponse(route)) {
      return null;
    }
    const hasRouteLimit = Boolean(
      route && typeof route.response_bytes === 'number' && Number.isFinite(route.response_bytes) && route.response_bytes >= 0
    );
    const wireLimit = (
      route && route.wire_plan
      && typeof route.wire_plan.response_bytes === 'number'
      && Number.isFinite(route.wire_plan.response_bytes)
      && route.wire_plan.response_bytes > 0
    )
      ? route.wire_plan.response_bytes
      : null;
    if (hasRouteLimit && route.response_bytes > 0) {
      return wireLimit !== null ? Math.min(route.response_bytes, wireLimit) : route.response_bytes;
    }
    if (wireLimit !== null) {
      return wireLimit;
    }
    if (hasRouteLimit) {
      return route.response_bytes;
    }
    if (route && route.wire_plan && typeof route.wire_plan.response_bytes === 'number' && Number.isFinite(route.wire_plan.response_bytes) && route.wire_plan.response_bytes >= 0) {
      return route.wire_plan.response_bytes;
    }
    return null;
  }

  function getRouteMaxResponseHeaders(route) {
    if (route && typeof route.max_response_headers === 'number' && Number.isFinite(route.max_response_headers) && route.max_response_headers >= 0) {
      return route.max_response_headers;
    }
    return DEFAULT_MAX_RESPONSE_HEADERS;
  }

  function measureResponseHeaders(resp, route, maxRespBytes = getRouteResponseLimit(route)) {
    const hasByteLimit = typeof maxRespBytes === 'number' && Number.isFinite(maxRespBytes) && maxRespBytes >= 0;
    if (route && route.transport === 'wire') {
      return {
        ok: true,
        headerCount: 0,
        headerBytes: 0,
        remainingBodyBytes: hasByteLimit ? maxRespBytes : null,
        reason: null,
      };
    }
    const maxHeaders = getRouteMaxResponseHeaders(route);
    const seen = new Set();
    let headerCount = 0;
    let headerBytes = 0;
    if (resp && resp.headers) {
      const entries = Array.isArray(resp.headers)
        ? resp.headers
        : (typeof resp.headers.entries === 'function'
          ? resp.headers.entries()
          : (typeof resp.headers[Symbol.iterator] === 'function'
            ? resp.headers
            : Object.entries(resp.headers)));
      for (const [rawK, rawV] of entries) {
        const k = String(rawK).toLowerCase();
        if (k === 'set-cookie') continue;
        const v = trimHttpWhitespace(rawV);
        if (!seen.has(k)) {
          seen.add(k);
          headerCount += 1;
          if (headerCount > maxHeaders) {
            return {
              ok: false,
              headerCount,
              headerBytes,
              remainingBodyBytes: 0,
              reason: `RESPONSE_BUDGET_EXCEEDED: response header count ${headerCount} exceeded ${maxHeaders}`,
            };
          }
          headerBytes += enc.encode(k).byteLength + enc.encode(v).byteLength;
        } else {
          headerBytes += 2 + enc.encode(v).byteLength;
        }
        if (hasByteLimit && headerBytes > maxRespBytes) {
          return {
            ok: false,
            headerCount,
            headerBytes,
            remainingBodyBytes: 0,
            reason: `RESPONSE_BUDGET_EXCEEDED: response headers (${headerBytes} bytes) exceeded ${maxRespBytes} bytes`,
          };
        }
      }
    }
    return {
      ok: true,
      headerCount,
      headerBytes,
      remainingBodyBytes: hasByteLimit ? (maxRespBytes - headerBytes) : null,
      reason: null,
    };
  }

  function decodeStrictCapFailure(outBytes) {
    if (!outBytes || outBytes.byteLength === 0) {
      return { ok: false, code: null, message: null };
    }
    let parsed;
    try {
      parsed = JSON.parse(decFatal.decode(outBytes));
    } catch {
      return { ok: false, code: null, message: null };
    }
    if (
      parsed === null
      || typeof parsed !== 'object'
      || Array.isArray(parsed)
      || typeof parsed.code !== 'string'
      || parsed.code.length === 0
    ) {
      return { ok: false, code: null, message: null };
    }
    const message = typeof parsed.message === 'string' && parsed.message.length > 0
      ? parsed.message
      : null;
    return { ok: true, code: parsed.code, message };
  }

  function checkRequestByteBudget(canonical, route) {
    if (!route || typeof route.request_bytes !== 'number' || !Number.isFinite(route.request_bytes) || route.request_bytes < 0) {
      return true;
    }
    const wireReq = canonical && canonical.wireReq ? canonical.wireReq : canonical;
    const bodyBytes = wireReq && wireReq.body ? wireReq.body.byteLength : 0;
    if (route.transport === 'wire') {
      let relUrlBytes = 0;
      if (canonical && typeof canonical.url === 'string' && canonical.url.length > 0) {
        try {
          const parsedUrl = new URL(canonical.url);
          relUrlBytes = enc.encode(parsedUrl.pathname + parsedUrl.search).byteLength;
        } catch {
          return false;
        }
      }
      if (relUrlBytes > WIRE_MAX_ROUTE_URL_BYTES) {
        return false;
      }
      return relUrlBytes + bodyBytes <= route.request_bytes;
    }
    const urlBytes = canonical && typeof canonical.url === 'string'
      ? enc.encode(canonical.url).byteLength
      : 0;
    if (route.transport === 'neutral' && urlBytes > NEUTRAL_MAX_TRANSPORT_URL_BYTES) {
      return false;
    }
    if (route.transport === 'neutral' && !route.local_only && !route.stream_limits && route.request_bytes === 0) {
      return true;
    }
    let headerBytes = 0;
    const hdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (hdrs) {
      const entries = hdrs instanceof Headers
        ? Array.from(hdrs.entries())
        : (Array.isArray(hdrs) ? hdrs : Object.entries(hdrs));
      for (const [k, v] of entries) {
        headerBytes += enc.encode(String(k)).byteLength + enc.encode(String(v)).byteLength;
      }
    }
    if (urlBytes + headerBytes + bodyBytes > route.request_bytes) {
      return false;
    }
    let fieldTotal = bodyBytes;
    for (const f of (wireReq && wireReq.fields) || []) {
      fieldTotal += f.value ? f.value.byteLength : 0;
    }
    return fieldTotal <= route.request_bytes;
  }

  function isValidCredentialHeaderValue(val) {
    if (typeof val !== 'string') return false;
    for (let i = 0; i < val.length; i++) {
      const c = val.charCodeAt(i);
      if (c < 0x20 || c > 0x7e) return false;
    }
    return true;
  }

  const RFC7230_HEADER_TOKEN_RE = /^[a-z0-9!#$%&'*+.^_`|~-]+$/;

  function isAllowedCredentialOrigin(parsedUrl) {
    if (!parsedUrl || parsedUrl.username || parsedUrl.password) return false;
    if (parsedUrl.protocol === 'https:') return true;
    if (parsedUrl.protocol === 'http:') {
      return parsedUrl.hostname === 'localhost' || parsedUrl.hostname === '127.0.0.1';
    }
    return false;
  }

  function getDeclaredCredentialHeaders(route) {
    if (!route || !route.credential_headers || typeof route.credential_headers !== 'object') {
      return null;
    }
    const keys = Object.keys(route.credential_headers);
    if (keys.length === 0) return null;
    const declared = Object.create(null);
    for (const rawKey of keys) {
      const maxBytes = route.credential_headers[rawKey];
      if (
        !rawKey
        || !RFC7230_HEADER_TOKEN_RE.test(rawKey)
        || Object.prototype.hasOwnProperty.call(declared, rawKey)
        || typeof maxBytes !== 'number'
        || !Number.isInteger(maxBytes)
        || maxBytes <= 0
      ) {
        return { invalid: true, declared: null };
      }
      declared[rawKey] = maxBytes;
    }
    return { invalid: false, declared };
  }

  function getFixedRouteHeaderNames(route) {
    const names = new Set();
    const fields = route && route.plan && Array.isArray(route.plan.fields) ? route.plan.fields : [];
    let expectName = true;
    for (const f of fields) {
      if (f && Number(f.channel) === 2) {
        if (expectName && typeof f.fixed === 'string' && f.fixed.length > 0) {
          names.add(f.fixed.toLowerCase());
        }
        expectName = !expectName;
      } else {
        expectName = true;
      }
    }
    return names;
  }

  // Produces a value-oblivious byte mask of identical length and printable-ASCII
  // validity (`FM-07` `supplied_value_equivalent`) so raw secret credential bytes
  // are never copied into WASM broker linear memory.
  function redactCredentialValueMask(val) {
    const raw = enc.encode(String(val));
    const mask = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) {
      const b = raw[i];
      mask[i] = (b >= 0x20 && b <= 0x7e) ? 0x41 : 0x00;
    }
    return mask;
  }

  function mapBrokerCredError(code) {
    switch (code) {
      case 0:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination', blocked: true };
      case 1:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request transport is not canonical HTTPS or loopback', blocked: true };
      case 2:
        return { code: 'denied', message: 'CREDENTIAL_ORIGIN_INVALID: route missing valid 64-hex plan_digest', blocked: true };
      case 3:
        return { code: 'denied', message: 'CREDENTIAL_HEADERS_INVALID: malformed credential header name', blocked: true };
      case 4:
        return { code: 'denied', message: 'CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header', blocked: true };
      case 5:
        return { code: 'denied', message: 'CREDENTIAL_UNDECLARED_HEADER: undeclared host credential header rejected', blocked: true };
      case 6:
        return { code: 'denied', message: 'CREDENTIAL_HEADER_CONFLICT: credential header conflicts with fixed or provider header', blocked: true };
      case 7:
        return { code: 'denied', message: 'CREDENTIAL_INVALID_VALUE: malformed credential header value', blocked: true };
      case 8:
        return { code: 'budget', message: 'CREDENTIAL_HEADER_TOO_LARGE: credential header exceeds max_bytes', blocked: true };
      case 9:
        return { code: 'auth_required', message: 'CREDENTIAL_MISSING: missing required host credential header', blocked: true };
      case 10:
        return { code: 'budget', message: 'REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes', blocked: true };
      default:
        return { code: 'denied', message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials failed closed', blocked: true };
    }
  }

  // Verified FM-07 credential policy & post-Issue injection validation via fetch-broker-wasm.
  function brokerValidateCredentials(opts) {
    if (!brokerEx || typeof brokerEx.broker_validate_credentials !== 'function') {
      return {
        ok: false,
        code: 'denied',
        message: 'WASM_BROKER_REQUIRED: broker_validate_credentials export is missing',
        blocked: true,
      };
    }
    const declared = opts.declared || [];
    const existing = opts.existingHeaderNames || [];
    const supplied = opts.suppliedPairs || [];
    const w = new BW(256 + declared.length * 40 + existing.length * 32 + supplied.length * 64);
    w.u8(opts.originMatchesDest ? 1 : 0);
    w.u8(opts.isCanonicalTransport ? 1 : 0);
    w.bytes(enc.encode(String(opts.planDigest || '')));
    w.u32(declared.length);
    for (const [name, maxBytes] of declared) {
      w.bytes(enc.encode(String(name)));
      w.u32(Number(maxBytes) >>> 0);
    }
    w.u32(existing.length);
    for (const h of existing) {
      w.bytes(enc.encode(String(h)));
    }
    w.u8(opts.checkInjection ? 1 : 0);
    w.u32(supplied.length);
    for (const [name, maskBytes] of supplied) {
      w.bytes(enc.encode(String(name)));
      w.bytes(maskBytes);
    }
    w.u32(Number(opts.baseRequestBytes || 0) >>> 0);
    w.u32(Number(opts.maxRequestBytes || 0) >>> 0);
    w.u8(opts.unboundedCompleteNeutral ? 1 : 0);
    const r = callWasm(brokerEx, 'broker', 'broker_validate_credentials', w.out());
    if (r.rc === 1 && r.out && r.out.length === 5 && r.out[0] === 1) {
      const totalBytes = new DataView(r.out.buffer, r.out.byteOffset, r.out.byteLength).getUint32(1, true);
      stats.brokerValidatedCredentials += 1;
      return { ok: true, totalBytes };
    }
    if (r.rc === 0 && r.out && r.out.length === 5 && r.out[0] === 0) {
      const errCode = new DataView(r.out.buffer, r.out.byteOffset, r.out.byteLength).getUint32(1, true);
      return { ok: false, ...mapBrokerCredError(errCode) };
    }
    return {
      ok: false,
      code: 'denied',
      message: 'CREDENTIAL_BROKER_REJECTED: broker_validate_credentials wire error',
      blocked: true,
    };
  }

  function checkProviderCredentialHeaderOverride(canonical, route) {
    const spec = getDeclaredCredentialHeaders(route);
    if (!spec) return null;
    if (spec.invalid) {
      return {
        code: 'denied',
        message: 'CREDENTIAL_HEADERS_INVALID: malformed route credential_headers declaration',
        blocked: true,
      };
    }
    const declared = spec.declared;
    const existingNames = [];
    const hdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (hdrs) {
      const entries = hdrs instanceof Headers
        ? Array.from(hdrs.entries())
        : (Array.isArray(hdrs) ? hdrs : Object.entries(hdrs));
      for (const [k] of entries) {
        const lk = String(k).toLowerCase();
        existingNames.push(lk);
        if (Object.prototype.hasOwnProperty.call(declared, lk)) {
          return {
            code: 'denied',
            message: `CREDENTIAL_HEADER_OVERRIDE: provider or actor attempted to supply host-owned credential header ${lk}`,
            blocked: true,
          };
        }
      }
    }
    let parsedUrl = null;
    try {
      parsedUrl = new URL(canonical.url);
    } catch {}
    const originMatchesDest = Boolean(
      typeof route.origin === 'string' && route.origin
      && typeof route.destination === 'string' && route.destination
      && route.origin === route.destination
      && parsedUrl
      && parsedUrl.origin === route.origin
    );
    const isCanonicalTransport = Boolean(parsedUrl && isAllowedCredentialOrigin(parsedUrl));
    const brokerCheck = brokerValidateCredentials({
      originMatchesDest,
      isCanonicalTransport,
      planDigest: typeof route.plan_digest === 'string' ? route.plan_digest : '',
      declared: Object.entries(declared),
      existingHeaderNames: existingNames,
      checkInjection: false,
      suppliedPairs: [],
      baseRequestBytes: 0,
      maxRequestBytes: 0,
      unboundedCompleteNeutral: true,
    });
    if (!brokerCheck.ok) {
      return {
        code: brokerCheck.code,
        message: brokerCheck.message,
        blocked: brokerCheck.blocked,
      };
    }
    return null;
  }

  // Host-owned credential acquisition and injection (Sec. 3).
  // Executes ONLY AFTER provider headers are validated and broker Issue succeeds.
  // Credential values are NEVER placed into broker frames, provider objects,
  // replay payloads, DOM attributes, actor state, or error messages.
  async function resolveAndInjectCredentialHeaders(ef, route, canonical, signal, isLive) {
    const spec = getDeclaredCredentialHeaders(route);
    if (!spec) {
      return { ok: true, init: canonical.init };
    }
    if (spec.invalid) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_HEADERS_INVALID: malformed route credential_headers declaration',
        blocked: true,
      };
    }
    const declared = spec.declared;

    const overrideErr = checkProviderCredentialHeaderOverride(canonical, route);
    if (overrideErr) {
      return { ok: false, ...overrideErr };
    }

    if (
      typeof route.origin !== 'string' || !route.origin
      || typeof route.destination !== 'string' || !route.destination
      || route.origin !== route.destination
      || typeof route.plan_digest !== 'string' || !route.plan_digest
    ) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_ORIGIN_INVALID: route missing matching approved origin, destination, or plan_digest',
        blocked: true,
      };
    }
    let parsedUrl = null;
    try {
      parsedUrl = new URL(canonical.url);
    } catch {}
    if (
      !parsedUrl
      || !isAllowedCredentialOrigin(parsedUrl)
      || parsedUrl.origin !== route.origin
      || parsedUrl.origin !== route.destination
    ) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_ORIGIN_MISMATCH: resolved request origin does not match approved credential origin/destination',
        blocked: true,
      };
    }

    const credReq = Object.freeze({
      planDigest: route.plan_digest,
      operation: ef.op,
      binding: route.binding || '',
      exportId: route.export || null,
      origin: route.origin,
      destination: route.destination,
      headers: Object.freeze(Object.assign(Object.create(null), declared)),
      signal,
    });

    let supplied = null;
    if (hostGetCredentials) {
      try {
        supplied = await hostGetCredentials(credReq);
      } catch {
        if (!isLive()) return { cancelled: true };
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_PROVIDER_ERROR: host credential provider rejected credential acquisition',
          blocked: false,
        };
      }
      if (!isLive()) return { cancelled: true };
    }
    if ((supplied === null || supplied === undefined) && hostCredentialsInput !== null) {
      if (typeof hostCredentialsInput !== 'object' || Array.isArray(hostCredentialsInput)) {
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_MISSING: host credentials map is invalid',
          blocked: true,
        };
      }
      const cProto = Object.getPrototypeOf(hostCredentialsInput);
      if (cProto !== Object.prototype && cProto !== null) {
        return {
          ok: false,
          code: 'auth_required',
          message: 'CREDENTIAL_MISSING: host credentials map must be a plain object',
          blocked: true,
        };
      }
      if (Object.prototype.hasOwnProperty.call(hostCredentialsInput, route.plan_digest)) {
        supplied = hostCredentialsInput[route.plan_digest];
      }
    }
    if (supplied === null || supplied === undefined || typeof supplied !== 'object' || Array.isArray(supplied)) {
      return {
        ok: false,
        code: 'auth_required',
        message: 'CREDENTIAL_MISSING: required host credential headers were not supplied',
        blocked: true,
      };
    }
    const sProto = Object.getPrototypeOf(supplied);
    if (sProto !== Object.prototype && sProto !== null) {
      return {
        ok: false,
        code: 'denied',
        message: 'CREDENTIAL_INVALID: supplied credentials must be a plain object',
        blocked: true,
      };
    }

    const fixedRouteHeaders = getFixedRouteHeaderNames(route);
    const existingHeaders = Object.create(null);
    const baseHdrs = canonical && canonical.init ? canonical.init.headers : null;
    if (baseHdrs) {
      const entries = baseHdrs instanceof Headers
        ? Array.from(baseHdrs.entries())
        : (Array.isArray(baseHdrs) ? baseHdrs : Object.entries(baseHdrs));
      for (const [hk, hv] of entries) {
        existingHeaders[String(hk).toLowerCase()] = String(hv);
      }
    }

    const injected = Object.create(null);
    const suppliedPairs = [];
    for (const rawKey of Reflect.ownKeys(supplied)) {
      if (typeof rawKey !== 'string') {
        return {
          ok: false,
          code: 'denied',
          message: 'CREDENTIAL_INVALID: non-string credential header key rejected',
          blocked: true,
        };
      }
      const desc = Object.getOwnPropertyDescriptor(supplied, rawKey);
      if (!desc || !desc.enumerable || !Object.prototype.hasOwnProperty.call(desc, 'value')) {
        return {
          ok: false,
          code: 'denied',
          message: 'CREDENTIAL_INVALID: non-data or non-enumerable credential header property rejected',
          blocked: true,
        };
      }
      const lk = rawKey.toLowerCase();
      if (typeof desc.value !== 'string') {
        return {
          ok: false,
          code: 'denied',
          message: `CREDENTIAL_INVALID_VALUE: malformed credential header value for ${lk}`,
          blocked: true,
        };
      }
      if (Object.prototype.hasOwnProperty.call(injected, lk)) {
        return {
          ok: false,
          code: 'denied',
          message: `CREDENTIAL_DUPLICATE_HEADER: duplicate or case-conflicting credential header ${lk}`,
          blocked: true,
        };
      }
      suppliedPairs.push([lk, redactCredentialValueMask(desc.value)]);
      injected[lk] = desc.value;
    }

    const boundedNeutral = route && typeof route.request_bytes === 'number'
      && Number.isFinite(route.request_bytes)
      && route.request_bytes > 0;
    const baseBodyBytes = (canonical.wireReq && canonical.wireReq.body ? canonical.wireReq.body.byteLength : 0);
    const baseUrlBytes = enc.encode(canonical.url || '').byteLength;
    let baseHeaderBytes = 0;
    for (const [hk, hv] of Object.entries(existingHeaders)) {
      baseHeaderBytes += enc.encode(hk).byteLength + enc.encode(hv).byteLength;
    }
    let baseFieldBytes = baseBodyBytes;
    for (const f of (canonical.wireReq && canonical.wireReq.fields) || []) {
      baseFieldBytes += f.value ? f.value.byteLength : 0;
    }
    const baseRequestBytes = Math.max(baseUrlBytes + baseHeaderBytes + baseBodyBytes, baseFieldBytes);
    const combinedExistingNames = Array.from(new Set([...fixedRouteHeaders, ...Object.keys(existingHeaders)]));
    const brokerCredRes = brokerValidateCredentials({
      originMatchesDest: parsedUrl.origin === route.origin && parsedUrl.origin === route.destination,
      isCanonicalTransport: isAllowedCredentialOrigin(parsedUrl),
      planDigest: route.plan_digest,
      declared: Object.entries(declared),
      existingHeaderNames: combinedExistingNames,
      checkInjection: true,
      suppliedPairs,
      baseRequestBytes,
      maxRequestBytes: boundedNeutral ? route.request_bytes : 0,
      unboundedCompleteNeutral: !boundedNeutral,
    });
    if (!brokerCredRes.ok) {
      return brokerCredRes;
    }

    const outboundHeaders = Object.create(null);
    for (const [hk, hv] of Object.entries(existingHeaders)) {
      outboundHeaders[hk] = hv;
    }
    for (const [ck, cv] of Object.entries(injected)) {
      outboundHeaders[ck] = cv;
    }
    const outboundInit = {
      ...canonical.init,
      headers: outboundHeaders,
    };
    const outboundCanonical = {
      wireReq: canonical.wireReq,
      url: canonical.url,
      init: outboundInit,
    };
    if (!checkRequestByteBudget(outboundCanonical, route)) {
      return {
        ok: false,
        code: 'budget',
        message: 'REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes',
        blocked: true,
      };
    }

    return {
      ok: true,
      init: outboundInit,
    };
  }

  async function readBoundedStreamBytes(resp, remainingBodyBytes, streamLimits, isLive = () => true, maxRespBytes = remainingBodyBytes) {
    const hasBodyLimit = typeof remainingBodyBytes === 'number' && Number.isFinite(remainingBodyBytes) && remainingBodyBytes >= 0;
    const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
      ? streamLimits.max_chunks
      : null;
    const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
      ? streamLimits.max_chunk_bytes
      : null;
    const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
      ? streamLimits.staging_bytes
      : null;
    const displayMaxBytes = (typeof maxRespBytes === 'number' && Number.isFinite(maxRespBytes) && maxRespBytes >= 0)
      ? maxRespBytes
      : remainingBodyBytes;
    let receivedChunks = 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (!isLive()) {
            try { await reader.cancel(); } catch {}
            return { cancelled: true, bytes: null };
          }
          if (done) break;
          if (value === undefined || value === null) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          if (u8.byteLength === 0) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
            continue;
          }
          if (stagingBytes !== null && u8.byteLength > stagingBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
          }
          total += u8.byteLength;
          if (hasBodyLimit && total > remainingBodyBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
          }
          const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
          for (let off = 0; off < u8.byteLength; off += sliceSize) {
            receivedChunks += 1;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              try { await reader.cancel(); } catch {}
              throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
            }
          }
          chunks.push(u8.slice());
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      return { cancelled: false, bytes: concatByteChunks(chunks, total) };
    }
    const ab = await resp.arrayBuffer();
    if (!isLive()) return { cancelled: true, bytes: null };
    const out = new Uint8Array(ab);
    if (hasBodyLimit && out.byteLength > remainingBodyBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: stream exceeded ${displayMaxBytes} bytes`);
    }
    if (stagingBytes !== null && out.byteLength > stagingBytes) {
      throw new Error(`STREAM_STAGING_EXCEEDED: native chunk ${out.byteLength} exceeded ${stagingBytes} staging_bytes`);
    }
    if (out.byteLength > 0) {
      const sliceSize = maxChunkBytes !== null ? maxChunkBytes : out.byteLength;
      for (let off = 0; off < out.byteLength; off += sliceSize) {
        receivedChunks += 1;
        if (maxChunks !== null && receivedChunks > maxChunks) {
          throw new Error(`STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
        }
      }
    }
    return { cancelled: false, bytes: out };
  }

  async function readBoundedResponseBytes(resp, maxBytes) {
    const hasLimit = typeof maxBytes === 'number' && Number.isFinite(maxBytes) && maxBytes >= 0;
    if (resp.body && typeof resp.body.getReader === 'function') {
      const reader = resp.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value || !value.length) continue;
          const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
          total += u8.byteLength;
          if (hasLimit && total > maxBytes) {
            try { await reader.cancel(); } catch {}
            throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
          }
          chunks.push(u8);
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      const out = new Uint8Array(total);
      let offset = 0;
      for (const c of chunks) {
        out.set(c, offset);
        offset += c.byteLength;
      }
      return out;
    }
    const ab = await resp.arrayBuffer();
    const out = new Uint8Array(ab);
    if (hasLimit && out.byteLength > maxBytes) {
      throw new Error(`RESPONSE_BUDGET_EXCEEDED: response exceeded ${maxBytes} bytes`);
    }
    return out;
  }

  // Lowers Wire plan (path `{param}` substitution, 2-field query mappings, body projection)
  // and JSON/NDJSON routes into ONE canonical `{ wireReq, url, init }` absolute-URL request.
  function buildDirectCanonicalRequest(ef, route, signal) {
    if (route.local_only) {
      return { error: { code: 'denied', message: 'local-only capability has no transport authority' } };
    }
    const rawMethod = Number(route.plan.method);
    const methodCode = (Number.isInteger(rawMethod) && rawMethod >= 0 && rawMethod < METHOD_NAMES.length)
      ? rawMethod
      : 99;
    const method = METHOD_NAMES[methodCode] || 'GET';
    const wirePlan = route.wire_plan || null;
    const approvedOrigin = route.origin || location.origin;

    if (wirePlan) {
      let arg = {};
      try { arg = JSON.parse(ef.body || '{}'); } catch {
        return { error: { code: 'protocol', message: 'malformed wire argument JSON' } };
      }
      const params = Array.isArray(wirePlan.parameters) ? wirePlan.parameters : [];
      const templateSegs = String(wirePlan.path_template || route.path).split('/').filter(Boolean);
      const fields = [];
      const urlSegs = [];
      let idx = 0;
      for (const seg of templateSegs) {
        if (seg.startsWith('{') && seg.endsWith('}')) {
          const paramName = seg.slice(1, -1);
          const mapping = params.find((p) => p.location === 'path' && p.name === paramName);
          if (!mapping || !arg || !Object.prototype.hasOwnProperty.call(arg, mapping.field)) {
            return { error: { code: 'protocol', message: `missing wire path parameter ${paramName}` } };
          }
          const rawVal = arg[mapping.field];
          if (rawVal === null || rawVal === undefined || typeof rawVal === 'object') {
            return { error: { code: 'protocol', message: `invalid wire path parameter ${paramName}` } };
          }
          const strVal = String(rawVal);
          if (!isSafeWirePathSegment(strVal)) {
            return { error: { code: 'denied', message: `unsafe wire path segment for ${paramName}` } };
          }
          fields.push({ name: idx++, channel: 0, value: enc.encode(strVal) });
          urlSegs.push(encodeURIComponent(strVal));
        } else {
          fields.push({ name: idx++, channel: 0, value: enc.encode(seg) });
          urlSegs.push(encodeURIComponent(seg));
        }
      }

      const routeQueryParams = Array.isArray(route && route.query_params) ? route.query_params : [];
      const canonicalQuery = [];
      for (const p of params) {
        if (p.location !== 'query') continue;
        const qSpec = routeQueryParams.find((q) => q.name === p.name) || null;
        const required = Boolean(qSpec && qSpec.required);
        const rawVal = arg && Object.prototype.hasOwnProperty.call(arg, p.field) ? arg[p.field] : null;
        if (rawVal !== null && rawVal !== undefined && typeof rawVal === 'object') {
          return { error: { code: 'protocol', message: `invalid wire query parameter ${p.name}` } };
        }
        if (required) {
          if (rawVal === null || rawVal === undefined) {
            return { error: { code: 'protocol', message: `missing required wire query parameter ${p.name}` } };
          }
          const strVal = String(rawVal);
          canonicalQuery.push({ name: p.name, present: true, strVal, fieldValue: enc.encode(strVal) });
        } else {
          const encodedOpt = encodeOptionalQueryValue(rawVal);
          canonicalQuery.push({ name: p.name, present: encodedOpt.present, strVal: encodedOpt.strVal, fieldValue: encodedOpt.fieldValue });
        }
      }
      const qsParams = new URLSearchParams();
      for (const q of canonicalQuery) {
        fields.push({ name: idx++, channel: 1, value: enc.encode(q.name) });
        fields.push({ name: idx++, channel: 1, value: q.fieldValue });
        if (q.present) qsParams.append(q.name, q.strVal);
      }

      let hasBody = false;
      let bodyBytes = new Uint8Array(0);
      const headerPairs = [];
      if (methodCode !== 0 && wirePlan.body) {
        let bodyVal;
        if (wirePlan.body.field) {
          if (!arg || !Object.prototype.hasOwnProperty.call(arg, wirePlan.body.field)) {
            return { error: { code: 'protocol', message: `missing wire body field ${wirePlan.body.field}` } };
          }
          bodyVal = arg[wirePlan.body.field];
        } else {
          bodyVal = arg;
        }
        if (wirePlan.body.nonempty && (!bodyVal || typeof bodyVal !== 'object' || Object.keys(bodyVal).length === 0)) {
          return { error: { code: 'budget', message: 'empty wire body rejected' } };
        }
        hasBody = true;
        bodyBytes = enc.encode(JSON.stringify(bodyVal));
        headerPairs.push(['content-type', 'application/json']);
      }

      const headers = Object.create(null);
      for (const [k, v] of headerPairs) {
        fields.push({ name: idx++, channel: 2, value: enc.encode(k) });
        fields.push({ name: idx++, channel: 2, value: enc.encode(v) });
        headers[k] = v;
      }

      let relUrl = '/' + urlSegs.join('/');
      const qs = qsParams.toString();
      if (qs) relUrl += `?${qs}`;
      let parsed;
      try { parsed = new URL(relUrl, approvedOrigin); } catch {
        return { error: { code: 'denied', message: 'invalid canonical wire URL' } };
      }
      if (parsed.origin !== approvedOrigin) {
        return { error: { code: 'denied', message: 'wire URL origin mismatch' } };
      }

      const wireReq = {
        origin: resolveOriginId(parsed.origin, route),
        method: methodCode,
        credentials: Number(route.plan.credentials) & 0xff,
        fields,
        hasBody,
        body: bodyBytes,
      };
      const init = {
        method,
        headers,
        body: wireReq.hasBody ? wireReq.body : undefined,
        credentials: wireReq.credentials === 1 ? 'same-origin' : 'omit',
        redirect: 'error',
        signal,
      };
      return { canonical: { wireReq, url: parsed.href, init } };
    }

    const hasBody = methodCode !== 0;
    const bodyBytes = hasBody ? enc.encode(ef.body || '{}') : new Uint8Array(0);
    const emitContentType = hasBody && (
      route.transport !== 'neutral'
      || Boolean(
        route.plan
        && Array.isArray(route.plan.fields)
        && route.plan.fields.some((f) => f && Number(f.channel) === 2)
      )
    );
    const headers = emitContentType ? { 'content-type': 'application/json' } : {};
    const canonical = buildCanonicalFetchRequest(
      route.path,
      methodCode,
      hasBody,
      bodyBytes,
      headers,
      route.plan.credentials || 0,
      signal,
      route,
    );
    if (canonical.invalidReason) {
      return { error: { code: 'denied', message: canonical.invalidReason } };
    }
    return { canonical };
  }

  // ---- Provider Kind 3: Default Direct Brokered Fetch ----
  async function runDirectBrokerFetch(ef, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || route.kind === 'mutation';
    let dispatched = false;
    let refused = false;

    if (route.local_only) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'local-only capability has no transport authority');
      return;
    }

    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (!opened || !opened.ok) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    liveBrokerCalls.set(ef.id, { opened, cancelled: false });

    const deadline = withRouteDeadline(route, ctrl);
    const built = buildDirectCanonicalRequest(ef, route, deadline.signal);
    if (built.error) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      if (built.error.code === 'denied') stats.blockedAttacks += 1;
      deliverError(ef.id, built.error.code, built.error.message);
      return;
    }
    const canonical = built.canonical;

    const credOverride = checkProviderCredentialHeaderOverride(canonical, route);
    if (credOverride) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      if (credOverride.blocked) stats.blockedAttacks += 1;
      deliverError(ef.id, credOverride.code, credOverride.message);
      return;
    }

    if (!checkRequestByteBudget(canonical, route)) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'budget', 'REQUEST_BUDGET_EXCEEDED: request exceeds route request_bytes');
      return;
    }

    if (!isEffectLive(ef.id, ctrl)) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      return;
    }
    const issued = brokerIssue(opened, canonical.wireReq);
    if (!issued.ok) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Issue denied');
      return;
    }
    const credInjected = await resolveAndInjectCredentialHeaders(
      ef,
      route,
      canonical,
      deadline.signal,
      () => isEffectLive(ef.id, ctrl),
    );
    if (credInjected.cancelled) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      return;
    }
    if (!credInjected.ok) {
      deadline.clear();
      cancelBrokerEffect(ef.id);
      if (credInjected.blocked) stats.blockedAttacks += 1;
      deliverError(ef.id, credInjected.code, credInjected.message);
      return;
    }
    const outboundInit = credInjected.init;
    lastDisp = {
      adapter: opened.adapter,
      handle: opened.handle,
      inv: opened.call.inv,
      slot: opened.slot,
      declaredSlot: opened.declaredSlot,
      approvedSlot: opened.approvedSlot,
      wireReq: canonical.wireReq,
      path: canonical.url,
      method: canonical.init.method,
    };
    stats.dispatches += 1;
    stats.inFlight += 1;
    const isActorStream = ef.opKind === 2;
    const usesStreamTransport = isActorStream || Boolean(route.ndjson) || Boolean(route.stream_limits);
    const streamLimits = route && route.stream_limits ? route.stream_limits : null;
    const maxChunks = streamLimits && typeof streamLimits.max_chunks === 'number' && streamLimits.max_chunks > 0
      ? streamLimits.max_chunks
      : null;
    const maxChunkBytes = streamLimits && typeof streamLimits.max_chunk_bytes === 'number' && streamLimits.max_chunk_bytes > 0
      ? streamLimits.max_chunk_bytes
      : null;
    const stagingBytes = streamLimits && typeof streamLimits.staging_bytes === 'number' && streamLimits.staging_bytes > 0
      ? streamLimits.staging_bytes
      : null;
    const maxStreamItems = streamLimits && typeof streamLimits.max_items === 'number' && streamLimits.max_items > 0
      ? streamLimits.max_items
      : null;
    const routeRespLimit = getRouteResponseLimit(route);
    const maxRespBytes = (streamLimits && streamLimits.max_bytes > 0)
      ? (routeRespLimit !== null ? Math.min(routeRespLimit, streamLimits.max_bytes) : streamLimits.max_bytes)
      : routeRespLimit;
    try {
      dispatched = true;
      const resp = await baseFetch(canonical.url, outboundInit);
      if (!isEffectLive(ef.id, ctrl)) {
        cancelBrokerEffect(ef.id);
        return;
      }
      if (route.wire_plan && route.wire_plan.schema_version === 2 && Array.isArray(route.wire_plan.responses) && route.wire_plan.responses.length) {
        const receipt = route.wire_plan.responses.find((r) => r.status === resp.status);
        if (!receipt) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', `unmatched wire status ${resp.status}`);
          return;
        }
        refused = receipt.effect === 'not_applied';
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        const rawBytes = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        let rawText;
        try {
          rawText = decFatal.decode(rawBytes);
        } catch {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'INVALID_UTF8_RESPONSE: wire response body is not valid UTF-8');
          return;
        }
        let payloadJson = 'null';
        if (receipt.body === 'empty') {
          if (rawText.trim()) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'expected empty wire response body');
            return;
          }
          payloadJson = 'null';
        } else if (receipt.body === 'json') {
          // Deliver exact raw JSON directly to actor_deliver_tagged_response without
          // JS JSON.parse/JSON.stringify (preserves exact 64-bit integer lexemes and
          // enforces duplicate-key & trailing-token rejection inside WASM).
          payloadJson = rawText;
        } else {
          payloadJson = 'null';
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        deliverTaggedJson(ef.id, receipt.variant, payloadJson);
        return;
      }

      const neutralEval = hasNeutralEvaluator(route);
      if (neutralEval && !isActorStream) {
        const hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        let rawU8;
        if (usesStreamTransport) {
          const streamRead = await readBoundedStreamBytes(
            resp,
            hdrBudget.remainingBodyBytes,
            streamLimits,
            () => isEffectLive(ef.id, ctrl),
            maxRespBytes,
          );
          if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          rawU8 = streamRead.bytes;
        } else {
          rawU8 = await readBoundedResponseBytes(resp, hdrBudget.remainingBodyBytes);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
        }
        const evalRes = await evaluateNeutralResponse(route, resp, rawU8);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        if (!evalRes.matched) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
          return;
        }
        const rule = evalRes.rule;
        const evalVerdict = evalRes.verdict || rule.verdict;
        const evalIndeterminate = evalRes.evalTag === 1
          || evalRes.verdict === 'indeterminate'
          || rule.verdict === 'indeterminate';
        if (isMutation && evalIndeterminate) {
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, 'unknown_completion', 'neutral evaluator verdict indeterminate');
          return;
        }
        refused = !evalIndeterminate && evalVerdict === 'not_applied';
        if (rule.completion && rule.completion.tag === 'failed') {
          cancelBrokerEffect(ef.id);
          if (evalVerdict === 'applied') {
            deliverError(
              ef.id,
              isMutation ? 'unknown_completion' : 'protocol',
              `neutral failed completion cannot carry applied verdict`,
            );
            return;
          }
          if (isMutation && (evalIndeterminate || evalVerdict !== 'not_applied')) {
            deliverError(
              ef.id,
              'unknown_completion',
              `neutral failed completion requires not_applied verdict (got ${evalVerdict})`,
            );
            return;
          }
          const refusalCode = (typeof rule.completion.code === 'string' && rule.completion.code) || httpRefusalCode(resp.status);
          refused = Boolean(refusalCode) && evalRes.settledOutcome !== 2;
          deliverError(
            ef.id,
            (isMutation && (evalRes.settledOutcome === 2 || !refusalCode))
              ? 'unknown_completion'
              : (refusalCode || 'unavailable'),
            `HTTP ${resp.status}`,
          );
          return;
        }
        if (rule.completion && rule.completion.tag === 'ok') {
          let text;
          try {
            text = decFatal.decode(rawU8);
          } catch {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'neutral response body is not valid UTF-8');
            return;
          }
          if (!matchesNeutralCompletion(rule, 'ok', text) || !isValidJsonText(text)) {
            cancelBrokerEffect(ef.id);
            deliverError(
              ef.id,
              isMutation && !refused ? 'unknown_completion' : 'protocol',
              'neutral response completion violates approved evaluator rule',
            );
            return;
          }
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const retObs = brokerReturn(opened, [{ tag: 0 }]);
          liveBrokerCalls.delete(ef.id);
          if (retObs.obs.t !== 5) {
            stats.blockedAttacks += 1;
            deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'denied', 'broker Return denied');
            return;
          }
          stats.directBrokerCalls += 1;
          deliverJson(ef.id, text);
          return;
        }
        cancelBrokerEffect(ef.id);
        deliverError(
          ef.id,
          isMutation && !refused ? 'unknown_completion' : 'protocol',
          `unsupported neutral completion tag ${rule.completion ? rule.completion.tag : 'none'}`,
        );
        return;
      }

      let hdrBudget;
      if (neutralEval && isActorStream) {
        hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
        if (!resp.ok) {
          const errRead = await readBoundedStreamBytes(
            resp,
            hdrBudget.remainingBodyBytes,
            streamLimits,
            () => isEffectLive(ef.id, ctrl),
            maxRespBytes,
          );
          if (errRead.cancelled || !isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const evalRes = await evaluateNeutralResponse(route, resp, errRead.bytes);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          cancelBrokerEffect(ef.id);
          if (!evalRes.matched) {
            deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', evalRes.reason);
            return;
          }
          const rule = evalRes.rule;
          const evalVerdict = evalRes.verdict || rule.verdict;
          const evalIndeterminate = evalRes.evalTag === 1
            || evalRes.verdict === 'indeterminate'
            || rule.verdict === 'indeterminate';
          if (isMutation && evalIndeterminate) {
            deliverError(ef.id, 'unknown_completion', 'neutral evaluator verdict indeterminate');
            return;
          }
          if (rule.completion && rule.completion.tag === 'failed') {
            if (evalVerdict === 'applied') {
              deliverError(
                ef.id,
                isMutation ? 'unknown_completion' : 'protocol',
                `neutral failed completion cannot carry applied verdict`,
              );
              return;
            }
            if (isMutation && (evalIndeterminate || evalVerdict !== 'not_applied')) {
              deliverError(
                ef.id,
                'unknown_completion',
                `neutral failed completion requires not_applied verdict (got ${evalVerdict})`,
              );
              return;
            }
            const refusalCode = (typeof rule.completion.code === 'string' && rule.completion.code) || httpRefusalCode(resp.status);
            if (!evalIndeterminate && evalVerdict === 'not_applied' && refusalCode && evalRes.settledOutcome !== 2) refused = true;
            deliverError(
              ef.id,
              (isMutation && (evalRes.settledOutcome === 2 || !refusalCode))
                ? 'unknown_completion'
                : (refusalCode || 'unavailable'),
              `HTTP ${resp.status}`,
            );
            return;
          }
          deliverError(
            ef.id,
            isMutation ? 'unknown_completion' : 'protocol',
            `unsupported neutral stream error completion tag ${rule.completion ? rule.completion.tag : 'none'}`,
          );
          return;
        }
        const streamStart = evaluateNeutralStreamStart(route, resp);
        if (!streamStart.matched) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation ? 'unknown_completion' : 'protocol', streamStart.reason);
          return;
        }
      } else {
        if (!resp.ok) {
          cancelBrokerEffect(ef.id);
          const refusalCode = httpRefusalCode(resp.status);
          refused = Boolean(refusalCode);
          const code = (isMutation && !refused) ? 'unknown_completion' : (refusalCode || 'unavailable');
          deliverError(ef.id, code, `HTTP ${resp.status}`);
          return;
        }
        hdrBudget = measureResponseHeaders(resp, route, maxRespBytes);
        if (!hdrBudget.ok) {
          try { if (resp.body && typeof resp.body.cancel === 'function') await resp.body.cancel(); } catch {}
          cancelBrokerEffect(ef.id);
          deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', hdrBudget.reason);
          return;
        }
      }
      const remainingBodyBytes = hdrBudget.remainingBodyBytes;
      if (isActorStream) {
        const needsRawStreamBytes = neutralEval
          && route.neutral_responses.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
        const rawStreamChunks = needsRawStreamBytes ? [] : null;
        let emittedItems = 0;
        let receivedChunks = 0;
        let streamBytes = 0;
        const deliverLine = (line) => {
          const trimmed = line.trim();
          if (!trimmed) return true;
          emittedItems += 1;
          if (maxStreamItems !== null && emittedItems > maxStreamItems) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_ITEMS_EXCEEDED: stream exceeded ${maxStreamItems} items`);
            return false;
          }
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return false;
          }
          const delObs = brokerDeliver(opened, [{ tag: 0 }]);
          if (delObs.obs.t !== 6) {
            cancelBrokerEffect(ef.id);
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
          const streamDec = new TextDecoder('utf-8', { fatal: true });
          let buf = '';
          let failed = false;
          try {
            while (true) {
              const { done, value } = await reader.read();
              if (!isEffectLive(ef.id, ctrl)) {
                try { await reader.cancel(); } catch {}
                cancelBrokerEffect(ef.id);
                failed = true;
                break;
              }
              if (done) {
                try {
                  buf += streamDec.decode();
                } catch {
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'INVALID_UTF8_RESPONSE: stream response body is not valid UTF-8');
                  failed = true;
                  break;
                }
                if (buf.trim() && !deliverLine(buf)) failed = true;
                break;
              }
              if (value !== undefined && value !== null) {
                const u8 = value instanceof Uint8Array ? value : new Uint8Array(value);
                if (u8.byteLength === 0) {
                  receivedChunks += 1;
                  if (maxChunks !== null && receivedChunks > maxChunks) {
                    try { await reader.cancel(); } catch {}
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                    failed = true;
                    break;
                  }
                  continue;
                }
                if (stagingBytes !== null && u8.byteLength > stagingBytes) {
                  try { await reader.cancel(); } catch {}
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${u8.byteLength} exceeded ${stagingBytes} staging_bytes`);
                  failed = true;
                  break;
                }
                streamBytes += u8.byteLength;
                if (remainingBodyBytes !== null && streamBytes > remainingBodyBytes) {
                  try { await reader.cancel(); } catch {}
                  cancelBrokerEffect(ef.id);
                  deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `RESPONSE_BUDGET_EXCEEDED: stream exceeded ${maxRespBytes} bytes`);
                  failed = true;
                  break;
                }
                if (rawStreamChunks) rawStreamChunks.push(u8.slice());
                const sliceSize = maxChunkBytes !== null ? maxChunkBytes : u8.byteLength;
                for (let off = 0; off < u8.byteLength; off += sliceSize) {
                  receivedChunks += 1;
                  if (maxChunks !== null && receivedChunks > maxChunks) {
                    try { await reader.cancel(); } catch {}
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
                    failed = true;
                    break;
                  }
                  const nextOff = Math.min(off + sliceSize, u8.byteLength);
                  const slice = (off === 0 && nextOff === u8.byteLength)
                    ? u8
                    : u8.subarray(off, nextOff);
                  try {
                    buf += streamDec.decode(slice, { stream: true });
                  } catch {
                    try { await reader.cancel(); } catch {}
                    cancelBrokerEffect(ef.id);
                    deliverError(ef.id, isMutation && !refused ? 'unknown_completion' : 'protocol', 'INVALID_UTF8_RESPONSE: stream response body is not valid UTF-8');
                    failed = true;
                    break;
                  }
                  let nl;
                  while ((nl = buf.indexOf('\n')) !== -1) {
                    const line = buf.slice(0, nl);
                    buf = buf.slice(nl + 1);
                    if (!deliverLine(line)) {
                      try { await reader.cancel(); } catch {}
                      failed = true;
                      break;
                    }
                  }
                  if (failed) break;
                }
              }
              if (failed) break;
            }
          } finally {
            try { reader.releaseLock(); } catch {}
          }
          if (failed) return;
        } else {
          const rawBytes = await readBoundedResponseBytes(resp, remainingBodyBytes);
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          if (stagingBytes !== null && rawBytes.byteLength > stagingBytes) {
            cancelBrokerEffect(ef.id);
            deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_STAGING_EXCEEDED: native chunk ${rawBytes.byteLength} exceeded ${stagingBytes} staging_bytes`);
            return;
          }
          streamBytes = rawBytes.byteLength;
          if (rawStreamChunks && rawBytes.byteLength > 0) rawStreamChunks.push(rawBytes);
          if (rawBytes.byteLength > 0) {
            const sliceSize = maxChunkBytes !== null ? maxChunkBytes : rawBytes.byteLength;
            const totalSlices = Math.ceil(rawBytes.byteLength / sliceSize);
            receivedChunks = totalSlices;
            if (maxChunks !== null && receivedChunks > maxChunks) {
              cancelBrokerEffect(ef.id);
              deliverError(ef.id, isMutation && dispatched && !refused ? 'unknown_completion' : 'budget', `STREAM_CHUNKS_EXCEEDED: stream exceeded ${maxChunks} chunks`);
              return;
            }
          }
          const text = decodeUtf8Strict(rawBytes, 'stream response body');
          for (const line of text.split('\n')) {
            if (!deliverLine(line)) return;
          }
        }
        if (neutralEval) {
          const allStreamBytes = rawStreamChunks
            ? concatByteChunks(rawStreamChunks, streamBytes)
            : new Uint8Array(0);
          const eofEval = await evaluateNeutralResponse(route, resp, allStreamBytes, 'end');
          if (!isEffectLive(ef.id, ctrl)) {
            cancelBrokerEffect(ef.id);
            return;
          }
          const eofIndeterminate = eofEval.matched && (
            eofEval.evalTag === 1
            || eofEval.verdict === 'indeterminate'
            || eofEval.rule.verdict === 'indeterminate'
            || (isMutation && eofEval.settledOutcome === 2)
          );
          if (!eofEval.matched || (isMutation && eofIndeterminate)) {
            cancelBrokerEffect(ef.id);
            deliverError(
              ef.id,
              isMutation ? 'unknown_completion' : 'protocol',
              eofEval.matched ? 'neutral stream evaluator verdict indeterminate' : eofEval.reason,
            );
            return;
          }
        }
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        const retObs = brokerReturn(opened, [{ tag: 0 }]);
        liveBrokerCalls.delete(ef.id);
        if (retObs.obs.t !== 5) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', 'broker Return denied');
          return;
        }
        stats.directBrokerCalls += 1;
        completeStream(ef.id);
        return;
      }
      let rawBytes;
      if (usesStreamTransport) {
        const streamRead = await readBoundedStreamBytes(
          resp,
          remainingBodyBytes,
          streamLimits,
          () => isEffectLive(ef.id, ctrl),
          maxRespBytes,
        );
        if (streamRead.cancelled || !isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
        rawBytes = streamRead.bytes;
      } else {
        rawBytes = await readBoundedResponseBytes(resp, remainingBodyBytes);
        if (!isEffectLive(ef.id, ctrl)) {
          cancelBrokerEffect(ef.id);
          return;
        }
      }
      const text = decodeUtf8Strict(rawBytes, 'response body');
      const retObs = brokerReturn(opened, [{ tag: 0 }]);
      liveBrokerCalls.delete(ef.id);
      if (retObs.obs.t !== 5) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, isMutation ? 'unknown_completion' : 'denied', 'broker Return denied');
        return;
      }
      stats.directBrokerCalls += 1;
      deliverJson(ef.id, text);
    } catch (err) {
      const wasLive = isEffectLive(ef.id, ctrl);
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      const isProtocol = (err && err.code === 'protocol')
        || msg.includes('INVALID_UTF8_RESPONSE');
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (isBudget ? 'budget' : (isProtocol ? 'protocol' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      deadline.clear();
      stats.inFlight -= 1;
    }
  }
"#;

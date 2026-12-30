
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

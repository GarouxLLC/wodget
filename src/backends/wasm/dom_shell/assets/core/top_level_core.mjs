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


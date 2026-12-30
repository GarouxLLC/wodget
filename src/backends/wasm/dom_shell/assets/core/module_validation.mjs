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

function validateBrokerInstanceExports(ex, cfg = null) {
  if (!ex || !(ex.memory instanceof WebAssembly.Memory)) {
    incompatibleRuntime('broker module missing WebAssembly.Memory export');
  }
  if (requiredHostAbi !== undefined &&
      (typeof ex.broker_host_abi_version !== 'function' ||
       typeof ex.broker_host_input_ptr !== 'function' ||
       typeof ex.broker_host_step !== 'function' ||
       ex.broker_host_abi_version() !== requiredHostAbi)) {
    throw Error('HOST_ABI_MISMATCH');
  }
  // The selected protocol fixes the required surface before instantiation.

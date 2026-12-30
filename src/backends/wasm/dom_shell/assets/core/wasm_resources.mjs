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


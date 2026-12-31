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


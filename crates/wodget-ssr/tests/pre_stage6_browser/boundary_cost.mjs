(async () => {
  // Diagnostic in a separate page. Capture the real initialized instance.
  // Leave all its exports intact, including the ordinary click path.
  const {mount} = await import('/dom-shell.mjs');
  const root = document.querySelector('main');
  const instantiate = WebAssembly.instantiate;
  let ex, app;
  try {
    WebAssembly.instantiate = async (...args) => {
      const result = await instantiate(...args);
      const exports = (result.instance ?? result).exports;
      if (exports.broker_host_step) ex = exports;
      return result;
    };
    app = await mount(root, {config:'/manifest.json'});
  } finally {
    WebAssembly.instantiate = instantiate;
  }
  try {
    // WHST v1 Observe(EFFECT_COUNTS). The counters have no live effects.
    const request = new Uint8Array([87,72,83,84,1,0,4,0,1,0,0,0,2]);
    const reply = new Uint8Array(48);
    const view = new DataView(reply.buffer);
    const input = ex.broker_host_input_ptr, step = ex.broker_host_step;
    const offset = ex.broker_output_ptr, length = ex.broker_output_len;
    const buffer = ex.memory.buffer;
    const bytes = new Uint8Array(buffer);
    function effectCounts() {
      const ptr = input(request.length);
      if (!ptr || ex.memory.buffer !== buffer) throw Error('unexpected allocation');
      bytes.set(request, ptr);
      if (step(request.length) !== 1 || length() !== reply.length ||
          ex.memory.buffer !== buffer) throw Error('unexpected broker reply');
      const start = offset();
      reply.set(bytes.subarray(start, start + reply.length));
      if (view.getUint32(0,true) !== 0x54534857 || view.getUint16(4,true) !== 1 ||
          view.getUint16(6,true) !== 104 || view.getUint32(8,true) !== 36 ||
          view.getUint32(12,true) !== 0) throw Error('unexpected effect count');
      return reply.length;
    }
    effectCounts();
    const controls = [
      ['version', ex.broker_host_abi_version, 1],
      ['outputLength', length, reply.length],
      ['effectCounts', effectCounts, reply.length],
    ];
    const times = {version:[], outputLength:[], effectCounts:[]};
    // Time batches to avoid quantizing individual calls to the browser clock.
    // Each result includes the JS loop, invocation and checksum.
    const count = 50000;
    for (let i = 0; i < 36; i++) {
      for (let j = 0; j < controls.length; j++) {
        const [name, call, expected] = controls[(i+j) % controls.length];
        let sum = 0;
        const start = performance.now();
        for (let k = 0; k < count; k++) sum += call();
        const elapsed = performance.now() - start;
        if (sum !== expected * count) throw Error('wrong control result');
        if (i >= 5) times[name].push(elapsed * 1e6 / count);
      }
    }
    const button = root.querySelector('button');
    button.click();
    if (button.textContent !== '1' || app.getStats().isolatedActorFaults) {
      throw Error('control changed the mounted counter');
    }
    return times;
  } finally {
    app.unmount();
  }
})()

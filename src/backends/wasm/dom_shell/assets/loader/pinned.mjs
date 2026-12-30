
  const isPerActor = true;
  function planActors() {
    const modules = runtimeRefs.actor_modules, count = Number(config.actor_count);
    if (!Number.isInteger(count) || count <= 0 || !Array.isArray(modules) || modules.length !== count)
      rejectIsolation('per_actor requires one module per actor');
    if (runtimeRefs.wir != null || hostEnv.wir != null)
      rejectIsolation('aggregate WIR forbidden in per_actor mode');
    if (!config.relays || typeof config.relays !== 'object' || Array.isArray(config.relays))
      rejectIsolation('per_actor requires manifest.relays');
    const isBytes = v => v instanceof Uint8Array || v instanceof ArrayBuffer;
    const isMap = v => v && typeof v === 'object' && !isBytes(v) && !(v instanceof WebAssembly.Module);
    if (hostEnv.actorWir != null && !isMap(hostEnv.actorWir))
      rejectIsolation('hostEnv.actorWir must be an array or map');

    const sources = new Map(), wasm = new Set(), slices = new Set();
    const url = ref => resolveResourceUrl(ref, assetBase, allowedAssetOrigins);
    function pin(src, sha256, bytes) {
      const existing = sources.get(src);
      if (existing) {
        if (existing.sha256 !== sha256 || existing.bytes !== bytes)
          actorDigestMismatch('conflicting digest or size for shared resource');
        return existing;
      }
      const resource = {src, sha256, bytes};
      sources.set(src, resource);
      return resource;
    }
    function resolve(ref, override, sha, bytes, work) {
      const original = url(ref);
      const fallback = pin(original, sha, bytes);
      if (override instanceof WebAssembly.Module)
        actorDigestMismatch('precompiled actor override cannot be digest checked');
      if (override != null && typeof override !== 'string' && !isBytes(override))
        rejectIsolation('invalid per-actor override');
      const resource = override == null ? fallback : pin(url(override), sha, bytes);
      work.add(resource);
      return resource;
    }

    const brokerRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';
    const brokerPin = resolveRuntimePin(brokerRef, 'broker', true);
    if (snapHostBrokerWasm instanceof WebAssembly.Module)
      shellFailure('BROKER_MODULE_DIGEST_MISMATCH', 'precompiled broker cannot be digest checked');
    const originalBroker = pin(url(brokerRef), brokerPin.sha256, brokerPin.bytes);
    const broker = snapHostBrokerWasm == null ? originalBroker
      : pin(url(snapHostBrokerWasm), brokerPin.sha256, brokerPin.bytes);
    const slots = [];
    for (let idx = 0; idx < count; idx++) {
      const m = modules[idx];
      if (!m || Array.isArray(m) || m.actor_idx !== idx ||
          typeof m.actor_name !== 'string' || !m.actor_name ||
          (Array.isArray(config.actor_names) && config.actor_names[idx] !== m.actor_name) ||
          typeof m.wasm !== 'string' || !m.wasm ||
          typeof m.sha256 !== 'string' || !SHA256_HEX_RE.test(m.sha256))
        invalidActorModule('invalid per-actor descriptor at index ' + idx);
      const requiredCapabilities = parseRequiredCapabilities(m.required_capabilities, m.actor_name);
      const art = resolveRuntimePin(m.wasm, 'actor', false);
      if (art.bytes === null || (art.sha256 && art.sha256 !== m.sha256))
        actorDigestMismatch('missing size or conflicting actor digest');
      const override = isMap(snapHostActorWasm)
        ? resolvePerActorOverride(snapHostActorWasm, m, m.wasm, true) : snapHostActorWasm;
      const instance = resolve(m.wasm, override, m.sha256, art.bytes, wasm);
      let slice = null;
      if (m.needs_wir) {
        if (typeof m.wir !== 'string' || !m.wir) invalidActorModule('missing actor slice');
        const entry = lookupArtifactEntry(m.wir);
        if (!entry || typeof entry.sha256 !== 'string' || !SHA256_HEX_RE.test(entry.sha256)
            || !Number.isInteger(entry.bytes) || entry.bytes <= 0)
          actorDigestMismatch('missing or invalid actor slice pin');
        slice = resolve(m.wir, resolvePerActorOverride(hostEnv.actorWir, m, m.wir),
                        entry.sha256, entry.bytes, slices);
      }
      slots.push({idx, name:m.actor_name, headless:Boolean(m.headless), instance, slice, requiredCapabilities});
    }
    return {broker, slots, wasm, slices};
  }

  async function loadActorModules({broker, slots, wasm, slices}) {
    const n = hostEnv.sliceFetchConcurrency;
    const limit = Number.isInteger(n) && n >= 1 && n <= 32 ? n : 8;
    const cache = baseFetch === snapshottedFetch ? 'default' : 'no-store';
    const load = ({src, sha256, bytes}, role) =>
      loadVerifiedWasmModule(src, baseFetch, sha256, sha256, bytes, role);
    const [loaded] = await Promise.all([
      startEarlyBroker(load(broker, 'broker'), slots.length),
      Promise.all(Array.from(wasm, async item => {
        const result = await load(item, 'actor');
        item.mod = result.mod;
        totalActorWasmBytes += result.bytesLen;
      })),
      runBoundedWork(Array.from(slices), limit, async item => {
        const bytes = await loadVerifiedBinaryResource(item.src, baseFetch, item.sha256, cache, item.bytes);
        validateWirBytes(bytes);
        item.wir = bytes;
        totalWirBytes += bytes.length;
      }),
    ]);
    brokerLoaded = loaded;
    for (const {idx, name, headless, requiredCapabilities, instance, slice} of slots) {
      actorSlots.push({
        idx, actorId:idx+1, name, headless, requiredCapabilities,
        mod:instance.mod, wirBytes:slice?.wir ?? null, needsWir:!!slice,
        ex:null, mem:null, capFlags:1, nodes:new Map(), ...newFrameState(),
        listeners:new Map(), nodeListeners:new Map(), hostViews:new Map(),
        faulted:false, hydrating:false,
      });
    }
  }
  await loadActorModules(planActors());

  async function loadActorModules() {
    const needsSharedWir = validatedActorSpecs.some((s) => s.usesSharedWir);
    const sharedWirSrc = needsSharedWir
      ? resolveResourceUrl(hostEnv.wir || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)
      : null;
    const compiledModuleByUrl = new Map();
    const hostActorWasmIsMap = Boolean(
      snapHostActorWasm
      && typeof snapHostActorWasm === 'object'
      && !(snapHostActorWasm instanceof Uint8Array)
      && !(snapHostActorWasm instanceof ArrayBuffer)
      && !(snapHostActorWasm instanceof WebAssembly.Module)
    );
    const resolvedWasmUrlPins = new Map();
    if (typeof brokerSrc === 'string' && brokerPin.sha256) {
      resolvedWasmUrlPins.set(brokerSrc, { sha256: brokerPin.sha256, bytes: brokerPin.bytes });
    }
    const resolvedWasmPlans = new Map();
    for (const spec of validatedActorSpecs) {
      let wasmSrc = spec.modWasmUrl;
      let wasmKey = `url:${spec.modWasmUrl}#sha256:${spec.modRef.sha256}`;
      if (snapHostActorWasm !== undefined && snapHostActorWasm !== null) {
        const overrideWasm = hostActorWasmIsMap
          ? resolvePerActorOverride(snapHostActorWasm, spec.modRef, spec.modRef.wasm, true)
          : snapHostActorWasm;
        if (overrideWasm !== undefined && overrideWasm !== null) {
          if (overrideWasm instanceof WebAssembly.Module) {
            actorDigestMismatch(`precompiled WebAssembly.Module override for ${spec.modRef.actor_name} cannot be sha256-verified in per_actor mode; pass URL or Uint8Array bytes`);
          }
          if (typeof overrideWasm === 'string') {
            wasmSrc = resolveResourceUrl(overrideWasm, assetBase, allowedAssetOrigins);
            wasmKey = `url:${wasmSrc}#sha256:${spec.modRef.sha256}`;
          } else if (overrideWasm instanceof Uint8Array || overrideWasm instanceof ArrayBuffer) {
            wasmSrc = overrideWasm;
            wasmKey = `bytes:${inlineObjId(overrideWasm)}#sha256:${spec.modRef.sha256}`;
          } else {
            rejectIsolation(`invalid hostEnv.actorWasm entry for actor ${spec.modRef.actor_name}`);
          }
        }
      }
      if (typeof wasmSrc === 'string') {
        const prevWasmPin = resolvedWasmUrlPins.get(wasmSrc);
        if (
          prevWasmPin
          && (prevWasmPin.sha256 !== spec.modRef.sha256
            || (prevWasmPin.bytes !== null && spec.artBytes !== null && prevWasmPin.bytes !== spec.artBytes))
        ) {
          actorDigestMismatch(`conflicting expected sha256/size for WASM module URL ${wasmSrc}`);
        }
        resolvedWasmUrlPins.set(wasmSrc, { sha256: spec.modRef.sha256, bytes: spec.artBytes });
      }
      resolvedWasmPlans.set(spec, { wasmSrc, wasmKey });
    }
    const sliceFetchConcurrency = (
      Number.isInteger(hostEnv.sliceFetchConcurrency)
      && hostEnv.sliceFetchConcurrency >= 1
      && hostEnv.sliceFetchConcurrency <= 32
    ) ? hostEnv.sliceFetchConcurrency : 8;
    const wirWorkItems = [];
    const seenWirKeys = new Set();
    for (const spec of validatedActorSpecs) {
      const plan = resolvedWasmPlans.get(spec);
      if (!compiledModuleByUrl.has(plan.wasmKey)) {
        compiledModuleByUrl.set(
          plan.wasmKey,
          loadVerifiedWasmModule(plan.wasmSrc, baseFetch, spec.modRef.sha256, spec.artSha, spec.artBytes, 'actor'),
        );
      }
      if (spec.modWirSrc != null && spec.modWirKey && !seenWirKeys.has(spec.modWirKey)) {
        seenWirKeys.add(spec.modWirKey);
        wirWorkItems.push([spec.modWirKey, spec.modWirSrc, spec.modWirSha, spec.modWirBytes]);
      }
    }
    const brokerLoadPromise = brokerPin.sha256
      ? loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')
      : loadWasmModule(brokerSrc, baseFetch, artifactBytesHint(brokerManifestRef));
    const [sharedWirLoaded, brokerRes, distinctMods, distinctWirs] = await Promise.all([
      sharedWirSrc != null ? loadBinaryResource(sharedWirSrc, baseFetch, wirCacheMode) : Promise.resolve(null),
      startEarlyBroker(brokerLoadPromise, validatedActorSpecs.length),
      Promise.all(Array.from(compiledModuleByUrl.entries()).map(async ([k, p]) => [k, await p])),
      runBoundedWork(wirWorkItems, sliceFetchConcurrency, async ([k, src, sha, expBytes]) => [
        k,
        await loadVerifiedBinaryResource(src, baseFetch, sha, wirCacheMode, expBytes),
      ]),
    ]);
    brokerLoaded = brokerRes;
    wirBytes = sharedWirLoaded;
    if (wirBytes) {
      validateWirBytes(wirBytes);
      totalWirBytes += wirBytes.length;
    }
    const modByKey = new Map(distinctMods);
    const wirByKey = new Map(distinctWirs);
    for (const m of modByKey.values()) totalActorWasmBytes += m.bytesLen;
    for (const wb of wirByKey.values()) {
      validateWirBytes(wb);
      totalWirBytes += wb.length;
    }
    for (const spec of validatedActorSpecs) {
      const loadedMod = modByKey.get(resolvedWasmPlans.get(spec).wasmKey);
      const slotWir = spec.modWirKey ? wirByKey.get(spec.modWirKey) : (spec.usesSharedWir ? wirBytes : null);
      actorSlots.push({
        idx: spec.modRef.actor_idx,
        actorId: spec.modRef.actor_idx + 1,
        name: spec.modRef.actor_name,
        mod: loadedMod.mod,
        wirBytes: slotWir,
        usesSharedWir: spec.usesSharedWir,
        needsWir: Boolean(spec.modRef.needs_wir),
        requiredCapabilities: spec.requiredCapabilities,
        headless: Boolean(spec.modRef.headless),
        ex: null,
        mem: null,
        capFlags: 1,
        nodes: new Map(),
        ...newFrameState(),
        listeners: new Map(),
        nodeListeners: new Map(),
        hostViews: new Map(),
        faulted: false,
        hydrating: false,
      });
    }
    actorLoaded = { mod: actorSlots[0].mod, bytesLen: totalActorWasmBytes };
  }
  await loadActorModules();


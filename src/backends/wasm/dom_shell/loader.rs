//! Isolated module resolution and startup. Validation finishes before IO.
//! Slot installation is scoped to the current mount.
pub(super) const ISOLATED: &str = r#"
  const declaredIsolation = config.actor_isolation;
  const explicitPerActor = declaredIsolation === 'per_actor';
  function validateIsolation() {
    if (
      declaredIsolation !== undefined
      && declaredIsolation !== null
      && declaredIsolation !== 'per_actor'
      && declaredIsolation !== 'shared'
      && declaredIsolation !== 'not_applicable'
    ) {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (declaredIsolation === 'shared' || declaredIsolation === 'not_applicable') {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: default per-actor dom-shell rejects "${declaredIsolation}" isolation; compile with --no-per-actor-isolation for shared/legacy bundles`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (explicitPerActor) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires positive integer manifest.actor_count');
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
      if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
        const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires non-empty manifest.runtime.actor_modules');
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
      if (runtimeRefs.actor_modules.length !== declaredActorCount) {
        const err = new Error(`ACTOR_ISOLATION_MISMATCH: actor_modules length (${runtimeRefs.actor_modules.length}) must match manifest.actor_count (${declaredActorCount})`);
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
      if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
        const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode forbids aggregate manifest.runtime.wir');
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
      if (!config.relays || typeof config.relays !== 'object' || Array.isArray(config.relays)) {
        const err = new Error('ACTOR_ISOLATION_MISMATCH: per_actor mode requires manifest.relays');
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
      if (hostEnv.wir !== undefined && hostEnv.wir !== null) {
        const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.wir cannot replace per-actor WIR slices in per_actor mode; use hostEnv.actorWir');
        err.code = 'ACTOR_ISOLATION_MISMATCH';
        throw err;
      }
    } else if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: default per-actor dom-shell requires non-empty manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }

  }

  const resolvePerActorOverride = (overrides, modRef, refPath, allowBaseName = false) => {
    if (overrides === undefined || overrides === null) return undefined;
    if (Array.isArray(overrides)) return overrides[modRef.actor_idx];
    if (typeof overrides === 'object' && !(overrides instanceof Uint8Array) && !(overrides instanceof ArrayBuffer) && !(overrides instanceof WebAssembly.Module)) {
      const idxKey = String(modRef.actor_idx);
      if (Object.prototype.hasOwnProperty.call(overrides, idxKey)) return overrides[idxKey];
      if (Object.prototype.hasOwnProperty.call(overrides, modRef.actor_name)) return overrides[modRef.actor_name];
      if (typeof refPath === 'string') {
        if (Object.prototype.hasOwnProperty.call(overrides, refPath)) return overrides[refPath];
        const cleaned = refPath.replace(/^\.\//, '');
        if (Object.prototype.hasOwnProperty.call(overrides, cleaned)) return overrides[cleaned];
        if (allowBaseName) {
          const baseName = cleaned.split('/').pop();
          if (baseName && Object.prototype.hasOwnProperty.call(overrides, baseName)) return overrides[baseName];
        }
      }
    }
    return undefined;
  };

  function planActors() {
    if (
      hostEnv.actorWir !== undefined
      && hostEnv.actorWir !== null
      && (typeof hostEnv.actorWir !== 'object' || hostEnv.actorWir instanceof Uint8Array || hostEnv.actorWir instanceof ArrayBuffer)
    ) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.actorWir must be an array or map keyed by actor index, actor name, or slice path');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }

    const validatedActorSpecs = [];
    if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      const err = new Error('INVALID_ACTOR_MODULES: manifest.runtime.actor_modules must be a non-empty array');
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      const err = new Error('INVALID_ACTOR_MODULES: manifest.actor_count must be a positive integer');
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    const seenActorIdxs = new Set();
    const urlExpectedSha = new Map();
    const wirUrlExpectedPin = new Map();
    function checkActorIdentity(modRef,orderIdx) {
      if (!modRef || typeof modRef !== 'object' || Array.isArray(modRef)) {
        const err = new Error('INVALID_ACTOR_MODULES: actor_module entry must be an object');
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (!Number.isInteger(modRef.actor_idx) || modRef.actor_idx < 0 || modRef.actor_idx >= declaredActorCount) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_idx out of range (${String(modRef.actor_idx)})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (explicitPerActor && modRef.actor_idx !== orderIdx) {
        const err = new Error(`INVALID_ACTOR_MODULES: per_actor actor_modules must be in contiguous actor_idx order (expected ${orderIdx}, got ${modRef.actor_idx})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (seenActorIdxs.has(modRef.actor_idx)) {
        const err = new Error(`INVALID_ACTOR_MODULES: duplicate actor_idx ${modRef.actor_idx}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      seenActorIdxs.add(modRef.actor_idx);
      if (typeof modRef.actor_name !== 'string' || !modRef.actor_name) {
        const err = new Error(`INVALID_ACTOR_MODULES: missing actor_name for actor_idx ${modRef.actor_idx}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (Array.isArray(config.actor_names) && config.actor_names[modRef.actor_idx] !== modRef.actor_name) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_name mismatch for actor_idx ${modRef.actor_idx}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (typeof modRef.wasm !== 'string' || !modRef.wasm) {
        const err = new Error(`INVALID_ACTOR_MODULES: missing wasm path for actor_module ${modRef.actor_name}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (typeof modRef.sha256 !== 'string' || !SHA256_HEX_RE.test(modRef.sha256)) {
        const err = new Error(`INVALID_ACTOR_MODULES: invalid sha256 digest for actor_module ${modRef.actor_name}`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
    }
    function resolveActor(modRef,orderIdx) {
      checkActorIdentity(modRef,orderIdx);
      const modRequiredCaps = parseRequiredCapabilities(modRef.required_capabilities, modRef.actor_name);
      const artEntry = lookupRuntimeArtifactEntry(modRef.wasm);
      let artSha = null;
      let artBytes = null;
      if (artEntry && typeof artEntry === 'object') {
        if (artEntry.sha256 !== undefined && artEntry.sha256 !== null) {
          if (typeof artEntry.sha256 !== 'string' || !SHA256_HEX_RE.test(artEntry.sha256) || artEntry.sha256 !== modRef.sha256) {
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          artSha = artEntry.sha256;
        }
        if (artEntry.bytes !== undefined && artEntry.bytes !== null) {
          if (!Number.isInteger(artEntry.bytes) || artEntry.bytes <= 0) {
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: invalid byte length in manifest.artifacts for ${modRef.wasm}`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          artBytes = artEntry.bytes;
        }
      }
      if (explicitPerActor && artBytes === null) {
        const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing runtime byte length in manifest.artifacts for ${modRef.actor_name}`);
        err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
        throw err;
      }
      const modWasmUrl = resolveResourceUrl(modRef.wasm, assetBase, allowedAssetOrigins);
      if (urlExpectedSha.has(modWasmUrl) && urlExpectedSha.get(modWasmUrl) !== modRef.sha256) {
        const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting sha256 digests for shared module ${modWasmUrl}`);
        err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
        throw err;
      }
      urlExpectedSha.set(modWasmUrl, modRef.sha256);
      let modWirSrc = null;
      let modWirKey = null;
      let modWirSha = null;
      let modWirBytes = null;
      let usesSharedWir = false;
      if (modRef.needs_wir) {
        if (explicitPerActor || (modRef.wir && !hostEnv.wir)) {
          if (typeof modRef.wir !== 'string' || !modRef.wir) {
            const err = new Error(`INVALID_ACTOR_MODULES: per_actor module ${modRef.actor_name} requires portable wir slice path`);
            err.code = 'INVALID_ACTOR_MODULES';
            throw err;
          }
          const defaultWirUrl = resolveResourceUrl(modRef.wir, assetBase, allowedAssetOrigins);
          const wirArt = lookupArtifactEntry(modRef.wir);
          if (!wirArt || typeof wirArt.sha256 !== 'string' || !SHA256_HEX_RE.test(wirArt.sha256)) {
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing or invalid wir sha256 in manifest.artifacts for ${modRef.actor_name}`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          if (explicitPerActor || (wirArt.bytes !== undefined && wirArt.bytes !== null)) {
            if (!Number.isInteger(wirArt.bytes) || wirArt.bytes <= 0) {
              const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: missing or invalid wir byte length in manifest.artifacts for ${modRef.actor_name}`);
              err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
              throw err;
            }
            modWirBytes = wirArt.bytes;
          }
          modWirSha = wirArt.sha256;
          const overrideWir = resolvePerActorOverride(hostEnv.actorWir, modRef, modRef.wir, false);
          if (overrideWir !== undefined && overrideWir !== null) {
            if (typeof overrideWir === 'string') {
              modWirSrc = resolveResourceUrl(overrideWir, assetBase, allowedAssetOrigins);
              modWirKey = `url:${modWirSrc}#sha256:${modWirSha}`;
            } else if (overrideWir instanceof Uint8Array || overrideWir instanceof ArrayBuffer) {
              modWirSrc = overrideWir;
              modWirKey = `inline:${inlineObjId(overrideWir)}#sha256:${modWirSha}`;
            } else {
              const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid hostEnv.actorWir entry for actor ${modRef.actor_name}`);
              err.code = 'ACTOR_ISOLATION_MISMATCH';
              throw err;
            }
          } else {
            modWirSrc = defaultWirUrl;
            modWirKey = `url:${defaultWirUrl}#sha256:${modWirSha}`;
          }
        } else {
          if (hostEnv.wir !== undefined && hostEnv.wir !== null && runtimeRefs.actor_modules.length > 1) {
            const err = new Error('ACTOR_ISOLATION_MISMATCH: hostEnv.wir cannot replace per-actor WIR slices; use hostEnv.actorWir');
            err.code = 'ACTOR_ISOLATION_MISMATCH';
            throw err;
          }
          usesSharedWir = true;
        }
      }
      if (typeof modWirSrc === 'string' && modWirSha) {
        const prevWirPin = wirUrlExpectedPin.get(modWirSrc);
        if (
          prevWirPin
          && (prevWirPin.sha256 !== modWirSha
            || (prevWirPin.bytes !== null && modWirBytes !== null && prevWirPin.bytes !== modWirBytes))
        ) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting expected sha256/size for WIR slice URL ${modWirSrc}`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        wirUrlExpectedPin.set(modWirSrc, { sha256: modWirSha, bytes: modWirBytes });
      }
      validatedActorSpecs.push({
        modRef,
        requiredCapabilities: modRequiredCaps,
        artSha,
        artBytes,
        modWasmUrl,
        modWirSrc,
        modWirKey,
        modWirSha,
        modWirBytes,
        usesSharedWir,
      });
    }
    runtimeRefs.actor_modules.forEach(resolveActor);
    if (seenActorIdxs.size !== declaredActorCount) {
      const err = new Error(`INVALID_ACTOR_MODULES: actor_modules count (${seenActorIdxs.size}) must match manifest.actor_count (${declaredActorCount})`);
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    validatedActorSpecs.sort((a, b) => a.modRef.actor_idx - b.modRef.actor_idx);
    return validatedActorSpecs;
  }

  validateIsolation();
  const validatedActorSpecs = planActors();
  const isPerActor = true;
  const brokerManifestRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';
  const brokerPin = resolveRuntimePin(brokerManifestRef, 'broker', declaredIsolation != null);
  const brokerSrc = resolveResourceUrl(snapHostBrokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm', assetBase, allowedAssetOrigins);
  if (brokerPin.sha256 && brokerSrc instanceof WebAssembly.Module) {
    const err = new Error('BROKER_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'BROKER_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  const artifactBytesHint = (ref) => {
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return 0;
    const cleaned = ref.replace(/^\.\//, '');
    const direct = Object.prototype.hasOwnProperty.call(config.artifacts, cleaned) ? config.artifacts[cleaned] : null;
    if (direct && Number.isFinite(Number(direct.bytes))) return Number(direct.bytes);
    const baseName = cleaned.split('/').pop();
    const byName = baseName && Object.prototype.hasOwnProperty.call(config.artifacts, baseName) ? config.artifacts[baseName] : null;
    return byName && Number.isFinite(Number(byName.bytes)) ? Number(byName.bytes) : 0;
  };
  const wirCacheMode = baseFetch === snapshottedFetch ? 'default' : 'no-store';

  let wirBytes = null;
  let actorLoaded = null;
  let brokerLoaded = null;
  let aMem = null;
  let bMem = null;
  let actorEx = null;
  let brokerEx = null;
  let totalActorWasmBytes = 0;
  let totalWirBytes = 0;
  const actorSlots = [];
  const startEarlyBroker = (bLoadPromise, actorCountHint) => bLoadPromise.then(async (bRes) => {
    if (!confirmReplay && !mountAborted && rootEl && rootEl.dataset && rootEl.dataset.wodgetSsr === 'true') {
      const inst = await WebAssembly.instantiate(bRes.mod, makeWasiImports(() => bMem, null));
      const ex = inst && inst.exports ? inst.exports : null;
      if (!mountAborted && ex) {
        brokerEx = ex;
        bMem = ex.memory || null;
        try {
          if (typeof registerEarlyBrokerSwapAdmitter === 'function') {
            registerEarlyBrokerSwapAdmitter(rootEl, brokerEx, config, declaredIsolation, actorCountHint);
          }
        } catch {}
      }
    }
    return bRes;
  });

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
            const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for ${spec.modRef.actor_name} cannot be sha256-verified in per_actor mode; pass URL or Uint8Array bytes`);
            err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
            throw err;
          }
          if (typeof overrideWasm === 'string') {
            wasmSrc = resolveResourceUrl(overrideWasm, assetBase, allowedAssetOrigins);
            wasmKey = `url:${wasmSrc}#sha256:${spec.modRef.sha256}`;
          } else if (overrideWasm instanceof Uint8Array || overrideWasm instanceof ArrayBuffer) {
            wasmSrc = overrideWasm;
            wasmKey = `bytes:${inlineObjId(overrideWasm)}#sha256:${spec.modRef.sha256}`;
          } else {
            const err = new Error(`ACTOR_ISOLATION_MISMATCH: invalid hostEnv.actorWasm entry for actor ${spec.modRef.actor_name}`);
            err.code = 'ACTOR_ISOLATION_MISMATCH';
            throw err;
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
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting expected sha256/size for WASM module URL ${wasmSrc}`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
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

  snapHostBrokerWasm = undefined;
  snapHostActorWasm = undefined;
  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = ambientFetchDisabled;
  }

  let capFlags = 1;
  async function instantiateModules() {
    const requestedActorCount = actorSlots.length;
    let instantiatedActors = 0;
    const disposePartialPerActor = () => {
      mountAborted = true;
      try {
        if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
          globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
        }
      } catch {}
      for (let i = 0; i < actorSlots.length; i++) {
        const slot = actorSlots[i];
        if (!slot) continue;
        const ex = slot.ex;
        slot.ex = null;
        slot.mem = null;
        slot.mod = null;
        slot.wirBytes = null;
        slot.nodes.clear();
        clearFrameState(slot);
        slot.listeners.clear();
        slot.nodeListeners.clear();
        slot.hostViews.clear();
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
      }
      actorSlots.length = 0;
      actorEx = null;
      aMem = null;
      const bEx = brokerEx;
      brokerEx = null;
      bMem = null;
      if (bEx && typeof bEx.broker_step === 'function') {
        try {
          const dw = new BW(16);
          dw.owner({ k: 0 });
          dw.u8(7);
          callWasm(bEx, 'broker', 'broker_step', dw.out());
        } catch {}
      }
      actorLoaded = null;
      brokerLoaded = null;
      wirBytes = null;
    };
    disposeOnMountError = disposePartialPerActor;
    const abortAndClassify = (err, role) => {
      mountAborted = true;
      return isWasmMemoryAllocationError(err)
        ? makeWasmAllocationError(err, role, requestedActorCount, instantiatedActors)
        : err;
    };
    const instBroker = async () => {
      if (mountAborted || brokerEx) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(brokerLoaded.mod, makeWasiImports(() => bMem, null));
      } catch (err) {
        throw abortAndClassify(err, 'broker');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.broker_step === 'function') {
          try {
            const dw = new BW(16);
            dw.owner({ k: 0 });
            dw.u8(7);
            callWasm(ex, 'broker', 'broker_step', dw.out());
          } catch {}
        }
        return null;
      }
      brokerEx = ex;
      bMem = ex ? ex.memory : null;
      return null;
    };
    const instConcurrency = (
      Number.isInteger(hostEnv.instantiateConcurrency)
      && hostEnv.instantiateConcurrency >= 1
      && hostEnv.instantiateConcurrency <= 64
    ) ? hostEnv.instantiateConcurrency : 8;
    const instSlot = async (slot) => {
      if (mountAborted) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
      } catch (err) {
        throw abortAndClassify(err, 'actor');
      }
      const ex = inst && inst.exports ? inst.exports : null;
      if (mountAborted) {
        if (ex && typeof ex.actor_dispose === 'function') {
          try { ex.actor_dispose(); } catch {}
        }
        return null;
      }
      instantiatedActors += 1;
      slot.ex = ex;
      slot.mem = ex ? ex.memory : null;
      return null;
    };
    let settled = await Promise.allSettled([
      runBoundedWork(actorSlots, instConcurrency, instSlot),
      instBroker(),
    ]);
    let firstReject = null;
    for (const s of settled) {
      if (s.status === 'rejected') {
        if (isWasmMemoryAllocationError(s.reason)) {
          firstReject = s.reason;
          break;
        }
        if (firstReject === null) firstReject = s.reason;
      }
    }
    settled = null;
    if (firstReject !== null) throw firstReject;
  }
  function validateInstances() {
    const hasLegacyRelays = Boolean(
      config.relays
      && typeof config.relays === 'object'
      && ((Array.isArray(config.relays.declared_writes) && config.relays.declared_writes.length > 0)
        || (Array.isArray(config.relays.declared_invalidations) && config.relays.declared_invalidations.length > 0))
    );
    validateBrokerInstanceExports(brokerEx, declaredIsolation != null, config);
    if (explicitPerActor || hasLegacyRelays) {
      validateIsolatedBrokerExports(brokerEx);
    }
    for (let i = 0; i < actorSlots.length; i++) {
      const slot = actorSlots[i];
      slot.capFlags = validateActorInstanceExports(slot.ex, {
        label: slot.name,
        requiredCapabilities: slot.requiredCapabilities,
        needsWir: slot.needsWir,
        requireHydration: declaredIsolation != null && requireHydrationSurface,
        requireIsolated: explicitPerActor,
        validateIsolated: validateIsolatedActorExports,
        requireCapsExport: declaredIsolation != null,
      });
      if (!explicitPerActor && actorSlots.length > 1 && (slot.capFlags & CAP_NEEDS_WIR) !== 0) {
        const hasIsolatedExport = slot.usesSharedWir
          ? typeof slot.ex.actor_load_program_for_actor === 'function'
          : (typeof slot.ex.actor_bind_isolated_actor === 'function' || typeof slot.ex.actor_set_isolated_actor === 'function');
        if (!hasIsolatedExport) {
          const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: actor runtime lacks isolated per-actor exports');
          err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
          throw err;
        }
      }
    }
    actorEx = actorSlots[0].ex;
    aMem = actorSlots[0].mem;
    capFlags = actorSlots.reduce((acc, s) => (acc & s.capFlags) >>> 0, 0xffffffff);
    if (actorSlots.length === 0 || !actorSlots.every((s) => typeof s.ex.actor_hydrate === 'function')) {
      capFlags &= ~CAP_HYDRATE;
    }
  }
  await instantiateModules();
  validateInstances();
"#;

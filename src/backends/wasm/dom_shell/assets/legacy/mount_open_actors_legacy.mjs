  const declaredIsolation = config.actor_isolation;
  if (
    declaredIsolation !== undefined
    && declaredIsolation !== null
    && declaredIsolation !== 'per_actor'
    && declaredIsolation !== 'shared'
    && declaredIsolation !== 'not_applicable'
  ) {
    rejectIsolation(`invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
  }
  if (declaredIsolation === 'per_actor') {
    rejectIsolation('manifest requires per_actor isolation but dom-shell was built without per-actor isolation');
  }
  if (declaredIsolation === 'shared') {
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      rejectIsolation('shared mode requires positive integer manifest.actor_count');
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      rejectIsolation('shared mode forbids manifest.runtime.actor_modules');
    }
    if (typeof runtimeRefs.wir !== 'string' || !runtimeRefs.wir) {
      rejectIsolation('shared mode requires manifest.runtime.wir');
    }
  } else if (declaredIsolation === 'not_applicable') {
    if (Number(config.actor_count) !== 0) {
      rejectIsolation(`not_applicable mode requires manifest.actor_count === 0 (got ${String(config.actor_count)})`);
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      rejectIsolation('not_applicable mode forbids manifest.runtime.actor_modules');
    }
    if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
      rejectIsolation('not_applicable mode forbids manifest.runtime.wir');
    }
  }
  const sharedRequiredCaps = parseRequiredCapabilities(config.required_capabilities, 'actor');
  let actorModuleRefs = null;
  let primaryActorModRef = null;
  let primaryActorArtifactSha256 = null;
  if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
    if (!Array.isArray(runtimeRefs.actor_modules)) {
      invalidActorModule('manifest.runtime.actor_modules must be an array');
    }
    if (runtimeRefs.actor_modules.length > 0) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        invalidActorModule('manifest.actor_count must be a positive integer');
      }
      if (runtimeRefs.actor_modules.length > 1) {
        shellFailure('MULTI_ACTOR_WASM_UNSUPPORTED', 'bundle dom-shell was built without per-actor isolation');
      }
      const modRef = runtimeRefs.actor_modules[0];
      if (!modRef || typeof modRef !== 'object' || Array.isArray(modRef)) {
        invalidActorModule('actor_module entry must be an object');
      }
      if (!Number.isInteger(modRef.actor_idx) || modRef.actor_idx < 0 || modRef.actor_idx >= declaredActorCount) {
        invalidActorModule(`actor_idx out of range (${String(modRef.actor_idx)})`);
      }
      if (typeof modRef.actor_name !== 'string' || !modRef.actor_name) {
        invalidActorModule(`missing actor_name for actor_idx ${modRef.actor_idx}`);
      }
      if (Array.isArray(config.actor_names) && config.actor_names[modRef.actor_idx] !== modRef.actor_name) {
        invalidActorModule(`actor_name mismatch for actor_idx ${modRef.actor_idx}`);
      }
      if (typeof modRef.wasm !== 'string' || !modRef.wasm) {
        invalidActorModule(`missing wasm path for actor_module ${modRef.actor_name}`);
      }
      if (typeof modRef.sha256 !== 'string' || !SHA256_HEX_RE.test(modRef.sha256)) {
        invalidActorModule(`invalid sha256 digest for actor_module ${modRef.actor_name}`);
      }
      const artEntry = lookupRuntimeArtifactEntry(modRef.wasm);
      if (artEntry && artEntry.sha256 !== undefined && artEntry.sha256 !== null) {
        if (typeof artEntry.sha256 !== 'string' || !SHA256_HEX_RE.test(artEntry.sha256) || artEntry.sha256 !== modRef.sha256) {
          actorDigestMismatch(`actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
        }
        primaryActorArtifactSha256 = artEntry.sha256;
      }
      if (declaredActorCount !== 1) {
        invalidActorModule(`actor_modules count (1) must match manifest.actor_count (${declaredActorCount})`);
      }
      primaryActorModRef = modRef;
      actorModuleRefs = [modRef];
    }
  }
  const isPerActor = false;
  const primaryRequiredCaps = primaryActorModRef
    ? parseRequiredCapabilities(primaryActorModRef.required_capabilities, primaryActorModRef.actor_name)
    : null;
  const explicitRequiredCaps = primaryRequiredCaps !== null ? primaryRequiredCaps : sharedRequiredCaps;
  const brokerManifestRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';
  const brokerPin = resolveRuntimePin(brokerManifestRef, 'broker', declaredIsolation != null);
  const brokerSrc = resolveResourceUrl(snapHostBrokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm', assetBase, allowedAssetOrigins);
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

  const hasWirRef = hostEnv.wir !== undefined
    ? hostEnv.wir != null
    : (primaryActorModRef ? Boolean(primaryActorModRef.needs_wir) : runtimeRefs.wir != null);
  const wirSrc = hasWirRef
    ? resolveResourceUrl(hostEnv.wir || (primaryActorModRef && primaryActorModRef.wir) || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)
    : null;
  const actorManifestRef = (primaryActorModRef && primaryActorModRef.wasm) || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
  const actorPin = resolveRuntimePin(actorManifestRef, 'actor', declaredIsolation === 'shared');
  const actorExpectedSha = primaryActorModRef ? primaryActorModRef.sha256 : actorPin.sha256;
  const actorArtSha = primaryActorArtifactSha256 || actorPin.sha256;
  const actorWasmRef = snapHostActorWasm || (primaryActorModRef && primaryActorModRef.wasm) || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';
  const actorSrc = resolveResourceUrl(actorWasmRef, assetBase, allowedAssetOrigins);
  if (actorExpectedSha && actorSrc instanceof WebAssembly.Module) {
    actorDigestMismatch('precompiled WebAssembly.Module override for actorWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
  }
  if (brokerPin.sha256 && brokerSrc instanceof WebAssembly.Module) {
    shellFailure('BROKER_MODULE_DIGEST_MISMATCH', 'precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
  }
  if (
    typeof actorSrc === 'string'
    && typeof brokerSrc === 'string'
    && actorSrc === brokerSrc
    && actorExpectedSha
    && brokerPin.sha256
    && (actorExpectedSha !== brokerPin.sha256 || (actorPin.bytes !== null && brokerPin.bytes !== null && actorPin.bytes !== brokerPin.bytes))
  ) {
    actorDigestMismatch(`conflicting sha256/size pins for shared URL ${actorSrc}`);
  }
  let aMem = null;
  let bMem = null;
  let actorEx = null;
  let brokerEx = null;
  const actorLoadPromise = actorExpectedSha
    ? loadVerifiedWasmModule(actorSrc, baseFetch, actorExpectedSha, actorArtSha, actorPin.bytes, 'actor')
    : loadWasmModule(actorSrc, baseFetch, artifactBytesHint(actorManifestRef));
  const brokerLoadPromise = brokerPin.sha256
    ? loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')
    : loadWasmModule(brokerSrc, baseFetch, artifactBytesHint(brokerManifestRef));
  const brokerReadyPromise = brokerLoadPromise.then(async (bRes) => {
    if (!confirmReplay && !mountAborted && rootEl && rootEl.dataset && rootEl.dataset.wodgetSsr === 'true') {
      const inst = await WebAssembly.instantiate(bRes.mod, makeWasiImports(() => bMem, null));
      const ex = inst && inst.exports ? inst.exports : null;
      if (!mountAborted && ex) {
        brokerEx = ex;
        bMem = ex.memory || null;
        try {
          if (typeof registerEarlyBrokerSwapAdmitter === 'function') {
            registerEarlyBrokerSwapAdmitter(rootEl, brokerEx, config, declaredIsolation, config.actor_count);
          }
        } catch {}
      }
    }
    return bRes;
  });
  const [wirRes, actorRes, brokerRes] = await Promise.all([
    wirSrc != null ? loadBinaryResource(wirSrc, baseFetch, wirCacheMode) : Promise.resolve(null),
    actorLoadPromise,
    brokerReadyPromise,
  ]);
  let wirBytes = wirRes;
  let actorLoaded = actorRes;
  let brokerLoaded = brokerRes;
  snapHostBrokerWasm = undefined;
  snapHostActorWasm = undefined;
  const totalActorWasmBytes = actorLoaded.bytesLen;
  const totalWirBytes = wirBytes ? wirBytes.length : 0;
  validateWirBytes(wirBytes);

  if (hostEnv.disableAmbientFetch) {
    globalThis.fetch = ambientFetchDisabled;
  }

  {
    const requestedActorCount = declaredIsolation === 'not_applicable' ? 0 : 1;
    let instantiatedActors = 0;
    const disposePartialLegacy = () => {
      mountAborted = true;
      try {
        if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
          globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
        }
      } catch {}
      const aEx = actorEx;
      actorEx = null;
      aMem = null;
      if (aEx && typeof aEx.actor_dispose === 'function') {
        try { aEx.actor_dispose(); } catch {}
      }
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
    disposeOnMountError = disposePartialLegacy;
    const abortAndClassify = (err, role) => {
      mountAborted = true;
      return isWasmMemoryAllocationError(err)
        ? makeWasmAllocationError(err, role, requestedActorCount, instantiatedActors)
        : err;
    };
    const instActor = async () => {
      if (mountAborted) return null;
      let inst;
      try {
        inst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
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
      instantiatedActors = 1;
      actorEx = ex;
      aMem = ex ? ex.memory : null;
      return null;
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
    let settled = await Promise.allSettled([instActor(), instBroker()]);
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
  validateBrokerInstanceExports(brokerEx, config);
  const capFlags = validateActorInstanceExports(actorEx, {
    label: (primaryActorModRef && primaryActorModRef.actor_name) || 'actor',
    requiredCapabilities: explicitRequiredCaps,
    needsWir: declaredIsolation !== 'not_applicable' && hasWirRef,
    requireHydration: declaredIsolation != null && declaredIsolation !== 'not_applicable' && requireHydrationSurface,
    requireCapsExport: declaredIsolation != null,
  });

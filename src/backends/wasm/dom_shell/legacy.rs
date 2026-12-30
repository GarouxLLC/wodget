//! Isolated `LEGACY` shared-VM (`--no-per-actor-isolation` / `not_applicable`)
//! DOM shell chunks and emitter path.
//!
//! Separated out of `core.rs` and `hydrate.rs` in Pre-Stage 6B so the audited
//! default per-actor `dom-shell.mjs` kernel covers ONLY isolated per-actor
//! execution while preserving full explicit `--no-per-actor-isolation`
//! compatibility until shared-VM retirement.

use super::{DomShellFeatures, caps, core, history, hydrate, services, stream_swap, timers};

pub(super) const MOUNT_OPEN_ACTORS_LEGACY: &str = r#"  const declaredIsolation = config.actor_isolation;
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
  if (declaredIsolation === 'per_actor') {
    const err = new Error('ACTOR_ISOLATION_MISMATCH: manifest requires per_actor isolation but dom-shell was built without per-actor isolation');
    err.code = 'ACTOR_ISOLATION_MISMATCH';
    throw err;
  }
  if (declaredIsolation === 'shared') {
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires positive integer manifest.actor_count');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (typeof runtimeRefs.wir !== 'string' || !runtimeRefs.wir) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: shared mode requires manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  } else if (declaredIsolation === 'not_applicable') {
    if (Number(config.actor_count) !== 0) {
      const err = new Error(`ACTOR_ISOLATION_MISMATCH: not_applicable mode requires manifest.actor_count === 0 (got ${String(config.actor_count)})`);
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.actor_modules');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
    if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
      const err = new Error('ACTOR_ISOLATION_MISMATCH: not_applicable mode forbids manifest.runtime.wir');
      err.code = 'ACTOR_ISOLATION_MISMATCH';
      throw err;
    }
  }
  const sharedRequiredCaps = parseRequiredCapabilities(config.required_capabilities, 'actor');
  let actorModuleRefs = null;
  let primaryActorModRef = null;
  let primaryActorArtifactSha256 = null;
  if (runtimeRefs.actor_modules !== undefined && runtimeRefs.actor_modules !== null) {
    if (!Array.isArray(runtimeRefs.actor_modules)) {
      const err = new Error('INVALID_ACTOR_MODULES: manifest.runtime.actor_modules must be an array');
      err.code = 'INVALID_ACTOR_MODULES';
      throw err;
    }
    if (runtimeRefs.actor_modules.length > 0) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        const err = new Error('INVALID_ACTOR_MODULES: manifest.actor_count must be a positive integer');
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
      }
      if (runtimeRefs.actor_modules.length > 1) {
        const err = new Error('MULTI_ACTOR_WASM_UNSUPPORTED: bundle dom-shell was built without per-actor isolation');
        err.code = 'MULTI_ACTOR_WASM_UNSUPPORTED';
        throw err;
      }
      const modRef = runtimeRefs.actor_modules[0];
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
      const artEntry = lookupRuntimeArtifactEntry(modRef.wasm);
      if (artEntry && artEntry.sha256 !== undefined && artEntry.sha256 !== null) {
        if (typeof artEntry.sha256 !== 'string' || !SHA256_HEX_RE.test(artEntry.sha256) || artEntry.sha256 !== modRef.sha256) {
          const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
          err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
          throw err;
        }
        primaryActorArtifactSha256 = artEntry.sha256;
      }
      if (declaredActorCount !== 1) {
        const err = new Error(`INVALID_ACTOR_MODULES: actor_modules count (1) must match manifest.actor_count (${declaredActorCount})`);
        err.code = 'INVALID_ACTOR_MODULES';
        throw err;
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
    const err = new Error('ACTOR_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for actorWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  if (brokerPin.sha256 && brokerSrc instanceof WebAssembly.Module) {
    const err = new Error('BROKER_MODULE_DIGEST_MISMATCH: precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
    err.code = 'BROKER_MODULE_DIGEST_MISMATCH';
    throw err;
  }
  if (
    typeof actorSrc === 'string'
    && typeof brokerSrc === 'string'
    && actorSrc === brokerSrc
    && actorExpectedSha
    && brokerPin.sha256
    && (actorExpectedSha !== brokerPin.sha256 || (actorPin.bytes !== null && brokerPin.bytes !== null && actorPin.bytes !== brokerPin.bytes))
  ) {
    const err = new Error(`ACTOR_MODULE_DIGEST_MISMATCH: conflicting sha256/size pins for shared URL ${actorSrc}`);
    err.code = 'ACTOR_MODULE_DIGEST_MISMATCH';
    throw err;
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
  validateBrokerInstanceExports(brokerEx, declaredIsolation != null, config);
  const capFlags = validateActorInstanceExports(actorEx, {
    label: (primaryActorModRef && primaryActorModRef.actor_name) || 'actor',
    requiredCapabilities: explicitRequiredCaps,
    needsWir: declaredIsolation !== 'not_applicable' && hasWirRef,
    requireHydration: declaredIsolation != null && declaredIsolation !== 'not_applicable' && requireHydrationSurface,
    requireCapsExport: declaredIsolation != null,
  });
"#;

pub(super) const MOUNT_OPEN_STATS_LEGACY_FIELDS: &str = r#"    perActorIsolation: false,
    actorInstanceCount: declaredIsolation === 'not_applicable' ? 0 : 1,
    relayStoreWrites: 0,
    relayInvalidations: 0,
    relaySlotLookups: 0,
    relayQueueOps: 0,
    isolatedActorFaults: 0,
"#;

pub(super) const MOUNT_LEGACY_ACTOR_SHIMS: &str = r#"
  function actorNodesMap() { return nodes; }
  function actorNodeChildrenMap() { return nodeChildren; }
  function actorNodeParentMap() { return nodeParent; }
  function actorListenersMap() { return listeners; }
  function actorNodeListenersMap() { return nodeListeners; }
  function actorHostViewsMap() { return hostViews; }
  function getActorExports() { return actorEx; }
  function isActorFaulted() { return false; }
  function markShellEffectPersistent() {}
  function releaseShellEffect() {}
  function resolveEffectTarget(id) {
    return { actorIdx: null, localId: id, ex: actorEx, faulted: false, meta: null };
  }
  function isolateActorFault() {}
  function getAllListeners() { return listeners; }
"#;

pub(super) const MOUNT_DISPATCH_LEGACY: &str = r#"
  function dispatchEffects(effects, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    for (const ef of effects) {
      Promise.resolve(runEffect(ef, triggerEvent)).catch((err) => {
        const msg = String(err && err.message || err);
        recordError('unhandled_effect', msg);
        if (ef.k === 1) {
          deliverError(ef.id, ef.opKind === 1 ? 'unknown_completion' : 'unavailable', msg);
        }
      });
    }
  }
"#;

pub(super) const MOUNT_APPLY_EFFECTS_LEGACY: &str = r#"    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: expectedActorIdx });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: expectedActorIdx, ms });
      }
    }
"#;

pub(super) const MOUNT_BOOT_HELPERS_LEGACY: &str = r#"
  function loadActorProgramIfNeeded() {
    if ((capFlags & 1) !== 0) {
      if (!wirBytes) throw new Error('actor runtime requires app.wir (CAP_NEEDS_WIR) but wir was omitted');
      if (callWasm(actorEx, 'actor', 'actor_load_program', wirBytes).rc < 0) {
        throw new Error('actor_load_program failed');
      }
    }
  }

  function resolveDomPrefix(preferredPrefix) {
    return (typeof preferredPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(preferredPrefix))
      ? preferredPrefix
      : (typeof hostEnv.domPrefix === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/.test(hostEnv.domPrefix))
        ? hostEnv.domPrefix
        : (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? `wm-${crypto.randomUUID()}`
          : `wm-${(globalThis.__WODGET_WASM_MOUNT_SEQ__ = (Number(globalThis.__WODGET_WASM_MOUNT_SEQ__) || 0) + 1)}`);
  }

  function setActorDomPrefix(preferredPrefix) {
    const domPrefix = resolveDomPrefix(preferredPrefix);
    const prefixBytes = enc.encode(domPrefix);
    if (typeof actorEx.actor_set_dom_prefix === 'function') {
      if (callWasm(actorEx, 'actor', 'actor_set_dom_prefix', prefixBytes).rc < 0) {
        throw new Error('actor_set_dom_prefix failed');
      }
    }
    return domPrefix;
  }

  function mountLayoutSkeletonIfNeeded() {
    if (!hostSurfaceSlots.size && Array.isArray(config.layout_tree) && config.layout_tree.length > 0) {
      rootEl.replaceChildren(buildLayoutSkeleton(config.layout_tree));
    }
  }

  function mountCsrFresh() {
    mountLayoutSkeletonIfNeeded();
    if (declaredIsolation === 'not_applicable') {
      wirBytes = null;
      return;
    }
    loadActorProgramIfNeeded();
    setActorDomPrefix(null);
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) throw new Error(`actor_mount rc=${mountRes.rc}`);
    applyFrame(mountRes.out, null, false, (actorModuleRefs && actorModuleRefs.length === 1) ? primaryActorModRef.actor_idx : null);
    wirBytes = null;
  }

  initDeclaredSurfaces();
"#;

pub(super) const MOUNT_READY_AND_UNMOUNT_OPEN_LEGACY: &str = r#"  await waitForPendingAdapters();
  stats.ready = true;

  function clearMountReferences() {
    actorEx = null;
    aMem = null;
    brokerEx = null;
    bMem = null;
    actorLoaded = null;
    brokerLoaded = null;
    wirBytes = null;
    lastDisp = null;
    activeNativeEvent = null;
    disposeOnMountError = null;
    actorTelemetryByIdx.clear();
    originToId.clear();
    idToOrigin.clear();
    actorGrantMap.clear();
  }

  function unmount() {
    if (unmountStarted || stats.disposed) return;
    unmountStarted = true;
    mountAborted = true;
    stats.disposed = true;
    try { discardStrictHydrationHold(); } catch {}
    try {
      if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
        globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, null);
      }
    } catch {}
    try { shellDomAbort.abort(); } catch {}
    for (const effectId of Array.from(liveBrokerCalls.keys())) { try { cancelBrokerEffect(effectId); } catch {} }
    liveBrokerCalls.clear();
    for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    hostViews.clear();
    if (actorEx && typeof actorEx.actor_dispose === 'function') try { actorEx.actor_dispose(); } catch {}
    try { brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL); } catch {}
    wirBytes = null;
    try { brokerDispose(); } catch {}
    try { cancelDragSession(); } catch {}
    dragAdapter = null;
    dragAdapterLoading = false;
    pendingDragBindings.length = 0;
    lazyAdapterPromises.clear();
    lazyAdapterRetrySeq.clear();
    pendingAdapterLoads.clear();
    mountAdapterError = null;
    actorApiSlots.clear();
"#;

pub(super) const MOUNT_GET_STATS_ACTOR_MEM_LEGACY: &str = r#"      actorMemoryBytes: isDisposedSnapshot ? 0 : (aMem ? aMem.buffer.byteLength : 0),
      vdomNodesLive: isDisposedSnapshot ? 0 : stats.telemetry[0],
      actionsTotal: stats.telemetry[4],
      rendersTotal: stats.telemetry[5],
      stateCommitsTotal: stats.telemetry[6],
      trackedNodes: isDisposedSnapshot ? 0 : nodes.size,
      trackedListeners: isDisposedSnapshot ? 0 : listeners.size,
      trackedHostViews: isDisposedSnapshot ? 0 : hostViews.size,
      activeEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      localToShellMappings: 0,
      persistentEffectMappings: isDisposedSnapshot ? 0 : (liveBrokerCalls.size + inFlightCtrl.size + timers.size),
      terminalEffectMappings: 0,
      orphanedLocalMappings: 0,
"#;

pub(super) const MOUNT_HYDRATE_LEGACY_DECODE_AND_OPEN: &str = r#"
  async function resetActorInstance() {
    if (actorEx && typeof actorEx.actor_dispose === 'function') {
      try { actorEx.actor_dispose(); } catch {}
    }
    actorEx = null;
    aMem = null;
    if (stats.disposed || mountAborted || !actorLoaded) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(actorLoaded.mod, makeWasiImports(() => aMem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        throw makeWasmAllocationError(err, 'actor', 1, 0);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    actorEx = freshEx;
    aMem = actorEx ? actorEx.memory : null;
  }

  function collectReplayEntries(domPrefix, preIndexedScripts = null) {
    const strict = Boolean(confirmReplay);
    const entries = [];
    if (typeof document === 'undefined') return entries;
    const pushEntry = (entry) => {
      if (!entry || typeof entry !== 'object') return;
      entries.push(entry);
    };
    const scripts = preIndexedScripts
      ? preIndexedScripts
      : indexReplayScripts(domPrefix, false, 0).sharedScripts;
    for (const scriptEl of scripts) {
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) {
        if (strict) throw new HydrationMismatchError(`empty replay script block for prefix "${domPrefix}"`);
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        if (strict) {
          throw new HydrationMismatchError(`malformed replay JSON: ${String(err && err.message || err)}`);
        }
        continue;
      }
      if (strict) {
        if (!Array.isArray(parsed)) {
          throw new HydrationMismatchError('strict replay batch must be a JSON array');
        }
        for (const item of parsed) {
          validateStrictReplayEffectEntry(item, null);
          entries.push(item);
        }
      } else if (Array.isArray(parsed)) {
        for (const item of parsed) pushEntry(item);
      } else {
        pushEntry(parsed);
      }
    }
    return entries;
  }

  function deliverReplayEntry(effectId, entry) {
    return deliverReplayEntryForActor(actorEx, effectId, entry);
  }

  function decodeHydrateEffects(bytes) {
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    if (pCount !== 0) {
      throw new HydrationMismatchError(`expected 0 patches during hydrate prepare/replay, got ${pCount}`);
    }
    const eCount = r.u32();
    const effects = [];
    for (let i = 0; i < eCount; i++) {
      const ek = r.u8v();
      if (ek === 1) {
        const rawId = r.u32(), rawActor = r.u32(), opKind = r.u8v(), op = r.str(), body = r.str();
        effects.push({ k: 1, id: rawId, localId: rawId, actor: rawActor, opKind, op, body });
      } else if (ek === 2) {
        const rawId = r.u32();
        effects.push({ k: 2, id: rawId, localId: rawId, actor: null });
      } else if (ek === 3) {
        const rawId = r.u32(), ms = r.u32();
        effects.push({ k: 3, id: rawId, localId: rawId, actor: null, ms });
      }
    }
    for (let i = 0; i < 7; i++) stats.telemetry[i] = r.u32();
    return effects;
  }

  async function hydrateSsr() {
    hydrationGateActive = true;
    hydrationGateHold = true;
    if (confirmReplay) strictHydrationHold = true;
    const sharedActorCount = Math.max(1, Number(config.actor_count) || 1);
    if (!brokerEx || typeof brokerEx.broker_hydration_begin !== 'function' || brokerEx.broker_hydration_begin(sharedActorCount >>> 0) !== 1) {
      throw new HydrationMismatchError('HYDRATION_GATE_FAILED: broker_hydration_begin rejected');
    }
    try {
      flushSwaps(!confirmReplay);
    } catch (swapErr) {
      if (confirmReplay || !(swapErr instanceof HydrationMismatchError)) {
        try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        throw swapErr;
      }
      recordError('hydration_swap_rejected', String(swapErr && swapErr.message || swapErr));
      try { brokerEx.broker_hydration_confirm(0); } catch {}
      hydrationGateActive = false;
      hydrationGateHold = false;
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      const savedFocus = preHydrateJournal.captureFocus(rootEl);
      const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
      return;
    }
"#;

pub(super) const MOUNT_HYDRATE_SSR_BODY: &str = r#"    const consumed = confirmReplay ? [] : null;
    const savedFocus = preHydrateJournal.captureFocus(rootEl);
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    const prevPatchTotal = stats.patchTotal;
    try {
      const sharedReplayIdx = indexReplayScripts(domPrefix, false, 0);
      const replayEntries = collectReplayEntries(domPrefix, sharedReplayIdx.sharedScripts);
      loadActorProgramIfNeeded();
      setActorDomPrefix(domPrefix || null);
      const activeEffects = new Map();
      const deferredTimers = new Map();
      const otherDeferred = [];
      const ingestEffects = (effects) => {
        for (const ef of effects) {
          if (ef.k === 1) {
            activeEffects.set(ef.id, ef);
          } else if (ef.k === 2) {
            if (!activeEffects.delete(ef.id) && !deferredTimers.delete(ef.id)) {
              otherDeferred.push(ef);
            }
          } else if (ef.k === 3) {
            deferredTimers.set(ef.id, ef);
          } else {
            otherDeferred.push(ef);
          }
        }
      };
      if (typeof actorEx.actor_hydrate_prepare === 'function') {
        const prepRes = callWasm(actorEx, 'actor', 'actor_hydrate_prepare', null);
        if (prepRes.rc !== 0) {
          throw new HydrationMismatchError(`actor_hydrate_prepare rc=${prepRes.rc}`);
        }
        ingestEffects(decodeHydrateEffects(prepRes.out));
      }
      let replaySteps = 0;
      for (const entry of replayEntries) {
        if (++replaySteps > 1024) {
          throw new HydrationMismatchError('hydration replay exceeded step limit');
        }
        const entryBody = String(entry.body ?? '');
        let ef = null;
        if (typeof entry.effect_id === 'number') {
          const cand = activeEffects.get(entry.effect_id);
          if (
            cand &&
            cand.actor === entry.actor &&
            cand.op === entry.op &&
            cand.body === entryBody
          ) {
            ef = cand;
          } else {
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: entry.effect_id, op: entry.op, opKind: 0 }, entry);
            throw new HydrationMismatchError(
              `hydration replay effect_id ${entry.effect_id} mismatch for ${entry.op}`
            );
          }
        } else {
          for (const cand of activeEffects.values()) {
            if (cand.actor === entry.actor && cand.op === entry.op && cand.body === entryBody) {
              ef = cand;
              break;
            }
          }
          if (!ef) {
            brokerAdmitReplayEffect(Number.isInteger(entry.actor) ? entry.actor : 0, { localId: Number.isInteger(entry.effect_id) ? entry.effect_id : 1, op: entry.op, opKind: 0 }, entry);
            throw new HydrationMismatchError(`hydration replay unmatched entry for ${entry.op}`);
          }
        }
        activeEffects.delete(ef.id);
        brokerAdmitReplayEffect(ef.actor, ef, entry);
"#;

pub(super) const MOUNT_HYDRATE_REPLAY_HISTORY_HOOK: &str = r#"        const replayHostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
          ? config.host_ops[ef.op]
          : null;
        const replayHostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
        if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed) {
          historyWatchers.set(ef.id, { op: ef.op, cfg: replayHostOp.configuration || {} });
        }
"#;

pub(super) const MOUNT_HYDRATE_MID: &str = r#"        const res = deliverReplayEntry(ef.id, entry);
        if (!res || res.rc !== 0) {
          throw new HydrationMismatchError(`hydration replay delivery failed for ${ef.op} (rc=${res ? res.rc : 'invalid'})`);
        }
        ingestEffects(decodeHydrateEffects(res.out));
        if (consumed) {
          // Use the effect selected by the actor, after successful delivery.
          consumed.push(Object.freeze({
            ...entry, effect_id: ef.id, actor: ef.actor, op: ef.op, body: ef.body
          }));
        }
      }
      const deferredEffects = [...activeEffects.values(), ...deferredTimers.values(), ...otherDeferred];
      const hydrateRes = callWasm(actorEx, 'actor', 'actor_hydrate', null);
      if (hydrateRes.rc !== 0) {
        throw new HydrationMismatchError(`actor_hydrate rc=${hydrateRes.rc}`);
      }
      adoptSubtreeBeforeHydrateFrame(null, hydrateRes.out);
      const hydrateEffects = applyFrame(hydrateRes.out, null, true, null, true);
      for (let a = 0; a < sharedActorCount; a++) {
        if (brokerEx.broker_hydration_mark_actor_bound(a >>> 0) !== 1) {
          throw new HydrationMismatchError(`HYDRATION_GATE_FAILED: broker_hydration_mark_actor_bound rejected actor ${a}`);
        }
      }
      wirBytes = null;
      let strictSavedFocus = savedFocus;
      if (confirmReplay) {
        // Check pre-hydration queue bounds before confirmation without blinding
        // preHydrateJournal, so form edits typed during confirmReplay and
        // preloadWasmCapabilities() continue to be captured until immediately
        // before flushPendingListeners().
        assertStrictQueueWithinBounds();
        // `receipt.pending` counts actor effects deferred from prepare/replay
        // plus effects emitted by `actor_hydrate` awaiting dispatch upon
        // confirmation (`deferredEffects.length + hydrateEffects.length`).
        const pending = deferredEffects.length + hydrateEffects.length;
        const receipt = Object.freeze({
          version: 1, prefix: domPrefix, consumed: Object.freeze(consumed), pending
        });
        if (confirmReplay(receipt) !== true) throw new Error('SSR replay not confirmed');
        assertStrictQueueWithinBounds();
        if (typeof preloadWasmCapabilities === 'function') {
          await preloadWasmCapabilities();
        }
        if (stats.disposed) return;
        strictSavedFocus = preHydrateJournal.captureFocus(rootEl) || savedFocus;
        ingestPreHydrateJournalIntoStrictQueue();
        assertStrictQueueWithinBounds();
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
          throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
        }
        strictHydrateCommentSwaps.length = 0;
        strictSwapRollbacks.length = 0;
        finalizeHydratedRoot();
        strictHydrationHold = false;
        hydrationGateHold = false;
        if (rootEl) {
          try { delete rootEl._wodgetStrictBound; } catch {}
        }
      } else {
        if (brokerEx.broker_hydration_confirm(1) !== 1 || !brokerHydrationIsLive()) {
          throw new Error('HYDRATION_GATE_FAILED: broker_hydration_confirm(1) rejected');
        }
        hydrationGateHold = false;
      }
      stats.hydrated = true;
      flushPendingListeners();
      flushDeferredHostViews();
      flushDeferredImgNotifies();
      flushPendingDomActivations();
      dispatchEffects(deferredEffects, null);
      dispatchEffects(hydrateEffects, null);
      if (confirmReplay) {
        flushPendingStrictEvents(strictSavedFocus);
      } else {
        preHydrateJournal.replayEdits(rootEl, listeners, savedFocus);
        flushPendingStrictEvents();
      }
    } catch (err) {
      try { if (brokerEx && typeof brokerEx.broker_hydration_confirm === 'function') brokerEx.broker_hydration_confirm(0); } catch {}
      if (confirmReplay || !(err instanceof HydrationMismatchError)) {
        discardStrictHydrationHold();
        if (confirmReplay) preHydrateJournal.clearRoot(rootEl);
        wirBytes = null;
        throw err;
      }
      hydrationGateActive = false;
      hydrationGateHold = false;
      discardAllPendingListeners();
      deferredHostViewSyncs.length = 0;
      deferredImgNotifies.length = 0;
      pendingDomActivations.length = 0;
      brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL);
      stats.patchTotal = prevPatchTotal;
      recordError('hydration_fallback', String(err && err.message || err));
      for (const hv of hostViews.values()) { try { hv.inst.dispose(); } catch {} }
      hostViews.clear();
      try { removeAllDomListeners(nodes, listeners); } catch {}
      nodes.clear();
      nodeChildren.clear();
      nodeParent.clear();
      actorRoots.clear();
      listeners.clear();
      nodeListeners.clear();
"#;

pub(super) const MOUNT_HYDRATE_FALLBACK_HISTORY_CLEANUP: &str = r#"      historyWatchers.clear();
      navGuards.clear();
"#;

pub(super) const MOUNT_HYDRATE_CLOSE: &str = r#"      rootEl.replaceChildren();
      clearHostSurfaceElements(false);
      layoutSlots.clear();
      await resetActorInstance();
      stats.hydrationFallback = true;
      mountCsrFallback(domPrefix, savedFocus);
    }
  }

  function mountCsrFallback(domPrefix, savedFocus) {
    mountLayoutSkeletonIfNeeded();
    loadActorProgramIfNeeded();
    setActorDomPrefix(domPrefix || null);
    const hasPendingEdits = preHydrateJournal.hasEdits(rootEl);
    const hasPendingCidRestore = hasPendingEdits || Boolean(savedFocus && savedFocus.cid);
    if (hasPendingCidRestore) {
      const onControlEdit = (ev) => {
        if (preHydrateJournal.isReplaying() || !fallbackRecovery) return;
        const target = ev && ev.target;
        if (fallbackRecovery.focus && fallbackRecovery.focus.cid) {
          fallbackRecovery.focus.cid = null;
        }
        const remaining = preHydrateJournal.supersedeControl(rootEl, target);
        if (remaining === 0) endFallbackRecovery();
      };
      const onFocusChange = (ev) => {
        if (preHydrateJournal.isReplaying() || !fallbackRecovery) return;
        const focus = fallbackRecovery.focus;
        if (!focus || !focus.cid) return;
        const target = ev && ev.target;
        const targetCid = target && target.getAttribute ? target.getAttribute('data-wodget-cid') : null;
        if (targetCid !== focus.cid) {
          focus.cid = null;
        }
      };
      rootEl.addEventListener('input', onControlEdit, true);
      rootEl.addEventListener('change', onControlEdit, true);
      rootEl.addEventListener('focusin', onFocusChange, true);
      fallbackRecovery = {
        focus: savedFocus,
        steps: 0,
        deadline: Date.now() + 5000,
        active: false,
        onControlEdit,
        onFocusChange,
        timer: setTimeout(endFallbackRecovery, 5000),
      };
"#;

pub(super) const MOUNT_HYDRATE_FALLBACK_MOUNT_LEGACY: &str = r#"      if (typeof actorEx.actor_set_ssr_context === 'function') {
        const ctxRc = callWasm(actorEx, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
        if (ctxRc < 0) throw new Error(`actor_set_ssr_context rc=${ctxRc}`);
      }
    }
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) {
      endFallbackRecovery();
      throw new Error(`actor_mount rc=${mountRes.rc}`);
    }
    applyFrame(mountRes.out);
    wirBytes = null;
"#;

/// Dedicated opt-out emitter for legacy shared-VM (`--no-per-actor-isolation`)
/// and 0-actor (`not_applicable`) bundles.
pub(super) fn emit_legacy_for_unminified(features: DomShellFeatures) -> String {
    debug_assert!(!features.has_per_actor_isolation);
    let mut out = String::with_capacity(32 * 1024);

    // 1. Top-level helpers
    out.push_str(core::TOP_LEVEL_CORE);
    if features.has_hydration {
        out.push_str(stream_swap::SHARED_PREHYDRATE_JOURNAL_JS);
        out.push_str(hydrate::TOP_LEVEL_HYDRATE);
    }
    if features.has_clipboard_print {
        out.push_str(services::TOP_LEVEL_EXTERNAL_URL);
        out.push_str(services::TOP_LEVEL_SERVICE_REPLIES);
    }
    out.push_str(caps::TOP_LEVEL_SHA256);
    if features.has_wasm_caps {
        out.push_str(caps::TOP_LEVEL_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(caps::TOP_LEVEL_JS_CAPS);
    }

    // 2. mount() preamble & broker initialization (legacy shared-VM path)
    out.push_str(core::MOUNT_OPEN_PREAMBLE_HEAD);
    if features.has_hydration {
        out.push_str(
            "  if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true')) {\n    throw new Error('SSR document required');\n  }\n",
        );
    } else {
        out.push_str("  if (confirmReplay) throw new Error('SSR hydration unavailable');\n");
    }
    out.push_str(core::MOUNT_OPEN_PREAMBLE_TAIL);
    out.push_str(MOUNT_OPEN_ACTORS_LEGACY);
    out.push_str(core::MOUNT_OPEN_STATS_PREFIX);
    out.push_str(MOUNT_OPEN_STATS_LEGACY_FIELDS);
    out.push_str(core::MOUNT_OPEN_STATS_SUFFIX);
    out.push_str(core::IMMEDIATE_DOM);
    out.push_str(MOUNT_LEGACY_ACTOR_SHIMS);
    out.push_str(core::MOUNT_BROKER_HELPERS_AND_INIT_OPEN);
    out.push_str(core::MOUNT_BROKER_INIT_CLOSE_AND_DELIVER);
    out.push_str(core::IMMEDIATE_DELIVERY);
    out.push_str(core::MOUNT_JSON_EVENTS);

    // 3. Optional feature helpers inside mount()
    if features.has_history {
        out.push_str(history::MOUNT_HISTORY_HELPERS);
    } else if features.has_clipboard_print {
        out.push_str(history::ALLOW_NAV_STUB);
    }
    out.push_str(core::MOUNT_DOM_HELPERS);
    if features.has_clipboard_print {
        out.push_str(services::MOUNT_CLIPBOARD_PRINT_HELPERS);
    }

    // 4. Host views (`OP_SYNC_HOST` — rich views load lazily from manifest.runtime.adapters)
    out.push_str(core::MOUNT_HOST_VIEW_OPEN);
    if features.has_timers_shortcuts {
        out.push_str(timers::HOST_VIEW_TIMERS_SHORTCUTS);
    }
    if features.has_history {
        out.push_str(history::HOST_VIEW_NAVIGATION_GUARD);
    }
    out.push_str(core::MOUNT_HOST_VIEW_CLOSE);

    // 5. Event encoder & frame patcher
    out.push_str(core::MOUNT_EVENT_AND_APPLY_PREFIX);
    out.push_str(MOUNT_DISPATCH_LEGACY);
    out.push_str(core::MOUNT_APPLY_FRAME_OPEN_HEAD);
    if features.has_hydration {
        out.push_str(core::MOUNT_APPLY_FRAME_HYDRATE_MISMATCH);
    }
    out.push_str(core::MOUNT_APPLY_FRAME_OPEN);
    if features.has_clipboard_print {
        out.push_str(
            "          } else if (k === 'href' && el.hasAttribute('data-external-op')) {\n            el._rawExternalHref = v;\n            syncExternalLink(el);\n",
        );
    }
    out.push_str(core::MOUNT_APPLY_SET_ATTR_ELSE);
    if features.has_hydration {
        out.push_str(
            "            if (k !== 'data-wodget-cid' || fallbackRecovery || (hydrationGateHold && stats.hydrationFallback)) el.setAttribute(k, v);\n",
        );
    } else {
        out.push_str("            el.setAttribute(k, v);\n");
    }
    out.push_str(
        "            if ((k === 'data-drag-source' || k === 'data-drag-target') && config.dom_shell_features && config.dom_shell_features.has_drag === true) bindDrag(el, id);\n",
    );
    if features.has_history {
        out.push_str(
            "            if (k === 'data-route-op' || k === 'data-route-arg') syncRouteHref(el);\n",
        );
    }
    if features.has_clipboard_print {
        out.push_str("            if (k === 'data-external-op') syncExternalLink(el);\n");
    }
    out.push_str(core::MOUNT_APPLY_REMOVE_ATTR_PREFIX);
    if features.has_clipboard_print {
        out.push_str(
            "          else if (k === 'href') { el._rawExternalHref = null; el.removeAttribute('href'); if (el.hasAttribute('data-external-op')) syncExternalLink(el); }\n          else if (k === 'data-external-op') { el.removeAttribute(k); syncExternalLink(el); }\n",
        );
    }
    out.push_str(core::MOUNT_APPLY_BEFORE_BIND_OPS);
    if features.has_hydration {
        out.push_str(hydrate::APPLY_BIND_OPS);
    }
    out.push_str(core::MOUNT_APPLY_AFTER_BIND_OPS_PREFIX);
    out.push_str(MOUNT_APPLY_EFFECTS_LEGACY);
    out.push_str(core::MOUNT_APPLY_TELEMETRY_AND_DISPATCH);
    if features.has_hydration {
        out.push_str("    if (!deferEffects && fallbackRecovery) advanceFallbackRecovery();\n");
    }
    out.push_str(core::MOUNT_APPLY_RETURN_AND_WIRE);
    out.push_str(core::MOUNT_WIRE);

    // 6. Capabilities & direct brokered fetch
    let has_network_caps = features.has_wasm_caps || features.has_js_caps;
    if has_network_caps {
        out.push_str("\n  const capabilities = hostEnv.capabilities || {};\n");
        out.push_str(caps::IMMEDIATE_STREAM);
        out.push_str(caps::MOUNT_NETWORK_UTILS);
        out.push_str(caps::IMMEDIATE_EVALUATOR);
        out.push_str(caps::MOUNT_DIRECT_BROKER_FETCH);
    }
    if features.has_wasm_caps {
        out.push_str(caps::MOUNT_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(caps::MOUNT_JS_CAPS);
    }

    // 7. Built-in host operations
    out.push_str(core::MOUNT_HOST_OP_OPEN);
    if features.has_history {
        out.push_str(history::HOST_OP_HISTORY);
    }
    if features.has_preferences_session {
        out.push_str(services::HOST_OP_PREFERENCES_SESSION);
    }
    if features.has_clipboard_print {
        out.push_str(services::HOST_OP_CLIPBOARD_PRINT);
    }
    out.push_str(core::MOUNT_HOST_OP_CLOSE);

    // 8. Effect dispatcher
    out.push_str(core::MOUNT_RUN_EFFECT_OPEN);
    if features.has_history {
        out.push_str("      historyWatchers.delete(ef.id);\n");
    }
    out.push_str(core::MOUNT_RUN_EFFECT_MID);
    out.push_str(core::MOUNT_RUN_EFFECT_HOST_OP);
    super::push_network_effect_dispatch(&mut out, features);
    out.push_str(core::MOUNT_RUN_EFFECT_CLOSE);

    // 9. Broker security probes, initial mount, and unmount
    out.push_str(core::MOUNT_PROBES);
    if features.has_wasm_caps {
        if features.has_hydration {
            out.push_str("\n  if (!confirmReplay) await preloadWasmCapabilities();\n");
        } else {
            out.push_str("\n  await preloadWasmCapabilities();\n");
        }
    }
    out.push_str(MOUNT_BOOT_HELPERS_LEGACY);
    if features.has_hydration {
        out.push_str(hydrate::MOUNT_HYDRATE_OPEN);
        out.push_str(MOUNT_HYDRATE_LEGACY_DECODE_AND_OPEN);
        out.push_str(MOUNT_HYDRATE_SSR_BODY);
        if features.has_history {
            out.push_str(MOUNT_HYDRATE_REPLAY_HISTORY_HOOK);
        }
        out.push_str(MOUNT_HYDRATE_MID);
        if features.has_history {
            out.push_str(MOUNT_HYDRATE_FALLBACK_HISTORY_CLEANUP);
        }
        out.push_str(MOUNT_HYDRATE_CLOSE);
        out.push_str(MOUNT_HYDRATE_FALLBACK_MOUNT_LEGACY);
        out.push_str(hydrate::MOUNT_HYDRATE_TAIL);
    } else {
        out.push_str("  mountCsrFresh();\n");
    }
    out.push_str(MOUNT_READY_AND_UNMOUNT_OPEN_LEGACY);
    if features.has_hydration {
        out.push_str(
            "    try { endFallbackRecovery(); } catch {}\n    try { preHydrateJournal.clearRoot(rootEl); } catch {}\n",
        );
    }
    if features.has_history {
        out.push_str(
            "    try { window.removeEventListener('popstate', onPopState); } catch {}\n    try { historyWatchers.clear(); } catch {}\n    try { navGuards.clear(); } catch {}\n",
        );
    }
    if features.has_wasm_caps {
        out.push_str("    try { preloadedWasmCaps.clear(); compiledWasmCaps.clear(); } catch {}\n");
    }
    out.push_str(core::MOUNT_UNMOUNT_CLOSE_PREFIX);
    out.push_str(MOUNT_GET_STATS_ACTOR_MEM_LEGACY);
    out.push_str(core::MOUNT_UNMOUNT_CLOSE_SUFFIX);

    out
}

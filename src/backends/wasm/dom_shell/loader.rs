//! Isolated module resolution and startup. Validation finishes before IO.
//! Slot installation is scoped to the current mount.
// Only the pre-WHST loader accepts a manifest predating actor_isolation.
pub(super) const IMMEDIATE_ISOLATION: &str = r#"
  const declaredIsolation = config.actor_isolation;
  const explicitPerActor = declaredIsolation === 'per_actor';"#;

pub(super) const STAGED_ISOLATION: &str = r#"
  const declaredIsolation = 'per_actor';
  if (config.actor_isolation !== declaredIsolation) rejectIsolation('WHST requires per_actor isolation');
"#;

pub(super) const IMMEDIATE_VALIDATE_ISOLATION: &str = r#"
  function validateIsolation() {
    if (
      declaredIsolation !== undefined
      && declaredIsolation !== null
      && declaredIsolation !== 'per_actor'
      && declaredIsolation !== 'shared'
      && declaredIsolation !== 'not_applicable'
    ) {
      rejectIsolation(`invalid manifest.actor_isolation "${String(declaredIsolation)}"`);
    }
    if (declaredIsolation === 'shared' || declaredIsolation === 'not_applicable') {
      rejectIsolation(`default per-actor dom-shell rejects "${declaredIsolation}" isolation; compile with --no-per-actor-isolation for shared/legacy bundles`);
    }
    if (explicitPerActor) {
      const declaredActorCount = Number(config.actor_count);
      if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
        rejectIsolation('per_actor mode requires positive integer manifest.actor_count');
      }
      if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
        rejectIsolation('per_actor mode requires non-empty manifest.runtime.actor_modules');
      }
      if (runtimeRefs.actor_modules.length !== declaredActorCount) {
        rejectIsolation(`actor_modules length (${runtimeRefs.actor_modules.length}) must match manifest.actor_count (${declaredActorCount})`);
      }
      if (runtimeRefs.wir !== undefined && runtimeRefs.wir !== null) {
        rejectIsolation('per_actor mode forbids aggregate manifest.runtime.wir');
      }
      if (!config.relays || typeof config.relays !== 'object' || Array.isArray(config.relays)) {
        rejectIsolation('per_actor mode requires manifest.relays');
      }
      if (hostEnv.wir !== undefined && hostEnv.wir !== null) {
        rejectIsolation('hostEnv.wir cannot replace per-actor WIR slices in per_actor mode; use hostEnv.actorWir');
      }
    } else if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      rejectIsolation('default per-actor dom-shell requires non-empty manifest.runtime.actor_modules');
    }

  }

"#;

pub(super) const OVERRIDES: &str = r#"  const resolvePerActorOverride = (overrides, modRef, refPath, allowBaseName = false) => {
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

"#;

pub(super) const IMMEDIATE_PLAN: &str = r#"  function planActors() {
    if (
      hostEnv.actorWir !== undefined
      && hostEnv.actorWir !== null
      && (typeof hostEnv.actorWir !== 'object' || hostEnv.actorWir instanceof Uint8Array || hostEnv.actorWir instanceof ArrayBuffer)
    ) {
      rejectIsolation('hostEnv.actorWir must be an array or map keyed by actor index, actor name, or slice path');
    }

    const validatedActorSpecs = [];
    if (!Array.isArray(runtimeRefs.actor_modules) || runtimeRefs.actor_modules.length === 0) {
      invalidActorModule('manifest.runtime.actor_modules must be a non-empty array');
    }
    const declaredActorCount = Number(config.actor_count);
    if (!Number.isInteger(declaredActorCount) || declaredActorCount <= 0) {
      invalidActorModule('manifest.actor_count must be a positive integer');
    }
    const seenActorIdxs = new Set();
    const urlExpectedSha = new Map();
    const wirUrlExpectedPin = new Map();
    function checkActorIdentity(modRef,orderIdx) {
      if (!modRef || typeof modRef !== 'object' || Array.isArray(modRef)) {
        invalidActorModule('actor_module entry must be an object');
      }
      if (!Number.isInteger(modRef.actor_idx) || modRef.actor_idx < 0 || modRef.actor_idx >= declaredActorCount) {
        invalidActorModule(`actor_idx out of range (${String(modRef.actor_idx)})`);
      }
      if (explicitPerActor && modRef.actor_idx !== orderIdx) {
        invalidActorModule(`per_actor actor_modules must be in contiguous actor_idx order (expected ${orderIdx}, got ${modRef.actor_idx})`);
      }
      if (seenActorIdxs.has(modRef.actor_idx)) {
        invalidActorModule(`duplicate actor_idx ${modRef.actor_idx}`);
      }
      seenActorIdxs.add(modRef.actor_idx);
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
            actorDigestMismatch(`actor_module ${modRef.actor_name} sha256 disagrees with manifest.artifacts`);
          }
          artSha = artEntry.sha256;
        }
        if (artEntry.bytes !== undefined && artEntry.bytes !== null) {
          if (!Number.isInteger(artEntry.bytes) || artEntry.bytes <= 0) {
            actorDigestMismatch(`invalid byte length in manifest.artifacts for ${modRef.wasm}`);
          }
          artBytes = artEntry.bytes;
        }
      }
      if (explicitPerActor && artBytes === null) {
        actorDigestMismatch(`missing runtime byte length in manifest.artifacts for ${modRef.actor_name}`);
      }
      const modWasmUrl = resolveResourceUrl(modRef.wasm, assetBase, allowedAssetOrigins);
      if (urlExpectedSha.has(modWasmUrl) && urlExpectedSha.get(modWasmUrl) !== modRef.sha256) {
        actorDigestMismatch(`conflicting sha256 digests for shared module ${modWasmUrl}`);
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
            invalidActorModule(`per_actor module ${modRef.actor_name} requires portable wir slice path`);
          }
          const defaultWirUrl = resolveResourceUrl(modRef.wir, assetBase, allowedAssetOrigins);
          const wirArt = lookupArtifactEntry(modRef.wir);
          if (!wirArt || typeof wirArt.sha256 !== 'string' || !SHA256_HEX_RE.test(wirArt.sha256)) {
            actorDigestMismatch(`missing or invalid wir sha256 in manifest.artifacts for ${modRef.actor_name}`);
          }
          if (explicitPerActor || (wirArt.bytes !== undefined && wirArt.bytes !== null)) {
            if (!Number.isInteger(wirArt.bytes) || wirArt.bytes <= 0) {
              actorDigestMismatch(`missing or invalid wir byte length in manifest.artifacts for ${modRef.actor_name}`);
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
              rejectIsolation(`invalid hostEnv.actorWir entry for actor ${modRef.actor_name}`);
            }
          } else {
            modWirSrc = defaultWirUrl;
            modWirKey = `url:${defaultWirUrl}#sha256:${modWirSha}`;
          }
        } else {
          if (hostEnv.wir !== undefined && hostEnv.wir !== null && runtimeRefs.actor_modules.length > 1) {
            rejectIsolation('hostEnv.wir cannot replace per-actor WIR slices; use hostEnv.actorWir');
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
          actorDigestMismatch(`conflicting expected sha256/size for WIR slice URL ${modWirSrc}`);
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
      invalidActorModule(`actor_modules count (${seenActorIdxs.size}) must match manifest.actor_count (${declaredActorCount})`);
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
    shellFailure('BROKER_MODULE_DIGEST_MISMATCH', 'precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified on a pinned manifest; pass URL or Uint8Array bytes');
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

"#;

pub(super) const STATE: &str = r#"  let wirBytes = null;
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

"#;

pub(super) const IMMEDIATE_LOAD: &str = r#"  async function loadActorModules() {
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

"#;

pub(super) const INSTANTIATE: &str = r#"  snapHostBrokerWasm = undefined;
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
"#;

pub(super) const IMMEDIATE_VALIDATE: &str = r#"  function validateInstances() {
    const hasLegacyRelays = Boolean(
      config.relays
      && typeof config.relays === 'object'
      && ((Array.isArray(config.relays.declared_writes) && config.relays.declared_writes.length > 0)
        || (Array.isArray(config.relays.declared_invalidations) && config.relays.declared_invalidations.length > 0))
    );
    validateBrokerInstanceExports(brokerEx, config);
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
          shellFailure('MULTI_ACTOR_WASM_UNSUPPORTED', 'actor runtime lacks isolated per-actor exports');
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

pub(super) const CONFIG: &str = r#"
  const snapshotInlineBytes = (v) => {
    if (v instanceof Uint8Array || v instanceof ArrayBuffer) {
      return copyIntoPrivateUint8Array(v);
    }
    if (v && typeof v === 'object' && !(v instanceof WebAssembly.Module)) {
      const out = Object.create(null);
      for (const k of Object.keys(v)) {
        const entry = v[k];
        out[k] = (entry instanceof Uint8Array || entry instanceof ArrayBuffer)
          ? copyIntoPrivateUint8Array(entry)
          : entry;
      }
      return out;
    }
    return v;
  };
  let snapHostBrokerWasm = hostEnv ? snapshotInlineBytes(hostEnv.brokerWasm) : undefined;
  let snapHostActorWasm = hostEnv ? snapshotInlineBytes(hostEnv.actorWasm) : undefined;
  const baseFetch = (hostEnv.transport && typeof hostEnv.transport.fetch === 'function')
    ? hostEnv.transport.fetch.bind(hostEnv.transport)
    : snapshottedFetch;
  const hostCredentialsInput = Object.prototype.hasOwnProperty.call(hostEnv, 'credentials')
    ? hostEnv.credentials
    : null;
  const hostGetCredentials = typeof hostEnv.getCredentials === 'function'
    ? hostEnv.getCredentials.bind(hostEnv)
    : null;

  const docDataset = (typeof document !== 'undefined' && document.documentElement && document.documentElement.dataset)
    ? document.documentElement.dataset
    : null;
  const rawConfigSrc = hostEnv.config || hostEnv.manifest;
  const preConfigObj = (rawConfigSrc && typeof rawConfigSrc === 'object') ? rawConfigSrc : null;
  const preAllowedAssetOrigins = collectAllowedAssetOrigins(hostEnv, preConfigObj);
  const rawExplicitAssetBase = hostEnv.assetBase
    ?? (docDataset && docDataset.wodgetAssetBase ? docDataset.wodgetAssetBase : null);
  const initialAssetBase = rawExplicitAssetBase
    ? validateAssetBase(rawExplicitAssetBase, preAllowedAssetOrigins)
    : null;
  const defaultConfigBase = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  const configSrc = typeof rawConfigSrc === 'string'
    ? resolveResourceUrl(rawConfigSrc, initialAssetBase || defaultConfigBase, preAllowedAssetOrigins)
    : rawConfigSrc;
  const config = await loadConfig(configSrc, baseFetch, initialAssetBase ? initialAssetBase.href : undefined);
  if (config.host_abi_version !== requiredHostAbi) throw Error('HOST_ABI_MISMATCH');
  const allowedAssetOrigins = collectAllowedAssetOrigins(hostEnv, config);
  const allowedImageOrigins = collectAllowedImageOrigins(allowedAssetOrigins, config);
  const rawAppBase = hostEnv.applicationBase
    ?? (docDataset && docDataset.appBase ? docDataset.appBase : null)
    ?? (config && config.base_path)
    ?? '/';
  const applicationBase = validateApplicationBase(rawAppBase);
  const assetBase = rawExplicitAssetBase
    ? validateAssetBase(rawExplicitAssetBase, allowedAssetOrigins)
    : (typeof rawConfigSrc === 'string'
      ? validateAssetBase(new URL('.', new URL(configSrc, defaultConfigBase)).href, allowedAssetOrigins)
      : validateAssetBase(applicationBase, allowedAssetOrigins));
  const valueProfile = config.value_profile ?? 'bounded';
  const runtimeRefs = config.runtime || {};
  const lookupArtifactEntry = (ref) => {
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return null;
    if (Object.prototype.hasOwnProperty.call(config.artifacts, ref)) {
      return config.artifacts[ref];
    }
    const cleaned = ref.replace(/^\.\//, '');
    if (Object.prototype.hasOwnProperty.call(config.artifacts, cleaned)) {
      return config.artifacts[cleaned];
    }
    return null;
  };
  const lookupRuntimeArtifactEntry = (ref) => {
    const direct = lookupArtifactEntry(ref);
    if (direct) return direct;
    if (typeof ref !== 'string' || !config.artifacts || typeof config.artifacts !== 'object') return null;
    const cleaned = ref.replace(/^\.\//, '');
    const baseName = cleaned.split('/').pop();
    if (baseName && Object.prototype.hasOwnProperty.call(config.artifacts, baseName)) {
      return config.artifacts[baseName];
    }
    return null;
  };
  const resolveRuntimePin = (manifestRef, role, required) => {
    const errCode = role === 'broker' ? 'BROKER_MODULE_DIGEST_MISMATCH' : 'ACTOR_MODULE_DIGEST_MISMATCH';
    const entry = lookupRuntimeArtifactEntry(manifestRef);
    let sha256 = null;
    let bytes = null;
    if (entry && typeof entry === 'object') {
      if (entry.sha256 !== undefined && entry.sha256 !== null) {
        if (typeof entry.sha256 !== 'string' || !SHA256_HEX_RE.test(entry.sha256)) {
          const err = new Error(`${errCode}: invalid ${role} sha256 in manifest.artifacts for ${manifestRef}`);
          err.code = errCode;
          throw err;
        }
        sha256 = entry.sha256;
      }
      if (entry.bytes !== undefined && entry.bytes !== null) {
        if (!Number.isInteger(entry.bytes) || entry.bytes <= 0) {
          const err = new Error(`${errCode}: invalid ${role} byte length in manifest.artifacts for ${manifestRef}`);
          err.code = errCode;
          throw err;
        }
        bytes = entry.bytes;
      }
    }
    if (required && (!sha256 || bytes === null)) {
      const err = new Error(`${errCode}: missing ${role} sha256/bytes pin in manifest.artifacts for ${manifestRef}`);
      err.code = errCode;
      throw err;
    }
    return { sha256, bytes };
  };
  const isSsrHydrateMount = Boolean(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true');
  const requireHydrationSurface = Boolean(
    isSsrHydrateMount
    && config.dom_shell_features
    && config.dom_shell_features.has_hydration === true
  );
  const inlineObjIds = new WeakMap();
  let nextInlineObjId = 0;
  const inlineObjId = (obj) => {
    let id = inlineObjIds.get(obj);
    if (id === undefined) {
      id = ++nextInlineObjId;
      inlineObjIds.set(obj, id);
    }
    return id;
  };
  const validateWirBytes = (bytes) => {
    if (!bytes) return;
    // The operator manifest and actor program must select the same value policy.
    if (bytes.byteLength < 8) {
      throw new Error('WIR header truncated');
    }
    const wirHeader = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const wirVersion = wirHeader.getUint32(4, true);
    const hasProfileByte = wirVersion === 6 || wirVersion === 8 || wirVersion === 9 || wirVersion >= 10;
    if (hasProfileByte && bytes.byteLength < 9) {
      throw new Error(`WIR v${wirVersion} profile header truncated`);
    }
    const profileTag = hasProfileByte ? wirHeader.getUint8(8) : 0;
    const wirValueProfile = profileTag === 0 ? 'bounded' : profileTag === 1 ? 'complete' : null;
    if (!wirValueProfile || wirValueProfile !== valueProfile) {
      throw new Error('WIR value profile differs from manifest');
    }
  };
"#;
// WHST has one loader contract. Plan all sources, including overrides, before
// starting any fetch. Only immutable inputs with matching pins can share work.
pub(super) const PINNED: &str = r#"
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
"#;

pub(super) const VALIDATE_PINNED: &str = r#"
  function validateInstances() {
    validateBrokerInstanceExports(brokerEx, config);
    validateIsolatedBrokerExports(brokerEx);
    for (const slot of actorSlots) {
      slot.capFlags = validateActorInstanceExports(slot.ex, {
        label:slot.name, requiredCapabilities:slot.requiredCapabilities, needsWir:slot.needsWir,
        requireHydration:requireHydrationSurface, requireIsolated:true,
        validateIsolated:validateIsolatedActorExports, requireCapsExport:true,
      });
    }
    actorEx = actorSlots[0].ex;
    aMem = actorSlots[0].mem;
    capFlags = actorSlots.reduce((acc, s) => (acc & s.capFlags) >>> 0, 0xffffffff);
    if (!actorSlots.every(s => typeof s.ex.actor_hydrate === 'function')) capFlags &= ~CAP_HYDRATE;
  }
  await instantiateModules();
  validateInstances();
"#;

pub(super) const BIND_PINNED: &str = r#"
  function loadActorSlotProgram(slot) {
    if (!(slot.capFlags & CAP_NEEDS_WIR)) return;
    if (!slot.wirBytes) throw Error('missing actor slice');
    if (callWasm(slot.ex, 'actor', 'actor_load_program', slot.wirBytes).rc < 0)
      throw Error('actor_load_program failed');
    const name = enc.encode(slot.name);
    const p = slot.ex.actor_input_ptr(name.length) >>> 0;
    if (!p) throw Object.assign(Error('CAP_INPUT_BUDGET_EXCEEDED: actor name'), {code:'budget'});
    new Uint8Array(slot.ex.memory.buffer, p, name.length).set(name);
    const rc = slot.ex.actor_bind_isolated_actor(slot.idx, name.length);
    if (rc !== 0)
      shellFailure('ACTOR_SLICE_BINDING_MISMATCH', 'actor_bind_isolated_actor failed for actor ' + slot.idx + ' with rc=' + rc);
  }
"#;

  function planActors() {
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


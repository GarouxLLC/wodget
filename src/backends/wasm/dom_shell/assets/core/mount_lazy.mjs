
  // ---- Lazy Content-Pinned Rich Host-View & Drag Adapter Loader ----
  const LAZY_ADAPTER_FEATURES = Object.freeze({
    document_editor: 'has_document_editor',
    canvas_points: 'has_canvas',
    canvas_board: 'has_canvas_board',
    force_graph: 'has_force_graph',
    tile_map: 'has_tile_map',
    drag: 'has_drag',
  });
  const lazyAdapterPromises = new Map();
  const lazyAdapterRetrySeq = new Map();
  const pendingAdapterLoads = new Set();
  let mountAdapterError = null;
  function trackAdapterLoad(p) {
    pendingAdapterLoads.add(p);
    p.then(
      () => { pendingAdapterLoads.delete(p); },
      (err) => {
        pendingAdapterLoads.delete(p);
        if (!mountCommitted && mountAdapterError === null) mountAdapterError = err;
      },
    );
    return p;
  }
  async function waitForPendingAdapters() {
    if (mountAdapterError !== null) {
      const err = mountAdapterError;
      mountAdapterError = null;
      throw err;
    }
    while (pendingAdapterLoads.size > 0) {
      await Promise.all(Array.from(pendingAdapterLoads));
    }
    if (mountAdapterError !== null) {
      const err = mountAdapterError;
      mountAdapterError = null;
      throw err;
    }
  }
  function loadSriModuleScript(adapterKey, adapterUrl, expectedSha256) {
    const cacheKey = `${adapterUrl}#sha256:${expectedSha256}`;
    if (verifiedSriAdapterCache.has(cacheKey)) {
      return Promise.resolve(verifiedSriAdapterCache.get(cacheKey));
    }
    const run = async () => {
      if (verifiedSriAdapterCache.has(cacheKey)) {
        return verifiedSriAdapterCache.get(cacheKey);
      }
      if (typeof document === 'undefined' || !document.createElement) {
        throw new Error(`ADAPTER_LOAD_FAILED: browser DOM unavailable for SRI module script ${adapterKey}`);
      }
      const attempt = lazyAdapterRetrySeq.get(adapterKey) || 0;
      const scriptUrl = attempt > 0 ? `${adapterUrl}#wodget-retry=${attempt}` : adapterUrl;
      const sri = sha256HexToSri(expectedSha256);
      return await new Promise((resolve, reject) => {
        let registered = null;
        let settled = false;
        const prevReg = globalThis[LAZY_ADAPTER_REG_SYM];
        globalThis[LAZY_ADAPTER_REG_SYM] = (k, exportsObj) => {
          if (k === adapterKey && exportsObj && typeof exportsObj === 'object') {
            registered = Object.freeze({ ...exportsObj });
          }
        };
        const script = document.createElement('script');
        script.type = 'module';
        script.src = scriptUrl;
        script.integrity = sri;
        script.crossOrigin = 'anonymous';
        const cleanup = () => {
          script.onload = null;
          script.onerror = null;
          try { script.remove(); } catch {}
          if (prevReg === undefined) {
            try { delete globalThis[LAZY_ADAPTER_REG_SYM]; } catch { globalThis[LAZY_ADAPTER_REG_SYM] = undefined; }
          } else {
            globalThis[LAZY_ADAPTER_REG_SYM] = prevReg;
          }
        };
        script.onload = () => {
          if (settled) return;
          settled = true;
          cleanup();
          if (!registered) {
            lazyAdapterRetrySeq.set(adapterKey, attempt + 1);
            stats.digestRejections += 1;
            reject(new Error(`ADAPTER_DIGEST_MISMATCH: ${adapterKey} did not register verified exports`));
            return;
          }
          verifiedSriAdapterCache.set(cacheKey, registered);
          resolve(registered);
        };
        script.onerror = () => {
          if (settled) return;
          settled = true;
          cleanup();
          lazyAdapterRetrySeq.set(adapterKey, attempt + 1);
          let httpStatus = 0;
          try {
            if (typeof performance !== 'undefined' && typeof performance.getEntriesByName === 'function') {
              const entries = performance.getEntriesByName(scriptUrl);
              const last = entries && entries.length ? entries[entries.length - 1] : null;
              if (last && typeof last.responseStatus === 'number') httpStatus = last.responseStatus;
            }
          } catch {}
          if (httpStatus >= 400) {
            reject(new Error(`ADAPTER_LOAD_FAILED: HTTP ${httpStatus} loading ${adapterKey}`));
            return;
          }
          stats.digestRejections += 1;
          reject(new Error(`ADAPTER_DIGEST_MISMATCH: ${adapterKey}`));
        };
        const parent = document.head || document.documentElement;
        if (!parent) {
          settled = true;
          cleanup();
          reject(new Error(`ADAPTER_LOAD_FAILED: document head unavailable for ${adapterKey}`));
          return;
        }
        parent.appendChild(script);
      });
    };
    const queued = sriScriptLoadQueue.then(run, run);
    sriScriptLoadQueue = queued.then(() => {}, () => {});
    return queued;
  }
  function loadLazyAdapter(adapterKey) {
    const expectedFeature = Object.prototype.hasOwnProperty.call(LAZY_ADAPTER_FEATURES, adapterKey)
      ? LAZY_ADAPTER_FEATURES[adapterKey]
      : null;
    if (!expectedFeature) {
      return Promise.reject(new Error(`ADAPTER_UNDECLARED: unknown lazy adapter ${adapterKey}`));
    }
    if (!config.dom_shell_features || config.dom_shell_features[expectedFeature] !== true) {
      return Promise.reject(new Error(`ADAPTER_UNDECLARED: feature ${expectedFeature} not enabled in manifest.dom_shell_features`));
    }
    if (lazyAdapterPromises.has(adapterKey)) return lazyAdapterPromises.get(adapterKey);
    const adaptersMap = runtimeRefs && runtimeRefs.adapters && typeof runtimeRefs.adapters === 'object'
      ? runtimeRefs.adapters
      : null;
    const ref = adaptersMap && Object.prototype.hasOwnProperty.call(adaptersMap, adapterKey)
      ? adaptersMap[adapterKey]
      : null;
    if (!ref || typeof ref !== 'object' || typeof ref.module !== 'string' || !ref.module
        || ref.feature !== expectedFeature
        || !Number.isInteger(ref.bytes) || ref.bytes <= 0
        || typeof ref.sha256 !== 'string' || !SHA256_HEX_RE.test(ref.sha256)) {
      return Promise.reject(new Error(`ADAPTER_MANIFEST_INVALID: invalid manifest.runtime.adapters entry for ${adapterKey}`));
    }
    const art = lookupArtifactEntry(ref.module);
    if (art && (art.sha256 !== ref.sha256 || art.bytes !== ref.bytes)) {
      return Promise.reject(new Error(`ADAPTER_DIGEST_MISMATCH: manifest.artifacts disagrees with manifest.runtime.adapters for ${adapterKey}`));
    }
    const cleanRel = ref.module.replace(/^\.\//, '');
    const hostAdapters = hostEnv && hostEnv.adapterModules && typeof hostEnv.adapterModules === 'object'
      ? hostEnv.adapterModules
      : null;
    const hostEntry = hostAdapters
      ? (Object.prototype.hasOwnProperty.call(hostAdapters, cleanRel)
          ? hostAdapters[cleanRel]
          : (Object.prototype.hasOwnProperty.call(hostAdapters, ref.module)
              ? hostAdapters[ref.module]
              : (Object.prototype.hasOwnProperty.call(hostAdapters, adapterKey) ? hostAdapters[adapterKey] : null)))
      : null;
    const promise = (async () => {
      const useHost = Boolean(hostEntry && typeof hostEntry === 'object' && typeof hostEntry.load === 'function');
      let mod;
      if (useHost) {
        const rawBytes = typeof hostEntry.source === 'string'
          ? enc.encode(hostEntry.source)
          : (hostEntry.bytes instanceof Uint8Array ? copyIntoPrivateUint8Array(hostEntry.bytes) : null);
        if (!rawBytes || rawBytes.byteLength !== ref.bytes || (await sha256Hex(rawBytes)) !== ref.sha256) {
          stats.digestRejections += 1;
          throw new Error(`ADAPTER_DIGEST_MISMATCH: ${adapterKey}`);
        }
        mod = await hostEntry.load(rawBytes.slice());
      } else {
        const adapterUrl = resolveResourceUrl(ref.module, assetBase, allowedAssetOrigins);
        mod = await loadSriModuleScript(adapterKey, adapterUrl, ref.sha256);
      }
      stats.lazyAdaptersLoaded += 1;
      return mod;
    })();
    const guarded = promise.catch((err) => {
      lazyAdapterPromises.delete(adapterKey);
      recordError('adapter_load_failed', String(err && err.message || err));
      throw err;
    });
    lazyAdapterPromises.set(adapterKey, guarded);
    return guarded;
  }

  let dragAdapter = null;
  let dragAdapterLoading = false;
  const pendingDragBindings = [];
  function cancelDragSession() {
    if (dragAdapter && typeof dragAdapter.cancelDragSession === 'function') {
      dragAdapter.cancelDragSession();
    }
  }
  function cancelDragForActor(actorIdx) {
    if (dragAdapter && typeof dragAdapter.cancelForActor === 'function') {
      dragAdapter.cancelForActor(actorIdx);
    }
  }
  function dispatchDragDrop(srcId, tgtId, actorIdx = null) {
    cancelDragSession();
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const ex = getActorExports(actorIdx);
    if (!ex) return;
    const w = new BW(16);
    w.u8(1); w.u32(srcId); w.u32(tgtId);
    try {
      const r = callWasm(ex, 'actor', 'actor_dispatch_event', w.out());
      stats.eventCount += 1;
      if (r.rc >= 0) applyFrame(r.out, null, false, isPerActor ? actorIdx : null);
    } catch (err) {
      if (isPerActor && actorIdx !== null && actorIdx !== undefined) {
        isolateActorFault(actorIdx, 'actor_dispatch_event', String(err && err.message || err));
      } else {
        throw err;
      }
    }
  }
  function bindDrag(el, id) {
    if (!config.dom_shell_features || config.dom_shell_features.has_drag !== true) return;
    if (el._dragBound) return;
    if (isHydrationGateBlocked()) {
      stageAuxBinding('drag', nodeActorIdx(el), id, el, (targetEl) => bindDrag(targetEl, id));
      return;
    }
    if (dragAdapter) {
      dragAdapter.bindDrag(el, id);
      return;
    }
    pendingDragBindings.push([el, id]);
    if (!dragAdapterLoading) {
      dragAdapterLoading = true;
      const p = loadLazyAdapter('drag').then((mod) => {
        dragAdapterLoading = false;
        if (stats.disposed) {
          pendingDragBindings.length = 0;
          return;
        }
        if (!mod || typeof mod.createDragAdapter !== 'function') {
          const expErr = new Error('ADAPTER_INVALID_EXPORT: drag missing createDragAdapter');
          recordError('adapter_mount_failed', expErr.message);
          throw expErr;
        }
        try {
          dragAdapter = mod.createDragAdapter({
            stats,
            shellDomAbort,
            isBlocked: () => stats.disposed || strictHydrationHold || isHydrationGateBlocked(),
            nodeActorIdx,
            findContainingActorRoot,
            actorNodesMap,
            actorRoots,
            isActiveActorRoot,
            stageAuxBinding,
            dispatchDragDrop,
          });
        } catch (initErr) {
          recordError('adapter_mount_failed', String(initErr && initErr.message || initErr));
          throw initErr;
        }
        const queued = pendingDragBindings.splice(0, pendingDragBindings.length);
        for (const [qEl, qId] of queued) {
          if (!stats.disposed && qEl && qEl.isConnected && !qEl._dragBound) dragAdapter.bindDrag(qEl, qId);
        }
      }).catch((err) => {
        dragAdapterLoading = false;
        stats.adapterLoadFailures += 1;
        for (let i = pendingDragBindings.length - 1; i >= 0; i--) {
          const entry = pendingDragBindings[i];
          if (!entry || !entry[0] || !entry[0].isConnected) pendingDragBindings.splice(i, 1);
        }
        throw err;
      });
      trackAdapterLoad(p);
    }
  }

  function mountLazyHostView(el, adapterKey, cfg, getLid, dispatchJsonEvent) {
    let real = null;
    let disposed = false;
    let loadState = 'idle';
    let hasPending = false;
    let pendingScene = null;
    function startLoad() {
      if (disposed || stats.disposed || loadState === 'loading' || loadState === 'ready') return;
      loadState = 'loading';
      if (el && el.dataset) {
        el.dataset.wodgetAdapterState = 'loading';
        delete el.dataset.wodgetAdapterError;
      }
      const loadPromise = loadLazyAdapter(adapterKey).then((mod) => {
        if (disposed || stats.disposed) return;
        if (!mod || typeof mod.mountAdapter !== 'function') {
          const expErr = new Error(`ADAPTER_INVALID_EXPORT: ${adapterKey} missing mountAdapter`);
          recordError('adapter_mount_failed', expErr.message);
          throw expErr;
        }
        try {
          real = mod.mountAdapter(el, { cfg, getLid, dispatchJsonEvent, recordError, stats });
        } catch (mountErr) {
          recordError('adapter_mount_failed', String(mountErr && mountErr.message || mountErr));
          throw mountErr;
        }
        loadState = 'ready';
        if (el && el.dataset) {
          el.dataset.wodgetAdapterState = 'ready';
          delete el.dataset.wodgetAdapterError;
        }
        if (hasPending && real && typeof real.update === 'function') {
          const scene = pendingScene;
          pendingScene = null;
          hasPending = false;
          try {
            real.update(scene);
          } catch (updErr) {
            recordError('adapter_update_failed', String(updErr && updErr.message || updErr));
            throw updErr;
          }
        }
      }).catch((err) => {
        loadState = 'failed';
        stats.adapterLoadFailures += 1;
        const msg = String(err && err.message || err);
        if (!disposed && el && el.dataset) {
          el.dataset.wodgetAdapterState = 'error';
          el.dataset.wodgetAdapterError = msg;
        }
        throw err;
      });
      trackAdapterLoad(loadPromise);
    }
    startLoad();
    return {
      update(scene) {
        if (disposed) return;
        if (loadState === 'ready' && real && typeof real.update === 'function') {
          real.update(scene);
        } else {
          hasPending = true;
          pendingScene = scene;
          if (loadState === 'failed' || loadState === 'idle') {
            startLoad();
          }
        }
      },
      dispose() {
        disposed = true;
        loadState = 'disposed';
        hasPending = false;
        pendingScene = null;
        if (el && el.dataset) {
          delete el.dataset.wodgetAdapterState;
          delete el.dataset.wodgetAdapterError;
        }
        if (real && typeof real.dispose === 'function') {
          try { real.dispose(); } catch {}
        }
        real = null;
      },
    };
  }

  function releaseAdapters(){
    try { cancelDragSession(); } catch {}
    dragAdapter = null;
    dragAdapterLoading = false;
    pendingDragBindings.length = 0;
    lazyAdapterPromises.clear();
    lazyAdapterRetrySeq.clear();
    pendingAdapterLoads.clear();
    mountAdapterError = null;
  }

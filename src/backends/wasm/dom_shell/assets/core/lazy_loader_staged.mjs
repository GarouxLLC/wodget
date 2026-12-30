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
      const attempt=lazyAdapterRetrySeq.get(adapterKey);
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
            reject(Object.assign(Error('missing adapter registration'),{adapterStatus:0}));
            return;
          }
          verifiedSriAdapterCache.set(cacheKey, registered);
          resolve(registered);
        };
        script.onerror = () => {
          if (settled) return;
          settled = true;
          cleanup();
          let httpStatus = 0;
          try {
            if (typeof performance !== 'undefined' && typeof performance.getEntriesByName === 'function') {
              const entries = performance.getEntriesByName(scriptUrl);
              const last = entries && entries.length ? entries[entries.length - 1] : null;
              if (last && typeof last.responseStatus === 'number') httpStatus = last.responseStatus;
            }
          } catch {}
          reject(Object.assign(Error('adapter script failed'),{adapterStatus:httpStatus}));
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
    if(lazyAdapterPromises.has(adapterKey))return lazyAdapterPromises.get(adapterKey);
    const feature=Object.hasOwn(LAZY_ADAPTER_FEATURES,adapterKey)?LAZY_ADAPTER_FEATURES[adapterKey]:null;
    const ref=runtimeRefs.adapters?.[adapterKey],artifact=lookupArtifactEntry(ref?.module);
    const request=decide('adapter.open',{key:adapterKey,feature,ref,artifact,enabled:config.dom_shell_features?.[feature]===true});
    if(request.error)return Promise.reject(Error(request.error+': '+request.message+' '+adapterKey));
    const {attempt}=request;
    lazyAdapterRetrySeq.set(adapterKey,attempt);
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
      if(!hostStep||stats.disposed||!decide('adapter.loaded',{key:adapterKey,attempt}))throw Error('stale adapter');
      stats.lazyAdaptersLoaded++;
      return mod;
    })();
    const guarded=promise.catch(err=>{
      lazyAdapterPromises.delete(adapterKey);
      if(hostStep&&!stats.disposed){
        const code=decide('adapter.failed',{key:adapterKey,attempt,status:err.adapterStatus});
        if(code==='ADAPTER_DIGEST_MISMATCH')stats.digestRejections++;
        if(code){
          const detail=code==='ADAPTER_LOAD_FAILED'&&err.adapterStatus
            ? 'HTTP '+err.adapterStatus+' loading '+adapterKey
            : adapterKey;
          err=Error(code+': '+detail);
        }
      }
      recordError('adapter_load_failed', String(err && err.message || err));
      throw err;
    });
    lazyAdapterPromises.set(adapterKey, guarded);
    return guarded;
  }


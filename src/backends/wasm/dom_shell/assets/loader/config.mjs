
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

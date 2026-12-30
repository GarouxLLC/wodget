  // The authority rows and the adapters used later must describe the same
  // manifest, even when the caller supplies a mutable object.
  const manifestInput = configSrc && typeof configSrc === 'object'
    ? configSrc : await loadConfig(configSrc, baseFetch, initialAssetBase ? initialAssetBase.href : undefined);
  const config = structuredClone(manifestInput);

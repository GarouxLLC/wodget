  // The authority rows and the adapters used later must describe the same
  // manifest, even when the caller supplies a mutable object.
  const manifestInput = configSrc && typeof configSrc === 'object'
    ? configSrc : await loadConfig(configSrc, baseFetch, initialAssetBase ? initialAssetBase.href : undefined);
  const config = { ...manifestInput };
  const { host_ops, actor_host_ops } = structuredClone({
    host_ops:config.host_ops, actor_host_ops:config.actor_host_ops
  });
  config.host_ops=host_ops;
  config.actor_host_ops=actor_host_ops;

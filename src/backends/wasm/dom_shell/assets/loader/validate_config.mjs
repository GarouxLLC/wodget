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

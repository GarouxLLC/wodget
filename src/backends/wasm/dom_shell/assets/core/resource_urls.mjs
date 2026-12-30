function resolveResourceUrl(src, base, allowedOrigins = null) {
  if (typeof src !== 'string') return src;
  const checkPath = src.startsWith('./') ? src.slice(2) : src;
  if (hasUnsafeBasePath(checkPath)) {
    throw new Error('INVALID_RESOURCE_URL: unsafe or malformed resource URL');
  }
  let parsed;
  try {
    parsed = new URL(src, base);
  } catch {
    throw new Error('INVALID_RESOURCE_URL: malformed resource URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_RESOURCE_URL: disallowed resource URL scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_RESOURCE_URL: userinfo not permitted in resource URL');
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_RESOURCE_URL: query or hash not permitted in resource URL');
  }
  if (allowedOrigins && !allowedOrigins.has(parsed.origin)) {
    throw new Error(`INVALID_RESOURCE_URL: unauthorized resource origin ${parsed.origin}`);
  }
  return parsed.href;
}

function hasUnsafeBasePath(raw) {
  if (typeof raw !== 'string' || !raw) return true;
  if (/[\u0000-\u0020\u007f\\?#]/.test(raw) || raw.startsWith('//')) return true;
  if (/%(?![0-9a-fA-F]{2})/.test(raw) || /%(?:[01][0-9a-f]|20|23|25|2e|2f|3f|5c|7f)/i.test(raw)) return true;
  let pathPart = raw;
  const schemeMatch = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.exec(raw);
  if (schemeMatch) {
    const scheme = schemeMatch[0].toLowerCase();
    if (scheme !== 'http://' && scheme !== 'https://') return true;
    const slashIdx = raw.indexOf('/', schemeMatch[0].length);
    const rawAuthority = slashIdx === -1
      ? raw.slice(schemeMatch[0].length)
      : raw.slice(schemeMatch[0].length, slashIdx);
    if (rawAuthority.includes('@')) return true;
    pathPart = slashIdx === -1 ? '/' : raw.slice(slashIdx);
  } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) {
    return true;
  }
  for (const seg of pathPart.split('/')) {
    if (seg === '.' || seg === '..') return true;
  }
  return false;
}

function collectAllowedAssetOrigins(hostEnv, config) {
  const allowed = new Set();
  if (typeof location === 'undefined') {
    allowed.add('http://localhost');
  } else if (location.origin && location.origin !== 'null') {
    allowed.add(location.origin);
  }
  const addOrigin = (raw) => {
    if (typeof raw !== 'string' || !raw) return;
    try {
      const parsed = new URL(raw);
      if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
        allowed.add(parsed.origin);
      }
    } catch {}
  };
  if (hostEnv && Array.isArray(hostEnv.allowedAssetOrigins)) {
    for (const o of hostEnv.allowedAssetOrigins) addOrigin(o);
  }
  if (config && typeof config === 'object') {
    if (config.origins && typeof config.origins === 'object') {
      for (const o of Object.keys(config.origins)) addOrigin(o);
    }
  }
  return allowed;
}

function collectAllowedImageOrigins(allowedAssetOrigins, config) {
  const allowed = new Set(allowedAssetOrigins);
  if (config && typeof config === 'object' && Array.isArray(config.img_origins)) {
    for (const raw of config.img_origins) {
      if (typeof raw !== 'string' || !raw) continue;
      try {
        const parsed = new URL(raw);
        if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
          allowed.add(parsed.origin);
        }
      } catch {}
    }
  }
  return allowed;
}

function validateApplicationBase(raw) {
  if (raw === null || raw === undefined || raw === '') return '/';
  if (hasUnsafeBasePath(raw)) {
    throw new Error('INVALID_APPLICATION_BASE: unsafe or malformed applicationBase');
  }
  const isAbsUrl = /^https?:\/\//i.test(raw);
  if (!isAbsUrl && !raw.startsWith('/')) {
    throw new Error('INVALID_APPLICATION_BASE: applicationBase must be an absolute path or same-origin URL');
  }
  const baseHref = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  let parsed;
  try {
    parsed = new URL(raw, baseHref);
  } catch {
    throw new Error('INVALID_APPLICATION_BASE: malformed applicationBase URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_APPLICATION_BASE: disallowed applicationBase scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_APPLICATION_BASE: userinfo not permitted in applicationBase');
  }
  if (typeof location !== 'undefined' && location.origin === 'null' && /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(raw)) {
    throw new Error(`INVALID_APPLICATION_BASE: cross-origin applicationBase ${parsed.origin} rejected under opaque origin`);
  }
  if (typeof location !== 'undefined' && location.origin && location.origin !== 'null' && parsed.origin !== location.origin) {
    throw new Error(`INVALID_APPLICATION_BASE: cross-origin applicationBase ${parsed.origin} rejected`);
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_APPLICATION_BASE: query or hash not permitted in applicationBase');
  }
  let p = parsed.pathname || '/';
  if (!p.startsWith('/')) p = '/' + p;
  if (!p.endsWith('/')) p += '/';
  return p;
}

function validateAssetBase(raw, allowedOrigins) {
  if (hasUnsafeBasePath(raw)) {
    throw new Error('INVALID_ASSET_BASE: unsafe or malformed assetBase');
  }
  const baseHref = typeof location !== 'undefined' ? location.href : 'http://localhost/';
  let parsed;
  try {
    parsed = new URL(raw, baseHref);
  } catch {
    throw new Error('INVALID_ASSET_BASE: malformed assetBase URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('INVALID_ASSET_BASE: disallowed assetBase scheme');
  }
  if (parsed.username || parsed.password) {
    throw new Error('INVALID_ASSET_BASE: userinfo not permitted in assetBase');
  }
  if (parsed.search || parsed.hash) {
    throw new Error('INVALID_ASSET_BASE: query or hash not permitted in assetBase');
  }
  if (allowedOrigins && !allowedOrigins.has(parsed.origin)) {
    throw new Error(`INVALID_ASSET_BASE: unauthorized asset origin ${parsed.origin}`);
  }
  if (!parsed.pathname.endsWith('/')) {
    parsed.pathname += '/';
  }
  return parsed;
}

async function loadBinaryResource(src, fetcher, cacheMode = 'no-store') {
  if (src instanceof Uint8Array) return src;
  if (src instanceof ArrayBuffer) return new Uint8Array(src);
  if (typeof src === 'string') {
    const resp = await fetcher(src, { cache: cacheMode, redirect: 'error' });
    if (!resp.ok) throw new Error(`failed to fetch ${src}: HTTP ${resp.status}`);
    return new Uint8Array(await resp.arrayBuffer());
  }
  throw new Error('invalid binary resource input');
}

function copyIntoPrivateUint8Array(rawBytes) {
  const copy = new Uint8Array(rawBytes.byteLength);
  // TypedArray.set needs a view. ArrayBuffer itself has no indexed elements.
  copy.set(rawBytes instanceof ArrayBuffer ? new Uint8Array(rawBytes) : rawBytes);
  return copy;
}

function hasExclusiveNativeBufferOwnership(src, fetcher, rawBytes) {
  return (
    typeof src === 'string'
    && fetcher === snapshottedFetch
    && rawBytes instanceof Uint8Array
    && rawBytes.byteOffset === 0
    && rawBytes.byteLength === rawBytes.buffer.byteLength
  );
}


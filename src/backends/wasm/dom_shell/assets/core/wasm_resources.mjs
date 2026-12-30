function makeWasiImports(getMem, allowedSet) {
  const fullWasi = {
    environ_get: () => 0,
    fd_write: () => 0,
    fd_close: () => 0,
    fd_seek: () => 0,
    proc_exit: (c) => { throw new Error(`wasm proc_exit(${c})`); },
    environ_sizes_get: (c, s) => {
      const d = new DataView(getMem().buffer);
      d.setUint32(c >>> 0, 0, true);
      d.setUint32(s >>> 0, 0, true);
      return 0;
    },
  };
  if (!allowedSet) return { wasi_snapshot_preview1: fullWasi };
  const filtered = {};
  for (const [name, fn] of Object.entries(fullWasi)) {
    if (allowedSet.has(`wasi_snapshot_preview1.${name}`) || allowedSet.has(`wasi_snapshot_preview1:${name}`)) {
      filtered[name] = fn;
    }
  }
  return Object.keys(filtered).length ? { wasi_snapshot_preview1: filtered } : {};
}

function callWasm(ex, pre, fn, payload) {
  const t0 = performance.now();
  if (payload && payload.length) {
    const p = ex[`${pre}_input_ptr`](payload.length) >>> 0;
    if (p === 0) {
      const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: ${pre}_input_ptr(${payload.length}) failed`);
      err.code = 'budget';
      throw err;
    }
    new Uint8Array(ex.memory.buffer, p, payload.length).set(payload);
  } else if (payload) {
    ex[`${pre}_input_ptr`](0);
  }
  const rc = payload ? ex[fn](payload.length) : ex[fn]();
  const op = ex[`${pre}_output_ptr`]() >>> 0;
  const ol = ex[`${pre}_output_len`]() >>> 0;
  const out = new Uint8Array(ol);
  if (ol) out.set(new Uint8Array(ex.memory.buffer, op, ol));
  return { rc, out, us: (performance.now() - t0) * 1000 };
}

function parseRangePlan(raw) {
  try {
    const p = JSON.parse(raw);
    if (p && typeof p.min === 'string' && typeof p.step === 'string' && Number.isInteger(p.scale) && Number.isInteger(p.last)) {
      return { min: BigInt(p.min), step: BigInt(p.step), scale: p.scale, last: p.last };
    }
  } catch {}
  return null;
}

function rangePoint(p, i) {
  return Number(String(p.min + p.step * BigInt(i)) + 'e-' + p.scale);
}

function rangeNearest(p, value) {
  if (!Number.isFinite(value)) return NaN;
  let low = 0, high = p.last;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (rangePoint(p, mid) < value) low = mid + 1;
    else high = mid;
  }
  const previous = Math.max(0, low - 1);
  const above = rangePoint(p, low);
  const below = rangePoint(p, previous);
  const midpoint = Number(String((2n * p.min + p.step * BigInt(low + previous)) * 5n) + 'e-' + (p.scale + 1));
  return value < midpoint ? below : above;
}

function snapRangeValue(el, rawVal) {
  const num = Number(rawVal);
  if (!Number.isFinite(num)) return NaN;
  if (el._rangePlan) return rangeNearest(el._rangePlan, num);
  const min = el.min !== '' && Number.isFinite(Number(el.min)) ? Number(el.min) : 0;
  const max = el.max !== '' && Number.isFinite(Number(el.max)) ? Number(el.max) : 100;
  const stepStr = el.step;
  if (stepStr === 'any') return Math.min(max, Math.max(min, num));
  const step = stepStr !== '' && Number.isFinite(Number(stepStr)) && Number(stepStr) > 0 ? Number(stepStr) : 1;
  const clamped = Math.min(max, Math.max(min, num));
  const steps = Math.round((clamped - min) / step);
  const snapped = min + steps * step;
  return Number(Math.min(max, Math.max(min, snapped)).toPrecision(12));
}

function nativeDateValid(kind, s) {
  if (typeof s !== 'string' || s.length > 64) return false;
  if (s === '') return true;
  const leap = (y) => y % 4 === 0 && (y % 100 !== 0 || y % 400 === 0);
  const date = (v) => {
    const m = /^([0-9]{4})-([0-9]{2})-([0-9]{2})$/.exec(v);
    if (!m) return false;
    const y = Number(m[1]), month = Number(m[2]), day = Number(m[3]);
    return y > 0 && month > 0 && month <= 12 && day > 0 && day <= [31, leap(y) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  };
  const time = (v) => {
    const m = /^([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.[0-9]{1,3})?)?$/.exec(v);
    return !!m && Number(m[1]) < 24 && Number(m[2]) < 60 && (m[3] === undefined || Number(m[3]) < 60);
  };
  if (kind === 'date') return date(s);
  if (kind === 'time') return time(s);
  if (kind === 'datetime-local') { const parts = s.split('T'); return parts.length === 2 && date(parts[0]) && time(parts[1]); }
  if (kind === 'month') { const m = /^([0-9]{4})-([0-9]{2})$/.exec(s); return !!m && Number(m[1]) > 0 && Number(m[2]) > 0 && Number(m[2]) <= 12; }
  if (kind === 'week') {
    const m = /^([0-9]{4})-W([0-9]{2})$/.exec(s);
    if (!m) return false;
    const year = Number(m[1]), y = year - 1;
    const weekday = (365 * y + Math.floor(y / 4) - Math.floor(y / 100) + Math.floor(y / 400)) % 7;
    return year > 0 && Number(m[2]) > 0 && Number(m[2]) <= 52 + Number(weekday === 3 || (weekday === 2 && leap(year)));
  }
  return false;
}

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


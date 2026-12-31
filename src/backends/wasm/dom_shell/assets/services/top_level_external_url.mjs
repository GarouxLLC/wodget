
function validateExternalUrl(cfg, value) {
  if (typeof value !== 'string' || enc.encode(value).length > 65536 || /[\u0000-\u0020\u007f\\]/.test(value)) {
    return null;
  }
  let url;
  try { url = new URL(value); } catch { return null; }
  const hosts = Array.isArray(cfg && cfg.hosts) ? cfg.hosts : [];
  if (url.protocol !== 'https:' || url.username || url.password || url.port || !hosts.includes(url.hostname)) {
    return null;
  }
  return url.href;
}

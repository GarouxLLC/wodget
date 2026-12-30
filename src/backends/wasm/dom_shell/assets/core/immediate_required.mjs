function parseRequiredCapabilities(raw, label) {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < 0 || raw > 0xffffffff) {
    incompatibleRuntime(`invalid required_capabilities (${String(raw)}) for ${label}`);
  }
  return raw >>> 0;
}

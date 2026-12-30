
function checkBrokerAbi(code, name, expected, actual, declared) {
  const broker = actual >>> 0;
  if (broker === expected && (declared === undefined || declared === null ||
      (Number.isInteger(declared) && (declared >>> 0) === expected))) return;
  const source = broker !== expected ? 'broker' : 'manifest';
  const value = broker !== expected ? broker : declared;
  const err = new Error(`${code}: ${source} ${name} ${String(value)} !== ${expected}`);
  err.code = 'RUNTIME_INCOMPATIBLE';
  throw err;
}

function parseRequiredCapabilities(raw, label) {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < 0 || raw > 0xffffffff) {
    incompatibleRuntime(`invalid required_capabilities (${String(raw)}) for ${label}`);
  }
  return raw >>> 0;
}

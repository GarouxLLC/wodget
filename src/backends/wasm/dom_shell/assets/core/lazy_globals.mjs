const LAZY_ADAPTER_REG_SYM = Symbol.for('wodget.lazyAdapterRegister.v1');
const verifiedSriAdapterCache = new Map();
let sriScriptLoadQueue = Promise.resolve();

function sha256HexToSri(hex) {
  const bytes = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  let b64 = '';
  for (let i = 0; i < 32; i += 3) {
    const a = bytes[i];
    const b = i + 1 < 32 ? bytes[i + 1] : 0;
    const c = i + 2 < 32 ? bytes[i + 2] : 0;
    const trip = (a << 16) | (b << 8) | c;
    b64 += alphabet[(trip >>> 18) & 63];
    b64 += alphabet[(trip >>> 12) & 63];
    b64 += i + 1 < 32 ? alphabet[(trip >>> 6) & 63] : '=';
    b64 += i + 2 < 32 ? alphabet[trip & 63] : '=';
  }
  return `sha256-${b64}`;
}

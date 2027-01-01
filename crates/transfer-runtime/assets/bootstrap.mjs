// Trusted deployment entry point. The browser checks integrity before evaluation.
const loaded = new Map();
export async function bootstrap(pins, module, image, root, render, url="/shell.mjs") {
  const record = JSON.parse(JSON.stringify(pins));
  for (const pin of [record.shell, record.csp]) {
    if (!Array.isArray(pin) || pin.length !== 32 ||
        !pin.every(v => Number.isInteger(v) && v >= 0 && v <= 255)) throw Error("TRANSFER_PIN");
  }

  const policies = document.querySelectorAll('meta[http-equiv="Content-Security-Policy" i]');
  const policy = policies[0];
  if (policies.length !== 1 || policy.parentNode !== document.head ||
      Array.from(document.scripts).some(script =>
        !(policy.compareDocumentPosition(script) & Node.DOCUMENT_POSITION_FOLLOWING))) {
    throw Error("TRANSFER_CSP");
  }
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(policy.content));
  if (!new Uint8Array(hash).every((b,i) => b === record.csp[i])) throw Error("TRANSFER_CSP");

  const integrity = "sha256-" + btoa(String.fromCharCode(...record.shell));
  const src = new URL(url, location.href);
  if (src.origin !== location.origin) throw Error("TRANSFER_ORIGIN");
  const key = src.href + " " + integrity;
  if (!loaded.has(key)) {
    loaded.set(key, new Promise((resolve, reject) => {
      const script = document.createElement("script");
      script.integrity = integrity;
      script.src = src.href;
      script.onload = () => resolve(script.installReviewedTransfer);
      script.onerror = () => reject(Error("TRANSFER_SHELL"));
      document.head.append(script);
    }));
  }
  const install = await loaded.get(key);
  return install(record, module, image, root, render);
}

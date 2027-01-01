// This factory is linked only into reviewed network packages.
(() => {
  async function read(response, limit) {
    if (!response.body) return "";
    const reader = response.body.getReader();
    const decode = new TextDecoder("utf-8", {fatal:true, ignoreBOM:true});
    let text = "";
    try {
      for (;;) {
        const {done, value} = await reader.read();
        if (done) return text + decode.decode();
        limit -= value.byteLength;
        if (limit < 0) return null;
        text += decode.decode(value, {stream:true});
      }
    } finally {
      reader.cancel().catch(() => {});
    }
  }

  document.currentScript.createTransport = function(files, reply) {
    let active;
    async function execute(request, signal) {
      try {
        const {url, method, credentials, headers, file, metadata, statuses, discard, limit} = request;
        const parsed = new URL(url);
        if (parsed.protocol !== "https:" || parsed.href !== url) return null;
        const body = file === null ? metadata : files[file];
        if (file !== null && !(body instanceof File)) return null;
        const response = await fetch(url, {
          method, credentials, headers, body, signal, mode:"cors", redirect:"error",
          referrerPolicy:"no-referrer", referrer:"", cache:"no-store", keepalive:false
        });
        const status = response.status;
        if (discard || !statuses.includes(status)) {
          response.body?.cancel().catch(() => {});
          return {status, body:discard ? "" : null};
        }
        return {status, body:await read(response, limit)};
      } catch {
        return null;
      }
    }
    return {
      issue(request, step) {
        if (active) throw Error("TRANSFER_BUSY");
        const controller = active = new AbortController();
        execute(request, controller.signal).then(result => {
          if (active !== controller) return;
          active = undefined;
          reply(step, result?.status ?? 0, result?.body ?? null);
        });
      },
      abort() {
        const controller = active;
        active = undefined;
        controller?.abort();
      }
    };
  };
})();

// Only linked in explicitly reviewed local packages. No network primitive.
(() => {
  document.currentScript.createLocal = function(files, reply) {
    const urls = new Map();
    let active;
    async function read(request, job) {
      const file = files[request.file];
      if (request.method !== "READ" || !(file instanceof File) ||
          file.size !== request.limit || file.size > 65536) return;
      const bytes = new Uint8Array(file.size);
      let offset = 0;
      const reader = job.reader = file.stream().getReader();
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (job !== active) return;
          if (done) return offset === bytes.length ? bytes : undefined;
          if (value.byteLength > bytes.length - offset) return;
          bytes.set(value, offset);
          offset += value.byteLength;
        }
      } finally {
        reader.cancel().catch(() => {});
      }
    }
    function revoke(serial) {
      const url = urls.get(serial);
      if (url) URL.revokeObjectURL(url);
      urls.delete(serial);
    }
    return {
      issue(request, step) {
        if (active) throw Error("TRANSFER_BUSY");
        const job = active = {};
        read(request, job).catch(() => undefined).then(bytes => {
          if (job !== active) return;
          active = undefined;
          reply(step, bytes);
        });
      },
      abort() {
        const job = active;
        active = undefined;
        job?.reader?.cancel().catch(() => {});
      },
      save({serial, name, text}) {
        if (!navigator.userActivation.isActive || urls.has(serial)) return false;
        const link = document.createElement("a");
        try {
          const blob = new Blob([text], {type:"text/plain;charset=utf-8"});
          const url = URL.createObjectURL(blob);
          urls.set(serial, url);
          link.href = url;
          link.download = name;
          link.hidden = true;
          document.body.append(link);
          link.click();
          return true;
        } catch {
          revoke(serial);
          return false;
        } finally {
          link.remove();
        }
      },
      revoke,
      close() {
        for (const serial of urls.keys()) revoke(serial);
      }
    };
  };
})();

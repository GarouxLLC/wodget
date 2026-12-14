// Runs one WASM-compiled Wodget program inside a sandboxed, opaque-origin frame.
// The parent sends the emitted HTML, stylesheet, manifest, dom-shell.mjs,
// app.wir bytes, and shared WASM runtime bytes once; the frame's own Content
// Security Policy blocks all network access and forbids dynamic JavaScript evaluation.
'use strict';
(function () {
  var used = false;

  function toUint8Array(value) {
    if (value instanceof Uint8Array) return value;
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    if (ArrayBuffer.isView(value)) {
      return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    }
    return null;
  }

  window.addEventListener('message', function (event) {
    var program = event.data;
    if (used || event.source !== window.parent || !program || program.kind !== 'wodget-program') {
      return;
    }
    var wirBytes = toUint8Array(program.wirBytes);
    var actorWasmBytes = toUint8Array(program.actorWasmBytes);
    var brokerWasmBytes = toUint8Array(program.brokerWasmBytes);
    if (
      program.target !== 'wasm' ||
      typeof program.html !== 'string' ||
      typeof program.css !== 'string' ||
      typeof program.domShellMjs !== 'string' ||
      !program.manifest ||
      typeof program.manifest !== 'object' ||
      !wirBytes ||
      !actorWasmBytes ||
      !brokerWasmBytes
    ) {
      return;
    }
    used = true;
    var parsed = new DOMParser().parseFromString(program.html, 'text/html');
    document.documentElement.lang = parsed.documentElement.lang || 'en';
    document.title = parsed.title || 'Preview';
    var style = document.createElement('style');
    style.textContent = program.css;
    document.head.appendChild(style);
    Array.prototype.slice.call(parsed.body.childNodes).forEach(function (node) {
      if (node.nodeName !== 'SCRIPT') {
        document.body.appendChild(document.adoptNode(node));
      }
    });
    var mountTarget = document.getElementById('app') || document.body;
    var blob = new Blob([program.domShellMjs], { type: 'text/javascript' });
    var blobUrl = URL.createObjectURL(blob);
    import(blobUrl)
      .then(function (shell) {
        URL.revokeObjectURL(blobUrl);
        blobUrl = null;
        if (!shell || typeof shell.mount !== 'function') {
          throw new Error('Compiled bundle did not export mount()');
        }
        return shell.mount(mountTarget, {
          manifest: program.manifest,
          assetBase: 'https://preview.invalid/',
          wir: wirBytes,
          actorWasm: actorWasmBytes,
          brokerWasm: brokerWasmBytes,
          disableAmbientFetch: true,
        });
      })
      .catch(function (error) {
        if (blobUrl) {
          URL.revokeObjectURL(blobUrl);
          blobUrl = null;
        }
        mountTarget.textContent =
          'Preview could not start: ' + (error && error.message ? error.message : String(error));
      });
  });
  window.parent.postMessage({ kind: 'wodget-preview-ready' }, '*');
})();

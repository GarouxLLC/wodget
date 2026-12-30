// Runs one WASM-compiled Wodget program inside a sandboxed, opaque-origin frame.
// The parent sends the emitted HTML, stylesheet, manifest, dom-shell.mjs,
// manifest-declared WIR slice(s), and shared WASM runtime bytes once; the
// frame's own Content Security Policy blocks all network access and forbids
// dynamic JavaScript evaluation.
'use strict';
(function () {
  var used = false;

  function toUint8Array(value) {
    if (typeof WebAssembly !== 'undefined' && value instanceof WebAssembly.Module) return null;
    if (value instanceof Uint8Array) return value;
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    if (ArrayBuffer.isView(value)) {
      return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    }
    return null;
  }

  function toUint8ArrayMap(obj) {
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null;
    var out = {};
    var keys = Object.keys(obj);
    for (var i = 0; i < keys.length; i += 1) {
      var key = keys[i];
      var bytes = toUint8Array(obj[key]);
      if (!bytes) return null;
      out[key] = bytes;
    }
    return out;
  }

  window.addEventListener('message', function (event) {
    var program = event.data;
    if (used || event.source !== window.parent || !program || program.kind !== 'wodget-program') {
      return;
    }
    var brokerWasmBytes = toUint8Array(program.brokerWasmBytes);
    if (
      program.target !== 'wasm' ||
      typeof program.html !== 'string' ||
      typeof program.css !== 'string' ||
      typeof program.domShellMjs !== 'string' ||
      !program.manifest ||
      typeof program.manifest !== 'object' ||
      !brokerWasmBytes
    ) {
      return;
    }
    var runtimeRefs =
      program.manifest.runtime && typeof program.manifest.runtime === 'object'
        ? program.manifest.runtime
        : {};
    var isPerActor =
      program.manifest.actor_isolation === 'per_actor' ||
      (program.manifest.actor_isolation == null &&
        Array.isArray(runtimeRefs.actor_modules) &&
        runtimeRefs.actor_modules.length > 0);
    var isNotApplicable = program.manifest.actor_isolation === 'not_applicable';

    var mountOptions = {
      manifest: program.manifest,
      assetBase: 'https://preview.invalid/',
      allowedAssetOrigins: ['https://preview.invalid'],
      brokerWasm: brokerWasmBytes,
      disableAmbientFetch: true,
    };
    if (program.adapterModules && typeof program.adapterModules === 'object') {
      var adapters = {};
      var adapterKeys = Object.keys(program.adapterModules);
      for (var ai = 0; ai < adapterKeys.length; ai += 1) {
        (function (key, src) {
          if (typeof src !== 'string') return;
          adapters[key] = {
            source: src,
            load: function (verifiedBytes) {
              var payload = verifiedBytes instanceof Uint8Array ? verifiedBytes : src;
              var modBlob = new Blob([payload], { type: 'text/javascript' });
              var modUrl = URL.createObjectURL(modBlob);
              return import(modUrl).finally(function () {
                URL.revokeObjectURL(modUrl);
              });
            },
          };
        })(adapterKeys[ai], program.adapterModules[adapterKeys[ai]]);
      }
      mountOptions.adapterModules = adapters;
    }

    if (isPerActor) {
      var actorWir = toUint8ArrayMap(program.actorWirBytes);
      var actorWasmMap = toUint8ArrayMap(program.actorWasmBytesByFile);
      var singleActorWasm = actorWasmMap ? null : toUint8Array(program.actorWasmBytes);
      if (
        !actorWir ||
        (!actorWasmMap && !singleActorWasm) ||
        (actorWasmMap && Object.keys(actorWasmMap).length === 0)
      ) {
        return;
      }
      mountOptions.actorWir = actorWir;
      mountOptions.actorWasm = actorWasmMap || singleActorWasm;
    } else if (isNotApplicable) {
      var naActorWasm = toUint8Array(program.actorWasmBytes);
      if (!naActorWasm) {
        return;
      }
      mountOptions.actorWasm = naActorWasm;
    } else {
      var wirBytes = toUint8Array(program.wirBytes);
      var actorWasmBytes = toUint8Array(program.actorWasmBytes);
      if (!wirBytes || !actorWasmBytes) {
        return;
      }
      mountOptions.wir = wirBytes;
      mountOptions.actorWasm = actorWasmBytes;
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
        return shell.mount(mountTarget, mountOptions);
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

// Runs one compiled Wodget program inside a sandboxed, opaque-origin frame.
// The parent sends the emitted index.html, stylesheet and scripts once; the
// frame's own Content Security Policy blocks all network access.
'use strict';
(function () {
  var used = false;
  window.addEventListener('message', function (event) {
    var program = event.data;
    if (used || event.source !== window.parent || !program || program.kind !== 'wodget-program') {
      return;
    }
    if (typeof program.html !== 'string' || typeof program.css !== 'string' || !Array.isArray(program.scripts)) {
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
    program.scripts.forEach(function (script) {
      if (typeof script === 'string') {
        (0, eval)(script);
      }
    });
  });
  window.parent.postMessage({ kind: 'wodget-preview-ready' }, '*');
})();

// Wodget HTML Streaming — CSP-Safe Swapper (ES Module).
// ZERO inline scripts, ZERO eval/Function, ZERO innerHTML.

const SLOT_ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
const preHydrateJournal = ensurePreHydrateJournal();
const rootAdmitters = new WeakMap();
const rootRejectionErrors = new WeakMap();
let globalAdmitter = null;

function getAdmitterForRoot(root) {
  if (root) {
    const fn = rootAdmitters.get(root);
    if (typeof fn === 'function') return fn;
  }
  return typeof globalAdmitter === 'function' ? globalAdmitter : null;
}

function resolveTargetRoot(prefix, rootEl) {
  if (prefix) {
    if (!SLOT_ID_RE.test(prefix)) return null;
    if (rootEl) {
      return (rootEl.dataset && rootEl.dataset.wodgetDomPrefix === prefix) ? rootEl : null;
    }
    return typeof document !== 'undefined'
      ? document.querySelector(`[data-wodget-dom-prefix="${prefix}"]`)
      : null;
  }
  if (rootEl) {
    if (
      rootEl.dataset &&
      rootEl.dataset.wodgetDomPrefix &&
      typeof document !== 'undefined' &&
      rootEl !== document.getElementById('app')
    ) {
      return null;
    }
    return rootEl;
  }
  return typeof document !== 'undefined'
    ? (document.getElementById('app') || document.querySelector('[data-wodget-ssr="true"]:not([data-wodget-dom-prefix])'))
    : null;
}

function findMatchingSentinel(slotId, prefix) {
  if (typeof document === 'undefined') return null;
  const sel = prefix
    ? `meta[data-wodget-swap-end="${slotId}"][data-wodget-prefix="${prefix}"]`
    : `meta[data-wodget-swap-end="${slotId}"]`;
  for (const meta of document.querySelectorAll(sel)) {
    if ((meta.getAttribute('data-wodget-prefix') || '') === prefix) return meta;
  }
  return null;
}

function findMatchingTemplate(slotId, prefix) {
  if (typeof document === 'undefined') return null;
  const sel = prefix
    ? `template[data-wodget-swap="${slotId}"][data-wodget-prefix="${prefix}"]`
    : `template[data-wodget-swap="${slotId}"]`;
  for (const tpl of document.querySelectorAll(sel)) {
    if ((tpl.getAttribute('data-wodget-prefix') || '') === prefix) return tpl;
  }
  return null;
}

function findTemplateForSentinel(meta, slotId, prefix) {
  const prev = meta.previousElementSibling;
  if (
    prev &&
    prev.tagName === 'TEMPLATE' &&
    prev.getAttribute('data-wodget-swap') === slotId &&
    (prev.getAttribute('data-wodget-prefix') || '') === prefix
  ) {
    return prev;
  }
  return findMatchingTemplate(slotId, prefix);
}

function hasSlotAncestorWithin(el, root) {
  let cur = el ? el.parentNode : null;
  while (cur && cur !== root) {
    if (cur.nodeType === 1 && cur.hasAttribute && cur.hasAttribute('data-wodget-slot')) {
      return true;
    }
    cur = cur.parentNode;
  }
  return false;
}

function findTopLevelSlot(root, slotId) {
  if (!root || typeof root.querySelectorAll !== 'function') return null;
  for (const cand of root.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
    if (hasSlotAncestorWithin(cand, root)) continue;
    return cand;
  }
  return null;
}

function applySwap(tpl, rootEl, sentinelMeta = null, throwOnReject = false) {
  const slotId = tpl.getAttribute('data-wodget-swap');
  if (!slotId || !SLOT_ID_RE.test(slotId)) return false;
  const prefix = tpl.getAttribute('data-wodget-prefix') || '';
  if (prefix && !SLOT_ID_RE.test(prefix)) return false;
  const root = resolveTargetRoot(prefix, rootEl);
  if (!root) return false;
  const meta = sentinelMeta || findMatchingSentinel(slotId, prefix);
  if (root.dataset && root.dataset.wodgetHydrated === 'true') {
    tpl.remove();
    if (meta) meta.remove();
    return false;
  }
  const admitter = getAdmitterForRoot(root);
  if (typeof admitter !== 'function') {
    // Keep arriving <template data-wodget-swap> fragments inert until the
    // broker admission function is registered by dom-shell.mjs.
    return false;
  }
  let slot = (typeof admitter.resolveSlot === 'function' ? admitter.resolveSlot(slotId) : null)
    || findTopLevelSlot(root, slotId);
  if (!slot && !meta && document.readyState === 'loading') return false;
  try {
    admitter(slotId, tpl.content, root, slot);
  } catch (err) {
    tpl.remove();
    if (meta) meta.remove();
    if (!rootRejectionErrors.has(root)) rootRejectionErrors.set(root, err);
    if (throwOnReject) throw err;
    return false;
  }
  if (!slot) {
    tpl.remove();
    if (meta) meta.remove();
    return false;
  }
  if (typeof admitter.onBeforeSwap === 'function') {
    try { admitter.onBeforeSwap(slot, tpl, meta); } catch {}
  }
  preHydrateJournal.swapSlot(root, slot, tpl.content);
  tpl.remove();
  if (meta) meta.remove();
  return true;
}

function applySentinel(meta, rootEl, throwOnReject = false) {
  const slotId = meta.getAttribute('data-wodget-swap-end');
  if (!slotId || !SLOT_ID_RE.test(slotId)) return false;
  const prefix = meta.getAttribute('data-wodget-prefix') || '';
  if (prefix && !SLOT_ID_RE.test(prefix)) return false;
  const tpl = findTemplateForSentinel(meta, slotId, prefix);
  if (!tpl) {
    const root = resolveTargetRoot(prefix, rootEl);
    if (root && root.dataset && root.dataset.wodgetHydrated === 'true') {
      meta.remove();
    }
    return false;
  }
  return applySwap(tpl, rootEl, meta, throwOnReject);
}

function flushPendingSwaps(rootEl) {
  if (typeof document === 'undefined') return 0;
  if (rootEl && rootRejectionErrors.has(rootEl)) {
    const prevErr = rootRejectionErrors.get(rootEl);
    rootRejectionErrors.delete(rootEl);
    throw prevErr;
  }
  if (rootEl && !getAdmitterForRoot(rootEl)) {
    return 0;
  }
  const throwOnReject = Boolean(rootEl);
  let count = 0;
  for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
    if (applySentinel(meta, rootEl, throwOnReject)) count += 1;
  }
  if (document.readyState !== 'loading') {
    for (const tpl of document.querySelectorAll('template[data-wodget-swap]')) {
      if (applySwap(tpl, rootEl, null, throwOnReject)) count += 1;
    }
    for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
      const slotId = meta.getAttribute('data-wodget-swap-end');
      const prefix = meta.getAttribute('data-wodget-prefix') || '';
      if (!slotId || !SLOT_ID_RE.test(slotId)) continue;
      if (prefix && !SLOT_ID_RE.test(prefix)) continue;
      const targetRoot = resolveTargetRoot(prefix, rootEl);
      if (
        targetRoot &&
        ((targetRoot.dataset && targetRoot.dataset.wodgetHydrated === 'true') || getAdmitterForRoot(targetRoot))
      ) {
        meta.remove();
      }
    }
  }
  if (rootEl && rootRejectionErrors.has(rootEl)) {
    const err = rootRejectionErrors.get(rootEl);
    rootRejectionErrors.delete(rootEl);
    throw err;
  }
  return count;
}

function registerSwapAdmitter(rootElOrAdmitter, maybeAdmitter) {
  let targetRoot = null;
  let admitter = null;
  if (typeof rootElOrAdmitter === 'function' || (rootElOrAdmitter == null && maybeAdmitter === undefined)) {
    admitter = typeof rootElOrAdmitter === 'function' ? rootElOrAdmitter : null;
    globalAdmitter = admitter;
  } else {
    targetRoot = rootElOrAdmitter || null;
    admitter = typeof maybeAdmitter === 'function' ? maybeAdmitter : null;
    if (targetRoot) {
      if (admitter) {
        rootAdmitters.set(targetRoot, admitter);
      } else {
        rootAdmitters.delete(targetRoot);
        rootRejectionErrors.delete(targetRoot);
      }
    }
  }
  if (!admitter || typeof document === 'undefined') return 0;
  try {
    return flushPendingSwaps(targetRoot);
  } catch (err) {
    if (targetRoot && !rootRejectionErrors.has(targetRoot)) {
      rootRejectionErrors.set(targetRoot, err);
    }
    return 0;
  }
}

let observer = null;
let onReadyRef = null;
let stopped = false;

function stopStreamSwap(rootEl) {
  if (rootEl) {
    rootAdmitters.delete(rootEl);
    rootRejectionErrors.delete(rootEl);
    if (rootEl.dataset) rootEl.dataset.wodgetHydrated = 'true';
    preHydrateJournal.cleanupIfDone();
    return;
  }
  globalAdmitter = null;
  stopped = true;
  if (observer) {
    observer.disconnect();
    observer = null;
  }
  if (onReadyRef && typeof document !== 'undefined') {
    document.removeEventListener('DOMContentLoaded', onReadyRef);
    onReadyRef = null;
  }
  preHydrateJournal.cleanupIfDone();
}

function startStreamSwap() {
  if (stopped || typeof document === 'undefined') return;
  preHydrateJournal.install();
  flushPendingSwaps();
  const onReady = () => {
    if (stopped) return;
    flushPendingSwaps();
    const hasPendingRoots = Boolean(
      document.querySelector('[data-wodget-ssr="true"]:not([data-wodget-hydrated="true"])') ||
      document.querySelector('template[data-wodget-swap]')
    );
    if (!hasPendingRoots) {
      stopStreamSwap();
    }
  };
  onReadyRef = onReady;
  if (document.readyState !== 'loading') {
    onReady();
    return;
  }
  if (typeof MutationObserver === 'undefined') {
    document.addEventListener('DOMContentLoaded', onReady, { once: true });
    return;
  }
  const target = document.body || document.documentElement;
  if (!target) return;
  observer = new MutationObserver((mutations) => {
    if (stopped) return;
    for (const m of mutations) {
      for (const node of m.addedNodes) {
        if (node.nodeType !== 1) continue;
        if (node.tagName === 'META' && node.hasAttribute('data-wodget-swap-end')) {
          applySentinel(node, null, false);
        } else if (node.querySelectorAll) {
          const nested = node.querySelectorAll('meta[data-wodget-swap-end]');
          for (const meta of nested) applySentinel(meta, null, false);
        }
      }
    }
  });
  observer.observe(target, { childList: true, subtree: true });
  document.addEventListener('DOMContentLoaded', onReady, { once: true });
}

if (typeof globalThis !== 'undefined') {
  globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ = registerSwapAdmitter;
  globalThis.__WODGET_FLUSH_SWAPS__ = flushPendingSwaps;
  globalThis.__WODGET_STOP_STREAM_SWAP__ = stopStreamSwap;
}

if (typeof document !== 'undefined') {
  startStreamSwap();
}

//! CSP-safe standalone streaming swapper (`stream-swap.mjs`) and shared
//! pre-hydration edit journal for Wodget HTML streaming.
//!
//! Zero inline scripts, zero `eval`/`Function`, zero `innerHTML`/`outerHTML`.
//! Watches the streaming HTML document for closing `<meta data-wodget-swap-end="<slot_id>">`
//! sentinels (emitted right after `</template>` for both legacy `a{idx}` and
//! named layout surface slots) so partial `<template>` nodes
//! split across TCP chunks are never swapped early, scopes swaps per
//! `data-wodget-prefix` / `data-wodget-dom-prefix` for multi-root isolation,
//! and preserves genuine user edits + focus strictly by Rust-emitted
//! `data-wodget-cid` control identity.

/// Single shared pre-hydration edit journal implementation used by both
/// `stream-swap.mjs` and `dom-shell.mjs` (when `has_hydration` is enabled).
pub(super) const SHARED_PREHYDRATE_JOURNAL_JS: &str = r#"
function ensurePreHydrateJournal() {
  if (typeof globalThis === 'undefined' || typeof document === 'undefined') {
    return {
      install() {},
      captureFocus() { return null; },
      swapSlot(_root, slot, fragment) { slot.replaceChildren(fragment); },
      peekEdits() { return []; },
      takeEdits() { return []; },
      replaySingleEdit() {},
      finishStrictReplay() {},
      replayEdits() {},
      clearRoot() {},
      cleanupIfDone() {},
    };
  }
  if (globalThis.__WODGET_PREHYDRATE_JOURNAL__) {
    return globalThis.__WODGET_PREHYDRATE_JOURNAL__;
  }

  const roots = new WeakMap();
  let replaying = false;
  let listenersAttached = false;

  function getRootJournal(root) {
    let j = roots.get(root);
    if (!j) {
      j = { edits: new Map() };
      roots.set(root, j);
    }
    return j;
  }

  function formScopeKey(el, root) {
    if (!el.form) return 'root';
    const fid = el.form.getAttribute('id');
    if (fid) return `id:${fid}`;
    const forms = root.querySelectorAll('form');
    for (let i = 0; i < forms.length; i++) {
      if (forms[i] === el.form) return `form#${i}`;
    }
    return 'form';
  }

  function onUserInteraction(ev) {
    if (replaying || !ev) return;
    const el = ev.target;
    if (!el || el.nodeType !== 1) return;
    const tag = el.tagName;
    if (tag !== 'INPUT' && tag !== 'TEXTAREA' && tag !== 'SELECT') return;
    const cid = el.getAttribute('data-wodget-cid');
    if (!cid) return;
    const root = el.closest ? el.closest('[data-wodget-ssr="true"]') : null;
    if (!root || (root.dataset && root.dataset.wodgetHydrated === 'true') || root._wodgetStrictBound) return;

    const journal = getRootJournal(root);
    const prev = journal.edits.get(cid);
    const sawInput = Boolean(prev && prev.sawInput) || ev.type === 'input';
    const sawChange = Boolean(prev && prev.sawChange) || ev.type === 'change';

    let entry = null;
    if (tag === 'SELECT') {
      entry = {
        cid,
        kind: 'select',
        multiple: Boolean(el.multiple),
        values: Array.from(el.selectedOptions || []).map((o) => o.value),
        sawInput,
        sawChange,
      };
    } else if (tag === 'INPUT' && el.type === 'radio') {
      if (!el.checked) return;
      const groupName = el.getAttribute('name') || el.getAttribute('group') || '';
      const fScope = formScopeKey(el, root);
      if (groupName) {
        for (const [k, existing] of journal.edits.entries()) {
          if (existing.kind === 'radio' && existing.groupName === groupName && existing.formScope === fScope) {
            journal.edits.delete(k);
          }
        }
      }
      entry = {
        cid,
        kind: 'radio',
        checked: true,
        groupName,
        formScope: fScope,
        sawInput,
        sawChange,
      };
    } else if (tag === 'INPUT' && el.type === 'checkbox') {
      entry = {
        cid,
        kind: 'checkbox',
        checked: Boolean(el.checked),
        sawInput,
        sawChange,
      };
    } else {
      entry = {
        cid,
        kind: 'text',
        value: el.value,
        sawInput,
        sawChange,
      };
    }
    journal.edits.delete(cid);
    journal.edits.set(cid, entry);
  }

  function install() {
    if (listenersAttached) return;
    document.addEventListener('input', onUserInteraction, true);
    document.addEventListener('change', onUserInteraction, true);
    listenersAttached = true;
  }

  function cleanupIfDone() {
    if (!listenersAttached) return;
    if (document.querySelector('[data-wodget-ssr="true"]:not([data-wodget-hydrated="true"])')) {
      return;
    }
    document.removeEventListener('input', onUserInteraction, true);
    document.removeEventListener('change', onUserInteraction, true);
    listenersAttached = false;
  }

  function captureFocus(container) {
    const activeEl = document.activeElement;
    if (!activeEl || !container || !container.contains(activeEl)) return null;
    const cid = activeEl.getAttribute && activeEl.getAttribute('data-wodget-cid');
    if (!cid) return null;
    let selStart = null;
    let selEnd = null;
    let selDir = null;
    try {
      if (typeof activeEl.selectionStart === 'number') selStart = activeEl.selectionStart;
      if (typeof activeEl.selectionEnd === 'number') selEnd = activeEl.selectionEnd;
      if (typeof activeEl.selectionDirection === 'string') selDir = activeEl.selectionDirection;
    } catch {}
    return { cid, selStart, selEnd, selDir };
  }

  function indexControlsByCid(container) {
    const map = new Map();
    if (!container || !container.querySelectorAll) return map;
    for (const el of container.querySelectorAll('[data-wodget-cid]')) {
      const cid = el.getAttribute('data-wodget-cid');
      if (cid) map.set(cid, el);
    }
    return map;
  }

  function applyEntryToElement(el, entry) {
    if (entry.kind === 'select') {
      if (el.tagName !== 'SELECT') return false;
      const opts = Array.from(el.options || []);
      if (entry.multiple) {
        const wanted = new Set(entry.values);
        let matched = 0;
        for (const o of opts) {
          if (wanted.has(o.value)) matched += 1;
        }
        if (entry.values.length > 0 && matched === 0) return false;
        for (const o of opts) o.selected = wanted.has(o.value);
        return true;
      }
      const targetVal = entry.values[0];
      const match = opts.find((o) => o.value === targetVal);
      if (!match) return false;
      for (const o of opts) o.selected = (o === match);
      return true;
    }
    if (entry.kind === 'radio') {
      if (el.tagName !== 'INPUT' || el.type !== 'radio') return false;
      el.checked = true;
      return true;
    }
    if (entry.kind === 'checkbox') {
      if (el.tagName !== 'INPUT' || el.type !== 'checkbox') return false;
      el.checked = entry.checked;
      return true;
    }
    if (entry.kind === 'text') {
      if (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA') return false;
      el.value = entry.value;
      return true;
    }
    return false;
  }

  function restoreFocus(byCid, focusState) {
    if (!focusState || !focusState.cid) return;
    const target = byCid.get(focusState.cid);
    if (!target || !target.isConnected || typeof target.focus !== 'function') return;
    try {
      if (document.activeElement !== target) target.focus({ preventScroll: true });
      if (
        focusState.selStart !== null &&
        focusState.selEnd !== null &&
        typeof target.setSelectionRange === 'function' &&
        (target.selectionStart !== focusState.selStart || target.selectionEnd !== focusState.selEnd)
      ) {
        target.setSelectionRange(focusState.selStart, focusState.selEnd, focusState.selDir || 'none');
      }
    } catch {}
  }

  function swapSlot(root, slot, fragment) {
    const focusState = captureFocus(slot);
    slot.replaceChildren(fragment);
    const journal = root ? roots.get(root) : null;
    const byCid = indexControlsByCid(slot);
    if (journal && journal.edits.size > 0) {
      for (const entry of journal.edits.values()) {
        const el = byCid.get(entry.cid);
        if (el) applyEntryToElement(el, entry);
      }
    }
    restoreFocus(byCid, focusState);
  }

  function dispatchReplayedEntry(el, entry, listeners) {
    const wid = el._wid;
    const hasListener = (ev) => wid !== undefined && (typeof listeners === 'function' ? Boolean(listeners(el, ev)) : Boolean(listeners && listeners.has(`${wid}:${ev}`)));
    const hasInput = hasListener('input');
    const hasChange = hasListener('change');
    if (entry.kind === 'select') {
      if (hasInput) el.dispatchEvent(new Event('input', { bubbles: true }));
      if (hasChange || !hasInput) el.dispatchEvent(new Event('change', { bubbles: true }));
    } else if (entry.kind === 'radio' || entry.kind === 'checkbox') {
      if (hasInput) el.dispatchEvent(new Event('input', { bubbles: true }));
      if (hasChange) el.dispatchEvent(new Event('change', { bubbles: true }));
      if (!hasInput && !hasChange) el.dispatchEvent(new Event('change', { bubbles: true }));
    } else {
      if (hasInput) el.dispatchEvent(new Event('input', { bubbles: true }));
      if (hasChange && entry.sawChange) el.dispatchEvent(new Event('change', { bubbles: true }));
      if (!hasInput && !hasChange) el.dispatchEvent(new Event('input', { bubbles: true }));
    }
  }

  function hasEdits(root) {
    const journal = root ? roots.get(root) : null;
    return Boolean(journal && journal.edits.size > 0);
  }

  function stripCids(root) {
    if (!root || !root.querySelectorAll) return;
    for (const el of root.querySelectorAll('[data-wodget-cid]')) {
      el.removeAttribute('data-wodget-cid');
    }
  }

  function replayPendingEdits(root, listeners, focusState) {
    const journal = root ? roots.get(root) : null;
    const byCid = indexControlsByCid(root);
    replaying = true;
    try {
      if (journal && journal.edits.size > 0) {
        for (const [cid, entry] of Array.from(journal.edits.entries())) {
          const el = byCid.get(cid);
          if (!el || !el.isConnected) continue;
          if (!applyEntryToElement(el, entry)) continue;
          journal.edits.delete(cid);
          dispatchReplayedEntry(el, entry, listeners);
        }
      }
      if (focusState && focusState.cid && byCid.has(focusState.cid)) {
        restoreFocus(byCid, focusState);
        focusState.cid = null;
      }
    } finally {
      replaying = false;
    }
    for (const [cid, el] of byCid.entries()) {
      const keepForEdit = Boolean(journal && journal.edits.has(cid));
      const keepForFocus = Boolean(focusState && focusState.cid === cid);
      if (!keepForEdit && !keepForFocus) {
        el.removeAttribute('data-wodget-cid');
      }
    }
    const remaining = journal ? journal.edits.size : 0;
    if (remaining === 0) {
      if (root) roots.delete(root);
      cleanupIfDone();
    }
    return remaining;
  }

  function supersedeControl(root, el) {
    const journal = root ? roots.get(root) : null;
    if (!journal || journal.edits.size === 0) return 0;
    if (el && el.nodeType === 1) {
      const cid = el.getAttribute && el.getAttribute('data-wodget-cid');
      if (cid && journal.edits.delete(cid)) {
        el.removeAttribute('data-wodget-cid');
      }
      if (el.tagName === 'INPUT' && el.type === 'radio') {
        const groupName = el.getAttribute('name') || el.getAttribute('group') || '';
        if (groupName) {
          const fScope = formScopeKey(el, root);
          for (const [k, existing] of Array.from(journal.edits.entries())) {
            if (existing.kind === 'radio' && existing.groupName === groupName && existing.formScope === fScope) {
              journal.edits.delete(k);
              if (root && root.querySelectorAll) {
                for (const cand of root.querySelectorAll('[data-wodget-cid]')) {
                  if (cand.getAttribute('data-wodget-cid') === k) {
                    cand.removeAttribute('data-wodget-cid');
                  }
                }
              }
            }
          }
        }
      }
    }
    const remaining = journal.edits.size;
    if (remaining === 0) {
      if (root) {
        roots.delete(root);
        stripCids(root);
      }
      cleanupIfDone();
    }
    return remaining;
  }

  function peekEdits(root) {
    const journal = root ? roots.get(root) : null;
    if (!journal || journal.edits.size === 0) return [];
    return Array.from(journal.edits.values());
  }

  function takeEdits(root) {
    const journal = root ? roots.get(root) : null;
    if (!journal || journal.edits.size === 0) return [];
    const list = Array.from(journal.edits.values());
    roots.delete(root);
    return list;
  }

  function replaySingleEdit(root, entry, listeners) {
    if (!root || !entry || !entry.cid) return;
    const byCid = indexControlsByCid(root);
    const el = byCid.get(entry.cid);
    if (!el || !el.isConnected) return;
    replaying = true;
    try {
      if (!applyEntryToElement(el, entry)) return;
      dispatchReplayedEntry(el, entry, listeners);
    } finally {
      replaying = false;
    }
  }

  function finishStrictReplay(root, focusState) {
    const byCid = indexControlsByCid(root);
    replaying = true;
    try {
      restoreFocus(byCid, focusState);
    } finally {
      replaying = false;
    }
    for (const el of byCid.values()) {
      el.removeAttribute('data-wodget-cid');
    }
    cleanupIfDone();
  }

  function replayEdits(root, listeners, focusState) {
    const journal = root ? roots.get(root) : null;
    if (root) roots.delete(root);
    const byCid = indexControlsByCid(root);
    replaying = true;
    try {
      if (journal && journal.edits.size > 0) {
        for (const entry of journal.edits.values()) {
          const el = byCid.get(entry.cid);
          if (!el || !el.isConnected) continue;
          if (!applyEntryToElement(el, entry)) continue;
          dispatchReplayedEntry(el, entry, listeners);
        }
      }
      restoreFocus(byCid, focusState);
    } finally {
      replaying = false;
    }
    for (const el of byCid.values()) {
      el.removeAttribute('data-wodget-cid');
    }
    cleanupIfDone();
  }

  function clearRoot(root) {
    if (root) {
      roots.delete(root);
      stripCids(root);
    }
    cleanupIfDone();
  }

  const api = {
    install,
    captureFocus,
    swapSlot,
    hasEdits,
    isReplaying: () => replaying,
    peekEdits,
    takeEdits,
    replaySingleEdit,
    finishStrictReplay,
    replayPendingEdits,
    supersedeControl,
    replayEdits,
    clearRoot,
    cleanupIfDone,
  };
  globalThis.__WODGET_PREHYDRATE_JOURNAL__ = api;
  return api;
}
"#;

const STREAM_SWAP_MJS_BODY: &str = r#"// Wodget HTML Streaming — CSP-Safe Swapper (ES Module).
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
"#;

/// Emits the standalone CSP-safe classic script `stream-swap.mjs` (loaded
/// synchronously in `<head>` before `<body>` so pre-hydration edit capture is
/// guaranteed live before any control becomes interactive), minified by
/// default when the `minify-js` crate feature is active.
pub fn emit_stream_swap_mjs() -> String {
    emit_stream_swap_mjs_with_options(true)
}

/// Emits `stream-swap.mjs`, optionally minified.
pub fn emit_stream_swap_mjs_with_options(minify: bool) -> String {
    #[cfg(feature = "minify-js")]
    if minify {
        static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        return CACHE
            .get_or_init(|| super::minify_js(&emit_stream_swap_mjs_unminified(), false))
            .clone();
    }
    #[cfg(not(feature = "minify-js"))]
    let _ = minify;
    emit_stream_swap_mjs_unminified()
}

/// Emits the readable, unminified `stream-swap.mjs` classic script.
pub fn emit_stream_swap_mjs_unminified() -> String {
    let mut out =
        String::with_capacity(SHARED_PREHYDRATE_JOURNAL_JS.len() + STREAM_SWAP_MJS_BODY.len() + 36);
    out.push_str("(() => {\n'use strict';\n");
    out.push_str(SHARED_PREHYDRATE_JOURNAL_JS);
    out.push('\n');
    out.push_str(STREAM_SWAP_MJS_BODY);
    out.push_str("})();\n");
    out
}

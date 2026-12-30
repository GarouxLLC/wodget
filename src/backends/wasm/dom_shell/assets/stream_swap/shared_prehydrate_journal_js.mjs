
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

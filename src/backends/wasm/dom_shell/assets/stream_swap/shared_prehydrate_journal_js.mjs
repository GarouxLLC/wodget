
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


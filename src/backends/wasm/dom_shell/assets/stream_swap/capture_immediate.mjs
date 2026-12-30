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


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

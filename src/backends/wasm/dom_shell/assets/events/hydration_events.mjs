
  function measureStrictEventBytes(item) {
    if (!item || typeof item !== 'object') return 16;
    if (item.kind === 'encoded') {
      return item.payload && typeof item.payload.byteLength === 'number'
        ? Math.max(16, item.payload.byteLength)
        : 16;
    }
    if (item.kind === 'json') {
      try {
        return Math.max(16, enc.encode(JSON.stringify(item.json ?? null)).byteLength);
      } catch {
        return 64;
      }
    }
    if (item.kind === 'journal_edit') {
      const e = item.entry;
      if (!e || typeof e !== 'object') return 16;
      if (e.kind === 'text' && typeof e.value === 'string') {
        return Math.max(16, enc.encode(e.value).byteLength);
      }
      if (e.kind === 'select' && Array.isArray(e.values)) {
        let total = 16;
        for (const v of e.values) total += enc.encode(String(v)).byteLength;
        return total;
      }
      return 32;
    }
    return 16;
  }

  function queueStrictEvent(item, prepend = false) {
    if (stats.disposed || !strictHydrationHold) return false;
    const itemBytes = measureStrictEventBytes(item);
    if (pendingStrictEvents.length >= MAX_PENDING_STRICT_EVENTS) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    if (pendingStrictBytes + itemBytes > MAX_PENDING_STRICT_BYTES) {
      if (!pendingStrictOverflowReason) {
        pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
        recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
      }
      return false;
    }
    pendingStrictBytes += itemBytes;
    if (prepend) pendingStrictEvents.unshift(item);
    else pendingStrictEvents.push(item);
    return true;
  }

  function assertStrictQueueWithinBounds() {
    if (!pendingStrictOverflowReason && strictHydrationHold) {
      const peeked = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.peekEdits === 'function'
        ? preHydrateJournal.peekEdits(rootEl)
        : [];
      if (peeked.length > 0) {
        if (pendingStrictEvents.length + peeked.length > MAX_PENDING_STRICT_EVENTS) {
          pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_EVENTS} entries`;
          recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
        } else {
          let extraBytes = 0;
          for (let i = 0; i < peeked.length; i++) {
            extraBytes += measureStrictEventBytes({ kind: 'journal_edit', entry: peeked[i] });
            if (pendingStrictBytes + extraBytes > MAX_PENDING_STRICT_BYTES) {
              pendingStrictOverflowReason = `STRICT_HYDRATION_QUEUE_OVERFLOW: strict hydration event queue exceeded ${MAX_PENDING_STRICT_BYTES} bytes`;
              recordError('strict_hydration_queue_overflow', pendingStrictOverflowReason);
              break;
            }
          }
        }
      }
    }
    if (pendingStrictOverflowReason) {
      const err = new Error(pendingStrictOverflowReason);
      err.code = 'STRICT_HYDRATION_QUEUE_OVERFLOW';
      throw err;
    }
  }

  function ingestPreHydrateJournalIntoStrictQueue() {
    if (!strictHydrationHold) return;
    const preEdits = typeof preHydrateJournal !== 'undefined' && typeof preHydrateJournal.takeEdits === 'function'
      ? preHydrateJournal.takeEdits(rootEl)
      : [];
    for (let i = preEdits.length - 1; i >= 0; i--) {
      queueStrictEvent({ kind: 'journal_edit', entry: preEdits[i] }, true);
    }
    if (rootEl) rootEl._wodgetStrictBound = true;
  }


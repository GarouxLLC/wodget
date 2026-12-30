  const syncHistoryDataset = () => {
    el.dataset.undoEntries = String(undoStack.length);
    el.dataset.undoBytes = String(undoBytes);
    el.dataset.redoEntries = String(redoStack.length);
    el.dataset.redoBytes = String(redoBytes);
    el.dataset.historyBudgetBytes = String(MAX_HISTORY_BYTES);
  };
  syncHistoryDataset();

  const clearHistory = () => {
    undoStack.length = 0;
    redoStack.length = 0;
    undoBytes = 0;
    redoBytes = 0;
    syncHistoryDataset();
  };

  const cloneInline = (i, iIdx) => ({
    id: typeof i.id === 'string' && i.id ? i.id : `i${iIdx + 1}`,
    kind: typeof i.kind === 'string' && i.kind ? i.kind : 'text',
    text: typeof i.text === 'string' ? i.text : '',
    marks: Array.isArray(i.marks)
      ? i.marks.map((m) => ({
          kind: typeof m.kind === 'string' ? m.kind : '',
          href: typeof m.href === 'string' ? m.href : '',
        }))
      : [],
    key: typeof i.key === 'string' ? i.key : '',
    alt: typeof i.alt === 'string' ? i.alt : '',
  });

  const cloneBlock = (b, idx = 0) => ({
    id: typeof b.id === 'string' && b.id ? b.id : `b${idx + 1}`,
    kind: typeof b.kind === 'string' && b.kind ? b.kind : 'paragraph',
    level: Number.isInteger(b.level) ? b.level : 0,
    start: Number.isInteger(b.start) ? b.start : 0,
    language: typeof b.language === 'string' ? b.language : '',
    text: typeof b.text === 'string' ? b.text : '',
    inlines: Array.isArray(b.inlines)
      ? b.inlines.map((i, iIdx) => cloneInline(i, iIdx))
      : [],
    items: Array.isArray(b.items)
      ? b.items.map((it, tIdx) => ({
          id: typeof it.id === 'string' && it.id ? it.id : `t${tIdx + 1}`,
          text: typeof it.text === 'string' ? it.text : '',
          checked: Boolean(it.checked),
        }))
      : [],
    rows: Array.isArray(b.rows)
      ? b.rows.map((r) => ({
          header: Boolean(r.header),
          cells: Array.isArray(r.cells) ? r.cells.map((c) => String(c ?? '')) : [],
        }))
      : [],
  });

  const cloneDoc = (doc) => {
    const blocks = Array.isArray(doc && doc.blocks) ? doc.blocks : [];
    const outline = Array.isArray(doc && doc.outline) ? doc.outline : [];
    return {
      blocks: blocks.map((b, idx) => cloneBlock(b, idx)),
      outline: outline.map((h) => ({
        node: typeof h.node === 'string' ? h.node : '',
        level: Math.min(6, Math.max(1, Number(h.level) || 1)),
        text: typeof h.text === 'string' ? h.text : '',
      })),
    };
  };

  const flattenInlinesText = (inlines) => {
    let out = '';
    for (const inln of (inlines || [])) {
      if (inln.kind === 'hard_break') out += '\n';
      else if (inln.kind === 'image') continue;
      else out += (inln.text || '');
    }
    return out;
  };

  const isAtomicInline = (inln) => (
    Boolean(inln) && (inln.kind === 'hard_break' || inln.kind === 'image' || inln.kind === 'reference')
  );

  const inlineSelectionLen = (inln) => (
    isAtomicInline(inln) ? 1 : (inln && typeof inln.text === 'string' ? inln.text.length : 0)
  );

  const totalInlinesSelectionLen = (inlines) => {
    let total = 0;
    for (const inln of (inlines || [])) total += inlineSelectionLen(inln);
    return total;
  };

  const rebuildOutline = (doc) => {
    doc.outline = doc.blocks
      .filter((b) => b.kind === 'heading')
      .map((b) => ({
        node: b.id,
        level: Math.min(6, Math.max(1, Number(b.level) || 1)),
        text: (Array.isArray(b.inlines) && b.inlines.length)
          ? flattenInlinesText(b.inlines)
          : (b.text || ''),
      }));
    return doc;
  };

  const nextUniqueBlockId = () => {
    let n = docState.blocks.length + 1;
    while (docState.blocks.some((b) => b.id === `b${n}`)) n += 1;
    return `b${n}`;
  };

  const strBytes = (s) => (typeof s === 'string' ? s.length * 2 : 0);

  const estimateBlockBytes = (b) => {
    if (!b) return 0;
    let bytes = 96 + strBytes(b.id) + strBytes(b.kind) + strBytes(b.language) + strBytes(b.text);
    for (const i of (b.inlines || [])) {
      bytes += 64 + strBytes(i.id) + strBytes(i.kind) + strBytes(i.text) + strBytes(i.key) + strBytes(i.alt);
      for (const m of (i.marks || [])) bytes += 32 + strBytes(m.kind) + strBytes(m.href);
    }
    for (const it of (b.items || [])) {
      bytes += 48 + strBytes(it.id) + strBytes(it.text);
    }
    for (const r of (b.rows || [])) {
      bytes += 32;
      for (const c of (r.cells || [])) bytes += 16 + strBytes(c);
    }
    return bytes;
  };

  const estimateEntryBytes = (entry) => {
    if (!entry) return 0;
    if (entry.kind === 'text_splice') {
      return 96 + strBytes(entry.blockId) + strBytes(entry.removed) + strBytes(entry.inserted);
    }
    if (entry.kind === 'block_replace') {
      return 128 + estimateBlockBytes(entry.before) + estimateBlockBytes(entry.after);
    }
    if (entry.kind === 'block_insert') {
      return 96 + estimateBlockBytes(entry.block);
    }
    return 128;
  };

  const computeStringSplice = (oldStr, newStr) => {
    const a = String(oldStr || '');
    const b = String(newStr || '');
    let start = 0;
    const minLen = Math.min(a.length, b.length);
    while (start < minLen && a.charCodeAt(start) === b.charCodeAt(start)) start += 1;
    let aEnd = a.length;
    let bEnd = b.length;
    while (aEnd > start && bEnd > start && a.charCodeAt(aEnd - 1) === b.charCodeAt(bEnd - 1)) {
      aEnd -= 1;
      bEnd -= 1;
    }
    return {
      offset: start,
      removed: a.slice(start, aEnd),
      inserted: b.slice(start, bEnd),
    };
  };

  const pushUndoEntry = (entry) => {
    entry.bytes = estimateEntryBytes(entry);
    redoStack.length = 0;
    redoBytes = 0;
    if (entry.bytes > MAX_HISTORY_BYTES) {
      undoStack.length = 0;
      undoBytes = 0;
      syncHistoryDataset();
      return;
    }
    undoStack.push(entry);
    undoBytes += entry.bytes;
    while (undoStack.length > MAX_HISTORY_ENTRIES || (undoBytes + redoBytes) > MAX_HISTORY_BYTES) {
      const dropped = undoStack.shift();
      if (!dropped) break;
      undoBytes = Math.max(0, undoBytes - dropped.bytes);
    }
    syncHistoryDataset();
  };

  const marksKey = (marks) => {
    if (!Array.isArray(marks) || !marks.length) return '';
    return marks.map((m) => `${m.kind}:${m.href || ''}`).join('|');
  };

  const normalizeInlines = (rawInlines, blockId, prevInlines) => {
    const merged = [];
    for (const item of rawInlines) {
      if (item.kind === 'text') {
        if (!item.text) continue;
        const prev = merged.length ? merged[merged.length - 1] : null;
        if (prev && prev.kind === 'text' && marksKey(prev.marks) === marksKey(item.marks)) {
          prev.text += item.text;
          continue;
        }
      }
      merged.push(item);
    }
    if (!merged.length) {
      const fallbackId = (Array.isArray(prevInlines) && prevInlines[0] && prevInlines[0].id)
        ? prevInlines[0].id
        : `${blockId}-i1`;
      merged.push({ id: fallbackId, kind: 'text', text: '', marks: [], key: '', alt: '' });
    }
    return merged.map((inln, idx) => {
      const prev = Array.isArray(prevInlines) ? prevInlines[idx] : null;
      const id = (prev && prev.kind === inln.kind && marksKey(prev.marks) === marksKey(inln.marks) && prev.id)
        ? prev.id
        : `${blockId}-i${idx + 1}`;
      return {
        id,
        kind: inln.kind,
        text: inln.text || '',
        marks: Array.isArray(inln.marks) ? inln.marks.map((m) => ({ kind: m.kind, href: m.href || '' })) : [],
        key: inln.key || '',
        alt: inln.alt || '',
      };
    });
  };


  const spliceInlinesAtRange = (block, startOff, endOff, insertedText) => {
    const baseInlines = (Array.isArray(block.inlines) && block.inlines.length)
      ? block.inlines.map((i, idx) => cloneInline(i, idx))
      : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
    const totalLen = totalInlinesSelectionLen(baseInlines);
    const s = Math.max(0, Math.min(totalLen, startOff));
    const e = Math.max(s, Math.min(totalLen, endOff));

    const out = [];
    let pos = 0;
    let inserted = false;
    let inheritedMarks = [];

    const pushInserted = (marks) => {
      if (inserted) return;
      if (insertedText.length > 0) {
        out.push({ id: '', kind: 'text', text: insertedText, marks, key: '', alt: '' });
      }
      inserted = true;
    };

    for (const inln of baseInlines) {
      const unitLen = inlineSelectionLen(inln);
      const runStart = pos;
      const runEnd = pos + unitLen;
      pos = runEnd;

      if (isAtomicInline(inln)) {
        if (s === e) {
          // Collapsed caret: always preserve atomic inline (image/reference/hard_break).
          if (s <= runStart) {
            pushInserted(inheritedMarks);
            out.push(inln);
          } else if (s >= runEnd) {
            out.push(inln);
            if (s === runEnd) inheritedMarks = [];
          }
        } else {
          // Non-collapsed selection [s, e): delete atomic inline ONLY if selection overlaps [runStart, runEnd).
          if (e <= runStart) {
            pushInserted(inheritedMarks);
            out.push(inln);
          } else if (s >= runEnd) {
            out.push(inln);
            if (s === runEnd) inheritedMarks = [];
          } else {
            pushInserted(inheritedMarks);
          }
        }
        continue;
      }

      if (s === e) {
        if (runEnd < s) {
          out.push(inln);
          inheritedMarks = (inln.marks || []).map((m) => ({ kind: m.kind, href: m.href || '' }));
          continue;
        }
        if (runStart > s) {
          pushInserted(inheritedMarks);
          out.push(inln);
          continue;
        }
        if (!inserted) {
          const marks = (inln.marks || []).map((m) => ({ kind: m.kind, href: m.href || '' }));
          inheritedMarks = marks;
          const prefix = inln.text.slice(0, s - runStart);
          const suffix = inln.text.slice(s - runStart);
          const combined = prefix + insertedText + suffix;
          if (combined.length > 0) {
            out.push({ id: inln.id, kind: 'text', text: combined, marks, key: '', alt: '' });
          }
          inserted = true;
        } else {
          out.push(inln);
        }
        continue;
      }

      if (runEnd <= s) {
        out.push(inln);
        inheritedMarks = (inln.marks || []).map((m) => ({ kind: m.kind, href: m.href || '' }));
        continue;
      }
      if (runStart >= e) {
        pushInserted(inheritedMarks);
        out.push(inln);
        continue;
      }

      const prefix = s > runStart ? inln.text.slice(0, s - runStart) : '';
      const suffix = e < runEnd ? inln.text.slice(e - runStart) : '';
      if (!inserted) {
        inheritedMarks = (inln.marks || []).map((m) => ({ kind: m.kind, href: m.href || '' }));
        const combined = prefix + insertedText + (e <= runEnd ? suffix : '');
        if (combined.length > 0) {
          out.push({ id: inln.id, kind: 'text', text: combined, marks: inheritedMarks, key: '', alt: '' });
        }
        inserted = true;
      } else if (suffix.length > 0) {
        out.push({ id: inln.id, kind: 'text', text: suffix, marks: inln.marks, key: '', alt: '' });
      }
    }

    pushInserted(inheritedMarks);
    return normalizeInlines(out, block.id, block.inlines);
  };

  const activeBlock = () => {
    if (!docState.blocks.length) return null;
    return docState.blocks.find((b) => b.id === activeBlockId) || docState.blocks[0];
  };

  const emitSelection = () => {
    if (!live) return;
    const blk = activeBlock();
    const markSet = new Set();
    if (blk && Array.isArray(blk.inlines)) {
      for (const inln of blk.inlines) {
        for (const m of (inln.marks || [])) {
          if (m.kind && m.kind !== 'link') markSet.add(m.kind);
        }
      }
    }
    sendEvent({
      tag: 'SelectionChanged',
      value: {
        block_id: blk ? blk.id : '',
        block_kind: blk ? blk.kind : 'paragraph',
        marks: Array.from(markSet),
        can_undo: undoStack.length > 0,
        can_redo: redoStack.length > 0,
      },
    });
  };

  const emitChanged = () => {
    if (!live || !current) return;
    sequence += 1;
    rebuildOutline(docState);

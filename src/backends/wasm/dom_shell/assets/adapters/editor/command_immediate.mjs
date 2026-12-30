  const applyHistoryEntry = (entry, isUndo) => {
    if (!entry) return false;
    if (entry.kind === 'text_splice') {
      const blk = docState.blocks[entry.blockIdx];
      if (!blk || blk.id !== entry.blockId) return false;
      const delLen = isUndo ? entry.inserted.length : entry.removed.length;
      const insTxt = isUndo ? entry.removed : entry.inserted;
      if (entry.subKind === 'inline') {
        const inln = blk.inlines && blk.inlines[entry.inlineIdx];
        if (!inln) return false;
        inln.text = inln.text.slice(0, entry.offset) + insTxt + inln.text.slice(entry.offset + delLen);
        blk.text = flattenInlinesText(blk.inlines);
      } else if (entry.subKind === 'code') {
        const t = blk.text || '';
        blk.text = t.slice(0, entry.offset) + insTxt + t.slice(entry.offset + delLen);
      } else if (entry.subKind === 'list_item') {
        const it = blk.items && blk.items[entry.inlineIdx];
        if (!it) return false;
        const t = it.text || '';
        it.text = t.slice(0, entry.offset) + insTxt + t.slice(entry.offset + delLen);
        blk.text = blk.items.map((x) => x.text).join('\n');
      } else if (entry.subKind === 'table_cell') {
        const row = blk.rows && blk.rows[entry.rowIdx];
        if (!row || typeof row.cells[entry.colIdx] !== 'string') return false;
        const t = row.cells[entry.colIdx];
        row.cells[entry.colIdx] = t.slice(0, entry.offset) + insTxt + t.slice(entry.offset + delLen);
        blk.text = blk.rows.map((r) => r.cells.join(' | ')).join('\n');
      } else {
        return false;
      }
    } else if (entry.kind === 'block_replace') {
      if (entry.index < 0 || entry.index >= docState.blocks.length) return false;
      docState.blocks[entry.index] = cloneBlock(isUndo ? entry.before : entry.after, entry.index);
    } else if (entry.kind === 'block_insert') {
      if (isUndo) {
        if (entry.index < 0 || entry.index >= docState.blocks.length) return false;
        docState.blocks.splice(entry.index, 1);
      } else {
        const idx = Math.max(0, Math.min(docState.blocks.length, entry.index));
        docState.blocks.splice(idx, 0, cloneBlock(entry.block, idx));
      }
    } else {
      return false;
    }
    rebuildOutline(docState);
    const selState = isUndo ? entry.beforeSel : entry.afterSel;
    if (selState && selState.blockId && docState.blocks.some((b) => b.id === selState.blockId)) {
      activeBlockId = selState.blockId;
    } else if (docState.blocks.length) {
      activeBlockId = docState.blocks[0].id;
    }
    renderDoc();
    restoreSelectionState(selState);
    return true;
  };

  const applyCommand = (cmd) => {
    if (!cmd || typeof cmd !== 'object') return false;
    const kind = String(cmd.kind || '');
    if (!current || !current.editable) {
      sendEvent({ tag: 'Rejected', value: { reason: 'readonly' } });
      return false;
    }
    if (kind === 'undo') {
      if (!undoStack.length) return false;
      const entry = undoStack.pop();
      undoBytes = Math.max(0, undoBytes - entry.bytes);
      if (!applyHistoryEntry(entry, true)) {
        syncHistoryDataset();
        return false;
      }
      redoStack.push(entry);
      redoBytes += entry.bytes;
      while (redoStack.length > MAX_HISTORY_ENTRIES || (undoBytes + redoBytes) > MAX_HISTORY_BYTES) {
        const dropped = redoStack.shift();
        if (!dropped) break;
        redoBytes = Math.max(0, redoBytes - dropped.bytes);
      }
      syncHistoryDataset();
      emitChanged();
      return true;
    }
    if (kind === 'redo') {
      if (!redoStack.length) return false;
      const entry = redoStack.pop();
      redoBytes = Math.max(0, redoBytes - entry.bytes);
      if (!applyHistoryEntry(entry, false)) {
        syncHistoryDataset();
        return false;
      }
      undoStack.push(entry);
      undoBytes += entry.bytes;
      while (undoStack.length > MAX_HISTORY_ENTRIES || (undoBytes + redoBytes) > MAX_HISTORY_BYTES) {
        const dropped = undoStack.shift();
        if (!dropped) break;
        undoBytes = Math.max(0, undoBytes - dropped.bytes);
      }
      syncHistoryDataset();
      emitChanged();
      return true;
    }
    const targetId = (typeof cmd.block_id === 'string' && cmd.block_id) ? cmd.block_id : activeBlockId;
    let targetIdx = docState.blocks.findIndex((b) => b.id === targetId);
    if (targetIdx < 0) targetIdx = 0;
    const target = docState.blocks[targetIdx];
    if (!target) return false;

    if (kind === 'insert_block') {
      const prevActive = activeBlockId || target.id;
      const newId = nextUniqueBlockId();
      const newKind = String(cmd.mark || 'paragraph') || 'paragraph';
      const txt = String(cmd.text || '');
      const isListKind = newKind === 'bullet_list' || newKind === 'ordered_list' || newKind === 'task_list';
      const isInlineKind = newKind === 'paragraph' || newKind === 'heading' || newKind === 'blockquote';
      const isRuleKind = newKind === 'horizontal_rule' || newKind === 'thematic_break';
      const isTableKind = newKind === 'table';
      const newBlock = {
        id: newId,
        kind: newKind,
        level: newKind === 'heading' ? Math.min(6, Math.max(1, Number(cmd.level) || 2)) : 0,
        start: newKind === 'ordered_list' ? 1 : 0,
        language: newKind === 'code_block' ? String(cmd.language || '') : '',
        text: isRuleKind ? '' : txt,
        inlines: isInlineKind
          ? [{ id: `${newId}-i1`, kind: 'text', text: txt, marks: [], key: '', alt: '' }]
          : [],
        items: isListKind
          ? [{ id: `${newId}-i1`, text: txt, checked: false }]
          : [],
        rows: isTableKind
          ? [{ header: true, cells: [txt] }]
          : [],
      };
      const insertIdx = docState.blocks.length;
      docState.blocks.push(newBlock);
      activeBlockId = newId;
      const afterSel = newKind === 'code_block'
        ? { blockId: newId, subKind: 'code', start: txt.length, end: txt.length }
        : isListKind
          ? { blockId: newId, subKind: 'list_item', inlineIdx: 0, start: txt.length, end: txt.length }
          : isTableKind
            ? { blockId: newId, subKind: 'table_cell', rowIdx: 0, colIdx: 0, start: txt.length, end: txt.length }
            : { blockId: newId, subKind: 'inline', start: isRuleKind ? 0 : txt.length, end: isRuleKind ? 0 : txt.length };
      pushUndoEntry({
        kind: 'block_insert',
        index: insertIdx,
        block: cloneBlock(newBlock, insertIdx),
        beforeSel: { blockId: prevActive, subKind: 'inline', start: 0, end: 0 },
        afterSel,
      });
      renderDoc();
      emitChanged();
      return true;
    }

    const hadFocus = el.contains(document.activeElement);
    const activeEl = el.querySelector(`[data-block-id="${escapeId(target.id)}"]`);
    const curOffsets = (activeEl && getElementTextOffsets(activeEl)) || { start: 0, end: 0 };
    const before = cloneBlock(target, targetIdx);

    if (kind === 'set_heading') {
      const lvl = Number(cmd.level) || 0;
      if (lvl <= 0) {
        if (target.kind === 'paragraph' && target.level === 0) return false;
        target.kind = 'paragraph';
        target.level = 0;
      } else {
        const clamped = Math.min(6, Math.max(1, lvl));
        if (target.kind === 'heading' && target.level === clamped) return false;
        target.kind = 'heading';
        target.level = clamped;
      }
    } else if (kind === 'set_paragraph') {
      if (target.kind === 'paragraph' && target.level === 0) return false;
      target.kind = 'paragraph';
      target.level = 0;
    } else if (kind === 'toggle_mark') {
      const mk = String(cmd.mark || '');
      if (!['strong', 'emphasis', 'strike', 'code'].includes(mk)) return false;
      if (target.kind === 'horizontal_rule' || target.kind === 'table' || target.kind === 'code_block' || target.kind === 'bullet_list' || target.kind === 'ordered_list' || target.kind === 'task_list') {
        return false;
      }
      if (!target.inlines.length) {
        target.inlines = [{ id: `${target.id}-i1`, kind: 'text', text: target.text || '', marks: [], key: '', alt: '' }];
      }
      const textInlines = target.inlines.filter((i) => i.kind === 'text');
      if (!textInlines.length) return false;
      const allHave = textInlines.every((i) => i.marks.some((m) => m.kind === mk));
      for (const inln of textInlines) {
        if (allHave) inln.marks = inln.marks.filter((m) => m.kind !== mk);
        else if (!inln.marks.some((m) => m.kind === mk)) inln.marks.push({ kind: mk, href: '' });
      }
    } else if (kind === 'toggle_task' && target.kind === 'task_list') {
      const idx = Number(cmd.index) || 0;
      if (!target.items[idx]) return false;
      target.items[idx].checked = !target.items[idx].checked;
    } else if (kind === 'set_block_text') {
      const nextTxt = String(cmd.text || '');
      const prevSimple = target.inlines.length === 1
        && target.inlines[0].kind === 'text'
        && target.inlines[0].text === nextTxt
        && !(target.inlines[0].marks && target.inlines[0].marks.length);
      if (target.text === nextTxt && (target.kind === 'code_block' || prevSimple)) return false;
      target.text = nextTxt;
      if (target.kind !== 'code_block') {
        target.inlines = [{ id: `${target.id}-i1`, kind: 'text', text: target.text, marks: [], key: '', alt: '' }];
      }
    } else {
      sendEvent({ tag: 'Rejected', value: { reason: 'unsupported_context' } });
      return false;
    }

    const afterLen = target.kind === 'code_block'
      ? (target.text || '').length
      : totalInlinesSelectionLen(target.inlines);
    const afterSel = {
      blockId: target.id,
      subKind: target.kind === 'code_block' ? 'code' : 'inline',
      start: Math.min(curOffsets.start, afterLen),
      end: Math.min(curOffsets.end, afterLen),
    };
    pushUndoEntry({
      kind: 'block_replace',
      index: targetIdx,
      before,
      after: cloneBlock(target, targetIdx),
      beforeSel: {
        blockId: target.id,
        subKind: before.kind === 'code_block' ? 'code' : 'inline',
        start: curOffsets.start,
        end: curOffsets.end,
      },
      afterSel,
    });
    renderDoc();
    if (hadFocus) restoreSelectionState(afterSel);
    emitChanged();
    return true;
  };


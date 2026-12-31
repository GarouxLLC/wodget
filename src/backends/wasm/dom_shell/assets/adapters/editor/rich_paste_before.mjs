    applyNextText(nextStr);
    container.textContent = nextStr;
    restoreElementSelection(container, caret, caret);
    emitChanged();
  };

  const restoreSelectionState = (selState) => {
    if (!selState || !selState.blockId) return;
    const blockEl = el.querySelector(`[data-block-id="${escapeId(selState.blockId)}"]`);
    if (!blockEl) return;
    let target = blockEl;
    if (selState.subKind === 'code') {
      target = blockEl.querySelector('code') || blockEl;
    } else if (selState.subKind === 'list_item' && Number.isInteger(selState.inlineIdx)) {
      const spans = blockEl.querySelectorAll('li > span');
      if (spans[selState.inlineIdx]) target = spans[selState.inlineIdx];
    } else if (selState.subKind === 'table_cell' && Number.isInteger(selState.rowIdx) && Number.isInteger(selState.colIdx)) {
      const rows = blockEl.querySelectorAll('tr');
      const row = rows[selState.rowIdx];
      if (row && row.children[selState.colIdx]) target = row.children[selState.colIdx];
    }
    if (typeof target.focus === 'function') target.focus();
    restoreElementSelection(target, selState.start, selState.end);
  };

  const renderDoc = () => {
    if (!live || !current) return;
    domAbort.abort();
    domAbort = new AbortController();
    const sig = domAbort.signal;
    const style = current.style || {};
    const editable = Boolean(current.editable);
    el.setAttribute('aria-readonly', editable ? 'false' : 'true');
    const rootDiv = document.createElement('div');
    if (style.root) rootDiv.className = style.root;

    docState.blocks.forEach((block, blockIdx) => {
      const htmlTag = block.kind === 'heading'
        ? `h${Math.min(6, Math.max(1, Number(block.level) || 2))}`
        : ({
            paragraph: 'p',
            blockquote: 'blockquote',
            bullet_list: 'ul',
            ordered_list: 'ol',
            task_list: 'ul',
            code_block: 'pre',
            horizontal_rule: 'hr',
            table: 'table',
          })[block.kind] || 'p';
      const blockEl = document.createElement(htmlTag);
      blockEl.dataset.blockId = block.id;
      const styleKey = block.kind === 'heading'
        ? 'heading'
        : block.kind === 'paragraph'
          ? 'paragraph'
          : block.kind === 'table'
            ? 'table'
            : block.kind === 'code_block'
              ? 'code'
              : 'list';
      if (style[styleKey]) blockEl.className = style[styleKey];
      if (block.kind === 'ordered_list' && block.start > 1) blockEl.start = block.start;
      if (block.kind === 'task_list') blockEl.setAttribute('aria-label', 'Tasks');

      if (block.kind === 'horizontal_rule') {
        rootDiv.appendChild(blockEl);
        return;
      }
      if (block.kind === 'bullet_list' || block.kind === 'ordered_list' || block.kind === 'task_list') {
        (block.items || []).forEach((item, idx) => {
          const li = document.createElement('li');
          if (style.list) li.className = style.list;
          if (block.kind === 'task_list') {
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.setAttribute('role', 'checkbox');
            btn.setAttribute('aria-label', item.text || 'Task');
            btn.setAttribute('aria-checked', String(Boolean(item.checked)));
            btn.textContent = item.checked ? '\u2611 ' : '\u2610 ';
            btn.addEventListener('click', () => {
              if (!live || !current || !current.editable) {
                sendEvent({ tag: 'Rejected', value: { reason: 'readonly' } });
                return;
              }
              const before = cloneBlock(block, blockIdx);
              activeBlockId = block.id;
              item.checked = !item.checked;
              pushUndoEntry({
                kind: 'block_replace',
                index: blockIdx,
                before,
                after: cloneBlock(block, blockIdx),
                beforeSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: 0, end: 0 },
                afterSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: 0, end: 0 },
              });
              renderDoc();
              emitChanged();
            }, { signal: sig });
            li.appendChild(btn);
          }
          const span = document.createElement('span');
          span.textContent = item.text || '';
          if (editable) {
            span.contentEditable = 'true';
            span.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: sig });
            span.addEventListener(
              'paste',
              applyPlainPasteToSimpleText(
                span,
                () => item.text || '',
                (next) => {
                  item.text = next;
                  block.text = (block.items || []).map((x) => x.text).join('\n');
                },
                (offset, removed, inserted, beforeRange, afterRange) => {
                  activeBlockId = block.id;
                  pushUndoEntry({
                    kind: 'text_splice',
                    blockIdx,
                    blockId: block.id,
                    subKind: 'list_item',
                    inlineIdx: idx,
                    rowIdx: -1,
                    colIdx: -1,
                    offset,
                    removed,
                    inserted,
                    beforeSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: beforeRange.start, end: beforeRange.end },
                    afterSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: afterRange.start, end: afterRange.end },
                  });
                },
              ),
              { signal: sig },
            );
            span.addEventListener('input', () => {
              if (!live || !current || !current.editable) return;
              const oldStr = item.text || '';
              const newStr = span.textContent || '';
              if (oldStr === newStr) return;
              const sp = computeStringSplice(oldStr, newStr);
              activeBlockId = block.id;
              item.text = newStr;
              block.text = (block.items || []).map((x) => x.text).join('\n');
              pushUndoEntry({
                kind: 'text_splice',
                blockIdx,
                blockId: block.id,
                subKind: 'list_item',
                inlineIdx: idx,
                rowIdx: -1,
                colIdx: -1,
                offset: sp.offset,
                removed: sp.removed,
                inserted: sp.inserted,
                beforeSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: sp.offset, end: sp.offset + sp.removed.length },
                afterSel: { blockId: block.id, subKind: 'list_item', inlineIdx: idx, start: sp.offset + sp.inserted.length, end: sp.offset + sp.inserted.length },
              });
              emitChanged();
            }, { signal: sig });
          }
          li.appendChild(span);
          blockEl.appendChild(li);
        });
        rootDiv.appendChild(blockEl);
        return;
      }
      if (block.kind === 'table') {
        const thead = document.createElement('thead');
        const tbody = document.createElement('tbody');
        (block.rows || []).forEach((row, rIdx) => {
          const tr = document.createElement('tr');
          (row.cells || []).forEach((cellText, cIdx) => {
            const cell = document.createElement(row.header || rIdx === 0 ? 'th' : 'td');
            if (style.cell) cell.className = style.cell;
            cell.textContent = cellText;
            if (editable) {
              cell.contentEditable = 'true';
              cell.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: sig });
              cell.addEventListener(
                'paste',
                applyPlainPasteToSimpleText(
                  cell,
                  () => row.cells[cIdx] || '',
                  (next) => {
                    row.cells[cIdx] = next;
                    block.text = (block.rows || []).map((r) => r.cells.join(' | ')).join('\n');
                  },
                  (offset, removed, inserted, beforeRange, afterRange) => {
                    activeBlockId = block.id;
                    pushUndoEntry({
                      kind: 'text_splice',
                      blockIdx,
                      blockId: block.id,
                      subKind: 'table_cell',
                      inlineIdx: -1,
                      rowIdx: rIdx,
                      colIdx: cIdx,
                      offset,
                      removed,
                      inserted,
                      beforeSel: { blockId: block.id, subKind: 'table_cell', rowIdx: rIdx, colIdx: cIdx, start: beforeRange.start, end: beforeRange.end },
                      afterSel: { blockId: block.id, subKind: 'table_cell', rowIdx: rIdx, colIdx: cIdx, start: afterRange.start, end: afterRange.end },
                    });
                  },
                ),
                { signal: sig },
              );
              cell.addEventListener('input', () => {
                if (!live || !current || !current.editable) return;
                const oldStr = row.cells[cIdx] || '';
                const newStr = cell.textContent || '';
                if (oldStr === newStr) return;
                const sp = computeStringSplice(oldStr, newStr);
                activeBlockId = block.id;
                row.cells[cIdx] = newStr;
                block.text = (block.rows || []).map((r) => r.cells.join(' | ')).join('\n');
                pushUndoEntry({
                  kind: 'text_splice',
                  blockIdx,
                  blockId: block.id,
                  subKind: 'table_cell',
                  inlineIdx: -1,
                  rowIdx: rIdx,
                  colIdx: cIdx,
                  offset: sp.offset,
                  removed: sp.removed,
                  inserted: sp.inserted,
                  beforeSel: { blockId: block.id, subKind: 'table_cell', rowIdx: rIdx, colIdx: cIdx, start: sp.offset, end: sp.offset + sp.removed.length },
                  afterSel: { blockId: block.id, subKind: 'table_cell', rowIdx: rIdx, colIdx: cIdx, start: sp.offset + sp.inserted.length, end: sp.offset + sp.inserted.length },
                });
                emitChanged();
              }, { signal: sig });
            }
            tr.appendChild(cell);
          });
          (rIdx === 0 ? thead : tbody).appendChild(tr);
        });
        blockEl.appendChild(thead);
        blockEl.appendChild(tbody);
        rootDiv.appendChild(blockEl);
        return;
      }
      if (block.kind === 'code_block') {
        const code = document.createElement('code');
        code.textContent = block.text || '';
        if (editable) {
          code.contentEditable = 'true';
          code.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: sig });
          code.addEventListener(
            'paste',
            applyPlainPasteToSimpleText(
              code,
              () => block.text || '',
              (next) => { block.text = next; },
              (offset, removed, inserted, beforeRange, afterRange) => {
                activeBlockId = block.id;
                pushUndoEntry({
                  kind: 'text_splice',
                  blockIdx,
                  blockId: block.id,
                  subKind: 'code',
                  inlineIdx: -1,
                  rowIdx: -1,
                  colIdx: -1,
                  offset,
                  removed,
                  inserted,
                  beforeSel: { blockId: block.id, subKind: 'code', start: beforeRange.start, end: beforeRange.end },
                  afterSel: { blockId: block.id, subKind: 'code', start: afterRange.start, end: afterRange.end },
                });
              },
            ),
            { signal: sig },
          );
          code.addEventListener('input', () => {
            if (!live || !current || !current.editable) return;
            const oldStr = block.text || '';
            const newStr = code.textContent || '';
            if (oldStr === newStr) return;
            const sp = computeStringSplice(oldStr, newStr);
            activeBlockId = block.id;
            block.text = newStr;
            pushUndoEntry({
              kind: 'text_splice',
              blockIdx,
              blockId: block.id,
              subKind: 'code',
              inlineIdx: -1,
              rowIdx: -1,
              colIdx: -1,
              offset: sp.offset,
              removed: sp.removed,
              inserted: sp.inserted,
              beforeSel: { blockId: block.id, subKind: 'code', start: sp.offset, end: sp.offset + sp.removed.length },
              afterSel: { blockId: block.id, subKind: 'code', start: sp.offset + sp.inserted.length, end: sp.offset + sp.inserted.length },
            });
            emitChanged();
          }, { signal: sig });
        }
        blockEl.appendChild(code);
        rootDiv.appendChild(blockEl);
        return;
      }

      renderInlines(blockEl, block, style);
      if (editable) {
        blockEl.contentEditable = 'true';
        blockEl.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: sig });
        blockEl.addEventListener('paste', (e) => {

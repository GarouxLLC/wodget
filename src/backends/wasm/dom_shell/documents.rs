//! Policy-bound Tier 2 `document_editor` host `view` adapter chunk
//! (`has_document_editor`). Operates strictly behind the opaque `OP_SYNC_HOST`
//! container boundary over ordinary typed `DocDocument` records with ZERO
//! `actor_doc_call` or built-in `doc_engine` VM hooks.

pub(super) const HOST_VIEW_DOCUMENT_EDITOR: &str = r#"
    if (adapter === 'document_editor') {
      let live = true;
      let current = null;
      let docState = { blocks: [], outline: [] };
      let sequence = 0;
      let lastCommandSeq = -1;
      let activeBlockId = '';
      const undoStack = [];
      const redoStack = [];
      let undoBytes = 0;
      let redoBytes = 0;
      const MAX_HISTORY_ENTRIES = 64;
      const MAX_HISTORY_BYTES = 256 * 1024;
      const events = new AbortController();
      let domAbort = new AbortController();

      el.setAttribute('role', 'textbox');
      el.setAttribute('aria-multiline', 'true');
      if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', 'Document editor');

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

      const extractInlinesFromDom = (blockEl, block) => {
        const collected = [];
        const addMark = (list, kind, href) => {
          if (list.some((m) => m.kind === kind)) return list;
          return [...list, { kind, href: href || '' }];
        };
        const walk = (node, activeMarks) => {
          if (node.nodeType === Node.TEXT_NODE) {
            const txt = node.nodeValue || '';
            if (txt.length > 0) {
              collected.push({
                id: '',
                kind: 'text',
                text: txt,
                marks: activeMarks,
                key: '',
                alt: '',
              });
            }
            return;
          }
          if (node.nodeType !== Node.ELEMENT_NODE) return;
          const tag = node.tagName;
          const inlineKind = node.dataset ? node.dataset.inlineKind : '';
          if (inlineKind === 'reference') {
            collected.push({
              id: node.dataset.inlineId || '',
              kind: 'reference',
              text: node.textContent || node.dataset.inlineKey || '',
              marks: [],
              key: node.dataset.inlineKey || '',
              alt: '',
            });
            return;
          }
          if (inlineKind === 'image') {
            collected.push({
              id: node.dataset.inlineId || '',
              kind: 'image',
              text: '',
              marks: [],
              key: node.dataset.inlineKey || '',
              alt: node.dataset.inlineAlt || node.getAttribute('aria-label') || '',
            });
            return;
          }
          if (tag === 'BR') {
            collected.push({
              id: '',
              kind: 'hard_break',
              text: '',
              marks: [],
              key: '',
              alt: '',
            });
            return;
          }
          let nextMarks = activeMarks;
          if (tag === 'STRONG' || tag === 'B') nextMarks = addMark(nextMarks, 'strong', '');
          else if (tag === 'EM' || tag === 'I') nextMarks = addMark(nextMarks, 'emphasis', '');
          else if (tag === 'S' || tag === 'DEL' || tag === 'STRIKE') nextMarks = addMark(nextMarks, 'strike', '');
          else if (tag === 'CODE') nextMarks = addMark(nextMarks, 'code', '');
          else if (node.getAttribute('role') === 'link' || tag === 'A') {
            nextMarks = addMark(nextMarks, 'link', (node.dataset && node.dataset.href) || node.getAttribute('href') || '');
          }
          for (const child of Array.from(node.childNodes)) {
            walk(child, nextMarks);
          }
        };
        for (const child of Array.from(blockEl.childNodes)) {
          walk(child, []);
        }
        // Ignore a single trailing browser placeholder <br> inside an empty contentEditable block.
        if (collected.length === 1 && collected[0].kind === 'hard_break') {
          collected.length = 0;
        }
        return normalizeInlines(collected, block.id, block.inlines);
      };

      const inlinesEqual = (a, b) => {
        if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
        for (let i = 0; i < a.length; i += 1) {
          const x = a[i], y = b[i];
          if (x.kind !== y.kind || x.text !== y.text || x.key !== y.key || x.alt !== y.alt || marksKey(x.marks) !== marksKey(y.marks)) {
            return false;
          }
        }
        return true;
      };

      const findSingleInlineSplice = (prevInlines, nextInlines) => {
        if (!Array.isArray(prevInlines) || !Array.isArray(nextInlines) || prevInlines.length !== nextInlines.length) {
          return null;
        }
        let changedIdx = -1;
        for (let i = 0; i < prevInlines.length; i += 1) {
          const a = prevInlines[i], b = nextInlines[i];
          if (a.kind !== b.kind || a.key !== b.key || a.alt !== b.alt || marksKey(a.marks) !== marksKey(b.marks)) {
            return null;
          }
          if (a.text !== b.text) {
            if (changedIdx !== -1 || a.kind !== 'text') return null;
            changedIdx = i;
          }
        }
        if (changedIdx < 0) return null;
        let baseOffset = 0;
        for (let i = 0; i < changedIdx; i += 1) {
          const inln = prevInlines[i];
          if (inln.kind === 'hard_break') baseOffset += 1;
          else if (inln.kind !== 'image') baseOffset += (inln.text || '').length;
        }
        const sp = computeStringSplice(prevInlines[changedIdx].text, nextInlines[changedIdx].text);
        return { inlineIdx: changedIdx, baseOffset, ...sp };
      };

      const getElementTextOffsets = (container) => {
        const sel = document.getSelection();
        if (!sel || sel.rangeCount === 0) return null;
        const range = sel.getRangeAt(0);
        if (!container.contains(range.startContainer) || !container.contains(range.endContainer)) {
          return null;
        }
        const measurePoint = (targetNode, targetOffset) => {
          let total = 0;
          let found = false;
          const walk = (node) => {
            if (found) return;
            if (node === targetNode) {
              if (node.nodeType === Node.TEXT_NODE) {
                total += Math.min(targetOffset, (node.nodeValue || '').length);
                found = true;
                return;
              }
              const children = node.childNodes;
              const limit = Math.min(targetOffset, children.length);
              for (let i = 0; i < limit; i += 1) {
                walk(children[i]);
                if (found) return;
              }
              found = true;
              return;
            }
            if (node.nodeType === Node.TEXT_NODE) {
              total += (node.nodeValue || '').length;
              return;
            }
            if (node.nodeType === Node.ELEMENT_NODE) {
              if (node.tagName === 'BR') {
                total += 1;
                return;
              }
              const ik = node.dataset ? node.dataset.inlineKind : '';
              if (ik === 'image') return;
              for (const ch of Array.from(node.childNodes)) {
                walk(ch);
                if (found) return;
              }
            }
          };
          walk(container);
          return total;
        };
        const a = measurePoint(range.startContainer, range.startOffset);
        const b = measurePoint(range.endContainer, range.endOffset);
        return a <= b ? { start: a, end: b } : { start: b, end: a };
      };

      const restoreElementSelection = (container, startOff, endOff) => {
        if (!container || !container.isConnected) return;
        const resolvePoint = (targetOff) => {
          let remaining = Math.max(0, Number(targetOff) || 0);
          let lastText = null;
          const walk = (node) => {
            if (node.nodeType === Node.TEXT_NODE) {
              const len = (node.nodeValue || '').length;
              lastText = node;
              if (remaining <= len) return [node, remaining];
              remaining -= len;
              return null;
            }
            if (node.nodeType === Node.ELEMENT_NODE) {
              if (node.tagName === 'BR') {
                if (remaining === 0) {
                  const p = node.parentNode;
                  const idx = Array.prototype.indexOf.call(p.childNodes, node);
                  return [p, idx];
                }
                remaining = Math.max(0, remaining - 1);
                return null;
              }
              const ik = node.dataset ? node.dataset.inlineKind : '';
              if (ik === 'image') return null;
              for (const ch of Array.from(node.childNodes)) {
                const hit = walk(ch);
                if (hit) return hit;
              }
            }
            return null;
          };
          const found = walk(container);
          if (found) return found;
          if (lastText) return [lastText, (lastText.nodeValue || '').length];
          return [container, container.childNodes.length];
        };
        try {
          const s = resolvePoint(startOff);
          const e = resolvePoint(endOff);
          const sel = document.getSelection();
          if (!sel) return;
          const range = document.createRange();
          range.setStart(s[0], s[1]);
          range.setEnd(e[0], e[1]);
          sel.removeAllRanges();
          sel.addRange(range);
        } catch {}
      };

      const spliceInlinesAtRange = (block, startOff, endOff, insertedText) => {
        const baseInlines = (Array.isArray(block.inlines) && block.inlines.length)
          ? block.inlines.map((i, idx) => cloneInline(i, idx))
          : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
        const totalLen = flattenInlinesText(baseInlines).length;
        const s = Math.max(0, Math.min(totalLen, startOff));
        const e = Math.max(s, Math.min(totalLen, endOff));

        const out = [];
        let pos = 0;
        let inserted = false;
        let inheritedMarks = [];

        for (const inln of baseInlines) {
          if (inln.kind === 'image') {
            if (pos < s || pos > e) out.push(inln);
            continue;
          }
          const unitLen = inln.kind === 'hard_break' ? 1 : (inln.text || '').length;
          const runStart = pos;
          const runEnd = pos + unitLen;
          pos = runEnd;

          if (runEnd < s || (runEnd === s && s < totalLen && unitLen > 0 && inserted)) {
            out.push(inln);
            continue;
          }
          if (runStart > e) {
            if (!inserted) {
              if (insertedText.length > 0) {
                out.push({ id: '', kind: 'text', text: insertedText, marks: inheritedMarks, key: '', alt: '' });
              }
              inserted = true;
            }
            out.push(inln);
            continue;
          }

          if (inln.kind === 'text') {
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
          } else if (inln.kind === 'hard_break') {
            if (runStart === s && runStart === e) {
              if (!inserted) {
                if (insertedText.length > 0) {
                  out.push({ id: '', kind: 'text', text: insertedText, marks: inheritedMarks, key: '', alt: '' });
                }
                inserted = true;
              }
              out.push(inln);
            } else if (!inserted) {
              if (insertedText.length > 0) {
                out.push({ id: '', kind: 'text', text: insertedText, marks: inheritedMarks, key: '', alt: '' });
              }
              inserted = true;
            }
          } else {
            // Atomic reference inline
            if (s === e && runStart === s) {
              if (!inserted) {
                if (insertedText.length > 0) {
                  out.push({ id: '', kind: 'text', text: insertedText, marks: [], key: '', alt: '' });
                }
                inserted = true;
              }
              out.push(inln);
            } else if (s === e && runEnd === s) {
              out.push(inln);
              if (!inserted) {
                if (insertedText.length > 0) {
                  out.push({ id: '', kind: 'text', text: insertedText, marks: [], key: '', alt: '' });
                }
                inserted = true;
              }
            } else if (!inserted) {
              if (insertedText.length > 0) {
                out.push({ id: '', kind: 'text', text: insertedText, marks: [], key: '', alt: '' });
              }
              inserted = true;
            }
          }
        }

        if (!inserted && insertedText.length > 0) {
          out.push({ id: '', kind: 'text', text: insertedText, marks: inheritedMarks, key: '', alt: '' });
        }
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
        dispatchJsonEvent(getLid(), {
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
        dispatchJsonEvent(getLid(), {
          tag: 'Changed',
          value: {
            revision: Number(current.revision) || 0,
            sequence,
            document: cloneDoc(docState),
          },
        });
        emitSelection();
      };

      const renderInlines = (target, block, style) => {
        const inlines = Array.isArray(block.inlines) && block.inlines.length
          ? block.inlines
          : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
        for (const inln of inlines) {
          if (inln.kind === 'hard_break') {
            target.appendChild(document.createElement('br'));
            continue;
          }
          if (inln.kind === 'reference') {
            const ref = document.createElement('span');
            if (style.reference) ref.className = style.reference;
            ref.dataset.inlineKind = 'reference';
            ref.dataset.inlineId = inln.id || '';
            ref.dataset.inlineKey = inln.key || '';
            ref.contentEditable = 'false';
            ref.textContent = inln.text || inln.key || '';
            target.appendChild(ref);
            continue;
          }
          if (inln.kind === 'image') {
            const imgLabel = document.createElement('span');
            if (style.image) imgLabel.className = style.image;
            imgLabel.dataset.inlineKind = 'image';
            imgLabel.dataset.inlineId = inln.id || '';
            imgLabel.dataset.inlineKey = inln.key || '';
            imgLabel.dataset.inlineAlt = inln.alt || '';
            imgLabel.contentEditable = 'false';
            imgLabel.setAttribute('role', 'img');
            imgLabel.setAttribute('aria-label', inln.alt || inln.key || 'Image');
            imgLabel.textContent = inln.alt || inln.key || 'Image';
            target.appendChild(imgLabel);
            continue;
          }
          let node = document.createTextNode(inln.text || '');
          for (const mark of [...(inln.marks || [])].reverse()) {
            const tag = ({ strong: 'strong', emphasis: 'em', strike: 's', code: 'code', link: 'span' })[mark.kind] || 'span';
            const wrap = document.createElement(tag);
            if (mark.kind === 'code' && style.code) wrap.className = style.code;
            else if (style.selection) wrap.className = style.selection;
            if (mark.kind === 'link') {
              wrap.setAttribute('role', 'link');
              wrap.setAttribute('aria-disabled', 'true');
              wrap.dataset.href = mark.href || '';
            }
            wrap.appendChild(node);
            node = wrap;
          }
          target.appendChild(node);
        }
      };

      const applyPlainPasteToSimpleText = (container, oldText, applyNextText, onSplice) => (e) => {
        e.preventDefault();
        const dt = e.clipboardData;
        const types = dt ? Array.from(dt.types || []) : [];
        if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
          dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'paste_rejected' } });
          return;
        }
        const pasted = dt.getData('text/plain').replace(/\r\n/g, '\n').replace(/\r/g, '\n');
        const currentStr = oldText();
        const offsets = getElementTextOffsets(container) || { start: currentStr.length, end: currentStr.length };
        const nextStr = currentStr.slice(0, offsets.start) + pasted + currentStr.slice(offsets.end);
        const caret = offsets.start + pasted.length;
        onSplice(offsets.start, currentStr.slice(offsets.start, offsets.end), pasted, offsets, { start: caret, end: caret });
        applyNextText(nextStr);
        container.textContent = nextStr;
        restoreElementSelection(container, caret, caret);
        emitChanged();
      };

      const restoreSelectionState = (selState) => {
        if (!selState || !selState.blockId) return;
        const blockEl = el.querySelector(`[data-block-id="${CSS.escape(selState.blockId)}"]`);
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
                    dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'readonly' } });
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
              e.preventDefault();
              const dt = e.clipboardData;
              const types = dt ? Array.from(dt.types || []) : [];
              if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
                dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'paste_rejected' } });
                return;
              }
              const pasted = dt.getData('text/plain').replace(/\r\n/g, '\n').replace(/\r/g, '\n');
              const prevInlines = (Array.isArray(block.inlines) && block.inlines.length)
                ? block.inlines
                : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
              const curTextLen = flattenInlinesText(prevInlines).length;
              const offsets = getElementTextOffsets(blockEl) || { start: curTextLen, end: curTextLen };
              const nextInlines = spliceInlinesAtRange(block, offsets.start, offsets.end, pasted);
              const nextText = flattenInlinesText(nextInlines);
              if (nextText === block.text && inlinesEqual(prevInlines, nextInlines)) return;

              activeBlockId = block.id;
              const caret = offsets.start + pasted.length;
              const singleSplice = findSingleInlineSplice(prevInlines, nextInlines);
              if (singleSplice) {
                block.inlines = nextInlines;
                block.text = nextText;
                pushUndoEntry({
                  kind: 'text_splice',
                  blockIdx,
                  blockId: block.id,
                  subKind: 'inline',
                  inlineIdx: singleSplice.inlineIdx,
                  rowIdx: -1,
                  colIdx: -1,
                  offset: singleSplice.offset,
                  removed: singleSplice.removed,
                  inserted: singleSplice.inserted,
                  beforeSel: { blockId: block.id, subKind: 'inline', start: offsets.start, end: offsets.end },
                  afterSel: { blockId: block.id, subKind: 'inline', start: caret, end: caret },
                });
              } else {
                const before = cloneBlock(block, blockIdx);
                block.inlines = nextInlines;
                block.text = nextText;
                pushUndoEntry({
                  kind: 'block_replace',
                  index: blockIdx,
                  before,
                  after: cloneBlock(block, blockIdx),
                  beforeSel: { blockId: block.id, subKind: 'inline', start: offsets.start, end: offsets.end },
                  afterSel: { blockId: block.id, subKind: 'inline', start: caret, end: caret },
                });
              }
              blockEl.replaceChildren();
              renderInlines(blockEl, block, style);
              restoreElementSelection(blockEl, caret, caret);
              emitChanged();
            }, { signal: sig });
            blockEl.addEventListener('input', () => {
              if (!live || !current || !current.editable) return;
              const prevInlines = (Array.isArray(block.inlines) && block.inlines.length)
                ? block.inlines
                : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
              const nextInlines = extractInlinesFromDom(blockEl, block);
              const nextText = flattenInlinesText(nextInlines);
              if (nextText === block.text && inlinesEqual(prevInlines, nextInlines)) return;

              activeBlockId = block.id;
              const singleSplice = findSingleInlineSplice(prevInlines, nextInlines);
              if (singleSplice) {
                block.inlines = nextInlines;
                block.text = nextText;
                const absOff = singleSplice.baseOffset + singleSplice.offset;
                pushUndoEntry({
                  kind: 'text_splice',
                  blockIdx,
                  blockId: block.id,
                  subKind: 'inline',
                  inlineIdx: singleSplice.inlineIdx,
                  rowIdx: -1,
                  colIdx: -1,
                  offset: singleSplice.offset,
                  removed: singleSplice.removed,
                  inserted: singleSplice.inserted,
                  beforeSel: { blockId: block.id, subKind: 'inline', start: absOff, end: absOff + singleSplice.removed.length },
                  afterSel: { blockId: block.id, subKind: 'inline', start: absOff + singleSplice.inserted.length, end: absOff + singleSplice.inserted.length },
                });
              } else {
                const before = cloneBlock(block, blockIdx);
                const afterOffsets = getElementTextOffsets(blockEl) || { start: nextText.length, end: nextText.length };
                block.inlines = nextInlines;
                block.text = nextText;
                pushUndoEntry({
                  kind: 'block_replace',
                  index: blockIdx,
                  before,
                  after: cloneBlock(block, blockIdx),
                  beforeSel: { blockId: block.id, subKind: 'inline', start: afterOffsets.start, end: afterOffsets.end },
                  afterSel: { blockId: block.id, subKind: 'inline', start: afterOffsets.start, end: afterOffsets.end },
                });
              }
              emitChanged();
            }, { signal: sig });
          }
          rootDiv.appendChild(blockEl);
        });

        el.replaceChildren(rootDiv);
      };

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
          dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'readonly' } });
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
          const newId = `b${docState.blocks.length + 1}`;
          const newKind = String(cmd.mark || 'paragraph') || 'paragraph';
          const txt = String(cmd.text || '');
          const newBlock = {
            id: newId,
            kind: newKind,
            level: newKind === 'heading' ? Math.min(6, Math.max(1, Number(cmd.level) || 2)) : 0,
            start: newKind === 'ordered_list' ? 1 : 0,
            language: String(cmd.language || ''),
            text: txt,
            inlines: [{ id: `${newId}-i1`, kind: 'text', text: txt, marks: [], key: '', alt: '' }],
            items: (newKind === 'bullet_list' || newKind === 'ordered_list' || newKind === 'task_list')
              ? [{ id: `${newId}-i1`, text: txt, checked: false }]
              : [],
            rows: [],
          };
          const insertIdx = docState.blocks.length;
          docState.blocks.push(newBlock);
          activeBlockId = newId;
          pushUndoEntry({
            kind: 'block_insert',
            index: insertIdx,
            block: cloneBlock(newBlock, insertIdx),
            beforeSel: { blockId: prevActive, subKind: 'inline', start: 0, end: 0 },
            afterSel: { blockId: newId, subKind: 'inline', start: txt.length, end: txt.length },
          });
          renderDoc();
          emitChanged();
          return true;
        }

        const before = cloneBlock(target, targetIdx);
        if (kind === 'set_heading') {
          const lvl = Number(cmd.level) || 0;
          if (lvl <= 0) { target.kind = 'paragraph'; target.level = 0; }
          else { target.kind = 'heading'; target.level = Math.min(6, Math.max(1, lvl)); }
        } else if (kind === 'set_paragraph') {
          target.kind = 'paragraph'; target.level = 0;
        } else if (kind === 'toggle_mark') {
          const mk = String(cmd.mark || '');
          if (!['strong', 'emphasis', 'strike', 'code'].includes(mk)) return false;
          if (!target.inlines.length) {
            target.inlines = [{ id: `${target.id}-i1`, kind: 'text', text: target.text || '', marks: [], key: '', alt: '' }];
          }
          const allHave = target.inlines.filter((i) => i.kind === 'text').every((i) => i.marks.some((m) => m.kind === mk));
          for (const inln of target.inlines) {
            if (inln.kind !== 'text') continue;
            if (allHave) inln.marks = inln.marks.filter((m) => m.kind !== mk);
            else if (!inln.marks.some((m) => m.kind === mk)) inln.marks.push({ kind: mk, href: '' });
          }
        } else if (kind === 'toggle_task' && target.kind === 'task_list') {
          const idx = Number(cmd.index) || 0;
          if (!target.items[idx]) return false;
          target.items[idx].checked = !target.items[idx].checked;
        } else if (kind === 'set_block_text') {
          target.text = String(cmd.text || '');
          target.inlines = [{ id: `${target.id}-i1`, kind: 'text', text: target.text, marks: [], key: '', alt: '' }];
        } else {
          dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'unsupported_context' } });
          return false;
        }
        pushUndoEntry({
          kind: 'block_replace',
          index: targetIdx,
          before,
          after: cloneBlock(target, targetIdx),
          beforeSel: { blockId: target.id, subKind: 'inline', start: 0, end: 0 },
          afterSel: { blockId: target.id, subKind: 'inline', start: 0, end: 0 },
        });
        renderDoc();
        emitChanged();
        return true;
      };

      return {
        update(v) {
          if (!live || !v || !v.document) return;
          const isFirst = current === null;
          const prevRev = current ? Number(current.revision) : null;
          const prevEditable = current ? Boolean(current.editable) : null;
          const nextRev = Number(v.revision);
          const revChanged = !isFirst && prevRev !== nextRev;
          current = v;
          if (isFirst || revChanged) {
            if (revChanged) {
              clearHistory();
            }
            docState = rebuildOutline(cloneDoc(v.document));
            if (!activeBlockId || !docState.blocks.some((b) => b.id === activeBlockId)) {
              activeBlockId = docState.blocks.length ? docState.blocks[0].id : '';
            }
            renderDoc();
            if (revChanged) {
              queueMicrotask(() => {
                if (live) emitSelection();
              });
            }
          } else if (prevEditable !== Boolean(v.editable)) {
            renderDoc();
          }
          if (isFirst) {
            queueMicrotask(() => {
              if (live) {
                dispatchJsonEvent(getLid(), {
                  tag: 'Ready',
                  value: { revision: Number(v.revision) || 0, blocks: docState.blocks.length },
                });
                emitSelection();
              }
            });
          }
          if (v.command && typeof v.command_seq === 'number' && v.command_seq > lastCommandSeq) {
            lastCommandSeq = v.command_seq;
            const changed = applyCommand(v.command);
            queueMicrotask(() => {
              if (live) {
                dispatchJsonEvent(getLid(), {
                  tag: 'CommandApplied',
                  value: { command_seq: v.command_seq, changed, sequence },
                });
              }
            });
          }
        },
        dispose() {
          live = false;
          domAbort.abort();
          events.abort();
          clearHistory();
          el.replaceChildren();
        },
      };
    }
"#;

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
      const MAX_HISTORY = 64;
      const events = new AbortController();

      el.setAttribute('role', 'textbox');
      el.setAttribute('aria-multiline', 'true');
      if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', 'Document editor');

      const cloneDoc = (doc) => {
        const blocks = Array.isArray(doc && doc.blocks) ? doc.blocks : [];
        return {
          blocks: blocks.map((b, idx) => ({
            id: typeof b.id === 'string' && b.id ? b.id : `b${idx + 1}`,
            kind: typeof b.kind === 'string' && b.kind ? b.kind : 'paragraph',
            level: Number.isInteger(b.level) ? b.level : 0,
            start: Number.isInteger(b.start) ? b.start : 0,
            language: typeof b.language === 'string' ? b.language : '',
            text: typeof b.text === 'string' ? b.text : '',
            inlines: Array.isArray(b.inlines)
              ? b.inlines.map((i, iIdx) => ({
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
                }))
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
          })),
          outline: [],
        };
      };

      const rebuildOutline = (doc) => {
        doc.outline = doc.blocks
          .filter((b) => b.kind === 'heading')
          .map((b) => ({
            node: b.id,
            level: Math.min(6, Math.max(1, Number(b.level) || 1)),
            text: b.text || '',
          }));
        return doc;
      };

      const pushHistory = () => {
        undoStack.push(cloneDoc(docState));
        if (undoStack.length > MAX_HISTORY) undoStack.shift();
        redoStack.length = 0;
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
            ref.textContent = inln.text || inln.key || '';
            target.appendChild(ref);
            continue;
          }
          if (inln.kind === 'image') {
            const imgLabel = document.createElement('span');
            if (style.image) imgLabel.className = style.image;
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
            }
            wrap.appendChild(node);
            node = wrap;
          }
          target.appendChild(node);
        }
      };

      const renderDoc = () => {
        if (!live || !current) return;
        const style = current.style || {};
        const editable = Boolean(current.editable);
        el.setAttribute('aria-readonly', editable ? 'false' : 'true');
        const rootDiv = document.createElement('div');
        if (style.root) rootDiv.className = style.root;

        for (const block of docState.blocks) {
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
            continue;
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
                  pushHistory();
                  activeBlockId = block.id;
                  item.checked = !item.checked;
                  renderDoc();
                  emitChanged();
                }, { signal: events.signal });
                li.appendChild(btn);
              }
              const span = document.createElement('span');
              span.textContent = item.text || '';
              if (editable) {
                span.contentEditable = 'true';
                span.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: events.signal });
                span.addEventListener('input', () => {
                  if (!live || !current || !current.editable) return;
                  pushHistory();
                  item.text = span.textContent || '';
                  block.text = (block.items || []).map((x) => x.text).join('\n');
                  emitChanged();
                }, { signal: events.signal });
              }
              li.appendChild(span);
              blockEl.appendChild(li);
            });
            rootDiv.appendChild(blockEl);
            continue;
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
                  cell.addEventListener('input', () => {
                    if (!live || !current || !current.editable) return;
                    pushHistory();
                    row.cells[cIdx] = cell.textContent || '';
                    block.text = (block.rows || []).map((r) => r.cells.join(' | ')).join('\n');
                    emitChanged();
                  }, { signal: events.signal });
                }
                tr.appendChild(cell);
              });
              (rIdx === 0 ? thead : tbody).appendChild(tr);
            });
            blockEl.appendChild(thead);
            blockEl.appendChild(tbody);
            rootDiv.appendChild(blockEl);
            continue;
          }
          if (block.kind === 'code_block') {
            const code = document.createElement('code');
            code.textContent = block.text || '';
            if (editable) {
              code.contentEditable = 'true';
              code.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: events.signal });
              code.addEventListener('input', () => {
                if (!live || !current || !current.editable) return;
                pushHistory();
                block.text = code.textContent || '';
                emitChanged();
              }, { signal: events.signal });
            }
            blockEl.appendChild(code);
            rootDiv.appendChild(blockEl);
            continue;
          }

          renderInlines(blockEl, block, style);
          if (editable) {
            blockEl.contentEditable = 'true';
            blockEl.addEventListener('focus', () => { activeBlockId = block.id; emitSelection(); }, { signal: events.signal });
            blockEl.addEventListener('paste', (e) => {
              e.preventDefault();
              const dt = e.clipboardData;
              const types = dt ? Array.from(dt.types || []) : [];
              if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
                dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'paste_rejected' } });
                return;
              }
              pushHistory();
              const pasted = dt.getData('text/plain');
              block.text = (block.text || '') + pasted;
              block.inlines = [{ id: `${block.id}-i1`, kind: 'text', text: block.text, marks: [], key: '', alt: '' }];
              renderDoc();
              emitChanged();
            }, { signal: events.signal });
            blockEl.addEventListener('input', () => {
              if (!live || !current || !current.editable) return;
              pushHistory();
              block.text = blockEl.textContent || '';
              block.inlines = [{ id: `${block.id}-i1`, kind: 'text', text: block.text, marks: [], key: '', alt: '' }];
              emitChanged();
            }, { signal: events.signal });
          }
          rootDiv.appendChild(blockEl);
        }

        el.replaceChildren(rootDiv);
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
          redoStack.push(cloneDoc(docState));
          docState = rebuildOutline(undoStack.pop());
          renderDoc();
          emitChanged();
          return true;
        }
        if (kind === 'redo') {
          if (!redoStack.length) return false;
          undoStack.push(cloneDoc(docState));
          docState = rebuildOutline(redoStack.pop());
          renderDoc();
          emitChanged();
          return true;
        }
        const targetId = (typeof cmd.block_id === 'string' && cmd.block_id) ? cmd.block_id : activeBlockId;
        const target = docState.blocks.find((b) => b.id === targetId) || docState.blocks[0];
        if (!target) return false;
        pushHistory();
        if (kind === 'set_heading') {
          const lvl = Number(cmd.level) || 0;
          if (lvl <= 0) { target.kind = 'paragraph'; target.level = 0; }
          else { target.kind = 'heading'; target.level = Math.min(6, Math.max(1, lvl)); }
        } else if (kind === 'set_paragraph') {
          target.kind = 'paragraph'; target.level = 0;
        } else if (kind === 'toggle_mark') {
          const mk = String(cmd.mark || '');
          if (!['strong', 'emphasis', 'strike', 'code'].includes(mk)) { undoStack.pop(); return false; }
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
          if (!target.items[idx]) { undoStack.pop(); return false; }
          target.items[idx].checked = !target.items[idx].checked;
        } else if (kind === 'set_block_text') {
          target.text = String(cmd.text || '');
          target.inlines = [{ id: `${target.id}-i1`, kind: 'text', text: target.text, marks: [], key: '', alt: '' }];
        } else if (kind === 'insert_block') {
          const newId = `b${docState.blocks.length + 1}`;
          const newKind = String(cmd.mark || 'paragraph');
          const txt = String(cmd.text || '');
          docState.blocks.push({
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
          });
          activeBlockId = newId;
        } else {
          undoStack.pop();
          dispatchJsonEvent(getLid(), { tag: 'Rejected', value: { reason: 'unsupported_context' } });
          return false;
        }
        renderDoc();
        emitChanged();
        return true;
      };

      return {
        update(v) {
          if (!live || !v || !v.document) return;
          const isFirst = current === null;
          const prevRev = current ? Number(current.revision) : null;
          current = v;
          if (isFirst || prevRev !== Number(v.revision)) {
            docState = rebuildOutline(cloneDoc(v.document));
            if (!activeBlockId && docState.blocks.length) activeBlockId = docState.blocks[0].id;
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
          events.abort();
          undoStack.length = 0;
          redoStack.length = 0;
          el.replaceChildren();
        },
      };
    }
"#;

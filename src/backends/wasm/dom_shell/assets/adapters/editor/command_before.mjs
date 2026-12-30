          const prevInlines = (Array.isArray(block.inlines) && block.inlines.length)
            ? block.inlines
            : [{ id: `${block.id}-i1`, kind: 'text', text: block.text || '', marks: [], key: '', alt: '' }];
          const curSelLen = totalInlinesSelectionLen(prevInlines);
          const offsets = getElementTextOffsets(blockEl) || { start: curSelLen, end: curSelLen };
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
            const nextSelLen = totalInlinesSelectionLen(nextInlines);
            const afterOffsets = getElementTextOffsets(blockEl) || { start: nextSelLen, end: nextSelLen };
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


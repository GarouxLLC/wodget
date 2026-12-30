  const applyPlainPasteToSimpleText = (container, oldText, applyNextText, onSplice) => (e) => {
    e.preventDefault();
    if (!live || !current || !current.editable) {
      sendEvent({ tag: 'Rejected', value: { reason: 'readonly' } });
      return;
    }
    const dt = e.clipboardData;
    const types = dt ? Array.from(dt.types || []) : [];
    if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
      sendEvent({ tag: 'Rejected', value: { reason: 'paste_rejected' } });
      return;
    }
    const pasted = dt.getData('text/plain').replace(/\r\n/g, '\n').replace(/\r/g, '\n');
    const currentStr = oldText();
    const offsets = getElementTextOffsets(container) || { start: currentStr.length, end: currentStr.length };
    const nextStr = currentStr.slice(0, offsets.start) + pasted + currentStr.slice(offsets.end);
    const caret = offsets.start + pasted.length;
    onSplice(offsets.start, currentStr.slice(offsets.start, offsets.end), pasted, offsets, { start: caret, end: caret });

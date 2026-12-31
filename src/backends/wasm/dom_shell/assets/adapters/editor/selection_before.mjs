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
          if (node.nodeType === Node.ELEMENT_NODE) {
            const ik = node.dataset ? node.dataset.inlineKind : '';
            if (node.tagName === 'BR' || ik === 'image' || ik === 'reference') {
              if (targetOffset > 0) total += 1;
              found = true;
              return;
            }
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
          const ik = node.dataset ? node.dataset.inlineKind : '';
          if (node.tagName === 'BR' || ik === 'image' || ik === 'reference') {
            if (node.contains(targetNode)) {
              if (targetOffset > 0) total += 1;
              found = true;
              return;
            }
            total += 1;
            return;
          }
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
      const walk = (node) => {
        if (node.nodeType === Node.TEXT_NODE) {
          const len = (node.nodeValue || '').length;
          if (remaining <= len) return [node, remaining];
          remaining -= len;
          return null;
        }
        if (node.nodeType === Node.ELEMENT_NODE) {
          const ik = node.dataset ? node.dataset.inlineKind : '';
          if (node.tagName === 'BR' || ik === 'image' || ik === 'reference') {
            const p = node.parentNode;
            const idx = Array.prototype.indexOf.call(p.childNodes, node);
            if (remaining === 0) return [p, idx];
            remaining -= 1;
            if (remaining === 0) return [p, idx + 1];
            return null;
          }
          for (const ch of Array.from(node.childNodes)) {
            const hit = walk(ch);
            if (hit) return hit;
          }
        }
        return null;
      };
      const found = walk(container);
      if (found) return found;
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


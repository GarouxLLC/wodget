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
      baseOffset += inlineSelectionLen(prevInlines[i]);
    }
    const sp = computeStringSplice(prevInlines[changedIdx].text, nextInlines[changedIdx].text);
    return { inlineIdx: changedIdx, baseOffset, ...sp };
  };


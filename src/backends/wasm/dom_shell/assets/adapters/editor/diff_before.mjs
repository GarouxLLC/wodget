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
    if (collected.length === 1 && collected[0].kind === 'hard_break') {
      collected.length = 0;
    }
    return normalizeInlines(collected, block.id, block.inlines);
  };


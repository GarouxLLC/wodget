    sendEvent({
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


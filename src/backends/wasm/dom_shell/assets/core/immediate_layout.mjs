  function buildLayoutSkeleton(layoutTree) {
    layoutSlots.clear();
    if (!Array.isArray(layoutTree)) {
      throw new Error('LAYOUT_INVALID: layout_tree must be an array');
    }
    let nodeCount = 0;
    const buildNodes = (list, depth) => {
      if (depth > MAX_LAYOUT_DEPTH) {
        throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
      }
      if (!Array.isArray(list)) {
        throw new Error('LAYOUT_INVALID: layout_tree children must be an array');
      }
      const frag = document.createDocumentFragment();
      for (const node of list) {
        if (!node || typeof node !== 'object') {
          throw new Error('LAYOUT_INVALID: layout_tree node must be an object');
        }
        nodeCount += 1;
        if (nodeCount > MAX_LAYOUT_NODES) {
          throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum node count (${MAX_LAYOUT_NODES})`);
        }
        if (node.kind === 'text') {
          if (typeof node.text !== 'string') {
            throw new Error('LAYOUT_INVALID: layout text node must have string text');
          }
          frag.appendChild(document.createTextNode(node.text));
        } else if (node.kind === 'slot') {
          const slotId = typeof node.slot_id === 'string' ? node.slot_id : '';
          if (!SLOT_ID_RE.test(slotId)) {
            throw new Error(`LAYOUT_INVALID: invalid layout slot_id "${slotId}"`);
          }
          if (layoutSlots.has(slotId)) {
            throw new Error(`LAYOUT_INVALID: duplicate layout slot_id "${slotId}"`);
          }
          if (layoutSlots.size >= MAX_LAYOUT_SLOTS) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum slot count (${MAX_LAYOUT_SLOTS})`);
          }
          const slotEl = document.createElement('div');
          slotEl.setAttribute('data-wodget-slot', slotId);
          layoutSlots.set(slotId, slotEl);
          frag.appendChild(slotEl);
        } else if (node.kind === 'element') {
          const tag = typeof node.tag === 'string' ? node.tag.toLowerCase() : '';
          if (!ALLOWED_LAYOUT_TAGS.has(tag)) {
            throw new Error(`LAYOUT_INVALID: disallowed layout tag "${String(node.tag ?? '')}"`);
          }
          if (depth + 1 > MAX_LAYOUT_DEPTH) {
            throw new Error(`LAYOUT_INVALID: layout_tree exceeds maximum depth (${MAX_LAYOUT_DEPTH})`);
          }
          const el = document.createElement(tag);
          if (node.attrs !== undefined) {
            if (!Array.isArray(node.attrs)) {
              throw new Error(`LAYOUT_INVALID: layout attrs for <${tag}> must be an array`);
            }
            for (const pair of node.attrs) {
              if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== 'string' || typeof pair[1] !== 'string') {
                throw new Error(`LAYOUT_INVALID: invalid layout attribute pair on <${tag}>`);
              }
              const k = pair[0];
              if (!isAllowedLayoutAttr(k)) {
                throw new Error(`LAYOUT_INVALID: disallowed layout attribute "${pair[0]}" on <${tag}>`);
              }
              el.setAttribute(k, pair[1]);
            }
          }
          if (node.children !== undefined) {
            if (!Array.isArray(node.children)) {
              throw new Error(`LAYOUT_INVALID: layout children for <${tag}> must be an array`);
            }
            if (node.children.length > 0) {
              el.appendChild(buildNodes(node.children, depth + 1));
            }
          }
          frag.appendChild(el);
        } else {
          throw new Error(`LAYOUT_INVALID: unknown layout node kind "${String(node.kind ?? '')}"`);
        }
      }
      return frag;
    };
    return buildNodes(layoutTree, 0);
  }


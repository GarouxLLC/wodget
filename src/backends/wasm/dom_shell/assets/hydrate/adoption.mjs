  function allocAdoptSynthId(nsKey) {
    const ns = nsKey >>> 0;
    const id = adoptSynthIdCounters.has(ns) ? adoptSynthIdCounters.get(ns) : SYNTH_ADOPT_ID_MIN;
    if (!Number.isSafeInteger(id) || id < SYNTH_ADOPT_ID_MIN || id > SYNTH_ADOPT_ID_MAX) {
      stats.blockedAttacks += 1;
      throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
    }
    adoptSynthIdCounters.set(ns, id + 1);
    return id >>> 0;
  }

  function makeTransientSynthIdAllocator() {
    let next = SYNTH_ADOPT_ID_MIN;
    return () => {
      if (!Number.isSafeInteger(next) || next < SYNTH_ADOPT_ID_MIN || next > SYNTH_ADOPT_ID_MAX) {
        stats.blockedAttacks += 1;
        throw new HydrationMismatchError('SSR_ADOPT_REJECTED: synthetic adopt node ID space exhausted');
      }
      const id = next;
      next = id + 1;
      return id >>> 0;
    };
  }

  function serializeAdoptSubtree(slotName, rootNodeId, containerEl, bindByParentAndIndex, allocSynthId = makeTransientSynthIdAllocator()) {
    const outNodes = [];
    const walk = (parentEl, parentId) => {
      const boundMap = bindByParentAndIndex ? (bindByParentAndIndex.get(parentId) || null) : null;
      const flatChildren = [];
      const rawChildren = parentEl.childNodes || [];
      for (let i = 0; i < rawChildren.length; i++) {
        const ch = rawChildren[i];
        const nextIdx = flatChildren.length;
        const bound = boundMap ? boundMap.get(nextIdx) : null;
        if (
          parentEl.nodeType === 1
          && parentEl.tagName === 'TABLE'
          && ch.nodeType === 1
          && ch.tagName === 'TBODY'
          && ch.attributes.length === 0
          && bound
          && bound.kind === 0
          && bound.ltag === 'tr'
        ) {
          for (const tr of ch.childNodes) flatChildren.push(tr);
        } else {
          flatChildren.push(ch);
        }
      }
      for (let idx = 0; idx < flatChildren.length; idx++) {
        const ch = flatChildren[idx];
        const bound = boundMap ? boundMap.get(idx) : null;
        const nodeId = bound ? bound.nodeId : allocSynthId();
        if(bound)bound.el=ch;
        if (ch.nodeType === 1) {
          const isSvg = ch.namespaceURI === SVG_NS;
          const kind = isSvg ? 1 : 0;
          const tag = isSvg ? ch.tagName : ch.tagName.toLowerCase();
          const attrs = [];
          const attrList = ch.attributes || [];
          for (let ai = 0; ai < attrList.length; ai++) {
            const a = attrList[ai];
            attrs.push([a.name, a.value]);
          }
          outNodes.push({ nodeId, parentId, kind, isOpaque: false, tag, attrs });
          if(!bound?.opaque)walk(ch, nodeId);
        } else if (ch.nodeType === 3) {
          outNodes.push({ nodeId, parentId, kind: 2, isOpaque: false, tag: '', attrs: [] });
        } else if (ch.nodeType === 8) {
          if (ch.nodeValue === 'wte' || ch.nodeValue === 'wt') {
            outNodes.push({ nodeId, parentId, kind: 3, isOpaque: false, tag: '', attrs: [] });
          } else {
            throw new HydrationMismatchError('SSR_ADOPT_REJECTED: unexpected comment node in SSR slot subtree');
          }
        } else {
          throw new HydrationMismatchError(`SSR_ADOPT_REJECTED: unsupported DOM nodeType ${ch.nodeType} in SSR slot subtree`);
        }
      }
      if (boundMap) {
        for (const expectedIdx of boundMap.keys()) {
          if (expectedIdx >= flatChildren.length) {
            throw new HydrationMismatchError(`SSR_HYDRATION_MISMATCH: missing child[${expectedIdx}] under parent ${parentId} in observed SSR DOM`);
          }
        }
      }
    };
    walk(containerEl, rootNodeId);
    const bw = new BW(128 + outNodes.length * 48);
    bw.str(slotName);
    bw.u32(rootNodeId >>> 0);
    bw.u32(outNodes.length);
    for (const n of outNodes) {
      bw.u32(n.nodeId >>> 0);
      bw.u32(n.parentId >>> 0);
      bw.u8(n.kind);
      bw.u8(n.isOpaque ? 1 : 0);
      bw.str(n.tag);
      bw.u32(n.attrs.length);
      for (const [ak, av] of n.attrs) {
        bw.str(ak);
        bw.str(av);
      }
    }
    return bw.out();
  }


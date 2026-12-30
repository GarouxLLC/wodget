      } else if (op === 14) {
        const rid = r.u32(), actorIdx = r.u32(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot denied for actor ${actorIdx}`);
        }
        if (nodes.has(rid) || hasActorRoot(actorIdx)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate BindRoot denied for node ${rid} / actor ${actorIdx}`);
        }
        const slotName = `a${actorIdx}`;
        let el = null;
        for (const cand of rootEl.children) {
          if (cand.getAttribute && cand.getAttribute('data-wodget-slot') === slotName) {
            el = cand;
            break;
          }
        }
        if (!el || el.parentNode !== rootEl || el.dataset.actorRoot !== name) {
          throw new HydrationMismatchError(`missing or mismatched actor root a${actorIdx} (${name})`);
        }
        if (el._isActorRoot || typeof el._actorIdx === 'number') {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindRoot collision on actor root a${actorIdx} (${name})`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`actor root a${actorIdx} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        el._actorIdx = actorIdx;
        el._isActorRoot = true;
        nodes.set(rid, el);
        addActorRoot(actorIdx, el);
      } else if (op === 15) {
        const id = r.u32(), parentId = r.u32(), childIndex = r.u32(), kind = r.u8v(), tagOrText = r.str(), expectedChildren = r.u32();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate node id ${id} in BindNode`);
        }
        const parent = nodes.get(parentId);
        if (!parent) {
          throw new HydrationMismatchError(`missing parent ${parentId} for node ${id}`);
        }
        const parentActor = nodeActorIdx(parent);
        if (parentActor < 0) {
          throw new HydrationMismatchError(`unowned parent ${parentId} for node ${id}`);
        }
        if (expectedActorIdx !== null && parentActor !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindNode denied for node ${id} under parent ${parentId}`);
        }
        if (!isWithinActorRoots(parentActor, parent)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`parent ${parentId} outside actor root for node ${id}`);
        }
        const ltag = (kind === 0 || kind === 1) ? tagOrText.toLowerCase() : '';
        // Unwrap HTML5-parser-inserted implicit <tbody> directly into <table> so
        // hydrated table DOM matches CSR structure 1:1 for all subsequent patches.
        if (
          kind === 0 &&
          ltag === 'tr' &&
          parent.tagName === 'TABLE' &&
          parent.childNodes[childIndex] &&
          parent.childNodes[childIndex].nodeType === 1 &&
          parent.childNodes[childIndex].tagName === 'TBODY' &&
          parent.childNodes[childIndex].attributes.length === 0
        ) {
          const implicitTbody = parent.childNodes[childIndex];
          while (implicitTbody.firstChild) {
            parent.insertBefore(implicitTbody.firstChild, implicitTbody);
          }
          parent.removeChild(implicitTbody);
        }
        const child = parent.childNodes[childIndex];
        if (!child) {
          throw new HydrationMismatchError(`missing child[${childIndex}] under parent ${parentId} for node ${id}`);
        }
        if (child._isActorRoot || (typeof child._actorIdx === 'number' && child._actorIdx !== parentActor)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor bind conflict on node ${id} under parent ${parentId}`);
        }
        if (kind === 3) {
          if (child.nodeType !== 8 || child.nodeValue !== 'wte') {
            throw new HydrationMismatchError(`expected empty-text marker at child[${childIndex}] under parent ${parentId}`);
          }
          const tn = document.createTextNode('');
          tn._actorIdx = parentActor;
          parent.replaceChild(tn, child);
          if (strictHydrationHold) strictHydrateCommentSwaps.push({ parent, tn, comment: child });
          nodes.set(id, tn);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
        } else if (kind === 2) {
          if (child.nodeType !== 3 || child.nodeValue !== tagOrText) {
            throw new HydrationMismatchError(`expected text node at child[${childIndex}] under parent ${parentId}`);
          }
          child._actorIdx = parentActor;
          nodes.set(id, child);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
        } else if (kind === 0 || kind === 1) {
          const nsOk = kind === 1 ? (child.namespaceURI === SVG_NS) : (child.namespaceURI !== SVG_NS);
          if (child.nodeType !== 1 || child.tagName.toLowerCase() !== ltag || !nsOk) {
            throw new HydrationMismatchError(`expected <${tagOrText}> at child[${childIndex}] under parent ${parentId}, got nodeType=${child.nodeType} tag=${child.tagName || ''}`);
          }
          if (expectedChildren !== 0xFFFFFFFF) {
            let actualChildren = child.childNodes.length;
            if (kind === 0 && ltag === 'table' && actualChildren !== expectedChildren) {
              let unwrapped = 0;
              for (const tc of child.childNodes) {
                if (tc.nodeType === 1 && tc.tagName === 'TBODY' && tc.attributes.length === 0) {
                  unwrapped += tc.childNodes.length;
                } else {
                  unwrapped += 1;
                }
              }
              if (unwrapped === expectedChildren) actualChildren = unwrapped;
            }
            if (actualChildren !== expectedChildren) {
              throw new HydrationMismatchError(`child count mismatch on <${tagOrText}> (${id}): expected ${expectedChildren}, got ${actualChildren}`);
            }
          }
          child._wid = id;
          child._actorIdx = parentActor;
          if (kind === 0) {
            if (ltag === 'input' || ltag === 'textarea') {
              stageOrAttachComposition(expectedActorIdx, id, child);
            }
            if (ltag === 'form' && config.profile === 'web-uix-1') child.noValidate = true;
            if (ltag === 'button' && !child.hasAttribute('type')) child.type = 'button';
            if (ltag === 'option' && child.hasAttribute('value')) child._optKey = child.getAttribute('value');
          }
          nodes.set(id, child);
          nodeParent.set(id, parentId);
          { let cs = nodeChildren.get(parentId); if (!cs) { cs = new Set(); nodeChildren.set(parentId, cs); } cs.add(id); }
        } else {
          throw new HydrationMismatchError(`unknown bind kind ${kind} for node ${id}`);
        }
      } else if (op === 17) {
        const rid = r.u32(), actorIdx = r.u32(), slotId = r.str(), name = r.str(), expectedChildren = r.u32();
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot denied for actor ${actorIdx}`);
        }
        if (!SLOT_ID_RE.test(slotId)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`invalid slot id in BindSlotRoot: ${slotId}`);
        }
        if (slotOwners.get(slotId) !== actorIdx) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot owner mismatch for slot ${slotId}`);
        }
        if (!actorNameMatchesManifest(actorIdx, name)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot actor name mismatch for slot ${slotId} (${name})`);
        }
        if (nodes.has(rid)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`duplicate BindSlotRoot denied for node ${rid}`);
        }
        let el = null;
        if (hostSurfaceSlots.size > 0) {
          el = hostSurfaceSlots.get(slotId) || null;
        } else if (rootEl && typeof rootEl.querySelectorAll === 'function') {
          for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
            if (hasSlotAncestorWithin(cand, rootEl)) continue;
            if (cand._isActorRoot || typeof cand._actorIdx === 'number' || nodeActorIdx(cand) >= 0) continue;
            if (nestsWithAnyActorRoot(cand)) continue;
            el = cand;
            break;
          }
        }
        if (!el) {
          throw new HydrationMismatchError(`missing pre-rendered slot root ${slotId} (${name})`);
        }
        if (el.dataset && el.dataset.actorRoot && el.dataset.actorRoot !== name) {
          throw new HydrationMismatchError(`mismatched slot root ${slotId} (${name}): found ${el.dataset.actorRoot}`);
        }
        if (el.dataset && el.dataset.compartment && el.dataset.compartment !== name) {
          throw new HydrationMismatchError(`mismatched slot compartment ${slotId} (${name}): found ${el.dataset.compartment}`);
        }
        if (el._isActorRoot || typeof el._actorIdx === 'number' || nestsWithAnyActorRoot(el)) {
          stats.blockedAttacks += 1;
          throw new HydrationMismatchError(`cross-actor BindSlotRoot collision on slot ${slotId} (${name})`);
        }
        if (el.childNodes.length !== expectedChildren) {
          throw new HydrationMismatchError(`slot root ${slotId} (${name}) child count mismatch: expected ${expectedChildren}, got ${el.childNodes.length}`);
        }
        el._actorIdx = actorIdx;
        el._isActorRoot = true;
        el._slotId = slotId;
        el.dataset.actorRoot = name;
        el.dataset.compartment = name;
        if (config.profile === 'web-uix-1') el.dataset.ifcActor = name;
        nodes.set(rid, el);
        addActorRoot(actorIdx, el);

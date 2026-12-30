
  let activePendingDomSync = null;

  function nodeActorIdx(el) {
    let cur = el;
    while (cur && cur !== rootEl) {
      if (typeof cur._actorIdx === 'number') return cur._actorIdx;
      cur = cur.parentNode;
    }
    return -1;
  }

  function actorAllowedHostOps(actorIdx) {
    if (Array.isArray(config.actor_host_ops)) {
      if (Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_host_ops.length && Array.isArray(config.actor_host_ops[actorIdx])) {
        return config.actor_host_ops[actorIdx];
      }
      return [];
    }
    return [];
  }

  function subtreeHasForeignActor(node, targetActor) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number' && node._actorIdx !== targetActor) return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasForeignActor(ch, targetActor)) return true;
      }
    }
    return false;
  }

  function subtreeHasAnyActor(node) {
    if (!node) return false;
    if (typeof node._actorIdx === 'number') return true;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        if (subtreeHasAnyActor(ch)) return true;
      }
    }
    return false;
  }

  function stampSubtreeActor(node, actorIdx) {
    if (!node || !Number.isInteger(actorIdx) || actorIdx < 0) return;
    node._actorIdx = actorIdx;
    if (node.childNodes && node.childNodes.length) {
      for (const ch of node.childNodes) {
        stampSubtreeActor(ch, actorIdx);
      }
    }
  }

  function isActiveActorRoot(r) {
    if (!r) return false;
    if (rootEl.contains(r)) return true;
    return hostSurfaceElements.has(r) && (!rootEl.isConnected || r.isConnected);
  }

  function addActorRoot(actorIdx, el) {
    let set = actorRoots.get(actorIdx);
    if (!set) {
      set = new Set();
      actorRoots.set(actorIdx, set);
    }
    set.add(el);
  }

  function hasActorRoot(actorIdx, el = null) {
    const set = actorRoots.get(actorIdx);
    if (!set || set.size === 0) return false;
    return el === null ? true : set.has(el);
  }

  function findContainingActorRoot(actorIdx, el) {
    if (!el) return null;
    const set = actorRoots.get(actorIdx);
    if (!set) return null;
    for (const r of set) {
      if (isActiveActorRoot(r) && r.contains(el)) return r;
    }
    return null;
  }

  function isWithinActorRoots(actorIdx, el) {
    return findContainingActorRoot(actorIdx, el) !== null;
  }

  function isWithinAnyMountedRoot(el) {
    if (!el) return false;
    if (rootEl.contains(el)) return true;
    for (const r of hostSurfaceElements) {
      if (isActiveActorRoot(r) && r.contains(el)) return true;
    }
    return false;
  }

  function hasSlotAncestorWithin(el, root) {
    let cur = el ? el.parentNode : null;
    while (cur && cur !== root) {
      if (cur.nodeType === 1 && cur.hasAttribute && cur.hasAttribute('data-wodget-slot')) {
        return true;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function actorNameMatchesManifest(actorIdx, name) {
    if (!Array.isArray(config.actor_names)) return true;
    return Number.isInteger(actorIdx) && actorIdx >= 0 && actorIdx < config.actor_names.length && config.actor_names[actorIdx] === name;
  }

  function clearHostSurfaceElements(releaseMounted = false, preserveChildren = false) {
    for (const sEl of hostSurfaceElements) {
      try {
        if (!preserveChildren) sEl.replaceChildren();
        delete sEl._actorIdx;
        delete sEl._isActorRoot;
        delete sEl._slotId;
      } catch {}
      if (releaseMounted) {
        mountedRoots.delete(sEl);
      }
    }
  }

  function nestsWithAnyActorRoot(candidateEl) {
    if (!candidateEl) return false;
    for (const set of actorRoots.values()) {
      for (const existingRoot of set) {
        if (existingRoot === candidateEl || existingRoot.contains(candidateEl) || candidateEl.contains(existingRoot)) {
          return true;
        }
      }
    }
    return false;
  }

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


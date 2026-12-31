      stats.blockedAttacks += 1;
      stats.wfrmRejectedFrames += 1;
      const err = new Error(`WFRM_BROKER_REJECTED: broker_validate_frame denied frame for actor ${frameActorIdx} (rc=${vfRes.rc}, opIdx=${failIdx})`);
      err.code = 'WFRM_BROKER_REJECTED';
      err.brokerStatus = vfRes.rc;
      err.failingIndex = failIdx;
      recordError('wfrm_rejected', err.message);
      throw err;
    }
    stats.wfrmValidatedFrames += 1;
    const nodes = actorNodesMap(expectedActorIdx);
    const nodeChildren = actorNodeChildrenMap(expectedActorIdx);
    const nodeParent = actorNodeParentMap(expectedActorIdx);
    const listeners = actorListenersMap(expectedActorIdx);
    const nodeListeners = actorNodeListenersMap(expectedActorIdx);
    const hostViews = actorHostViewsMap(expectedActorIdx);
    const r = new BR(bytes);
    if (r.u32() !== WFRM) throw new Error('bad actor response frame magic');
    const pCount = r.u32();
    stats.patchTotal += pCount;
    const pendingDomSync = new Map();
    const pendingHostViews = [];
    const pendingActorOps = [];
    const prevPendingDomSync = activePendingDomSync;
    activePendingDomSync = pendingDomSync;
    try {
    for (let i = 0; i < pCount; i++) {
      const op = r.u8v();
      if (op === 0) {
        const rid = r.u32(); const actorIdx = r.u32(); const name = r.str();
        const existingNode = nodes.get(rid);
        if (expectedActorIdx !== null && actorIdx !== expectedActorIdx) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountRoot denied');
        } else if (!nodes.has(rid) && !hasActorRoot(actorIdx)) {
          const d = document.createElement('div');
          d._actorIdx = actorIdx;
          d._isActorRoot = true;
          d.dataset.actorRoot = name;
          d.dataset.compartment = name;
          if (config.profile === 'web-uix-1') d.dataset.ifcActor = name;
          rootEl.appendChild(d);
          nodes.set(rid, d);
          addActorRoot(actorIdx, d);
        } else if (!(existingNode && hasActorRoot(actorIdx, existingNode))) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountRoot denied');
        }
      } else if (op === 1) {
        const id = r.u32(), tag = r.str(), svg = r.u8v();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'duplicate node id in CreateElement');
        } else {
          const el = svg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
          if (!svg && tag === 'button') el.type = 'button';
          if (!svg && tag === 'form' && config.profile === 'web-uix-1') el.noValidate = true;
          el._wid = id;
          if (expectedActorIdx !== null) {
            el._actorIdx = expectedActorIdx;
            el._pureActor = expectedActorIdx;
          } else {
            el._pureActor = -2;
          }
          if (!svg && (tag === 'input' || tag === 'textarea')) {
            stageOrAttachComposition(expectedActorIdx, id, el);
          }
          nodes.set(id, el);
        }
      } else if (op === 2) {
        const id = r.u32(), txt = r.str();
        if (nodes.has(id)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'duplicate node id in CreateText');
        } else {
          const tn = document.createTextNode(txt);
          if (expectedActorIdx !== null) {
            tn._actorIdx = expectedActorIdx;
            tn._pureActor = expectedActorIdx;
          } else {
            tn._pureActor = -2;
          }
          nodes.set(id, tn);
        }
      } else if (op === 3) {
        const id = r.u32(), n = nodes.get(id), t = r.str();
        if (n) {
          if (!canMutatePatchNode(n, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor SetText denied');
          } else {
            const gateBlocked = strictHydrationHold || isHydrationGateBlocked();
            if (gateBlocked && shouldDeferLiveWrite(n)) {
              const applyLiveText = () => {
                if (!stats.disposed && nodes.get(id) === n && canMutatePatchNode(n, expectedActorIdx)) {
                  if (n.nodeValue !== t) n.nodeValue = t;
                }
              };
              queueDeferredDomOp(expectedActorIdx, applyLiveText, n, 'text');
            } else {
              n.nodeValue = t;
            }
          }
        }
      } else if (op === 4) {
        const id = r.u32(), k = r.str(), v = r.str(), el = nodes.get(id);
        if (el) {
          if (!canMutatePatchNode(el, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor SetAttr denied');
          } else if (isReservedShellAttr(k, true)) {
            stats.blockedAttacks += 1;
            recordError('denied', `reserved attribute SetAttr denied: ${k}`);
          } else if (k === 'native:range') {
            el._rangePlan = parseRangePlan(v);
          } else if (k.startsWith('native:')) {
            // Compiler-only native metadata.
          } else if (k === 'style') {
            applyInlineStyle(el, v);
          } else if (el.tagName === 'IMG' && k === 'src' && config.assets && Object.prototype.hasOwnProperty.call(config.assets, v)) {
            syncImgSrc(el, v);
          } else if (k === 'indeterminate') {
            el.indeterminate = (v === 'true');
          } else if (k === 'multiple') {
            el.multiple = (v === '' || v === 'true' || v === 'multiple');
            if (el.multiple) el.setAttribute('multiple', '');
            else el.removeAttribute('multiple');
          } else if ((strictHydrationHold || isHydrationGateBlocked()) && (k === 'aria-live' || k === 'role') && shouldDeferLiveWrite(el)) {
            const applyLiveAttr = () => {
              if (!stats.disposed && nodes.get(id) === el && canMutatePatchNode(el, expectedActorIdx)) {
                if (el.getAttribute(k) !== v) el.setAttribute(k, v);
              }
            };
            queueDeferredDomOp(expectedActorIdx, applyLiveAttr, el, k);

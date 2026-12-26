//! Document reader (`document_reader` / `document_reader_v2`), document editor
//! (`document_editor`, `editor_command`, `editor_state`), and document parse/export
//! adapters (`has_documents`).

pub(super) const MOUNT_DOC_HELPERS: &str = r#"
  function callDocEngine(req) {
    if (stats.disposed || strictHydrationHold) {
      throw new Error('actor_doc_call blocked during disposal or strict hydration hold');
    }
    const ex = getActorExports(req && typeof req.actor_idx === 'number' ? req.actor_idx : null);
    if (!ex || typeof ex.actor_doc_call !== 'function') {
      throw new Error('actor_doc_call export unavailable');
    }
    const res = callWasm(ex, 'actor', 'actor_doc_call', enc.encode(JSON.stringify(req)));
    if (res.rc !== 0) throw new Error(`actor_doc_call rc=${res.rc}`);
    return JSON.parse(dec.decode(res.out));
  }

  function buildLinkPolicy(actorIdx) {
    const external_hosts = [];
    const routesList = [];
    const allowedOps = actorAllowedHostOps(actorIdx);
    for (const opName of allowedOps) {
      const hOp = config.host_ops && config.host_ops[opName];
      if (!hOp) continue;
      if (hOp.adapter === 'external_open' && hOp.configuration && Array.isArray(hOp.configuration.hosts)) {
        for (const h of hOp.configuration.hosts) {
          if (!external_hosts.includes(h)) external_hosts.push(h);
        }
      } else if ((hOp.adapter === 'history_push' || hOp.adapter === 'history_replace') && hOp.configuration && hOp.configuration.routes) {
        for (const [tag, spec] of Object.entries(hOp.configuration.routes)) {
          routesList.push({ tag, path: spec.path, query: spec.query || {}, op: opName });
        }
      }
    }
    return { external_hosts, routes: routesList };
  }

  function resolveDocumentLink(target, actorIdx) {
    if (!target || typeof target !== 'object') return null;
    const allowedOps = actorAllowedHostOps(actorIdx);
    if (target.tag === 'External' && target.value && typeof target.value.href === 'string') {
      for (const opName of allowedOps) {
        const hOp = config.host_ops && config.host_ops[opName];
        if (hOp && hOp.adapter === 'external_open') {
          const href = validateExternalUrl(hOp.configuration, target.value.href);
          if (href) {
            return {
              href,
              navigate: async () => {
                if (!(await allowNavigation())) return;
                if (typeof hostEnv.externalOpen === 'function') hostEnv.externalOpen(href);
                else window.open(href, '_blank', 'noopener,noreferrer');
              },
            };
          }
        }
      }
      return null;
    }
    if (target.tag === 'Route' && target.value && typeof target.value.name === 'string' && typeof formatRouteUrl === 'function') {
      const params = {};
      for (const p of (target.value.parameters || [])) params[p.name] = p.value;
      const routeObj = { tag: target.value.name, value: Object.keys(params).length ? params : null };
      for (const opName of allowedOps) {
        const hOp = config.host_ops && config.host_ops[opName];
        if (hOp && (hOp.adapter === 'history_push' || hOp.adapter === 'history_replace') && hOp.configuration && hOp.configuration.routes && hOp.configuration.routes[target.value.name]) {
          const href = formatRouteUrl(hOp.configuration, routeObj);
          return {
            href,
            navigate: async () => {
              if (!(await allowNavigation())) return;
              if (hOp.adapter === 'history_replace') historyApi.replaceState(href);
              else historyApi.pushState(href);
              notifyHistoryWatchers();
            },
          };
        }
      }
      return null;
    }
    return null;
  }

  function documentScalarOffset(text, offset) {
    if (!Number.isInteger(offset) || offset < 0 || offset > text.length) throw new Error('selection');
    if (offset > 0 && offset < text.length && /[\uD800-\uDBFF]/.test(text[offset - 1]) && /[\uDC00-\uDFFF]/.test(text[offset])) {
      throw new Error('selection');
    }
    return Array.from(text.slice(0, offset)).length;
  }

  function documentDomOffset(text, offset) {
    const scalars = Array.from(text);
    if (!Number.isInteger(offset) || offset < 0 || offset > scalars.length) throw new Error('selection');
    return scalars.slice(0, offset).join('').length;
  }
"#;

pub(super) const HOST_VIEW_DOCUMENTS: &str = r#"
    if (adapter === 'document_reader' || adapter === 'document_reader_v2') {
      const isV2 = adapter === 'document_reader_v2';
      let live = true, current = null, prep = null, lastRev = null, lastDigest = null, lastScrollKey = null, lastSelectionSig = null;
      let maps = null, domAbort = new AbortController(), images = [];
      const events = new AbortController();

      const buildLeafIndex = (wire) => {
        const nodeMap = new Map((wire.nodes || []).map((n) => [n.id, n.content]));
        const leaves = [];
        const offsets = new Map();
        let pos = 0;
        const walk = (id) => {
          const content = nodeMap.get(id);
          if (!content) return;
          const tag = content.tag, p = content.value;
          if (tag === 'text') {
            const len = Array.from(p.text || '').length;
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: len, text: p.text || '', atomic: false });
            pos += len;
          } else if (tag === 'code_block') {
            const len = Array.from(p.text || '').length;
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: len, text: p.text || '', atomic: false });
            pos += len;
          } else if (tag === 'image' || tag === 'reference' || tag === 'hard_break' || tag === 'horizontal_rule') {
            offsets.set(id, pos);
            leaves.push({ id, start: pos, length: 1, text: '', atomic: true });
            pos += 1;
          } else if (p && Array.isArray(p.children)) {
            if ((tag === 'paragraph' || tag === 'heading') && p.children.length === 0) {
              offsets.set(id, pos);
              leaves.push({ id, start: pos, length: 0, text: '', atomic: false });
            }
            for (const c of p.children) walk(c);
          }
        };
        walk(wire.root);
        return { nodeMap, leaves, offsets };
      };

      const decorateDom = (targetMaps, wireIdx, decList, interactive) => {
        if (!targetMaps || !wireIdx) return;
        const resolvedDecs = [];
        for (const d of (decList || [])) {
          let s = typeof d.start === 'number' ? d.start : null;
          let e = typeof d.end === 'number' ? d.end : null;
          if ((s === null || e === null) && d.range && d.range.start && d.range.end) {
            const sb = wireIdx.offsets.get(d.range.start.node);
            const eb = wireIdx.offsets.get(d.range.end.node);
            if (sb !== undefined && eb !== undefined) {
              s = sb + Number(d.range.start.offset || 0);
              e = eb + Number(d.range.end.offset || 0);
            }
          }
          if (s !== null && e !== null && e > s) {
            resolvedDecs.push({ key: d.key, class: d.class || '', range: d.range, start: s, end: e });
          }
        }
        const boundaries = [];
        resolvedDecs.forEach((d, i) => {
          boundaries.push({ at: d.start, i, on: true }, { at: d.end, i, on: false });
        });
        boundaries.sort((a, b) => a.at - b.at || Number(a.on) - Number(b.on) || a.i - b.i);
        let cursor = 0, firstRange = null;
        const activeRanges = new Set();
        const change = (b) => {
          if (b.on) { activeRanges.add(b.i); if (firstRange === null || b.i < firstRange) firstRange = b.i; }
          else { activeRanges.delete(b.i); if (firstRange === b.i) firstRange = activeRanges.size ? Math.min(...activeRanges) : null; }
        };
        targetMaps.keySpans.clear();
        for (const leaf of wireIdx.leaves) {
          const owner = targetMaps.textOwners.get(leaf.id);
          while (cursor < boundaries.length && boundaries[cursor].at <= leaf.start) change(boundaries[cursor++]);
          if (!owner) continue;
          let at = leaf.start;
          const runs = [];
          while (at < leaf.start + leaf.length) {
            const end = Math.min(leaf.start + leaf.length, cursor < boundaries.length ? boundaries[cursor].at : Infinity);
            const first = firstRange;
            if (end > at) runs.push({ start: at - leaf.start, end: end - leaf.start, first });
            at = end;
            while (cursor < boundaries.length && boundaries[cursor].at === at) change(boundaries[cursor++]);
          }
          const chars = Array.from(leaf.text || '');
          const frag = document.createDocumentFragment();
          const segments = [];
          for (const run of runs) {
            const tn = document.createTextNode(chars.slice(run.start, run.end).join(''));
            targetMaps.positions.set(tn, { id: leaf.id, start: run.start });
            segments.push({ node: tn, start: run.start });
            if (run.first !== null) {
              const decItem = resolvedDecs[run.first];
              const span = document.createElement('span');
              if (decItem.class) span.className = decItem.class;
              span.dataset.decorationKey = decItem.key;
              if (!targetMaps.keySpans.has(decItem.key)) targetMaps.keySpans.set(decItem.key, span);
              if (interactive && !(owner.closest && owner.closest('a,button'))) {
                targetMaps.decorationKeys.set(span, decItem);
              }
              span.appendChild(tn);
              frag.appendChild(span);
            } else {
              frag.appendChild(tn);
            }
          }
          if (!runs.length) {
            const tn = document.createTextNode('');
            targetMaps.positions.set(tn, { id: leaf.id, start: 0 });
            segments.push({ node: tn, start: 0 });
            frag.appendChild(tn);
          }
          owner.replaceChildren(frag);
          targetMaps.segments.set(leaf.id, segments);
        }
        const reps = new Set();
        for (const [key, span] of targetMaps.keySpans.entries()) {
          if (interactive && targetMaps.decorationKeys.has(span) && !reps.has(key)) {
            reps.add(key);
            span.tabIndex = 0;
            span.setAttribute('role', 'button');
          }
        }
      };

      const edgePos = (node, last) => {
        const pt = maps && maps.positions.get(node);
        if (pt) return { node: pt.id, offset: pt.empty ? 0 : pt.atomic ? (last ? 1 : 0) : pt.start + (last ? Array.from(node.data).length : 0) };
        const kids = Array.from(node.childNodes || []);
        if (last) kids.reverse();
        for (const k of kids) { const f = edgePos(k, last); if (f) return f; }
        return null;
      };

      const resolveDomPos = (node, offset) => {
        if (!maps || (node !== el && !el.contains(node))) throw new Error('selection');
        if (node.nodeType === Node.TEXT_NODE) {
          const p = maps.positions.get(node);
          if (p) return { node: p.id, offset: p.start + documentScalarOffset(node.data, offset) };
          for (let cur = node.parentNode; cur && cur !== el; cur = cur.parentNode) {
            const atom = maps.positions.get(cur);
            if (atom && atom.atomic) return { node: atom.id, offset: offset === 0 ? 0 : 1 };
          }
          throw new Error('selection');
        }
        const own = maps.positions.get(node);
        if (own && (own.atomic || own.empty)) return { node: own.id, offset: own.empty ? 0 : (offset ? 1 : 0) };
        const kids = node.childNodes;
        const found = offset < kids.length ? edgePos(kids[offset], false) : (offset > 0 ? edgePos(kids[offset - 1], true) : null);
        if (!found) throw new Error('selection');
        return found;
      };

      const emitSelectionV2 = () => {
        if (!live || !isV2 || !current || !current.interactive || !maps || !prep) return;
        const sel = document.getSelection();
        if (!sel || !sel.anchorNode || !sel.focusNode || !el.contains(sel.anchorNode) || !el.contains(sel.focusNode)) {
          if (lastSelectionSig !== null) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionCleared', value: { revision: current.revision } });
          }
          return;
        }
        if (sel.isCollapsed) {
          if (lastSelectionSig !== null) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionCleared', value: { revision: current.revision } });
          }
          return;
        }
        try {
          const a = resolveDomPos(sel.anchorNode, sel.anchorOffset);
          const f = resolveDomPos(sel.focusNode, sel.focusOffset);
          const ownerActor = nodeActorIdx(el);
          if (ownerActor < 0) return;
          const check = callDocEngine({
            op: 'reader_range_text',
            actor_idx: ownerActor,
            document: current.document,
            revision: current.revision,
            start: a,
            end: f,
          });
          if (!check || !check.ok || !check.valid) {
            lastSelectionSig = null;
            dispatchJsonEvent(getLid(), { tag: 'SelectionRejected', value: { revision: current.revision, reason: 'unsupported_position' } });
            return;
          }
          const range = check.range || { revision: current.revision, start: a, end: f };
          const text = check.text !== undefined ? check.text : null;
          const sig = JSON.stringify([range, text]);
          if (sig === lastSelectionSig) return;
          lastSelectionSig = sig;
          dispatchJsonEvent(getLid(), { tag: 'SelectionChanged', value: { range, text } });
        } catch {
          lastSelectionSig = null;
          dispatchJsonEvent(getLid(), { tag: 'SelectionRejected', value: { revision: current.revision, reason: 'unsupported_position' } });
        }
      };

      if (isV2) {
        const onSelTask = () => queueMicrotask(emitSelectionV2);
        el.addEventListener('mouseup', onSelTask, { signal: events.signal });
        el.addEventListener('keyup', onSelTask, { signal: events.signal });
        document.addEventListener('selectionchange', () => {
          if (!live || !current || !current.interactive) return;
          const sel = document.getSelection();
          if (sel && sel.anchorNode && el.contains(sel.anchorNode) && !sel.isCollapsed) onSelTask();
          else if (lastSelectionSig !== null && (!sel || sel.isCollapsed || !el.contains(sel.anchorNode))) onSelTask();
        }, { signal: events.signal });
        const onActivateDec = (e) => {
          if (!live || !current || !current.interactive || !maps) return;
          if (e.type === 'keydown' && e.key !== 'Enter' && e.key !== ' ') return;
          let cur = e.target;
          while (cur && cur !== el) {
            const decItem = maps.decorationKeys.get(cur);
            if (decItem) {
              if (e.type === 'keydown') e.preventDefault();
              dispatchJsonEvent(getLid(), { tag: 'DecorationActivated', value: { key: decItem.key, range: decItem.range } });
              return;
            }
            cur = cur.parentNode;
          }
        };
        el.addEventListener('click', onActivateDec, { signal: events.signal });
        el.addEventListener('keydown', onActivateDec, { signal: events.signal });
      }

      el._hostAnchor = (spec) => {
        if (!maps || !spec) return null;
        if (spec.kind === 'key_anchor' && spec.key) {
          const span = maps.keySpans.get(String(spec.key));
          return span && span.isConnected ? span.getBoundingClientRect() : null;
        }
        if (spec.kind === 'range_anchor' && spec.range && spec.range.start && spec.range.end) {
          const findPoint = (p) => {
            const segs = maps.segments.get(p.node);
            if (segs) {
              for (const seg of segs) {
                const len = Array.from(seg.node.data).length;
                if (p.offset >= seg.start && p.offset <= seg.start + len) {
                  return [seg.node, documentDomOffset(seg.node.data, p.offset - seg.start)];
                }
              }
            }
            const targetEl = maps.elements.get(p.node);
            if (targetEl) return [targetEl, 0];
            return null;
          };
          const s = findPoint(spec.range.start);
          const e = findPoint(spec.range.end);
          if (s && e) {
            try {
              const range = document.createRange();
              range.setStart(s[0], s[1]);
              range.setEnd(e[0], e[1]);
              const rect = range.getBoundingClientRect();
              if (rect && (rect.width > 0 || rect.height > 0)) return rect;
            } catch {}
          }
        }
        return null;
      };

      const doScroll = () => {
        if (!isV2 || !live || !current || !current.scroll || !maps) return;
        const sk = JSON.stringify([current.revision, current.scroll.request]);
        if (sk === lastScrollKey) return;
        const target = maps.elements.get(current.scroll.node);
        if (target && target.isConnected) {
          lastScrollKey = sk;
          if (el.scrollHeight > el.clientHeight) {
            const box = el.getBoundingClientRect();
            const rect = target.getBoundingClientRect();
            el.scrollTo({ top: Math.max(0, rect.top - box.top + el.scrollTop), behavior: 'instant' });
          } else if (typeof target.scrollIntoView === 'function') {
            target.scrollIntoView({ behavior: 'auto', block: 'nearest' });
          }
        }
      };

      return {
        update(v) {
          if (!live || !v || !v.document) return;
          current = v;
          const actorIdx = nodeActorIdx(el);
          if (actorIdx < 0) return;
          const nextPrep = callDocEngine({
            op: 'reader_prepare',
            actor_idx: actorIdx,
            document: v.document,
            revision: isV2 ? v.revision : undefined,
            decorations: isV2 ? (v.decorations || []) : [],
            scroll: isV2 ? (v.scroll || null) : null,
            link_policy: buildLinkPolicy(actorIdx),
          });
          if (!nextPrep || !nextPrep.ok || !nextPrep.wire) return;
          prep = nextPrep;
          const wireIdx = buildLeafIndex(nextPrep.wire);
          const style = v.style || {};
          const imageMap = new Map((v.images || []).map((x) => [x.key, x.image]));
          const refMap = new Map((v.references || []).map((x) => [x.key, x]));
          const docChanged = nextPrep.digest !== lastDigest || (isV2 && v.revision !== lastRev);

          if (docChanged || !maps) {
            domAbort.abort();
            domAbort = new AbortController();
            for (const [img] of images) img.removeAttribute('src');
            images = [];
            const nextMaps = {
              elements: new Map(),
              textOwners: new Map(),
              positions: new WeakMap(),
              segments: new Map(),
              decorationKeys: new WeakMap(),
              keySpans: new Map(),
            };
            const part = (tag, styleKey) => {
              const node = document.createElement(tag);
              if (style[styleKey]) node.className = style[styleKey];
              return node;
            };
            const renderNode = (id) => {
              const content = wireIdx.nodeMap.get(id);
              if (!content) return document.createTextNode('');
              const tag = content.tag, p = content.value || {};
              let out;
              if (tag === 'text') {
                const tn = document.createTextNode(p.text || '');
                const owner = document.createElement('span');
                owner.appendChild(tn);
                nextMaps.textOwners.set(id, owner);
                nextMaps.positions.set(tn, { id, start: 0 });
                nextMaps.segments.set(id, [{ node: tn, start: 0 }]);
                let wrapped = owner;
                for (const mark of [...(p.marks || [])].reverse()) {
                  if (mark.tag === 'link') {
                    const resolved = resolveDocumentLink(mark.value, actorIdx);
                    const anchor = part(v.interactive && resolved ? 'a' : 'span', 'selection');
                    anchor.appendChild(wrapped);
                    if (v.interactive && resolved) {
                      anchor.href = resolved.href;
                      anchor.addEventListener('click', (e) => {
                        e.preventDefault();
                        dispatchJsonEvent(getLid(), { tag: 'LinkActivated', value: { href: resolved.href } });
                        void resolved.navigate();
                      }, { signal: domAbort.signal });
                    }
                    wrapped = anchor;
                  } else {
                    const mTag = ({ strong: 'strong', emphasis: 'em', strike: 's', code: 'code' })[mark.tag] || 'span';
                    const wrapper = part(mTag, mark.tag === 'code' ? 'code' : 'selection');
                    wrapper.appendChild(wrapped);
                    wrapped = wrapper;
                  }
                }
                nextMaps.elements.set(id, wrapped);
                return wrapped;
              }
              if (tag === 'hard_break') { out = document.createElement('br'); nextMaps.positions.set(out, { id, atomic: true }); nextMaps.elements.set(id, out); return out; }
              if (tag === 'horizontal_rule') { out = document.createElement('hr'); nextMaps.positions.set(out, { id, atomic: true }); nextMaps.elements.set(id, out); return out; }
              if (tag === 'code_block') {
                out = part('pre', 'code');
                const code = document.createElement('code');
                const tn = document.createTextNode(p.text || '');
                const owner = document.createElement('span');
                owner.appendChild(tn);
                nextMaps.textOwners.set(id, owner);
                nextMaps.positions.set(tn, { id, start: 0 });
                nextMaps.segments.set(id, [{ node: tn, start: 0 }]);
                code.appendChild(owner);
                out.appendChild(code);
                nextMaps.elements.set(id, out);
                return out;
              }
              if (tag === 'image') {
                const sym = imageMap.get(p.resource_key);
                const url = sym ? resolveAssetUrl(sym) : null;
                if (url) {
                  out = part('img', 'image');
                  out.alt = p.alt || '';
                  images.push([out, url, p.resource_key]);
                } else {
                  out = part('span', 'image');
                  out.textContent = p.alt || 'Image unavailable';
                  out.setAttribute('role', 'img');
                  out.setAttribute('aria-label', p.alt || 'Image unavailable');
                }
                nextMaps.positions.set(out, { id, atomic: true });
                nextMaps.elements.set(id, out);
                return out;
              }
              if (tag === 'reference') {
                const resolved = refMap.get(p.reference_key);
                out = part(v.interactive && resolved && resolved.enabled ? 'button' : 'span', 'reference');
                out.textContent = (resolved && resolved.label) || p.label || p.reference_key;
                if (out.tagName === 'BUTTON') {
                  out.type = 'button';
                  out.addEventListener('click', () => {
                    dispatchJsonEvent(getLid(), { tag: 'ReferenceActivated', value: { key: p.reference_key } });
                  }, { signal: domAbort.signal });
                }
                nextMaps.positions.set(out, { id, atomic: true });
                nextMaps.elements.set(id, out);
                return out;
              }
              const htmlTag = ({ document: 'div', paragraph: 'p', heading: 'h' + (p.level || 2), blockquote: 'blockquote', bullet_list: 'ul', ordered_list: 'ol', task_list: 'ul', list_item: 'li', task_item: 'li', table: 'table', table_row: 'tr', table_cell: p.header ? 'th' : 'td' })[tag] || 'div';
              const styleKey = tag === 'document' ? 'root' : tag === 'paragraph' ? 'paragraph' : tag === 'heading' ? 'heading' : tag === 'table' ? 'table' : tag === 'table_cell' ? 'cell' : 'list';
              out = part(htmlTag, styleKey);
              if (tag === 'paragraph' || tag === 'heading') out.style.whiteSpace = 'pre-wrap';
              if (tag === 'ordered_list' && p.start) out.start = p.start;
              if (tag === 'table_cell' && p.header) out.scope = 'col';
              if (tag === 'task_item') {
                const marker = document.createElement('span');
                marker.textContent = p.checked ? '\u2611 ' : '\u2610 ';
                marker.setAttribute('aria-label', p.checked ? 'Completed' : 'Not completed');
                out.appendChild(marker);
              }
              const kids = Array.isArray(p.children) ? p.children : [];
              if (tag === 'table') {
                const thead = document.createElement('thead'), tbody = document.createElement('tbody');
                kids.forEach((cid, idx) => (idx === 0 ? thead : tbody).appendChild(renderNode(cid)));
                out.appendChild(thead); out.appendChild(tbody);
              } else {
                for (const cid of kids) out.appendChild(renderNode(cid));
              }
              if ((tag === 'paragraph' || tag === 'heading') && kids.length === 0) {
                nextMaps.positions.set(out, { id, empty: true });
              }
              nextMaps.elements.set(id, out);
              return out;
            };
            const frag = document.createDocumentFragment();
            frag.appendChild(renderNode(nextPrep.wire.root));
            el.replaceChildren(frag);
            maps = nextMaps;
            for (const [img, url, imgKey] of images) {
              img.src = url;
              if (typeof img.decode === 'function') {
                img.decode().catch(() => {
                  if (!live || !img.isConnected) return;
                  const fb = document.createElement('span');
                  if (style.image) fb.className = style.image;
                  fb.textContent = img.alt || 'Image unavailable';
                  fb.setAttribute('role', 'img');
                  fb.setAttribute('aria-label', img.alt || 'Image unavailable');
                  img.replaceWith(fb);
                  dispatchJsonEvent(getLid(), { tag: 'MediaFailed', value: { key: imgKey } });
                });
              }
            }
            lastDigest = nextPrep.digest;
            lastRev = isV2 ? v.revision : null;
            lastSelectionSig = null;
            const readyPayload = isV2
              ? { tag: 'Ready', value: { nodes: nextPrep.node_count || 0, revision: v.revision } }
              : { tag: 'Ready', value: { nodes: nextPrep.node_count || 0 } };
            queueMicrotask(() => { if (live) dispatchJsonEvent(getLid(), readyPayload); });
          }

          if (isV2) {
            decorateDom(maps, wireIdx, nextPrep.decorations || v.decorations || [], !!v.interactive);
            queueMicrotask(doScroll);
          }
        },
        dispose() {
          live = false;
          domAbort.abort();
          events.abort();
          for (const [img] of images) img.removeAttribute('src');
          images = [];
          delete el._hostAnchor;
          el.replaceChildren();
        },
      };
    }
    if (adapter === 'document_editor') {
      const editorId = el.id || String(nodeId);
      const ownerActor = nodeActorIdx(el);
      let live = ownerActor >= 0, owned = false, current = null, editable = false, composition = null, revision = 0;
      let wire = null, lastSel = null, frozenAnchorRect = null, images = [];
      const elements = new Map(), textNodes = new Map(), positions = new WeakMap(), emptyPositions = new WeakMap();
      const events = new AbortController();

      const deactivateEditor = () => {
        live = false;
        owned = false;
        editable = false;
        composition = null;
        events.abort();
        el.contentEditable = 'false';
        el.setAttribute('aria-readonly', 'true');
        delete el._hostAnchor;
      };

      el.setAttribute('role', 'textbox');
      el.setAttribute('aria-multiline', 'true');
      if (!el.hasAttribute('aria-label')) el.setAttribute('aria-label', 'Document editor');
      el.contentEditable = 'false';
      el.spellcheck = true;

      const emitList = (evList, asyncMode) => {
        if (!Array.isArray(evList) || !evList.length) return;
        const send = () => {
          if (!live || stats.disposed) return;
          for (const item of evList) dispatchJsonEvent(getLid(), item);
        };
        if (asyncMode) queueMicrotask(send);
        else send();
      };

      const edgePos = (node, last) => {
        if (emptyPositions.has(node)) return { id: emptyPositions.get(node), offset: 0 };
        if (positions.has(node)) {
          const id = positions.get(node);
          return { id, offset: node.nodeType === Node.TEXT_NODE ? (last ? Array.from(node.data).length : 0) : (last ? 1 : 0) };
        }
        const kids = Array.from(node.childNodes || []);
        if (last) kids.reverse();
        for (const k of kids) { const f = edgePos(k, last); if (f) return f; }
        return null;
      };

      const domToPos = (node, offset) => {
        if (!el.contains(node) && node !== el) throw new Error('selection');
        if (emptyPositions.has(node)) return { id: emptyPositions.get(node), offset: 0 };
        if (node.nodeType === Node.TEXT_NODE) {
          const id = positions.get(node);
          if (!id) throw new Error('selection');
          return { id, offset: documentScalarOffset(node.data, offset) };
        }
        if (positions.has(node)) return { id: positions.get(node), offset: offset ? 1 : 0 };
        const kids = node.childNodes;
        const found = offset < kids.length ? edgePos(kids[offset], false) : (offset > 0 ? edgePos(kids[offset - 1], true) : null);
        if (!found) throw new Error('selection');
        return found;
      };

      const readSelection = () => {
        const sel = document.getSelection();
        if (!sel || !sel.anchorNode || !sel.focusNode) return lastSel;
        try {
          const res = { anchor: domToPos(sel.anchorNode, sel.anchorOffset), focus: domToPos(sel.focusNode, sel.focusOffset) };
          lastSel = res;
          return res;
        } catch {
          return lastSel;
        }
      };

      const restoreSelection = (selected) => {
        if (!selected || !live) return;
        lastSel = selected;
        const resolve = (p) => {
          const tn = textNodes.get(p.id);
          if (tn) return [tn, documentDomOffset(tn.data, Math.min(p.offset, Array.from(tn.data).length))];
          const domEl = elements.get(p.id);
          if (domEl && positions.has(domEl) && domEl.parentNode) {
            const idx = Array.from(domEl.parentNode.childNodes).indexOf(domEl);
            return [domEl.parentNode, idx + (p.offset ? 1 : 0)];
          }
          throw new Error('selection');
        };
        try {
          const [a, ao] = resolve(selected.anchor);
          const [f, fo] = resolve(selected.focus);
          const sel = document.getSelection();
          if (sel && document.activeElement === el) sel.setBaseAndExtent(a, ao, f, fo);
        } catch {}
      };

      const measureSelectionRect = () => {
        if (composition) return frozenAnchorRect;
        const sel = lastSel;
        if (!sel) return null;
        const resolve = (p) => {
          const tn = textNodes.get(p.id);
          if (tn && tn.isConnected) return [tn, documentDomOffset(tn.data, Math.min(p.offset, Array.from(tn.data).length))];
          const domEl = elements.get(p.id);
          if (domEl && domEl.isConnected) return [domEl, 0];
          return null;
        };
        const a = resolve(sel.anchor), f = resolve(sel.focus);
        if (!a || !f) return null;
        try {
          const range = document.createRange();
          range.setStart(a[0], a[1]);
          range.setEnd(f[0], f[1]);
          const rects = range.getClientRects();
          const rect = rects.length && rects[0].height > 0 ? rects[0] : range.getBoundingClientRect();
          if (rect && (rect.width > 0 || rect.height > 0)) return rect;
          return (a[0].nodeType === Node.TEXT_NODE ? a[0].parentElement : a[0]).getBoundingClientRect();
        } catch {
          return null;
        }
      };

      el._hostAnchor = (spec) => {
        if (spec && spec.kind === 'selection_anchor') return measureSelectionRect();
        return null;
      };

      const presentWire = (nextWire, selected) => {
        if (!live || !nextWire) return;
        wire = nextWire;
        revision += 1;
        for (const [img] of images) img.removeAttribute('src');
        images = [];
        elements.clear();
        textNodes.clear();
        const style = (current && current.style) || {};
        const imageMap = new Map(((current && current.images) || []).map((x) => [x.key, x.image]));
        const refMap = new Map(((current && current.references) || []).map((x) => [x.key, x]));
        const nodeMap = new Map((nextWire.nodes || []).map((n) => [n.id, n.content]));
        const part = (tag, styleKey) => {
          const dom = document.createElement(tag);
          if (style[styleKey]) dom.className = style[styleKey];
          return dom;
        };
        const render = (id) => {
          const content = nodeMap.get(id);
          if (!content) return document.createTextNode('');
          const tag = content.tag, p = content.value || {};
          if (tag === 'text') {
            const tn = document.createTextNode(p.text || '');
            positions.set(tn, id);
            textNodes.set(id, tn);
            let outer = tn;
            for (const mark of [...(p.marks || [])].reverse()) {
              const mTag = ({ strong: 'strong', emphasis: 'em', strike: 's', code: 'code', link: 'span' })[mark.tag] || 'span';
              const wrapper = part(mTag, mark.tag === 'code' ? 'code' : 'selection');
              if (mark.tag === 'link') { wrapper.setAttribute('role', 'link'); wrapper.setAttribute('aria-disabled', 'true'); }
              wrapper.appendChild(outer);
              outer = wrapper;
            }
            elements.set(id, outer);
            return outer;
          }
          if (tag === 'image' || tag === 'reference') {
            const resolved = tag === 'reference' ? refMap.get(p.reference_key) : null;
            const dom = part(resolved && resolved.enabled ? 'button' : 'span', tag === 'image' ? 'image' : 'reference');
            dom.contentEditable = 'false';
            dom.textContent = tag === 'image' ? (p.alt || 'Image') : ((resolved && resolved.label) || p.label || p.reference_key);
            dom.setAttribute('role', tag === 'image' ? 'img' : 'note');
            if (tag === 'image') {
              dom.setAttribute('aria-label', p.alt || 'Image');
              const sym = imageMap.get(p.resource_key);
              const url = sym ? resolveAssetUrl(sym) : null;
              if (url) {
                const img = document.createElement('img');
                img.alt = p.alt || '';
                dom.replaceChildren(img);
                images.push([img, url]);
              }
            }
            if (resolved && resolved.enabled) {
              const epoch = revision;
              dom.type = 'button';
              dom.removeAttribute('role');
              dom.addEventListener('pointerdown', (e) => e.preventDefault());
              dom.addEventListener('click', () => {
                if (live && owned && ownerActor >= 0 && epoch === revision && el.contains(dom) && editable) {
                  const res = callDocEngine({
                    op: 'editor_input',
                    actor_idx: ownerActor,
                    editor_id: editorId,
                    command: { tag: 'activate_reference', value: { key: p.reference_key } },
                    selection: readSelection(),
                  });
                  if (res && res.error === 'stale_owner') {
                    deactivateEditor();
                    return;
                  }
                  if (res && res.events) emitList(res.events, false);
                }
              }, { signal: events.signal });
            }
            positions.set(dom, id);
            elements.set(id, dom);
            return dom;
          }
          if (tag === 'hard_break') { const br = document.createElement('br'); positions.set(br, id); elements.set(id, br); return br; }
          if (tag === 'horizontal_rule') { const hr = document.createElement('hr'); hr.contentEditable = 'false'; positions.set(hr, id); elements.set(id, hr); return hr; }
          if (tag === 'code_block') {
            const pre = part('pre', 'code');
            const code = document.createElement('code');
            const tn = document.createTextNode(p.text || '');
            code.appendChild(tn);
            pre.appendChild(code);
            positions.set(tn, id);
            textNodes.set(id, tn);
            elements.set(id, pre);
            return pre;
          }
          const htmlTag = ({ document: 'div', paragraph: 'p', heading: 'h' + (p.level || 2), blockquote: 'blockquote', bullet_list: 'ul', ordered_list: 'ol', task_list: 'ul', list_item: 'li', task_item: 'li', table: 'table', table_row: 'tr', table_cell: p.header ? 'th' : 'td' })[tag] || 'div';
          const styleKey = tag === 'document' ? 'root' : tag === 'paragraph' ? 'paragraph' : tag === 'heading' ? 'heading' : tag === 'table' ? 'table' : tag === 'table_cell' ? 'cell' : 'list';
          const dom = part(htmlTag, styleKey);
          elements.set(id, dom);
          if (tag === 'paragraph' || tag === 'heading') dom.style.whiteSpace = 'pre-wrap';
          if (tag === 'ordered_list' && p.start) dom.start = p.start;
          if (tag === 'task_list') dom.setAttribute('aria-label', 'Tasks');
          if (tag === 'table_cell' && p.header) dom.scope = 'col';
          if (tag === 'task_item') {
            const marker = document.createElement('button');
            const epoch = revision;
            marker.type = 'button';
            marker.contentEditable = 'false';
            marker.setAttribute('role', 'checkbox');
            marker.setAttribute('aria-label', 'Completed');
            marker.setAttribute('aria-checked', String(!!p.checked));
            marker.textContent = p.checked ? '\u2611 ' : '\u2610 ';
            marker.addEventListener('pointerdown', (e) => e.preventDefault());
            marker.addEventListener('click', () => {
              if (epoch !== revision || !el.contains(marker) || !editable) return;
              const pt = edgePos(dom, false);
              runEditorInput({ tag: 'toggle_task', value: { id } }, pt ? { anchor: pt, focus: pt } : readSelection());
            });
            dom.appendChild(marker);
          }
          const kids = Array.isArray(p.children) ? p.children : [];
          if (tag === 'table') {
            const thead = document.createElement('thead'), tbody = document.createElement('tbody');
            kids.forEach((cid, idx) => (idx === 0 ? thead : tbody).appendChild(render(cid)));
            dom.appendChild(thead); dom.appendChild(tbody);
          } else {
            for (const cid of kids) dom.appendChild(render(cid));
          }
          if ((tag === 'paragraph' || tag === 'heading') && kids.length === 0) {
            const tn = document.createTextNode('');
            const br = document.createElement('br');
            positions.set(tn, id);
            textNodes.set(id, tn);
            emptyPositions.set(dom, id);
            emptyPositions.set(br, id);
            dom.appendChild(tn);
            dom.appendChild(br);
          }
          return dom;
        };
        el.replaceChildren(render(nextWire.root));
        if (selected) restoreSelection(selected);
        for (const [img, url] of images) {
          img.src = url;
          if (typeof img.decode === 'function') {
            const epoch = revision;
            img.decode().catch(() => {
              if (!live || epoch !== revision || !img.isConnected) return;
              img.replaceWith(document.createTextNode(img.alt || 'Image unavailable'));
            });
          }
        }
      };

      const applyEngineResult = (res, asyncEvents = false) => {
        if (!live || !owned || !res) return;
        if (res.error === 'stale_owner') {
          deactivateEditor();
          return;
        }
        if (res.text_patch && textNodes.has(res.text_patch.id)) {
          textNodes.get(res.text_patch.id).data = res.text_patch.text;
          if (res.selection) restoreSelection(res.selection);
        } else if (res.wire) {
          presentWire(res.wire, res.selection || lastSel);
        } else if (res.selection) {
          restoreSelection(res.selection);
        }
        if (res.events) emitList(res.events, asyncEvents);
      };

      const runEditorInput = (command, sel) => {
        if (!live || !owned || ownerActor < 0 || !editable) return;
        try {
          const res = callDocEngine({
            op: 'editor_input',
            actor_idx: ownerActor,
            editor_id: editorId,
            command,
            selection: sel || readSelection(),
          });
          applyEngineResult(res, false);
        } catch {}
      };

      el.addEventListener('beforeinput', (e) => {
        if (!editable) { e.preventDefault(); return; }
        if (composition || e.isComposing) return;
        let sel = readSelection();
        const ranges = typeof e.getTargetRanges === 'function' ? e.getTargetRanges() : null;
        if (ranges && ranges.length === 1) {
          try { sel = { anchor: domToPos(ranges[0].startContainer, ranges[0].startOffset), focus: domToPos(ranges[0].endContainer, ranges[0].endOffset) }; } catch {}
        }
        e.preventDefault();
        if (!sel) return;
        const map = {
          insertParagraph: { tag: 'insert_paragraph' },
          insertLineBreak: { tag: 'insert_break' },
          deleteContentBackward: { tag: 'delete_backward' },
          deleteContentForward: { tag: 'delete_forward' },
          deleteByCut: { tag: 'delete_selection' },
          historyUndo: { tag: 'undo' },
          historyRedo: { tag: 'redo' },
          formatBold: { tag: 'toggle_strong' },
          formatItalic: { tag: 'toggle_emphasis' },
          formatStrikeThrough: { tag: 'toggle_strike' },
        };
        const cmd = (e.inputType === 'insertText' || e.inputType === 'insertReplacementText')
          ? { tag: 'insert_text', value: { text: e.data ?? '' } }
          : map[e.inputType];
        if (cmd) runEditorInput(cmd, sel);
      }, { signal: events.signal });

      el.addEventListener('input', () => {
        if (!composition && live && wire) presentWire(wire, lastSel);
      }, { signal: events.signal });

      el.addEventListener('compositionstart', () => {
        if (editable) {
          frozenAnchorRect = measureSelectionRect();
          composition = { selection: readSelection(), revision };
        }
      }, { signal: events.signal });

      el.addEventListener('compositionend', (e) => {
        const prev = composition;
        composition = null;
        frozenAnchorRect = null;
        if (!prev) return;
        if (prev.revision === revision && wire) {
          presentWire(wire, prev.selection);
          if (editable) runEditorInput({ tag: 'insert_text', value: { text: e.data ?? '' } }, prev.selection);
        }
      }, { signal: events.signal });

      el.addEventListener('paste', (e) => {
        e.preventDefault();
        if (!editable || composition) return;
        const dt = e.clipboardData;
        const types = dt ? Array.from(dt.types || []) : [];
        if (!dt || !types.includes('text/plain') || (types.includes('text/html') && dt.getData('text/html').trim() !== '')) {
          runEditorInput({ tag: 'reject_paste' }, readSelection());
          return;
        }
        runEditorInput({ tag: 'insert_text', value: { text: dt.getData('text/plain') } }, readSelection());
      }, { signal: events.signal });

      el.addEventListener('drop', (e) => { e.preventDefault(); }, { signal: events.signal });

      document.addEventListener('selectionchange', () => {
        if (!live || !owned || ownerActor < 0 || composition) return;
        const selObj = document.getSelection();
        if (!selObj || !selObj.anchorNode || !el.contains(selObj.anchorNode)) return;
        const sel = readSelection();
        if (!sel) return;
        try {
          const res = callDocEngine({
            op: 'editor_selection',
            actor_idx: ownerActor,
            editor_id: editorId,
            selection: sel,
          });
          if (res && res.error === 'stale_owner') {
            deactivateEditor();
            return;
          }
          if (res && res.events) emitList(res.events, false);
        } catch {}
      }, { signal: events.signal });

      el.addEventListener('blur', () => {
        if (!live || !owned || ownerActor < 0 || composition) return;
        try {
          const res = callDocEngine({
            op: 'editor_flush',
            actor_idx: ownerActor,
            editor_id: editorId,
          });
          if (res && res.error === 'stale_owner') {
            deactivateEditor();
            return;
          }
          if (res && res.events) emitList(res.events, false);
        } catch {}
      }, { signal: events.signal });

      return {
        update(v) {
          if (!live || !v) return;
          current = v;
          const actorIdx = nodeActorIdx(el);
          if (actorIdx < 0 || actorIdx !== ownerActor) {
            deactivateEditor();
            return;
          }
          const res = callDocEngine({
            op: 'editor_sync',
            actor_idx: ownerActor,
            editor_id: editorId,
            node_id: nodeId,
            input: v,
            link_policy: buildLinkPolicy(ownerActor),
          });
          if (!res || !res.ok) {
            if (!res || res.error === 'stale_owner' || res.error === 'invalid_input' || !owned) {
              deactivateEditor();
            }
            return;
          }
          owned = true;
          editable = Boolean(res.editable);
          el.contentEditable = editable ? 'true' : 'false';
          el.setAttribute('aria-readonly', editable ? 'false' : 'true');
          if (res.action === 'present' && res.wire) {
            presentWire(res.wire, res.selection || lastSel);
          } else if (res.selection) {
            lastSel = res.selection;
          }
          if (res.events) emitList(res.events, true);
        },
        applyEngineResult(res) { applyEngineResult(res, true); },
        emitEngineEvents(evList) { if (live && owned) emitList(evList, true); },
        dispose() {
          const shouldDisposeEngine = live && owned && ownerActor >= 0;
          deactivateEditor();
          for (const [img] of images) img.removeAttribute('src');
          images = [];
          el.replaceChildren();
          if (shouldDisposeEngine) {
            try { callDocEngine({ op: 'editor_dispose', actor_idx: ownerActor, editor_id: editorId }); } catch {}
          }
        },
      };
    }
"#;

pub(super) const HOST_OP_DOCUMENTS: &str = r#"
    if (adapter === 'document_parse') {
      try {
        const resp = callDocEngine({
          op: 'document_parse',
          actor_idx: ef.actor,
          source: arg && arg.source,
          format: (arg && arg.format) || 'markdown',
          references: Boolean(cfg && cfg.references),
          link_policy: buildLinkPolicy(ef.actor),
        });
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'document_export') {
      try {
        const resp = callDocEngine({
          op: 'document_export',
          actor_idx: ef.actor,
          document: arg && arg.document,
          format: (arg && arg.format) || 'markdown',
          references: Boolean(cfg && cfg.references),
          link_policy: buildLinkPolicy(ef.actor),
        });
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'editor_command') {
      try {
        const resp = callDocEngine({
          op: 'editor_command',
          actor_idx: ef.actor,
          arg,
          link_policy: buildLinkPolicy(ef.actor),
        });
        const actorHvs = actorHostViewsMap(ef.actor);
        if (resp.node_id !== undefined && actorHvs.has(resp.node_id)) {
          const hv = actorHvs.get(resp.node_id);
          if (hv && hv.inst && typeof hv.inst.applyEngineResult === 'function') {
            hv.inst.applyEngineResult(resp);
          }
        }
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
    if (adapter === 'editor_state') {
      try {
        const resp = callDocEngine({
          op: 'editor_state',
          actor_idx: ef.actor,
          arg,
        });
        const actorHvs = actorHostViewsMap(ef.actor);
        if (resp.node_id !== undefined && actorHvs.has(resp.node_id)) {
          const hv = actorHvs.get(resp.node_id);
          if (hv && hv.inst && typeof hv.inst.emitEngineEvents === 'function' && Array.isArray(resp.events)) {
            hv.inst.emitEngineEvents(resp.events);
          }
        }
        deliverJson(ef.id, resp.reply);
      } catch (err) {
        deliverJson(ef.id, makeServiceError('invalid_input', String((err && err.message) || err)));
      }
      return;
    }
"#;

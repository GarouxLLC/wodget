          else el.removeAttribute(k);
        }
      } else if (op === 6) {
        const el = nodes.get(r.u32()), pk = r.u8v();
        if (pk === 0) {
          const v = r.str();
          if (el) {
            if (!canMutatePatchNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SetProp denied');
            } else if (el.tagName === 'SELECT') {
              syncSelectValue(el, v);
            } else if (!el._comp && el.value !== v) {
              el.value = v;
              el._invalidDraft = false;
              stats.controlledInputWrites += 1;
            }
          }
        } else {
          const b = !!r.u8v();
          if (el) {
            if (!canMutatePatchNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SetProp denied');
            } else if (BOOL_PROPS[pk]) {
              el[BOOL_PROPS[pk]] = b;
            }
          }
        }
      } else if (op === 7) {
        const id = r.u32(), ev = r.str(), lid = r.u32(), flags = r.u8v(), el = nodes.get(id), key = `${id}:${ev}`;
        if (el && !canMutatePatchNode(el, expectedActorIdx)) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor SetEventListener denied');
        } else {
        const ak = expectedActorIdx !== null ? expectedActorIdx : -1;
        const stagedKey = `${ak}:${id}:${ev}`;
        pendingListeners.delete(stagedKey);
        if (el && listeners.has(key)) {
          removeDomListenerEntry(el, ev, listeners.get(key));
          listeners.delete(key);
          const nSet = nodeListeners.get(id);
          if (nSet) {
            nSet.delete(key);
            if (nSet.size === 0) nodeListeners.delete(id);
          }
        }
        if (el && lid !== 0) {
          if (isHydrationGateBlocked()) {
            pendingListeners.set(stagedKey, { actorIdx: expectedActorIdx, id, ev, lid, flags, el, key });
          } else {
            installDomListener(expectedActorIdx, id, ev, lid, flags, el);
          }
        }
        }
      } else if (op === 8) {
        const pid = r.u32(), cid = r.u32(), b = r.u32();
        const p = nodes.get(pid), c = nodes.get(cid);
        if (p && c) {
          const gateBlocked = strictHydrationHold || isHydrationGateBlocked();
          const pActor = nodeActorIdx(p);
          const cActor = nodeActorIdx(c);
          const beforeNode = b ? (nodes.get(b) || null) : null;
          const bActor = beforeNode ? nodeActorIdx(beforeNode) : -1;
          const beforeInParent = !beforeNode
            || beforeNode.parentNode === p
            || (gateBlocked && pendingDeferredInserts.size > 0 && isPendingInsertInto(expectedActorIdx, b, pid));
          const isPureFreshChild = !c._isActorRoot && c.parentNode === null && c._pureActor !== undefined;
          let crossActor = false;
          let skipStamp = false;
          if (c._isActorRoot) {
            crossActor = true;
          } else if (!canInsertIntoParent(p, expectedActorIdx)) {
            crossActor = true;
          } else if (expectedActorIdx !== null && (pActor !== expectedActorIdx || cActor !== expectedActorIdx || (beforeNode && bActor !== expectedActorIdx))) {
            crossActor = true;
          } else if (pActor >= 0) {
            if (isPureFreshChild && c._pureActor === pActor) {
              skipStamp = true;
              if (beforeNode && (bActor !== pActor || !beforeInParent)) {
                crossActor = true;
              }
            } else if (isPureFreshChild && c._pureActor === -2) {
              if (beforeNode && (bActor !== pActor || !beforeInParent)) {
                crossActor = true;
              }
            } else if ((cActor >= 0 && cActor !== pActor) || subtreeHasForeignActor(c, pActor)) {
              crossActor = true;
            } else if (beforeNode && (bActor !== pActor || !beforeInParent)) {
              crossActor = true;
            }
          } else if (isPureFreshChild && c._pureActor === -2) {
            if (beforeNode && (bActor >= 0 || !beforeInParent)) {
              crossActor = true;
            }
          } else if (cActor >= 0 || subtreeHasAnyActor(c)) {
            crossActor = true;
          } else if (beforeNode && (bActor >= 0 || !beforeInParent)) {
            crossActor = true;
          }
          if (crossActor) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor InsertChild denied');
          } else {
            const beforeIsPending = Boolean(
              gateBlocked && beforeNode && beforeNode.parentNode !== p && pendingDeferredInserts.size > 0 && isPendingInsertInto(expectedActorIdx, b, pid)
            );
            const insertIntoLive = gateBlocked && p.isConnected && (
              beforeIsPending
              || isLiveRegionEl(p)
              || (c.nodeType === 1 && subtreeHasLiveRegion(c))
            );
            function updateIndex(deferred) {
              const prevPid = nodeParent.get(cid);
              if (prevPid !== undefined && prevPid !== pid) {
                const prevSiblings = nodeChildren.get(prevPid);
                if (prevSiblings) {
                  prevSiblings.delete(cid);
                  if (prevSiblings.size === 0) nodeChildren.delete(prevPid);
                }
                if (!deferred && pendingLogicalOrder.size > 0) {
                  removeNodeFromLogicalOrder(pendingInsertKey(expectedActorIdx, prevPid), c);
                }
              }
              nodeParent.set(cid, pid);
              let childSet = nodeChildren.get(pid);
              if (!childSet) {
                childSet = new Set();
                nodeChildren.set(pid, childSet);
              }
              childSet.add(cid);
            }
            if (!insertIntoLive) {
              if (pendingDeferredInserts.size > 0) {
                cancelPendingDeferredInsert(expectedActorIdx, cid);
              }
              updateIndex(false);
              moveRenderedChild(p, c, beforeNode);
              if (pendingLogicalOrder.size > 0) {
                const immPKey = pendingInsertKey(expectedActorIdx, pid);
                const immOrder = pendingLogicalOrder.get(immPKey);
                if (immOrder) {
                  const oldIdx = immOrder.indexOf(c);
                  if (oldIdx >= 0) immOrder.splice(oldIdx, 1);
                  const bIdx = beforeNode ? immOrder.indexOf(beforeNode) : -1;
                  if (bIdx >= 0) immOrder.splice(bIdx, 0, c);
                  else immOrder.push(c);
                }
              }
              if (pActor >= 0) {
                if (!skipStamp) {
                  stampSubtreeActor(c, pActor);
                  if (isPureFreshChild && !p.isConnected) c._pureActor = pActor;
                }
              }
              if (!isPureFreshChild) {
                clearPureAncestors(p);
              } else if (p.isConnected || p._pureActor === undefined || p._pureActor !== c._pureActor) {
                delete c._pureActor;
              }
              if (p.tagName === 'SELECT' && p._pv !== undefined) syncSelectValue(p, p._pv);
            } else {
              deferLiveInsert(expectedActorIdx, nodes, pid, cid, p, c, beforeNode, updateIndex);
            }
          }
        }
      } else if (op === 9) {
        const id = r.u32(), n = nodes.get(id);
        if (n) {
          const nActor = nodeActorIdx(n);
          const pActor = n.parentNode ? nodeActorIdx(n.parentNode) : -1;
          const crossActor = Boolean(
            n._isActorRoot
            || (expectedActorIdx !== null && nActor !== expectedActorIdx)
            || (n.parentNode && ((expectedActorIdx !== null && pActor !== expectedActorIdx) || (nActor >= 0 && pActor >= 0 && nActor !== pActor)))
            || (n.isConnected
              ? (n.parentNode && (!isWithinAnyMountedRoot(n) || (nActor >= 0 && !isWithinActorRoots(nActor, n))))
              : !canMutatePatchNode(n, expectedActorIdx))
          );
          if (crossActor) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor RemoveNode denied');
          } else {
            const parentId = nodeParent.get(id);
            if (parentId !== undefined) {
              const siblings = nodeChildren.get(parentId);
              if (siblings) {
                siblings.delete(id);
                if (siblings.size === 0) nodeChildren.delete(parentId);
              }
              nodeParent.delete(id);
              if (pendingLogicalOrder.size > 0) {
                removeNodeFromLogicalOrder(pendingInsertKey(expectedActorIdx, parentId), n);
              }
            }
            if (n.parentNode) n.parentNode.removeChild(n);
            let removedPopover = false;
            const visitedRemove = new Set();
            const stack = [id];
            while (stack.length > 0) {
              const curId = stack.pop();
              if (visitedRemove.has(curId)) continue;
              visitedRemove.add(curId);
              if (pendingDeferredInserts.size > 0 || pendingChildrenByParent.size > 0) {
                cancelPendingDeferredInsert(expectedActorIdx, curId);
                const curParentKey = pendingInsertKey(expectedActorIdx, curId);
                const pendKids = pendingChildrenByParent.get(curParentKey);
                if (pendKids) {
                  const kidKeys = Array.from(pendKids);
                  pendingChildrenByParent.delete(curParentKey);
                  pendingLogicalOrder.delete(curParentKey);
                  for (let ki = 0; ki < kidKeys.length; ki++) {
                    const childKey = kidKeys[ki];
                    const childRec = pendingDeferredInserts.get(childKey);
                    if (!childRec) continue;
                    pendingDeferredInserts.delete(childKey);
                    pendingDeferredNodes.delete(childRec.node);
                    // Newly created detached children awaiting insertion into this removed
                    // parent are recursively torn down; existing mounted children awaiting
                    // relocation simply have their pending move cancelled, staying intact in
                    // their original parent with consistent nodeParent/nodeChildren.
                    if (childRec.wasDetached) {
                      stack.push(childRec.cid);
                    }
                  }
                }
              }
              const childrenSet = nodeChildren.get(curId);
              if (childrenSet) {
                for (const childId of childrenSet) stack.push(childId);
                nodeChildren.delete(curId);
              }
              nodeParent.delete(curId);
              const curNode = nodes.get(curId);
              const hv = hostViews.get(curId);
              if (hv) {
                try { hv.inst.dispose(); } catch {}
                hostViews.delete(curId);
              }
              if (deferredHostViewSyncs.length > 0) {
                for (let di = deferredHostViewSyncs.length - 1; di >= 0; di--) {
                  const dhv = deferredHostViewSyncs[di];
                  if (dhv[0] === curId && (expectedActorIdx === null || dhv[4] === expectedActorIdx)) {
                    deferredHostViewSyncs.splice(di, 1);
                  }
                }
              }
              const nListenerKeys = nodeListeners.get(curId);
              if (nListenerKeys) {
                for (const lKey of nListenerKeys) {
                  const sep = lKey.indexOf(':');
                  const evName = sep > 0 ? lKey.slice(sep + 1) : '';
                  const rec = listeners.get(lKey);
                  if (curNode && rec) removeDomListenerEntry(curNode, evName, rec);
                  listeners.delete(lKey);
                }
                nodeListeners.delete(curId);
              }
              if (pendingListeners.size > 0 || pendingCompositionEls.size > 0 || pendingAuxBindings.size > 0) {
                clearPendingListenersForNode(expectedActorIdx, curId);
              }
              if (curNode) {
                detachCompositionListeners(curNode);
                if (curNode._routeClickFn) {
                  try { curNode.removeEventListener('click', curNode._routeClickFn); } catch {}
                  delete curNode._routeClickFn;
                  delete curNode._routeClickBound;
                }
                if (curNode._externalClickFn) {
                  try { curNode.removeEventListener('click', curNode._externalClickFn); } catch {}
                  delete curNode._externalClickFn;
                  delete curNode._externalClickBound;
                }
                if (openPopovers.delete(curNode)) removedPopover = true;
              }
              nodes.delete(curId);
            }
            if (removedPopover) syncPopoverDismissListeners();
          }
        }
      } else if (op === 10) {
        const el = nodes.get(r.u32()), open = !!r.u8v(), modal = !!r.u8v();
        if (el && el.tagName === 'DIALOG') {
          const applyDialog = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SyncDialog denied');
              return;
            }
            if (el.open !== open) {
              if (open) {
                if (modal && document.activeElement && document.activeElement !== document.body && !el.contains(document.activeElement)) {
                  el._returnFocus = document.activeElement;
                }
                try { modal ? el.showModal() : el.show(); } catch {}
              } else {
                const hadFocus = el.contains(document.activeElement);
                const returnTarget = el._returnFocus || null;
                el._returnFocus = null;
                try { el.close(); } catch {}
                if (hadFocus && returnTarget && returnTarget.isConnected && typeof returnTarget.focus === 'function' && canMutateActorNode(returnTarget, expectedActorIdx)) {
                  try { returnTarget.focus({ preventScroll: true }); } catch {}
                }
              }
            }
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyDialog });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyDialog });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyDialog);
          else applyDialog();
        }
      } else if (op === 11) {
        const el = nodes.get(r.u32()), open = !!r.u8v();
        if (el && el.showPopover) {
          const applyPopover = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor SyncPopover denied');
              return;
            }
            const ownerActor = nodeActorIdx(el);
            try {
              if (!el.hasAttribute('popover')) el.setAttribute('popover', 'manual');
              if (open) {
                el.style.removeProperty('display');
                if (!el.matches(':popover-open')) el.showPopover();
                positionAnchoredPopover(el);
                openPopovers.delete(el);
                openPopovers.add(el);
                syncPopoverDismissListeners();
              } else {
                const hadFocus = el.contains(document.activeElement);
                openPopovers.delete(el);
                syncPopoverDismissListeners();
                if (el.matches(':popover-open')) el.hidePopover();
                el.style.display = 'none';
                if (hadFocus && el.dataset.focusFallback) {
                  const fb = findActorElementById(ownerActor, el.dataset.focusFallback);
                  if (fb && nodeActorIdx(fb) === ownerActor && fb.focus) fb.focus({ preventScroll: true });
                }
              }
            } catch {}
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyPopover });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyPopover });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyPopover);
          else applyPopover();
        }
      } else if (op === 12) {
        const el = nodes.get(r.u32()), ps = !!r.u8v();
        if (el && el.focus) {
          const applyFocus = () => {
            if (!canMutateActorNode(el, expectedActorIdx)) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor FocusNode denied');
              return;
            }
            el.focus({ preventScroll: ps });
          };
          if (strictHydrationHold) {
            queueStrictEvent({ kind: 'dom_activation', run: applyFocus });
          } else if (isHydrationGateBlocked()) {
            pendingDomActivations.push({ actorIdx: expectedActorIdx, run: applyFocus });
          } else if (!isWithinAnyMountedRoot(el) && !el.isConnected && (expectedActorIdx === null || nodeActorIdx(el) === expectedActorIdx)) pendingActorOps.push(applyFocus);
          else applyFocus();
        }
      } else if (op === 13) {
        pendingHostViews.push([r.u32(), r.str(), r.u32(), r.str()]);
      } else if (op === 16) {
        const rid = r.u32(), actorIdx = r.u32(), slotId = r.str(), name = r.str();
        const existingNode = nodes.get(rid);
        if (
          (expectedActorIdx !== null && actorIdx !== expectedActorIdx)
          || !SLOT_ID_RE.test(slotId)
          || slotOwners.get(slotId) !== actorIdx
          || !actorNameMatchesManifest(actorIdx, name)
        ) {
          stats.blockedAttacks += 1;
          recordError('denied', 'cross-actor MountSlotRoot denied');
        } else if (existingNode) {
          if (!(hasActorRoot(actorIdx, existingNode) && existingNode._slotId === slotId)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor MountSlotRoot denied');
          }
        } else {
          let slotEl = hostSurfaceSlots.get(slotId) || layoutSlots.get(slotId) || null;
          if (!slotEl) {
            if (hostSurfaceSlots.size > 0) {
              stats.blockedAttacks += 1;
              recordError('denied', `SURFACE_MISSING: undeclared slot ${slotId}`);
            } else {
              slotEl = document.createElement('div');
              slotEl.setAttribute('data-wodget-slot', slotId);
              rootEl.appendChild(slotEl);
              layoutSlots.set(slotId, slotEl);
            }
          }
          if (slotEl) {
            if (
              slotEl._isActorRoot
              || (typeof slotEl._actorIdx === 'number' && slotEl._actorIdx !== actorIdx)
              || nestsWithAnyActorRoot(slotEl)
            ) {
              stats.blockedAttacks += 1;
              recordError('denied', 'cross-actor MountSlotRoot denied');
            } else {
              slotEl._actorIdx = actorIdx;
              slotEl._isActorRoot = true;
              slotEl._slotId = slotId;
              slotEl.dataset.actorRoot = name;
              slotEl.dataset.compartment = name;
              slotEl.setAttribute('data-wodget-slot', slotId);
              if (config.profile === 'web-uix-1') slotEl.dataset.ifcActor = name;
              nodes.set(rid, slotEl);
              addActorRoot(actorIdx, slotEl);
            }
          }
        }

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
          const pActor = nodeActorIdx(p);
          const cActor = nodeActorIdx(c);
          const beforeNode = b ? (nodes.get(b) || null) : null;
          const bActor = beforeNode ? nodeActorIdx(beforeNode) : -1;
          const isPureFreshChild = !c._isActorRoot && c.parentNode === null && c._pureActor !== undefined;
          let crossActor = false;
          let skipStamp = false;
          if (c._isActorRoot) {
            crossActor = true;
          } else if (expectedActorIdx !== null && (pActor !== expectedActorIdx || cActor !== expectedActorIdx || (beforeNode && bActor !== expectedActorIdx))) {
            crossActor = true;
          } else if (p.isConnected && !canMutateActorNode(p, expectedActorIdx)) {
            crossActor = true;
          } else if (pActor >= 0) {
            if (isPureFreshChild && c._pureActor === pActor) {
              skipStamp = true;
              if (beforeNode && (bActor !== pActor || beforeNode.parentNode !== p)) {
                crossActor = true;
              }
            } else if (isPureFreshChild && c._pureActor === -2) {
              if (beforeNode && (bActor !== pActor || beforeNode.parentNode !== p)) {
                crossActor = true;
              }
            } else if ((cActor >= 0 && cActor !== pActor) || subtreeHasForeignActor(c, pActor)) {
              crossActor = true;
            } else if (beforeNode && (bActor !== pActor || beforeNode.parentNode !== p)) {
              crossActor = true;
            }
          } else if (isPureFreshChild && c._pureActor === -2) {
            if (beforeNode && (bActor >= 0 || beforeNode.parentNode !== p)) {
              crossActor = true;
            }
          } else if (cActor >= 0 || subtreeHasAnyActor(c)) {
            crossActor = true;
          } else if (beforeNode && (bActor >= 0 || beforeNode.parentNode !== p)) {
            crossActor = true;
          }
          if (crossActor) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor InsertChild denied');
          } else {
            const prevPid = nodeParent.get(cid);
            if (prevPid !== undefined && prevPid !== pid) {
              const prevSiblings = nodeChildren.get(prevPid);
              if (prevSiblings) {
                prevSiblings.delete(cid);
                if (prevSiblings.size === 0) nodeChildren.delete(prevPid);
              }
            }
            nodeParent.set(cid, pid);
            let childSet = nodeChildren.get(pid);
            if (!childSet) {
              childSet = new Set();
              nodeChildren.set(pid, childSet);
            }
            childSet.add(cid);
            p.insertBefore(c, beforeNode);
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
            || (n.parentNode && (!isWithinAnyMountedRoot(n) || (nActor >= 0 && pActor >= 0 && nActor !== pActor)))
            || (nActor >= 0 && n.parentNode && !isWithinActorRoots(nActor, n))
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
            }
            if (n.parentNode) n.parentNode.removeChild(n);
            let removedPopover = false;
            const stack = [id];
            while (stack.length > 0) {
              const curId = stack.pop();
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
              try { open ? (modal ? el.showModal() : el.show()) : el.close(); } catch {}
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

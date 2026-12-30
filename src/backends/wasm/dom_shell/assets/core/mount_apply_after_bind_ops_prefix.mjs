      }
    }
    } finally {
      activePendingDomSync = prevPendingDomSync;
    }
    for (const [el, fn] of pendingDomSync) {
      if (nodeActorIdx(el) >= 0) fn(el);
    }
    for (const [hid, hop, hlid, harg] of pendingHostViews) {
      const hEl = nodes.get(hid);
      const gateHolding = strictHydrationHold || isHydrationGateBlocked();
      const canSync = !hEl
        ? true
        : (!hEl._isActorRoot && (gateHolding ? canMutatePatchNode(hEl, expectedActorIdx) : canMutateActorNode(hEl, expectedActorIdx)));
      if (!canSync) {
        stats.blockedAttacks += 1;
        recordError('denied', 'cross-actor SyncHost denied');
        continue;
      }
      const hActor = expectedActorIdx !== null ? expectedActorIdx : (hEl ? nodeActorIdx(hEl) : -1);
      if (gateHolding) {
        deferredHostViewSyncs.push([hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx]);
      } else {
        syncHostView(hid, hop, hlid, harg, hActor >= 0 ? hActor : expectedActorIdx);
      }
    }
    for (const runOp of pendingActorOps) {
      runOp();
    }
    const eCount = r.u32();
    const effects = [];

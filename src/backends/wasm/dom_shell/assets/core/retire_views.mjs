    for (const hv of slot.hostViews.values()) { try { hv.inst.dispose(); } catch {} }
    slot.hostViews.clear();
    try { cancelDragForActor(actorIdx); } catch {}
    clearActorEffects(actorIdx);
  }

  function getAllListeners() {
    return (el, ev) => {
      if (!el || el._wid === undefined) return false;
      const ownerActor = nodeActorIdx(el);
      if (ownerActor < 0) return false;
      return actorListenersMap(ownerActor).has(`${el._wid}:${ev}`);
    };
  }

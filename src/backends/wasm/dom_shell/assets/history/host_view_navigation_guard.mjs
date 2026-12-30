
  viewFactories.push(mountNavigationGuard);
  function mountNavigationGuard(el,adapter,cfg,getLid,dispatchJsonEvent) {
    if (adapter === 'navigation_guard') {
      let cur = { dirty: false, answer: 0, allow: false }, pending = null;
      const g = {
        ask() {
          if (stats.disposed || strictHydrationHold) return Promise.resolve(false);
          if (isHydrationGateBlocked()) return Promise.resolve(false);
          if (!cur.dirty) return Promise.resolve(true);
          if (pending) return Promise.resolve(false);
          return new Promise((resolve) => {
            const id = ++guardSeq; pending = { id, resolve };
            queueMicrotask(() => { if (pending && pending.id === id) dispatchJsonEvent(getLid(), { id }); });
          });
        },
      };
      navGuards.add(g);
      return {
        update(v) { cur = v || cur; if (pending && cur.answer === pending.id) { const p = pending; pending = null; p.resolve(!!cur.allow); } },
        dispose() { navGuards.delete(g); if (pending) { const p = pending; pending = null; p.resolve(false); } },
      };
    }
  }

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


  const lazyAdapterPromises = new Map();
  const lazyAdapterRetrySeq = new Map();
  const pendingAdapterLoads = new Set();
  let mountAdapterError = null;
  function trackAdapterLoad(p) {
    pendingAdapterLoads.add(p);
    p.then(
      () => { pendingAdapterLoads.delete(p); },
      (err) => {
        pendingAdapterLoads.delete(p);
        if (!mountCommitted && mountAdapterError === null) mountAdapterError = err;
      },
    );
    return p;
  }
  async function waitForPendingAdapters() {
    if (mountAdapterError !== null) {
      const err = mountAdapterError;
      mountAdapterError = null;
      throw err;
    }
    while (pendingAdapterLoads.size > 0) {
      await Promise.all(Array.from(pendingAdapterLoads));
    }
    if (mountAdapterError !== null) {
      const err = mountAdapterError;
      mountAdapterError = null;
      throw err;
    }
  }

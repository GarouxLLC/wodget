
  async function runEffect(ef, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (ef.k === 2) {

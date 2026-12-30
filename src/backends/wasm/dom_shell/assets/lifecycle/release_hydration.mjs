
  function releaseHydrationResources(){
    try { endFallbackRecovery(); } catch {}
    try { preHydrateJournal.clearRoot(rootEl); } catch {}
  }

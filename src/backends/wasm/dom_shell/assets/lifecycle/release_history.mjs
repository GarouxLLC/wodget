
  function releaseHistoryResources(){
    try { window.removeEventListener('popstate', onPopState); } catch {}
    try { historyWatchers.clear(); } catch {}
    try { navGuards.clear(); } catch {}
  }

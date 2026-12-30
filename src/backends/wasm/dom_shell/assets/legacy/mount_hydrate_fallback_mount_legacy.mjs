      if (typeof actorEx.actor_set_ssr_context === 'function') {
        const ctxRc = callWasm(actorEx, 'actor', 'actor_set_ssr_context', new Uint8Array(20)).rc;
        if (ctxRc < 0) throw new Error(`actor_set_ssr_context rc=${ctxRc}`);
      }
    }
    const mountRes = callWasm(actorEx, 'actor', 'actor_mount', null);
    if (mountRes.rc !== 0) {
      endFallbackRecovery();
      throw new Error(`actor_mount rc=${mountRes.rc}`);
    }
    applyFrame(mountRes.out);
    wirBytes = null;
    if (!hasPendingCidRestore) {
      preHydrateJournal.clearRoot(rootEl);
    }
  }

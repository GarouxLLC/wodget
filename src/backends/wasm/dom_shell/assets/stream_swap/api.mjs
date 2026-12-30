    install,
    captureFocus,
    swapSlot,
    hasEdits,
    isReplaying: () => replaying,
    peekEdits,
    takeEdits,
    replaySingleEdit,
    finishStrictReplay,
    replayPendingEdits,
    supersedeControl,
    replayEdits,
    clearRoot,
    cleanupIfDone,
  };
  globalThis.__WODGET_PREHYDRATE_JOURNAL__ = api;
  return api;
}

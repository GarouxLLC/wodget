    if (ef.k === 4 || ef.k === 5) {
      enqueueRelayIntent(ef);
      drainRelayQueue();
      return;
    }

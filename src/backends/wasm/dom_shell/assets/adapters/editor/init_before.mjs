  return {
    update(v) {
      if (!live || !v || !v.document) return;
      const batch = [];
      pendingUpdateEvents = batch;
      try {
        const isFirst = current === null;
        const prevRev = current ? Number(current.revision) : null;
        const prevEditable = current ? Boolean(current.editable) : null;
        const nextRev = Number(v.revision);
        const revChanged = !isFirst && prevRev !== nextRev;
        current = v;
        if (isFirst || revChanged) {
          if (revChanged) {
            clearHistory();
          }

  const undoStack = [];
  const redoStack = [];
  let undoBytes = 0;
  let redoBytes = 0;
  const MAX_HISTORY_ENTRIES = 64;
  const MAX_HISTORY_BYTES = 256 * 1024;

function checkedDataSnapshot(value, complete, checkBatch) {
  const active = new Set();
  const stack = [];
  const atoms = [];
  let count = 0;

  function flush() {
    if (!atoms.length) return true;
    const ok = checkBatch(atoms);
    atoms.length = 0;
    return ok;
  }

  function visit(v) {
    if (stack.length > 64 || (!complete && count >= 2048)) return undefined;
    count++;
    atoms.push({ tag: 0 });
    if (atoms.length === DATA_CHECK_LIMIT && !flush()) return undefined;

function checkedDataSnapshot(value, limits, checkBatch) {
  const active = new Set();
  const stack = [];
  const atoms = [];

  function flush() {
    if (!atoms.length) return true;
    const ok = checkBatch(atoms);
    atoms.length = 0;
    return ok;
  }

  function visit(v) {
    if (stack.length > limits.depth || atoms.length >= limits.remaining) return undefined;
    atoms.push({ tag: 0 });
    if (atoms.length === limits.batch && !flush()) return undefined;


async function runBoundedWork(items, limit, worker) {
  const n = items.length;
  if (n === 0) return [];
  if (n === 1) return [await worker(items[0], 0)];
  const concurrency = Math.max(1, Math.min(limit, n));
  const out = new Array(n);
  let nextIdx = 0;
  let firstErr = null;
  const runWorker = async () => {
    while (firstErr === null) {
      const idx = nextIdx++;
      if (idx >= n) break;
      try {
        out[idx] = await worker(items[idx], idx);
      } catch (err) {
        if (firstErr === null) firstErr = err;
        break;
      }
    }
  };
  const workers = new Array(concurrency);
  for (let w = 0; w < concurrency; w++) workers[w] = runWorker();
  await Promise.all(workers);
  if (firstErr !== null) {
    out.length = 0;
    throw firstErr;
  }
  return out;
}


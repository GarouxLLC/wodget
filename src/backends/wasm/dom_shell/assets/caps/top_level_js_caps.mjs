
const DATA_CHECK_LIMIT = 4096;

function deepFreeze(value, seen = new Set()) {
  if (value === null || typeof value !== 'object') return value;
  if (seen.has(value)) return value;
  seen.add(value);
  for (const key of Object.keys(value)) deepFreeze(value[key], seen);
  return Object.freeze(value);
}

// Return a snapshot constructed from inspected data properties. Each batch must
// pass the same broker predicate before any value can reach the actor. Only a
// complete buffered neutral response can span the bounded profile's limits.

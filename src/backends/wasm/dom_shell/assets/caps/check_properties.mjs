    if (v === null || typeof v === 'string' || typeof v === 'boolean' || Number.isFinite(v)) return v;
    if (typeof v !== 'object' || active.has(v)) return undefined;

    const array = Array.isArray(v);
    const proto = Object.getPrototypeOf(v);
    if (array ? proto !== Array.prototype : proto !== Object.prototype && proto !== null) return undefined;
    const keys = Reflect.ownKeys(v);
    if (array && keys.length !== v.length + 1) return undefined;
    const copy = array ? [] : Object.create(null);
    active.add(v);
    stack.push({ source: v, copy, keys, array, index: 0 });
    return copy;
  }

  const snapshot = visit(value);
  if (snapshot === undefined) return undefined;
  while (stack.length) {
    const frame = stack[stack.length - 1];
    if (frame.index === frame.keys.length) {
      active.delete(frame.source);
      stack.pop();
      continue;
    }
    const index = frame.index++;
    const key = frame.keys[index];
    // Array own keys are ordered indices, then length. Reject holes and extras.
    if (frame.array && key === 'length' && index === frame.source.length) continue;
    if (typeof key !== 'string' || (frame.array && key !== String(index))) return undefined;
    const desc = Object.getOwnPropertyDescriptor(frame.source, key);
    if (!desc || !desc.enumerable || !Object.hasOwn(desc, 'value')) return undefined;
    const child = visit(desc.value);
    if (child === undefined) return undefined;
    frame.copy[key] = child;
  }
  return flush() ? snapshot : undefined;
}

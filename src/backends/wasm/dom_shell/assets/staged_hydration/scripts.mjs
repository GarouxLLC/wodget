  // Only parse and check the JSON representation here. The broker
  // validates transaction boundaries and chooses the delivery widths.
  function readStrictReplay(actorIdx, parsed, block) {
    if (!isPlainReplayObject(parsed)) {
      throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} must be a plain JSON object`);
    }
    for (const k of Object.keys(parsed)) {
      if (!STRICT_ENVELOPE_KEYS.has(k)) {
        throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} contains unsupported field "${k}"`);
      }
    }
    if (parsed.schema_version !== 1) {
      throw new HydrationMismatchError(`unsupported per-actor replay schema_version for a${actorIdx}: ${String(parsed.schema_version)}`);
    }
    if (parsed.actor_idx !== actorIdx) {
      throw new HydrationMismatchError(`per-actor replay actor_idx mismatch: expected ${actorIdx}, got ${String(parsed.actor_idx)}`);
    }
    if (parsed.actor_name !== undefined) {
      const slot = actorSlots[actorIdx];
      if (
        typeof parsed.actor_name !== 'string'
        || !actorNameMatchesManifest(actorIdx, parsed.actor_name)
        || (slot && parsed.actor_name !== slot.name)
      ) {
        throw new HydrationMismatchError(`per-actor replay actor_name mismatch for a${actorIdx}: ${String(parsed.actor_name)}`);
      }
    }
    if (!Array.isArray(parsed.store_updates)) {
      throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing store_updates array`);
    }
    if (!isPlainReplayObject(parsed.store_revisions)) {
      throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing store_revisions object`);
    }
    if (!Array.isArray(parsed.entries)) {
      throw new HydrationMismatchError(`strict per-actor replay envelope for a${actorIdx} missing entries array`);
    }
    for (const item of parsed.store_updates) {
      validateStrictReplayStoreUpdate(item, actorIdx);
      block.storeUpdates.push(item);
      recordSnapshot(actorIdx, item);
    }
    for (const [key, revision] of Object.entries(parsed.store_revisions)) {
      if (!key.includes('.') || key.length < 3 || !isValidPosU32(revision)) {
        throw new HydrationMismatchError(`invalid store_revisions entry "${key}" on a${actorIdx}`);
      }
      recordRevision(actorIdx, key, revision);
    }
    for (const item of parsed.entries) {
      if (isPlainReplayObject(item) && item.kind === 'store_update') {
        validateStrictReplayStoreUpdate(item, actorIdx);
        recordSnapshot(actorIdx, item);
      } else {
        validateStrictReplayEffectEntry(item, actorIdx);
      }
      block.entries.push(item);
    }
  }

  function readLooseReplay(actorIdx, parsed, block) {
    if (!parsed || typeof parsed !== 'object') return;
    if (parsed.actor_idx !== undefined && parsed.actor_idx !== actorIdx) {
      throw new HydrationMismatchError(`per-actor replay actor_idx mismatch: expected ${actorIdx}, got ${parsed.actor_idx}`);
    }
    if (Array.isArray(parsed.store_updates)) {
      for (const item of parsed.store_updates) {
        if (!item || typeof item !== 'object') continue;
        block.storeUpdates.push(item);
        recordSnapshot(actorIdx, item);
      }
    }
    if (parsed.store_revisions && typeof parsed.store_revisions === 'object') {
      for (const [key, value] of Object.entries(parsed.store_revisions)) {
        const revision = Number(value);
        if (Number.isInteger(revision)) recordRevision(actorIdx, key, revision);
      }
    }
    const legacy = Array.isArray(parsed);
    const entries = legacy ? parsed : parsed.entries;
    if (!Array.isArray(entries)) return;
    for (const item of entries) {
      if (!item || typeof item !== 'object') continue;
      const update = item.kind === 'store_update';
      if (legacy && update) block.storeUpdates.push(item);
      else block.entries.push(item);
      if (update) recordSnapshot(actorIdx, item);
    }
  }

  function collectActorReplayBlock(actorIdx, scripts, strict) {
    const block = { entries: [], storeUpdates: [] };
    if (strict && scripts.length > 1) {
      throw new HydrationMismatchError(`duplicate per-actor replay envelope for a${actorIdx}`);
    }
    for (const script of scripts) {
      const raw = script.textContent || '';
      if (!raw.trim()) {
        if (strict) throw new HydrationMismatchError(`empty per-actor replay script for a${actorIdx}`);
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        throw new HydrationMismatchError(`invalid per-actor replay JSON for a${actorIdx}`);
      }
      if (strict) readStrictReplay(actorIdx, parsed, block);
      else readLooseReplay(actorIdx, parsed, block);
    }
    return block;
  }


  async function resetActorSlot(slot) {
    if (slot.ex && typeof slot.ex.actor_dispose === 'function') {
      try { slot.ex.actor_dispose(); } catch {}
    }
    if (slot.idx === 0 || actorEx === slot.ex) {
      actorEx = null;
      aMem = null;
    }
    slot.ex = null;
    slot.mem = null;
    if (stats.disposed || mountAborted || !slot.mod) return;
    let freshInst;
    try {
      freshInst = await WebAssembly.instantiate(slot.mod, makeWasiImports(() => slot.mem, null));
    } catch (err) {
      if (isWasmMemoryAllocationError(err)) {
        const liveCount = actorSlots.reduce((n, s) => n + (s && s.ex ? 1 : 0), 0);
        throw makeWasmAllocationError(err, 'actor', actorSlots.length, liveCount);
      }
      throw err;
    }
    const freshEx = freshInst && freshInst.exports ? freshInst.exports : null;
    if (stats.disposed || mountAborted) {
      if (freshEx && typeof freshEx.actor_dispose === 'function') {
        try { freshEx.actor_dispose(); } catch {}
      }
      return;
    }
    slot.ex = freshEx;
    slot.mem = slot.ex ? slot.ex.memory : null;
    slot.faulted = false;
    slot.hydrating = false;
    resetRecoverySequence(slot);
    slot.capFlags = slot.ex && typeof slot.ex.actor_capabilities_flags === 'function'
      ? (slot.ex.actor_capabilities_flags() >>> 0)
      : 1;
    if (slot.idx === 0) {
      actorEx = slot.ex;
      aMem = slot.mem;
    }
  }

  function collectActorReplayBlock(actorIdx, domPrefix, preIndexedScripts = null) {
    const strict = Boolean(confirmReplay);
    const block = { entries: [], storeUpdates: [], storeRevisions: {} };
    if (typeof document === 'undefined') return block;
    const scripts = preIndexedScripts
      ? preIndexedScripts
      : (indexReplayScripts(domPrefix, true, actorSlots.length).perActorScripts.get(actorIdx) || []);
    let matchedBlocks = 0;
    for (const scriptEl of scripts) {
      matchedBlocks += 1;
      if (strict && matchedBlocks > 1) {
        throw new HydrationMismatchError(`duplicate per-actor replay envelope for a${actorIdx}`);
      }
      const raw = scriptEl.textContent || '';
      if (!raw.trim()) {
        if (strict) {
          throw new HydrationMismatchError(`empty per-actor replay script for a${actorIdx}`);
        }
        continue;
      }
      let parsed;
      try {
        parsed = JSON.parse(raw);
      } catch (err) {
        recordError('hydrate_replay_parse', String(err && err.message || err));
        throw new HydrationMismatchError(`invalid per-actor replay JSON for a${actorIdx}`);
      }
      if (strict) {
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
        const seenBatches = new Set();
        let activeBatch = null;
        let activeBatchTxId = undefined;
        let activeBatchHasTxId = false;
        const closeActiveBatch = () => {
          if (activeBatch !== null) {
            seenBatches.add(activeBatch);
            activeBatch = null;
            activeBatchTxId = undefined;
            activeBatchHasTxId = false;
          }
        };
        const checkContiguousBatch = (su) => {
          const batchId = su.relay_batch !== undefined ? su.relay_batch : null;
          const hasTx = su.tx_id !== undefined;
          if (batchId !== activeBatch) {
            closeActiveBatch();
            if (batchId !== null && seenBatches.has(batchId)) {
              throw new HydrationMismatchError(`non-contiguous relay_batch ${batchId} in per-actor replay for a${actorIdx}`);
            }
            activeBatch = batchId;
            activeBatchHasTxId = hasTx;
            activeBatchTxId = su.tx_id;
          } else if (batchId !== null) {
            if (hasTx !== activeBatchHasTxId || su.tx_id !== activeBatchTxId) {
              throw new HydrationMismatchError(`inconsistent tx_id within relay_batch ${batchId} in per-actor replay for a${actorIdx}`);
            }
          }
        };
        for (const su of parsed.store_updates) {
          validateStrictReplayStoreUpdate(su, actorIdx);
          checkContiguousBatch(su);
          block.storeUpdates.push(su);
          recordSnapshot(actorIdx, su);
        }
        closeActiveBatch();
        for (const [k, rev] of Object.entries(parsed.store_revisions)) {
          if (typeof k !== 'string' || !k.includes('.') || k.length < 3 || !isValidPosU32(rev)) {
            throw new HydrationMismatchError(`invalid store_revisions entry "${k}" on a${actorIdx}`);
          }
          block.storeRevisions[k] = rev;
          recordRevision(actorIdx,k,rev);
        }
        for (const item of parsed.entries) {
          if (isPlainReplayObject(item) && item.kind === 'store_update') {
            validateStrictReplayStoreUpdate(item, actorIdx);
            checkContiguousBatch(item);
            block.entries.push(item);
            recordSnapshot(actorIdx, item);
          } else {
            closeActiveBatch();
            validateStrictReplayEffectEntry(item, actorIdx);
            block.entries.push(item);
          }
        }
        continue;
      }
      if (Array.isArray(parsed)) {
        for (const item of parsed) {
          if (!item || typeof item !== 'object') continue;
          if (item.kind === 'store_update') {
            block.storeUpdates.push(item);
            recordSnapshot(actorIdx, item);
          } else {
            block.entries.push(item);
          }
        }
      } else if (parsed && typeof parsed === 'object') {
        if (parsed.actor_idx !== undefined && parsed.actor_idx !== actorIdx) {
          throw new HydrationMismatchError(`per-actor replay actor_idx mismatch: expected ${actorIdx}, got ${parsed.actor_idx}`);
        }
        if (Array.isArray(parsed.store_updates)) {
          for (const su of parsed.store_updates) {
            if (!su || typeof su !== 'object') continue;
            block.storeUpdates.push(su);
            recordSnapshot(actorIdx, su);
          }
        }
        if (parsed.store_revisions && typeof parsed.store_revisions === 'object') {
          for (const [k, rev] of Object.entries(parsed.store_revisions)) {
            const rNum = Number(rev);
            if (Number.isInteger(rNum)) {
              block.storeRevisions[k] = rNum;
              recordRevision(actorIdx,k,rNum);
            }
          }
        }
        if (Array.isArray(parsed.entries)) {
          for (const item of parsed.entries) {
            if (!item || typeof item !== 'object') continue;
            if (item.kind === 'store_update') {
              block.entries.push(item);
              recordSnapshot(actorIdx, item);
            } else {
              block.entries.push(item);
            }
          }
        }
      }
    }
    return block;
  }


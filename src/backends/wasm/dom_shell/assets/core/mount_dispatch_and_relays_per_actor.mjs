
  function runNonRelayEffect(ef, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    if (ef.actor !== null && ef.actor !== undefined && isActorFaulted(ef.actor)) {
      if (ef.k === 1 || ef.k === 3) releaseShellEffect(ef.id);
      return;
    }
    Promise.resolve(runEffect(ef, triggerEvent)).catch((err) => {
      const msg = String(err && err.message || err);
      recordError('unhandled_effect', msg);
      if (ef.k === 1) {
        deliverError(ef.id, ef.opKind === 1 ? 'unknown_completion' : 'unavailable', msg);
      }
    });
  }

  function enqueueDeferredNonRelay(ef, triggerEvent = null) {
    if (ef.k === 2 && ef.id !== null && ef.id !== undefined && ef.id >= 0) {
      const queuedSlot = pendingNonRelayById.get(ef.id);
      if (queuedSlot) {
        pendingNonRelayById.delete(ef.id);
        queuedSlot.cancelled = true;
        releaseShellEffect(ef.id);
        return;
      }
    }
    const slot = { ef, triggerEvent, cancelled: false };
    pendingNonRelayEffects.push(slot);
    if ((ef.k === 1 || ef.k === 3) && ef.id !== null && ef.id !== undefined && ef.id >= 0) {
      pendingNonRelayById.set(ef.id, slot);
    }
  }

  function flushDeferredNonRelays() {
    while (pendingNonRelayHead < pendingNonRelayEffects.length && !stats.disposed && !strictHydrationHold && !isHydrationGateBlocked()) {
      const next = pendingNonRelayEffects[pendingNonRelayHead];
      pendingNonRelayEffects[pendingNonRelayHead] = null;
      pendingNonRelayHead += 1;
      if (pendingNonRelayHead === pendingNonRelayEffects.length) {
        pendingNonRelayEffects.length = 0;
        pendingNonRelayHead = 0;
      } else if (pendingNonRelayHead >= 64 && pendingNonRelayHead * 2 >= pendingNonRelayEffects.length) {
        pendingNonRelayEffects.splice(0, pendingNonRelayHead);
        pendingNonRelayHead = 0;
      }
      if (!next || next.cancelled) continue;
      if ((next.ef.k === 1 || next.ef.k === 3) && pendingNonRelayById.get(next.ef.id) === next) {
        pendingNonRelayById.delete(next.ef.id);
      }
      runNonRelayEffect(next.ef, next.triggerEvent);
    }
    if (stats.disposed || pendingNonRelayHead >= pendingNonRelayEffects.length) {
      pendingNonRelayEffects.length = 0;
      pendingNonRelayHead = 0;
      pendingNonRelayById.clear();
    }
  }

  function dispatchEffects(effects, triggerEvent = null) {
    if (stats.disposed || strictHydrationHold) return;
    if (isHydrationGateBlocked()) return;
    const nonRelays = [];
    for (const ef of effects) {
      if (ef.k === 4 || ef.k === 5) {
        enqueueRelayIntent(ef);
      } else {
        nonRelays.push(ef);
      }
    }
    if (isPerActor && (relayPumpActive || (relayQueueHead < relayQueue.length && suppressOutboundRelaysDepth === 0))) {
      for (const ef of nonRelays) {
        enqueueDeferredNonRelay(ef, triggerEvent);
      }
      if (!relayPumpActive && relayQueueHead < relayQueue.length && suppressOutboundRelaysDepth === 0) {
        drainRelayQueue();
      }
      return;
    }
    for (const ef of nonRelays) {
      runNonRelayEffect(ef, triggerEvent);
    }
  }

  function findStoreWriteSlots(writerIdx, capId, storeId, fieldId) {
    stats.relaySlotLookups += 1;
    if (!relayCfg) return null;
    const key = `${writerIdx}|${capId}|${storeId}|${fieldId}`;
    const decl = declaredWriteSlotMap.get(key);
    if (!decl) return null;
    const approvedSlot = approvedWriteSlotMap.get(key);
    if (approvedSlot === undefined) return null;
    return { declaredSlot: decl.slot, approvedSlot, grant: decl.grant };
  }

  function enqueueRelayIntent(ef) {
    if (!isPerActor || suppressOutboundRelaysDepth > 0 || stats.disposed || strictHydrationHold || isHydrationGateBlocked()) return;
    stats.relayQueueOps += 1;
    if (ef.k === 4) {
      const txId = (typeof ef.txId === 'number' && Number.isInteger(ef.txId) && ef.txId > 0)
        ? (ef.txId >>> 0)
        : 0;
      if (txId > 0) {
        const txKey = `${ef.actor}:${txId}`;
        const existing = relayTxBuckets.get(txKey);
        if (existing) {
          existing.writes.push(ef);
          return;
        }
        const entry = { kind: 'store_tx', actor: ef.actor, txId, txKey, writes: [ef] };
        relayTxBuckets.set(txKey, entry);
        relayQueue.push(entry);
        return;
      }
      const tail = relayQueueHead < relayQueue.length ? relayQueue[relayQueue.length - 1] : null;
      if (tail && tail.kind === 'store_tx' && tail.txId === 0 && tail.actor === ef.actor) {
        tail.writes.push(ef);
      } else {
        relayQueue.push({ kind: 'store_tx', actor: ef.actor, txId: 0, txKey: null, writes: [ef] });
      }
      return;
    }
    if (ef.k === 5) {
      relayQueue.push({ kind: 'invalidation', ef });
    }
  }

  function drainRelayQueue() {
    if (!isPerActor || relayPumpActive || stats.disposed || brokerDisposed || strictHydrationHold || isHydrationGateBlocked()) return;
    const maxPasses = (relayCfg && Number.isInteger(relayCfg.max_relay_passes) && relayCfg.max_relay_passes >= 0)
      ? relayCfg.max_relay_passes
      : 32;
    relayPumpActive = true;
    let passes = 0;
    try {
      if (typeof brokerEx.broker_begin_relay_drain === 'function') {
        brokerEx.broker_begin_relay_drain();
      }
      while (relayQueueHead < relayQueue.length && !stats.disposed && !brokerDisposed) {
        const entry = relayQueue[relayQueueHead];
        relayQueue[relayQueueHead] = null;
        relayQueueHead += 1;
        stats.relayQueueOps += 1;
        if (entry && entry.kind === 'store_tx' && entry.txKey !== null && relayTxBuckets.get(entry.txKey) === entry) {
          relayTxBuckets.delete(entry.txKey);
        }
        if (relayQueueHead === relayQueue.length) {
          relayQueue.length = 0;
          relayQueueHead = 0;
        } else if (relayQueueHead >= 64 && relayQueueHead * 2 >= relayQueue.length) {
          relayQueue.splice(0, relayQueueHead);
          relayQueueHead = 0;
        }
        if (!entry) continue;
        if (entry.kind === 'store_tx') {
          const writerIdx = entry.actor;
          const txId = entry.txId >>> 0;
          const writes = entry.writes;
          if (!Array.isArray(writes) || writes.length === 0) continue;
          if (!relaySessionReady || !relayCfg || isActorFaulted(writerIdx)) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', `relay store tx ${txId} denied (uninitialized or retired actor ${writerIdx})`);
            continue;
          }
          const hasBatchExport = typeof brokerEx.broker_route_store_write_batch === 'function';
          if (!hasBatchExport) {
            if (writes.length > 1 || typeof brokerEx.broker_route_store_write !== 'function') {
              stats.blockedAttacks += 1;
              isolateActorFault(writerIdx, 'relay_tx_denied', `broker_route_store_write_batch unavailable for tx ${txId} (${writes.length} writes)`);
              continue;
            }
          }
          const matchedWrites = [];
          let missingGrantMsg = null;
          for (const item of writes) {
            if (item.actor !== writerIdx) {
              missingGrantMsg = `mixed writer actors in relay tx ${txId}`;
              break;
            }
            const capId = relayCfg.cap_ids && Object.prototype.hasOwnProperty.call(relayCfg.cap_ids, item.capability)
              ? relayCfg.cap_ids[item.capability]
              : undefined;
            const storeId = relayCfg.store_ids && Object.prototype.hasOwnProperty.call(relayCfg.store_ids, item.store)
              ? relayCfg.store_ids[item.store]
              : undefined;
            const fieldMap = relayCfg.field_ids && Object.prototype.hasOwnProperty.call(relayCfg.field_ids, item.store)
              ? relayCfg.field_ids[item.store]
              : null;
            const fieldId = fieldMap && Object.prototype.hasOwnProperty.call(fieldMap, item.field)
              ? fieldMap[item.field]
              : undefined;
            const matched = (capId !== undefined && storeId !== undefined && fieldId !== undefined)
              ? findStoreWriteSlots(writerIdx, capId, storeId, fieldId)
              : null;
            if (!matched) {
              missingGrantMsg = `relay store write denied for ${item.store}.${item.field} in tx ${txId}`;
              break;
            }
            matchedWrites.push({ item, matched });
          }
          if (missingGrantMsg) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', missingGrantMsg);
            continue;
          }
          let routedEntries = null;
          let denyReason = null;
          if (hasBatchExport) {
            const bw = new BW(8 + matchedWrites.length * 24);
            bw.u32(txId);
            bw.u32(matchedWrites.length);
            for (const mw of matchedWrites) {
              bw.u32(mw.matched.grant.writer_actor);
              bw.u32(mw.matched.grant.cap_id);
              bw.u32(mw.matched.grant.store_id);
              bw.u32(mw.matched.grant.field_id);
              bw.u32(mw.matched.declaredSlot);
              bw.u32(mw.matched.approvedSlot);
            }
            let routed = null;
            try {
              routed = callWasm(brokerEx, 'broker', 'broker_route_store_write_batch', bw.out());
            } catch (err) {
              denyReason = `broker_route_store_write_batch error for tx ${txId}: ${String(err && err.message || err)}`;
            }
            if (!denyReason) {
              if (!routed || routed.rc !== 1) {
                denyReason = `broker_route_store_write_batch denied tx ${txId} (rc=${routed ? routed.rc : 'null'})`;
              } else {
                try {
                  const br = new BR(routed.out);
                  const admitted = br.u8v();
                  const outTxId = br.u32();
                  const outCount = br.u32();
                  if (admitted !== 1 || outTxId !== txId || outCount !== matchedWrites.length) {
                    denyReason = `broker_route_store_write_batch malformed output for tx ${txId}`;
                  } else {
                    const parsed = [];
                    for (let i = 0; i < outCount; i++) {
                      const relaySeq = br.u32();
                      const rCount = br.u32();
                      const recipients = [];
                      for (let j = 0; j < rCount; j++) recipients.push(br.u32());
                      parsed.push({ item: matchedWrites[i].item, relaySeq, recipients });
                    }
                    if (br.o !== routed.out.length) {
                      denyReason = `broker_route_store_write_batch trailing bytes for tx ${txId}`;
                    } else {
                      routedEntries = parsed;
                    }
                  }
                } catch (err) {
                  denyReason = `broker_route_store_write_batch decode error for tx ${txId}: ${String(err && err.message || err)}`;
                }
              }
            }
          } else {
            const mw = matchedWrites[0];
            if (passes >= maxPasses) {
              denyReason = `relay pump exceeded max_relay_passes (${maxPasses}) for tx ${txId}`;
            } else {
              const rw = new BW(24);
              rw.u32(mw.matched.grant.writer_actor);
              rw.u32(mw.matched.grant.cap_id);
              rw.u32(mw.matched.grant.store_id);
              rw.u32(mw.matched.grant.field_id);
              rw.u32(mw.matched.declaredSlot);
              rw.u32(mw.matched.approvedSlot);
              let routed = null;
              try {
                routed = callWasm(brokerEx, 'broker', 'broker_route_store_write', rw.out());
              } catch (err) {
                denyReason = `broker_route_store_write error for tx ${txId}: ${String(err && err.message || err)}`;
              }
              if (!denyReason) {
                if (!routed || routed.rc !== 1) {
                  denyReason = `broker_route_store_write denied tx ${txId} (rc=${routed ? routed.rc : 'null'})`;
                } else {
                  try {
                    const br = new BR(routed.out);
                    if (br.u8v() !== 1) {
                      denyReason = `broker_route_store_write denied output for tx ${txId}`;
                    } else {
                      const relaySeq = br.u32();
                      const count = br.u32();
                      const recipients = [];
                      for (let i = 0; i < count; i++) recipients.push(br.u32());
                      if (br.o !== routed.out.length) {
                        denyReason = `broker_route_store_write trailing bytes for tx ${txId}`;
                      } else {
                        routedEntries = [{ item: mw.item, relaySeq, recipients }];
                      }
                    }
                  } catch (err) {
                    denyReason = `broker_route_store_write decode error for tx ${txId}: ${String(err && err.message || err)}`;
                  }
                }
              }
            }
          }
          if (denyReason || !routedEntries) {
            stats.blockedAttacks += 1;
            isolateActorFault(writerIdx, 'relay_tx_denied', denyReason || `relay tx ${txId} denied`);
            continue;
          }
          passes += routedEntries.length;
          const recipientBatches = new Map();
          for (const re of routedEntries) {
            const { item, relaySeq, recipients } = re;
            liveStoreSnapshots.set(`${item.store}.${item.field}`, {
              store: item.store,
              field: item.field,
              relaySeq,
              valueJson: item.valueJson,
            });
            stats.relayStoreWrites += 1;
            for (const recipientIdx of recipients) {
              if (recipientIdx === writerIdx) continue;
              const slot = actorSlots[recipientIdx];
              if (!slot || slot.faulted) continue;
              const effSeq = relaySeq > 0 ? ((relaySeq + (slot.storeRelaySeqOffset || 0)) >>> 0) : 0;
              let list = recipientBatches.get(recipientIdx);
              if (!list) {
                list = [];
                recipientBatches.set(recipientIdx, list);
              }
              list.push({ store: item.store, field: item.field, effSeq, valueJson: item.valueJson });
            }
          }
          const sortedRecipients = Array.from(recipientBatches.keys()).sort((a, b) => a - b);
          for (const recipientIdx of sortedRecipients) {
            if (stats.disposed || brokerDisposed) break;
            const slot = actorSlots[recipientIdx];
            if (!slot || slot.faulted) continue;
            const batch = recipientBatches.get(recipientIdx);
            if (!batch || batch.length === 0) continue;
            if (typeof slot.ex.actor_deliver_store_update_batch === 'function') {
              let estBytes = 4;
              for (const u of batch) {
                estBytes += u.store.length + u.field.length + u.valueJson.length + 24;
              }
              const bw = new BW(estBytes);
              bw.u32(batch.length);
              for (const u of batch) {
                bw.str(u.store);
                bw.str(u.field);
                bw.u32(u.effSeq);
                bw.str(u.valueJson);
              }
              try {
                const dr = callWasm(slot.ex, 'actor', 'actor_deliver_store_update_batch', bw.out());
                if (dr.rc < 0) {
                  isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', `actor_deliver_store_update_batch rc=${dr.rc}`);
                } else if (dr.out && dr.out.length >= 8) {
                  applyFrameForActor(recipientIdx, dr.out, null, false, false);
                }
              } catch (err) {
                isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', String(err && err.message || err));
              }
            } else if (batch.length === 1 && typeof slot.ex.actor_deliver_store_update === 'function') {
              const u = batch[0];
              const uw = new BW(u.store.length + u.field.length + u.valueJson.length + 24);
              uw.str(u.store);
              uw.str(u.field);
              uw.u32(u.effSeq);
              uw.str(u.valueJson);
              try {
                const dr = callWasm(slot.ex, 'actor', 'actor_deliver_store_update', uw.out());
                if (dr.rc < 0) {
                  isolateActorFault(recipientIdx, 'actor_deliver_store_update', `actor_deliver_store_update rc=${dr.rc}`);
                } else if (dr.out && dr.out.length >= 8) {
                  applyFrameForActor(recipientIdx, dr.out, null, false, false);
                }
              } catch (err) {
                isolateActorFault(recipientIdx, 'actor_deliver_store_update', String(err && err.message || err));
              }
            } else {
              isolateActorFault(recipientIdx, 'actor_deliver_store_update_batch', `actor_deliver_store_update_batch unavailable for ${batch.length} updates`);
            }
          }
          continue;
        }
        if (entry.kind === 'invalidation') {
          const item = entry.ef;
          if (passes >= maxPasses) {
            stats.blockedAttacks += 1;
            recordError('relay_pass_limit', `relay pump exceeded max_relay_passes (${maxPasses})`);
            continue;
          }
          const writerIdx = item.actor;
          if (!relaySessionReady || !relayCfg || isActorFaulted(writerIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'relay intent denied (uninitialized or retired actor)');
            continue;
          }
          if (typeof brokerEx.broker_route_invalidation !== 'function') {
            stats.blockedAttacks += 1;
            recordError('denied', 'broker_route_invalidation unavailable');
            continue;
          }
          const opId = relayCfg.op_ids && Object.prototype.hasOwnProperty.call(relayCfg.op_ids, item.op)
            ? relayCfg.op_ids[item.op]
            : undefined;
          const whenTagId = (!item.hasWhen || item.whenTag === null || item.whenTag === '')
            ? 0
            : (relayCfg.when_tag_ids && Object.prototype.hasOwnProperty.call(relayCfg.when_tag_ids, item.whenTag)
              ? relayCfg.when_tag_ids[item.whenTag]
              : undefined);
          if (opId === undefined || whenTagId === undefined) {
            stats.blockedAttacks += 1;
            recordError('denied', `relay invalidation denied for ${item.op}`);
            continue;
          }
          const isLate = Boolean(item.isLate);
          const rw = new BW(16);
          rw.u32(writerIdx);
          rw.u32(opId);
          rw.u32(whenTagId);
          rw.u8(isLate ? 1 : 0);
          const routed = callWasm(brokerEx, 'broker', 'broker_route_invalidation', rw.out());
          if (routed.rc !== 1) {
            stats.blockedAttacks += 1;
            recordError('denied', `broker_route_invalidation denied (rc=${routed.rc})`);
            continue;
          }
          const br = new BR(routed.out);
          if (br.u8v() !== 1) {
            stats.blockedAttacks += 1;
            continue;
          }
          passes += 1;
          const relaySeq = br.u32();
          const count = br.u32();
          const targets = [];
          for (let i = 0; i < count; i++) {
            targets.push([br.u32(), br.u32()]);
          }
          stats.relayInvalidations += 1;
          for (const [recipientIdx, queryId] of targets) {
            if (recipientIdx === writerIdx) continue;
            const queryOp = relayQueryIdToName.get(queryId);
            if (!queryOp) continue;
            const slot = actorSlots[recipientIdx];
            if (!slot || slot.faulted) continue;
            const iw = new BW(queryOp.length + 12);
            iw.str(queryOp);
            iw.u32(relaySeq);
            iw.u8(isLate ? 1 : 0);
            try {
              const dr = callWasm(slot.ex, 'actor', 'actor_deliver_invalidation', iw.out());
              if (dr.rc < 0) {
                isolateActorFault(recipientIdx, 'actor_deliver_invalidation', `actor_deliver_invalidation rc=${dr.rc}`);
              } else if (dr.out && dr.out.length >= 8) {
                applyFrameForActor(recipientIdx, dr.out, null, false, false);
              }
            } catch (err) {
              isolateActorFault(recipientIdx, 'actor_deliver_invalidation', String(err && err.message || err));
            }
          }
        }
      }
    } finally {
      if (stats.disposed || brokerDisposed || relayQueueHead >= relayQueue.length) {
        resetRelayQueue();
      }
      relayPumpActive = false;
    }
    flushDeferredNonRelays();
  }

  function applyFrameForActor(actorIdx, bytes, triggerEvent = null, deferEffects = false, suppressOutboundRelays = false, isHydrateFrame = false) {
    if (suppressOutboundRelays) suppressOutboundRelaysDepth += 1;
    try {
      return applyFrame(bytes, triggerEvent, deferEffects, actorIdx, isHydrateFrame);
    } finally {
      if (suppressOutboundRelays) suppressOutboundRelaysDepth -= 1;
    }
  }

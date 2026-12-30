  let brokerSwapAdmitter = null;
  function recordStrictSwapRollback(slot, tpl, meta) {
    if (!confirmReplay || !slot) return;
    strictSwapRollbacks.push({
      slot,
      prevNodes: Array.from(slot.childNodes),
      tplParent: tpl ? tpl.parentNode : null,
      tplNext: tpl ? tpl.nextSibling : null,
      tplClone: tpl ? tpl.cloneNode(true) : null,
      metaParent: meta ? meta.parentNode : null,
      metaNext: meta ? meta.nextSibling : null,
      meta: meta || null,
    });
  }
  function registerBrokerSwapAdmitter() {
    if (!domSlotsInitialized || !brokerEx || typeof brokerEx.broker_adopt_subtree !== 'function') return;
    if (!brokerSwapAdmitter) {
      brokerSwapAdmitter = (slotId, fragment) => {
        validateSwapFragmentWithBroker(slotId, fragment);
      };
      brokerSwapAdmitter.resolveSlot = (slotId) => hostSurfaceSlots.get(slotId) || null;
      if (confirmReplay) {
        brokerSwapAdmitter.onBeforeSwap = (slot, tpl, meta) => {
          recordStrictSwapRollback(slot, tpl, meta);
        };
      }
    }
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_REGISTER_SWAP_ADMITTER__ === 'function') {
      globalThis.__WODGET_REGISTER_SWAP_ADMITTER__(rootEl, brokerSwapAdmitter);
    }
  }

  function flushSwaps(markHydrated = true) {
    const domPrefix = (rootEl.dataset && rootEl.dataset.wodgetDomPrefix) || '';
    if (typeof globalThis !== 'undefined' && typeof globalThis.__WODGET_FLUSH_SWAPS__ === 'function') {
      registerBrokerSwapAdmitter();
      globalThis.__WODGET_FLUSH_SWAPS__(rootEl);
    } else if (typeof document !== 'undefined') {
      const allowUnsentineled = document.readyState !== 'loading';
      const matchesPrefix = (el) => {
        const p = el.getAttribute('data-wodget-prefix') || '';
        if (p) return Boolean(domPrefix) && p === domPrefix;
        return !domPrefix || rootEl === document.getElementById('app');
      };
      const swapTokenRe = /^[A-Za-z0-9_-]{1,64}$/;
      for (const tpl of document.querySelectorAll('template[data-wodget-swap]')) {
        const slotId = tpl.getAttribute('data-wodget-swap');
        if (!slotId || !swapTokenRe.test(slotId)) continue;
        if (!matchesPrefix(tpl)) continue;
        const tplPrefix = tpl.getAttribute('data-wodget-prefix') || '';
        if (tplPrefix && !swapTokenRe.test(tplPrefix)) continue;
        const sentinelSel = tplPrefix
          ? `meta[data-wodget-swap-end="${slotId}"][data-wodget-prefix="${tplPrefix}"]`
          : `meta[data-wodget-swap-end="${slotId}"]`;
        let sentinel = null;
        for (const m of document.querySelectorAll(sentinelSel)) {
          if ((m.getAttribute('data-wodget-prefix') || '') === tplPrefix) {
            sentinel = m;
            break;
          }
        }
        if (!allowUnsentineled && !sentinel) continue;
        let slot = hostSurfaceSlots.get(slotId) || null;
        if (!slot && hostSurfaceSlots.size === 0 && rootEl && typeof rootEl.querySelectorAll === 'function') {
          for (const cand of rootEl.querySelectorAll(`[data-wodget-slot="${slotId}"]`)) {
            if (hasSlotAncestorWithin(cand, rootEl)) continue;
            slot = cand;
            break;
          }
        }
        if (slot) {
          try {
            validateSwapFragmentWithBroker(slotId, tpl.content);
          } catch (swapErr) {
            tpl.remove();
            if (sentinel) sentinel.remove();
            throw swapErr;
          }
          recordStrictSwapRollback(slot, tpl, sentinel);
          preHydrateJournal.swapSlot(rootEl, slot, tpl.content);
          tpl.remove();
          if (sentinel) sentinel.remove();
        }
      }
      for (const meta of document.querySelectorAll('meta[data-wodget-swap-end]')) {
        if (matchesPrefix(meta)) meta.remove();
      }
    }
    if (markHydrated) {
      finalizeHydratedRoot();
    }
  }

  function replayPrefixMatches(el, domPrefix) {
    const p = el.getAttribute('data-wodget-prefix') || '';
    if (confirmReplay) {
      return domPrefix ? (p === domPrefix) : !p;
    }
    if (p) return Boolean(domPrefix) && p === domPrefix;
    return !domPrefix || (typeof document !== 'undefined' && rootEl === document.getElementById('app'));
  }

  const STRICT_EFFECT_KEYS = new Set(['effect_id', 'actor', 'op', 'body', 'kind', 'variant', 'payload', 'code', 'message']);
  const STRICT_STORE_UPDATE_KEYS = new Set(['kind', 'store', 'field', 'relay_seq', 'value_json', 'tx_id', 'relay_batch']);
  const STRICT_ENVELOPE_KEYS = new Set(['schema_version', 'actor_idx', 'actor_name', 'entries', 'store_updates', 'store_revisions']);
  const CANONICAL_ACTOR_TAG_RE = /^a(0|[1-9]\d*)$/;

  function hasOtherMountedSsrRootWithPrefix(prefix) {
    if (!prefix || typeof document === 'undefined' || typeof document.querySelectorAll !== 'function') return false;
    for (const el of document.querySelectorAll('[data-wodget-ssr="true"][data-wodget-dom-prefix]')) {
      if (el !== rootEl && (el.getAttribute('data-wodget-dom-prefix') || '') === prefix) {
        return true;
      }
    }
    return false;
  }

  // Classify every replay <script> element in the document ONCE per mount
  // (Finding 4 + Recovery Plan §3: O(1) DOM scan, canonical actor tags, exact
  // prefix ownership, rejection of unknown/duplicate/non-canonical selected tags).
  function indexReplayScripts(domPrefix, isPerActorMode, actorCount = 0) {
    const strict = Boolean(confirmReplay);
    const sharedScripts = [];
    const perActorScripts = new Map();
    if (typeof document === 'undefined') return { sharedScripts, perActorScripts };

    const allScripts = document.querySelectorAll(
      'script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]'
    );
    for (const scriptEl of allScripts) {
      const hasAttrPrefix = scriptEl.hasAttribute('data-wodget-prefix');
      const attrPrefix = scriptEl.getAttribute('data-wodget-prefix') || '';
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';

      if (hasAttrPrefix && attrPrefix !== domPrefix) {
        continue;
      }
      if (!hasAttrPrefix && domPrefix) {
        if (tag !== domPrefix) {
          continue;
        }
      }

      if (isPerActorMode) {
        if (CANONICAL_ACTOR_TAG_RE.test(tag)) {
          if (!replayPrefixMatches(scriptEl, domPrefix)) continue;
          const idx = Number(tag.slice(1));
          if (!Number.isInteger(idx) || idx < 0 || idx >= actorCount) {
            if (strict) {
              throw new HydrationMismatchError(`out-of-range per-actor replay script ${tag} for domPrefix "${domPrefix}"`);
            }
            continue;
          }
          let bucket = perActorScripts.get(idx);
          if (!bucket) {
            bucket = [];
            perActorScripts.set(idx, bucket);
          }
          if (strict && bucket.length >= 1) {
            throw new HydrationMismatchError(`duplicate per-actor replay envelope for a${idx}`);
          }
          bucket.push(scriptEl);
          continue;
        }

        if (strict) {
          if (hasAttrPrefix && attrPrefix === domPrefix) {
            if (/^a\d+$/.test(tag)) {
              throw new HydrationMismatchError(`non-canonical per-actor replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
            if (domPrefix ? (tag === domPrefix) : (!tag || tag === 'true')) {
              throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
            }
            throw new HydrationMismatchError(`unknown replay tag "${tag}" for domPrefix "${domPrefix}"`);
          }
          if (domPrefix && tag === domPrefix) {
            throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
          }
          if (!domPrefix) {
            if (!tag || tag === 'true') {
              throw new HydrationMismatchError(`unexpected non-per-actor replay script "${tag}" in per-actor hydration mode`);
            }
            if (/^a\d+$/.test(tag)) {
              throw new HydrationMismatchError(`non-canonical per-actor replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
            if (!hasOtherMountedSsrRootWithPrefix(tag)) {
              throw new HydrationMismatchError(`unknown replay tag "${tag}" for domPrefix "${domPrefix}"`);
            }
          }
        }
        continue;
      }

      // Shared (Option A) hydration mode.
      // Option A scopes prefixed roots via `data-wodget-replay="<domPrefix>"`
      // (with optional matching `data-wodget-prefix`), and unprefixed roots via
      // `data-wodget-replay=""` / `"true"` without a mismatched prefix.
      const isSharedMatch = domPrefix
        ? (tag === domPrefix && (!hasAttrPrefix || attrPrefix === domPrefix))
        : ((!tag || tag === 'true') && !attrPrefix);
      if (isSharedMatch) {
        sharedScripts.push(scriptEl);
        continue;
      }
      if (strict) {
        if (hasAttrPrefix && attrPrefix === domPrefix) {
          if (/^a\d+$/.test(tag)) {
            throw new HydrationMismatchError(`unexpected per-actor replay envelope "${tag}" in shared hydration mode`);
          }
          throw new HydrationMismatchError(`unknown replay tag "${tag}" in shared hydration mode for domPrefix "${domPrefix}"`);
        }
        if (!domPrefix) {
          if (/^a\d+$/.test(tag)) {
            throw new HydrationMismatchError(`unexpected per-actor replay envelope "${tag}" in shared hydration mode`);
          }
          if (!hasOtherMountedSsrRootWithPrefix(tag)) {
            throw new HydrationMismatchError(`unknown replay tag "${tag}" in shared hydration mode for domPrefix "${domPrefix}"`);
          }
        }
      }
    }
    return { sharedScripts, perActorScripts };
  }

  function isPlainReplayObject(v) {
    if (!v || typeof v !== 'object' || Array.isArray(v)) return false;
    const proto = Object.getPrototypeOf(v);
    return proto === Object.prototype || proto === null;
  }

  function isValidU32(v) {
    return typeof v === 'number' && Number.isInteger(v) && v >= 0 && v <= 0xffffffff;
  }

  function isValidPosU32(v) {
    return typeof v === 'number' && Number.isInteger(v) && v > 0 && v <= 0xffffffff;
  }

  function validateStrictReplayEffectEntry(entry, expectedActorIdx = null) {
    if (!isPlainReplayObject(entry)) {
      throw new HydrationMismatchError('strict replay entry must be a plain JSON object');
    }
    for (const k of Object.keys(entry)) {
      if (!STRICT_EFFECT_KEYS.has(k)) {
        throw new HydrationMismatchError(`strict replay entry contains unsupported field "${k}"`);
      }
    }
    if (!isValidU32(entry.effect_id)) {
      throw new HydrationMismatchError(`strict replay entry has invalid effect_id: ${String(entry.effect_id)}`);
    }
    if (!isValidU32(entry.actor)) {
      throw new HydrationMismatchError(`strict replay entry has invalid actor: ${String(entry.actor)}`);
    }
    if (expectedActorIdx !== null && entry.actor !== expectedActorIdx) {
      throw new HydrationMismatchError(`strict replay entry actor mismatch: expected ${expectedActorIdx}, got ${entry.actor}`);
    }
    const declaredActorCount = Number(config.actor_count);
    if (Number.isInteger(declaredActorCount) && declaredActorCount > 0 && entry.actor >= declaredActorCount) {
      throw new HydrationMismatchError(`strict replay entry actor ${entry.actor} out of range (actor_count=${declaredActorCount})`);
    }
    if (typeof entry.op !== 'string' || !entry.op) {
      throw new HydrationMismatchError('strict replay entry missing non-empty string op');
    }
    if (typeof entry.body !== 'string') {
      throw new HydrationMismatchError(`strict replay entry for ${entry.op} missing string body`);
    }
    if (entry.kind === 'ok') {
      if (!Object.prototype.hasOwnProperty.call(entry, 'payload') || typeof entry.payload !== 'string') {
        throw new HydrationMismatchError(`strict replay ok entry for ${entry.op} missing string payload`);
      }
      if (entry.variant !== undefined || entry.code !== undefined || entry.message !== undefined) {
        throw new HydrationMismatchError(`strict replay ok entry for ${entry.op} contains unexpected error/tagged fields`);
      }
    } else if (entry.kind === 'tagged') {
      if (typeof entry.variant !== 'string' || !entry.variant) {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} missing non-empty variant`);
      }
      if (!Object.prototype.hasOwnProperty.call(entry, 'payload') || typeof entry.payload !== 'string') {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} missing string payload`);
      }
      if (entry.code !== undefined || entry.message !== undefined) {
        throw new HydrationMismatchError(`strict replay tagged entry for ${entry.op} contains unexpected error fields`);
      }
    } else if (entry.kind === 'error') {
      if (typeof entry.code !== 'string' || !entry.code) {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} missing non-empty code`);
      }
      if (typeof entry.message !== 'string') {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} missing string message`);
      }
      if (entry.variant !== undefined || entry.payload !== undefined) {
        throw new HydrationMismatchError(`strict replay error entry for ${entry.op} contains unexpected ok/tagged fields`);
      }
    } else {
      throw new HydrationMismatchError(`strict replay entry has unsupported kind "${String(entry.kind)}"`);
    }
  }

  function validateStrictReplayStoreUpdate(su, actorIdx) {
    if (!isPlainReplayObject(su)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} must be a plain JSON object`);
    }
    for (const k of Object.keys(su)) {
      if (!STRICT_STORE_UPDATE_KEYS.has(k)) {
        throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} contains unsupported field "${k}"`);
      }
    }
    if (su.kind !== 'store_update') {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid kind "${String(su.kind)}"`);
    }
    if (typeof su.store !== 'string' || !su.store) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing non-empty store`);
    }
    if (typeof su.field !== 'string' || !su.field) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing non-empty field`);
    }
    if (!isValidPosU32(su.relay_seq)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid relay_seq: ${String(su.relay_seq)}`);
    }
    if (typeof su.value_json !== 'string') {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} missing string value_json`);
    }
    try {
      JSON.parse(su.value_json);
    } catch {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has malformed value_json`);
    }
    if (su.tx_id !== undefined && !isValidPosU32(su.tx_id)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid tx_id: ${String(su.tx_id)}`);
    }
    if (su.relay_batch !== undefined && !isValidPosU32(su.relay_batch)) {
      throw new HydrationMismatchError(`strict replay store_update on a${actorIdx} has invalid relay_batch: ${String(su.relay_batch)}`);
    }
  }

  function clearReplayScripts(domPrefix) {
    if (typeof document === 'undefined') return;
    for (const scriptEl of document.querySelectorAll('script[type="application/json"][data-wodget-replay], script[type="application/wodget-replay+json"]')) {
      const tag = scriptEl.getAttribute('data-wodget-replay') || '';
      const isPerActorTag = /^a\d+$/.test(tag);
      const matches = isPerActorTag
        ? replayPrefixMatches(scriptEl, domPrefix)
        : (domPrefix ? (tag === domPrefix) : (!tag || tag === 'true'));
      if (matches) scriptEl.remove();
    }
  }

  function clearSwapTemplates(domPrefix) {
    if (typeof document === 'undefined') return;
    const matchesPrefix = (el) => {
      const p = el.getAttribute('data-wodget-prefix') || '';
      if (p) return Boolean(domPrefix) && p === domPrefix;
      return !domPrefix || rootEl === document.getElementById('app');
    };
    for (const el of document.querySelectorAll('template[data-wodget-swap], meta[data-wodget-swap-end]')) {
      if (matchesPrefix(el)) el.remove();
    }
  }

  function deliverReplayEntryForActor(ex, effectId, entry) {
    if (entry.kind === 'ok') {
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(text.length + 16);
      dw.u32(effectId);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_response', dw.out());
    }
    if (entry.kind === 'tagged') {
      const tagStr = String(entry.variant ?? '');
      const text = typeof entry.payload === 'string' ? entry.payload : JSON.stringify(entry.payload ?? null);
      const dw = new BW(tagStr.length + text.length + 24);
      dw.u32(effectId);
      dw.str(tagStr);
      dw.str(text);
      return callWasm(ex, 'actor', 'actor_deliver_tagged_response', dw.out());
    }
    if (entry.kind === 'error') {
      const code = String(entry.code ?? 'unavailable');
      const msg = String(entry.message ?? '');
      const dw = new BW(code.length + msg.length + 24);
      dw.u32(effectId);
      dw.str(code);
      dw.str(msg);
      return callWasm(ex, 'actor', 'actor_deliver_error', dw.out());
    }
    return null;
  }

  // ---- Provider Kind 1: Injected WASM Capability (State-Machine ABI v1) ----
  async function runWasmCapability(ef, bindingName, capSpec, route, ctrl) {
    const actorId = (ef.actor ?? 0) + 1;
    const isMutation = ef.opKind === 1 || Boolean(route && route.kind === 'mutation');

    let compiled = null;
    try {
      const preloaded = preloadedWasmCaps.get(capSpec);
      if (preloaded && !preloaded.ok) {
        throw new Error(preloaded.error);
      }
      const resolved = resolveAuthoritativeWasmSpec(bindingName, ef.op, capSpec);
      if (preloaded && preloaded.ok && preloaded.cacheKey === resolved.cacheKey && preloaded.url === resolved.capUrl) {
        compiled = preloaded.compiled;
      } else if (resolved.capUrl) {
        throw new Error(`CAP_NOT_PRELOADED: URL-backed WASM capability for ${bindingName || ef.op} was not preloaded before actor_mount`);
      } else if (resolved.inMemoryBytes) {
        const cached = compiledWasmCaps.get(capSpec);
        if (cached && cached.cacheKey === resolved.cacheKey) {
          compiled = cached.compiled;
        } else {
          compiled = await verifyWasmCapability({
            kind: 'wasm',
            bytes: resolved.inMemoryBytes,
            expectedDigest: resolved.expectedDigest,
            allowedImports: resolved.allowedImports,
          });
          brokerAdmitCapabilityPin(resolved, compiled);
          compiledWasmCaps.set(capSpec, { cacheKey: resolved.cacheKey, compiled });
        }
      } else {
        throw new Error('CAP_INVALID_BYTES: missing wasm bytes');
      }
    } catch (err) {
      const msg = String(err && err.message || err);
      stats.blockedAttacks += 1;
      if (msg.includes('CAP_DIGEST_MISMATCH')) stats.digestRejections += 1;
      if (msg.includes('CAP_FORBIDDEN_IMPORT')) stats.importRejections += 1;
      deliverError(ef.id, 'denied', msg);
      return;
    }

    if (stats.disposed || strictHydrationHold || isHydrationGateBlocked() || brokerDisposed || ctrl.signal.aborted) return;

    const grantEntry = findActorGrant(actorId, ef.op, route);
    const opened = grantEntry ? brokerOpenCall(actorId, grantEntry) : null;
    if (route && (!opened || !opened.ok)) {
      stats.blockedAttacks += 1;
      deliverError(ef.id, 'denied', 'broker Call denied');
      return;
    }
    if (opened && opened.ok) {
      liveBrokerCalls.set(ef.id, { opened, cancelled: false });
    }
    const effectStillLive = () => (opened ? isEffectLive(ef.id, ctrl) : (!stats.disposed && !strictHydrationHold && !isHydrationGateBlocked() && !brokerDisposed && !ctrl.signal.aborted));

    // One invocation owns one instance, even across stream reads and errors.
    const call = {ef, route, ctrl, opened, isMutation, dispatched:false, refused:false};
    let capMem = null;
    let capEx = null;
    try {
      const inst = await WebAssembly.instantiate(
        compiled.mod,
        makeWasiImports(() => capMem, compiled.allowedSet),
      );
      // The finally block owns even an instance that completed after abort.
      capEx = inst.exports;
      capMem = capEx.memory;
      if (!effectStillLive()) {
        cancelBrokerEffect(ef.id);
        return;
      }
      const plan = startWasmCall(call, capEx, bindingName, capSpec, effectStillLive);
      if (plan) await dispatchWasmCall(call, capEx, plan);
    } catch (err) {
      const wasLive = effectStillLive();
      cancelBrokerEffect(ef.id);
      if (!wasLive) return;
      const msg = String(err && err.message || err);
      const isBudget = (err && err.code === 'budget')
        || msg.includes('CAP_INPUT_BUDGET_EXCEEDED')
        || msg.includes('RESPONSE_BUDGET_EXCEEDED')
        || msg.includes('REQUEST_BUDGET_EXCEEDED')
        || msg.includes('STREAM_STAGING_EXCEEDED')
        || msg.includes('STREAM_CHUNKS_EXCEEDED');
      const isProtocol = (err && err.code === 'protocol')
        || msg.includes('INVALID_UTF8_RESPONSE');
      const {dispatched, refused} = call;
      const code = (isMutation && dispatched && !refused)
        ? 'unknown_completion'
        : (isBudget ? 'budget' : (isProtocol ? 'protocol' : 'unavailable'));
      deliverError(ef.id, code, msg);
    } finally {
      if (capEx && typeof capEx.cap_dispose === 'function') {
        try { capEx.cap_dispose(); } catch {}
      }
    }
  }


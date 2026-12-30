  function registerBrokerSwapAdmitter() {
    const register = globalThis.__WODGET_REGISTER_SWAP_ADMITTER__;
    if (!hostStep || !domSlotsInitialized || typeof register !== 'function') return;
    if (!brokerSwapAdmitter) {
      brokerSwapAdmitter = (slot, fragment) => validateSwapFragmentWithBroker(slot, fragment);
      brokerSwapAdmitter.resolveSlot = slot => hostSurfaceSlots.get(slot) || null;
      if (confirmReplay) brokerSwapAdmitter.onBeforeSwap = recordStrictSwapRollback;
    }
    register.call(globalThis, rootEl, brokerSwapAdmitter);
  }

  // A non-confirming stream is already active. Replace its prebind
  // callback before validateContext can yield to another fragment.
  // Unregistering here would also erase a recorded stream rejection.
  if (!confirmReplay && rootEl.dataset.wodgetSsr === 'true') registerBrokerSwapAdmitter();

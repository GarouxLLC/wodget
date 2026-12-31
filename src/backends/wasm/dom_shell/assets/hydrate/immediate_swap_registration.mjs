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



  function deferObservation(){ return false; }
  const nodeChildren = new Map();
  const nodeParent = new Map();
  function disposeFrameSession() {
    nodeChildren.clear();
    nodeParent.clear();
  }
  function registerFrameSlots(bytes) {
    return callWasm(brokerEx, 'broker', 'broker_init_dom_slots', bytes);
  }

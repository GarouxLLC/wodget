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

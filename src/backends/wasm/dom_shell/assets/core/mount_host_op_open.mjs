
  // ---- Built-In Browser Host Operations ----
  const serviceHandlers=[];
  async function runHostOp(ef, hostOp, triggerEvent = null) {
    const adapter = hostOp.adapter;
    const cfg = hostOp.configuration || {};
    let arg = null;
    try { arg = JSON.parse(ef.body || 'null'); } catch {}
    if (adapter === 'focus') {
      const t = arg && arg.target;
      const el = resolveActorTargetElement(ef.actor, t);
      if (el && nodeActorIdx(el) === ef.actor && el.focus) {
        el.focus({ preventScroll: Boolean(arg && arg.prevent_scroll) });
        deliverJson(ef.id, { tag: 'Ok', value: 'focused' });
      } else {
        deliverJson(ef.id, { tag: 'Ok', value: 'not_mounted' });
      }
      return;
    }
    if (adapter === 'scroll_to') {
      const t = arg && arg.target;
      const el = resolveActorTargetElement(ef.actor, t);
      const behavior = arg && arg.behavior === 'smooth' ? 'smooth' : 'auto';
      const block = arg && ['start', 'center', 'end', 'nearest'].includes(arg.block) ? arg.block : 'nearest';
      const canScroll = Boolean(el && nodeActorIdx(el) === ef.actor && el.scrollIntoView);
      if (canScroll) el.scrollIntoView({ behavior, block });
      deliverJson(ef.id, { tag: 'Ok', value: canScroll ? 'applied' : 'not_mounted' });
      return;
    }
    for(const handle of serviceHandlers){
      const result=handle(ef,adapter,cfg,arg,triggerEvent);
      if(result)return result;
    }
    deliverError(ef.id, 'unsupported', `unknown host adapter ${adapter}`);
  }

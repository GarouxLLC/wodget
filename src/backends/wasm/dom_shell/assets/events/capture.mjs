
  function modifierBits(e) {
    return (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
  }

  function captureInput(lid, flags, t) {
    if (t && t.tagName === 'SELECT') {
      const keys = Array.from(t.selectedOptions || [])
        .filter(o => !o.disabled && !(o.closest && o.closest('optgroup[disabled]')))
        .map(o => o._optKey !== undefined ? o._optKey : o.value);
      if ((flags & 4) && t.multiple) return domJson(lid, JSON.stringify(keys));
      return domInput(lid, keys.length ? String(keys[0]) : '', false, null);
    }
    if (t && t.type === 'range') {
      const n = snapRangeValue(t, t.value);
      if (Number.isFinite(n)) {
        if (String(t.value) !== String(n)) t.value = String(n);
        if (flags & 4) return domJson(lid, JSON.stringify(n));
        return domInput(lid, String(n), false, n);
      }
    }
    const value = t && 'value' in t ? String(t.value ?? '') : '';
    const number = t && t.type === 'number' ? Number(value) : NaN;
    if ((flags & 4) && value !== '' && Number.isFinite(number)) {
      return domJson(lid, JSON.stringify(number));
    }
    return domInput(lid, value, t && t.checked, number);
  }

  function encodeDomEvent(lid, ev, flags, e) {
    const t = e.target, mods = modifierBits(e);
    if ((flags & 4) || ev === 'input' || ev === 'change') return captureInput(lid, flags, t);
    if (ev === 'keydown' || ev === 'keyup') {
      return domKey(lid, e.key || '', e.code || '', mods, e.repeat, e.isComposing,
                    t && 'value' in t ? t.value : '', e.timeStamp || 0);
    }
    if (ev.startsWith('pointer') || ev === 'click') {
      return domPointer(lid, mods, e.clientX || 0, e.clientY || 0, e.button || 0,
                        e.buttons || 0, e.pointerId || 0);
    }
    if (ev === 'toggle') {
      const open = e.newState ? e.newState === 'open' : Boolean(t && (t.open || (t.matches && t.matches(':popover-open'))));
      return domToggle(lid, open);
    }
    if (ev === 'cancel') return domCancel(lid, e && e.detail && e.detail.reason ? String(e.detail.reason) : 'escape');
    return domNone(lid, mods);
  }

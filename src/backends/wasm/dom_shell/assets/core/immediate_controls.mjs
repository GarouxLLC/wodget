  function syncSelectValue(el, rawVal) {
    el._pv = rawVal;
    const opts = Array.from(el.options || []);
    if (el.multiple) {
      let keys = [];
      if (typeof rawVal === 'string' && rawVal.length > 0) {
        if (rawVal.startsWith('[')) {
          try { const parsed = JSON.parse(rawVal); if (Array.isArray(parsed)) keys = parsed.map(String); } catch { keys = rawVal.split(','); }
        } else {
          keys = rawVal.split(',');
        }
      }
      const selectedSet = new Set(keys);
      const presentKeys = new Set();
      for (const opt of opts) {
        const k = opt._optKey !== undefined ? opt._optKey : opt.value;
        presentKeys.add(k);
        opt.selected = selectedSet.has(k);
      }
      const missing = keys.some((k) => !presentKeys.has(k));
      el.dataset.selectionMissing = String(missing);
      if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
      return;
    }
    let matched = false;
    for (const opt of opts) {
      const k = opt._optKey !== undefined ? opt._optKey : opt.value;
      if (!matched && k === rawVal) {
        opt.selected = true;
        matched = true;
      } else {
        opt.selected = false;
      }
    }
    if (!matched) el.selectedIndex = -1;
    const missing = rawVal !== '' && !matched;
    el.dataset.selectionMissing = String(missing);
    if (typeof el.setCustomValidity === 'function') el.setCustomValidity(missing && el.required ? 'selection_missing' : '');
  }

  function nativeFormValidation(form) {
    const issues = [];
    let first = null;
    const elems = Array.from(form.elements || []);
    for (let index = 0; index < elems.length; index++) {
      const el = elems[index];
      if (!el.isConnected || !form.contains(el) || el.form !== form || (el.matches && el.matches(':disabled'))) continue;
      const validity = el.validity;
      const tooShort = el.willValidate && typeof el.value === 'string' && el.value.length > 0 && el.minLength >= 0 && el.value.length < el.minLength;
      let code = null;
      if (el._comp) code = 'composing';
      else if (el._invalidDraft) code = 'invalid_draft';
      else if (tooShort) code = 'tooShort';
      else if (el.willValidate && validity && !validity.valid) {
        code = ['valueMissing', 'typeMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'].find((k) => validity[k]) || 'invalid';
      }
      if (code) {
        issues.push({ index, code });
        if (!first && typeof el.focus === 'function') first = el;
      }
    }
    return { issues, first };
  }

  function checkControlValidity(el) {
    if (!el || (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA')) return true;
    const val = String(el.value ?? '');
    if (el.maxLength >= 0 && val.length > el.maxLength) return false;
    if (enc.encode(val).length > 65536) return false;
    if (el.type === 'number' && ((el.validity && el.validity.badInput) || (val !== '' && !Number.isFinite(el.valueAsNumber)))) return false;
    if (['date', 'time', 'datetime-local', 'month', 'week'].includes(el.type) && !nativeDateValid(el.type, val)) return false;
    return true;
  }

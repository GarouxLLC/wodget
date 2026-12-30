function parseRangePlan(raw) {
  try {
    const p = JSON.parse(raw);
    if (p && typeof p.min === 'string' && typeof p.step === 'string' && Number.isInteger(p.scale) && Number.isInteger(p.last)) {
      return { min: BigInt(p.min), step: BigInt(p.step), scale: p.scale, last: p.last };
    }
  } catch {}
  return null;
}

function rangePoint(p, i) {
  return Number(String(p.min + p.step * BigInt(i)) + 'e-' + p.scale);
}

function rangeNearest(p, value) {
  if (!Number.isFinite(value)) return NaN;
  let low = 0, high = p.last;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (rangePoint(p, mid) < value) low = mid + 1;
    else high = mid;
  }
  const previous = Math.max(0, low - 1);
  const above = rangePoint(p, low);
  const below = rangePoint(p, previous);
  const midpoint = Number(String((2n * p.min + p.step * BigInt(low + previous)) * 5n) + 'e-' + (p.scale + 1));
  return value < midpoint ? below : above;
}

function snapRangeValue(el, rawVal) {
  const num = Number(rawVal);
  if (!Number.isFinite(num)) return NaN;
  if (el._rangePlan) return rangeNearest(el._rangePlan, num);
  const min = el.min !== '' && Number.isFinite(Number(el.min)) ? Number(el.min) : 0;
  const max = el.max !== '' && Number.isFinite(Number(el.max)) ? Number(el.max) : 100;
  const stepStr = el.step;
  if (stepStr === 'any') return Math.min(max, Math.max(min, num));
  const step = stepStr !== '' && Number.isFinite(Number(stepStr)) && Number(stepStr) > 0 ? Number(stepStr) : 1;
  const clamped = Math.min(max, Math.max(min, num));
  const steps = Math.round((clamped - min) / step);
  const snapped = min + steps * step;
  return Number(Math.min(max, Math.max(min, snapped)).toPrecision(12));
}

function nativeDateValid(kind, s) {
  if (typeof s !== 'string' || s.length > 64) return false;
  if (s === '') return true;
  const leap = (y) => y % 4 === 0 && (y % 100 !== 0 || y % 400 === 0);
  const date = (v) => {
    const m = /^([0-9]{4})-([0-9]{2})-([0-9]{2})$/.exec(v);
    if (!m) return false;
    const y = Number(m[1]), month = Number(m[2]), day = Number(m[3]);
    return y > 0 && month > 0 && month <= 12 && day > 0 && day <= [31, leap(y) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  };
  const time = (v) => {
    const m = /^([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.[0-9]{1,3})?)?$/.exec(v);
    return !!m && Number(m[1]) < 24 && Number(m[2]) < 60 && (m[3] === undefined || Number(m[3]) < 60);
  };
  if (kind === 'date') return date(s);
  if (kind === 'time') return time(s);
  if (kind === 'datetime-local') { const parts = s.split('T'); return parts.length === 2 && date(parts[0]) && time(parts[1]); }
  if (kind === 'month') { const m = /^([0-9]{4})-([0-9]{2})$/.exec(s); return !!m && Number(m[1]) > 0 && Number(m[2]) > 0 && Number(m[2]) <= 12; }
  if (kind === 'week') {
    const m = /^([0-9]{4})-W([0-9]{2})$/.exec(s);
    if (!m) return false;
    const year = Number(m[1]), y = year - 1;
    const weekday = (365 * y + Math.floor(y / 4) - Math.floor(y / 100) + Math.floor(y / 400)) % 7;
    return year > 0 && Number(m[2]) > 0 && Number(m[2]) <= 52 + Number(weekday === 3 || (weekday === 2 && leap(year)));
  }
  return false;
}


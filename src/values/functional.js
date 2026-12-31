// Pure Web implementations. Callbacks are compiler-generated unary functions.
// Never expose a host object, mutable builder or ambient clock to a callback.
function mapValues(op, input, apply, type) {
  if (op === 'map_option' || op === 'and_then') {
    return typed(input === null ? null : apply(input), type);
  }
  const limit = __IFC_LIMIT_list_items__;
  if (!Array.isArray(input) || input.length > limit) fail('VALUE_REJECTED');
  const output = [];
  const budget = {n: 0};
  typed([], type, 0, budget);
  if (op === 'group_by') {
    const groups = new Map();
    const member = program.records[type.list.record].items.list;
    for (const item of input) {
      const key = apply(item);
      let row = groups.get(key);
      if (!row) {
        typed({key, items: []}, type.list, 1, budget);
        row = {key, items: []};
        groups.set(key, row);
        output.push(row);
      }
      row.items.push(typed(item, member, 3, budget));
    }
  } else {
    for (const item of input) {
      const value = apply(item);
      if (op === 'filter_map' && value === null) continue;
      const batch = op === 'flat_map' ? value : [value];
      if (!Array.isArray(batch) || batch.length > limit - output.length) fail('VALUE_REJECTED');
      for (const next of batch) output.push(typed(next, type.list, 1, budget));
    }
  }
  return harden(output);
}

function exactOperation(op, type, left, right) {
  const name = type.record, spec = program.scalars[name];
  const x = BigInt(left.replace('.', ''));
  if (op === 'checked_scale' && typeof right === 'number' && !Number.isSafeInteger(right)) return null;
  const result = op === 'checked_sub' ? x - BigInt(right.replace('.', '')) : x * BigInt(right);
  return scalarParse(name, decimalFormat(result, spec.scale || 0));
}

function textOperation(op, type, source, needle, replacement) {
  if (op === 'starts_with') return source.startsWith(needle);
  if (op === 'ends_with') return source.endsWith(needle);
  const limit = Math.min(__IFC_LIMIT_value_bytes__, type.record
    ? Math.min(__IFC_LIMIT_named_text_bytes__, program.scalars[type.record].max_utf8_bytes)
    : __IFC_LIMIT_text_bytes__);
  let result;
  if (op === 'replace') {
    if (!needle.length) fail('VALUE_REJECTED');
    const growth = utf8(replacement) - utf8(needle);
    const maxUnits = type.record ? program.scalars[type.record].max_utf16_units : null;
    let bytes = utf8(source), units = source.length, at = 0;
    while ((at = source.indexOf(needle, at)) >= 0) {
      bytes += growth;
      units += replacement.length - needle.length;
      if (growth > 0 && bytes > limit) fail('VALUE_REJECTED');
      at += needle.length;
    }
    if (bytes > limit || (maxUnits != null && units > maxUnits)) fail('VALUE_REJECTED');
    result = source.replaceAll(needle, () => replacement);
  } else {
    // Rust char::is_whitespace follows Unicode White_Space, unlike JS trim.
    let start = 0, end = source.length;
    const space = /\p{White_Space}/u;
    if (op === 'trim_start') while (start < end && space.test(source[start])) start++;
    if (op === 'trim_end') while (end > start && space.test(source[end-1])) end--;
    result = source.slice(start, end);
  }
  if (utf8(result) > limit) fail('VALUE_REJECTED');
  return typed(result, type);
}

function civilDate(year, month, day) {
  return String(year).padStart(4,'0') + '-' + String(month).padStart(2,'0') + '-' + String(day).padStart(2,'0');
}

function dateOrdinal(date) {
  const {year, month, day} = convertValue('date_parts', [date]);
  let n = convBeforeYear(year) + day - 1;
  for (let i = 1; i < month; i++) n += convMonthDays(year, i);
  return n;
}

function dateFromOrdinal(day) {
  if (day < 0 || day >= convBeforeYear(10000)) return null;
  let low = 1, high = 10000;
  while (low + 1 < high) {
    const mid = Math.floor((low + high) / 2);
    if (convBeforeYear(mid) <= day) low = mid;
    else high = mid;
  }
  day -= convBeforeYear(low);
  let month = 1;
  while (day >= convMonthDays(low, month)) day -= convMonthDays(low, month++);
  return civilDate(low, month, day + 1);
}

function calendarOperation(op, a, b) {
  if (op === 'days_in_month') {
    return Number.isSafeInteger(a) && Number.isSafeInteger(b) && a >= 1 && a <= 9999 && b >= 1 && b <= 12
      ? convMonthDays(a, b) : null;
  }
  if (op === 'diff_seconds' || op === 'add_seconds') {
    const seconds = s => Math.floor(convertValue('epoch_ms', [s]) / 1000);
    if (op === 'diff_seconds') {
      const nanos = s => BigInt(s.slice(20, -1).padEnd(9, '0'));
      return Number(BigInt(seconds(a) - seconds(b)) * 1000000000n + nanos(a) - nanos(b)) / 1e9;
    }
    if (!Number.isSafeInteger(b)) return null;
    const total = seconds(a) + b;
    const ordinal = Math.floor(total / 86400);
    const date = dateFromOrdinal(ordinal + 719162);
    if (!date) return null;
    const time = total - ordinal * 86400;
    const clock = [Math.floor(time / 3600), Math.floor(time / 60) % 60, time % 60];
    return date + 'T' + clock.map(n => String(n).padStart(2,'0')).join(':') + a.slice(19);
  }
  if (op === 'diff_days') return dateOrdinal(a) - dateOrdinal(b);
  if (op === 'add_days') return Number.isSafeInteger(b) ? dateFromOrdinal(dateOrdinal(a) + b) : null;
  const {year, month, day} = convertValue('date_parts', [a]);
  if (op === 'add_months') {
    const n = (year - 1) * 12 + month - 1 + b;
    if (!Number.isSafeInteger(b) || n < 0 || n >= 9999 * 12) return null;
    const y = Math.floor(n / 12) + 1, m = n % 12 + 1;
    return civilDate(y, m, Math.min(day, convMonthDays(y, m)));
  }
  return civilDate(year, month, op === 'start_of_month' ? 1 : convMonthDays(year, month));
}

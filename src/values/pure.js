function boundedIndex(n, max) {
  if (!Number.isSafeInteger(n) || n < 0 || n > max) fail('VALUE_REJECTED');
  return n;
}

// Plain and named text use the same limit, even in a transient expression.
function splitText(value, separator) {
  const out = [];
  if (separator === '') {
    // Unicode scalars, including separate combining marks.
    for (const scalar of value) {
      if (out.length === __IFC_LIMIT_list_items__) fail('VALUE_REJECTED');
      out.push(scalar);
    }
  } else {
    let start = 0;
    for (;;) {
      if (out.length === __IFC_LIMIT_list_items__) fail('VALUE_REJECTED');
      const end = value.indexOf(separator, start);
      if (end < 0) {
        out.push(value.slice(start));
        break;
      }
      out.push(value.slice(start, end));
      start = end + separator.length;
    }
  }
  return out;
}

function pureValue(name, args, t, actor = null) {
 let out;const a=args[0];
 if(name==='trim')out=a.replace(/^[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+|[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+$/g,'');
 else if(name==='lower_ascii')out=a.replace(/[A-Z]/g,c=>c.toLowerCase());
 else if(name==='upper_ascii')out=a.replace(/[a-z]/g,c=>c.toUpperCase());
 else if (name === 'split') out = splitText(a, args[1]);
 else if (name === 'substring') {
   const start = boundedIndex(args[1], __IFC_LIMIT_named_text_bytes__);
   const count = boundedIndex(args[2], __IFC_LIMIT_text_bytes__);
   out = Array.from(a).slice(start, start + count).join('');
 } else if (name === 'item_at') {
   out = a[boundedIndex(args[1], 999)] ?? null;
 } else if (name === 'take') {
   out = a.slice(0, boundedIndex(args[1], __IFC_LIMIT_list_items__));
 } else if (name === 'drop') {
   const n = boundedIndex(args[1], __IFC_LIMIT_list_items__);
   if (a.length - n > __IFC_LIMIT_list_items__) fail('VALUE_REJECTED');
   out = a.slice(n);
 } else if (name === 'chunk') {
   const n = boundedIndex(args[1], __IFC_LIMIT_list_items__);
   if (!n) fail('VALUE_REJECTED');
   out = [];
   for (let i = 0; i < a.length; i += n) out.push(a.slice(i, i + n));
 } else if (name === 'text') out = String(a);
 else fail('TYPE_DENIED');
 return typed(out, t, 0, {n: 0, actor});
}

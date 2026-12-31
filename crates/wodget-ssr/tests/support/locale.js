(async ({snapshot, hydrated, update, language, direction}) => {
  const deadline = performance.now() + 6000;
  while (!document.querySelector(".change") ||
         (!snapshot && document.documentElement.dataset.ready !== "true") ||
         (update && document.querySelector(".zone")?.textContent.trim() !== "true")) {
    if (performance.now() > deadline) throw Error(document.body.innerText.slice(0, 300));
    await new Promise(resolve => setTimeout(resolve, 15));
  }
  if (hydrated) {
    const stats = globalThis.__WODGET_WASM__.getStats();
    if (!stats.hydrated || stats.hydrationFallback) throw Error("expected SSR adoption");
  }
  const root = document.documentElement;
  const context = document.querySelector(".context");
  if (root.lang !== language || root.dir !== direction || getComputedStyle(context).direction !== direction)
    throw Error("document metadata " + root.lang + "/" + root.dir);
  const prefix = direction === "rtl" ? "المجموع" : "Total";
  const amount = update ? "$2.76" : "$1.23";
  const text = context.textContent.trim();
  if (text !== prefix + ": \u2066" + amount + "\u2069.") throw Error("mixed text " + text);
  if (root.scrollWidth > 320 || context.scrollWidth > context.clientWidth || context.scrollHeight > context.clientHeight)
    throw Error("clipped invoice");
  // Compare actual glyph positions within the isolated run and its surroundings.
  const node = [...context.childNodes].find(n => n.nodeValue?.includes(amount));
  const x = offset => {
    const range = document.createRange();
    range.setStart(node, offset);
    range.setEnd(node, offset + 1);
    return range.getBoundingClientRect().left;
  };
  const start = node.nodeValue.indexOf(amount);
  if (x(start) >= x(start + amount.length - 1) || (x(0) < x(start)) !== (direction === "ltr"))
    throw Error("unexpected bidirectional layout");
  if (update) {
    const edit = async (field, value, expected) => {
      const control = document.querySelector("." + field + "-edit");
      control.value = value;
      control.dispatchEvent(new Event("input", {bubbles: true}));
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const actual = document.querySelector("." + field + "-model").textContent.trim();
      if (actual !== expected) throw Error(field + " " + value + " published " + actual);
    };
    await edit("currency", "ZZZ", "USD");
    await edit("currency", "KWD", "KWD");
    await edit("zone", "Asia/Tokyo", "utc");
    await edit("zone", "Europe/London", "Europe/London");
    await edit("zone", "+23:59", "+23:59");
    await edit("zone", "+24:00", "+23:59");
  }
  return ["kwd","krw","eur","usd","jpy","clf","xxx","constant","code","zone"]
    .map(name => document.querySelector("." + name).textContent.trim());
})

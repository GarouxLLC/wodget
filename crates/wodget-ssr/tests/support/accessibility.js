(async ({scoped, hydrated, snapshot, expect, focus, enlarged}) => {
  const find = s => document.querySelector(s);
  const reflow = () => {
    const width = document.documentElement.clientWidth;
    if (width > 320 || document.documentElement.scrollWidth > width)
      throw Error("horizontal overflow " + document.documentElement.scrollWidth + "/" + width);
  };
  if (focus) {
    const el = document.activeElement;
    if (!el.matches(focus)) return false;
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    reflow();
    const style = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    const viewport = window.visualViewport;
    if (!el.matches(":focus-visible") || style.outlineStyle === "none" ||
        parseFloat(style.outlineWidth) <= 0 || style.visibility !== "visible" ||
        r.top < viewport.offsetTop || r.bottom > viewport.offsetTop + viewport.height ||
        r.left < viewport.offsetLeft || r.right > viewport.offsetLeft + viewport.width)
      throw Error("focus not visible " + focus + " " + JSON.stringify(r));
    for (const x of [r.left + 4, r.x + r.width / 2, r.right - 4]) {
      for (const y of [r.top + 4, r.y + r.height / 2, r.bottom - 4]) {
        const hit = document.elementFromPoint(x, y);
        if (!el.contains(hit)) throw Error("obscured " + focus + " by " + hit?.tagName + "." +
          hit?.className + " at " + x + "," + y + " in " + JSON.stringify(r));
      }
    }
    return true;
  }
  const deadline = performance.now() + 6000;
  if (expect) {
    while (find(expect[0])?.textContent.trim() !== expect[1]) {
      if (performance.now() > deadline) throw Error("expected " + expect + " in " + document.body.innerText);
      await new Promise(resolve => setTimeout(resolve, 15));
    }
    reflow();
    return true;
  }
  while (!find(scoped ? ".approve" : ".save") ||
         (!snapshot && document.documentElement.dataset.ready !== "true")) {
    if (performance.now() > deadline) throw Error(document.body.innerText.slice(0, 300));
    await new Promise(resolve => setTimeout(resolve, 15));
  }
  if (hydrated) {
    const stats = globalThis.__WODGET_WASM__.getStats();
    if (!stats.hydrated || stats.hydrationFallback) throw Error("expected SSR adoption");
  }
  const selectors = scoped ? ".order, .approve" : ".search, .win, .due, .amount, .save";
  const properties = () => Array.from(document.querySelectorAll(selectors), el => {
    const style = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    if (!rect.width || !rect.height || rect.left < 0 || rect.right > document.documentElement.clientWidth ||
        (scoped && (rect.top < 0 || rect.bottom > innerHeight)) ||
        (style.display !== "inline" && (el.scrollWidth > el.clientWidth || el.scrollHeight > el.clientHeight)))
      throw Error("clipped " + el.className + " " + JSON.stringify(rect));
    return [style.color, style.backgroundColor, parseFloat(style.fontSize)];
  });
  const normal = properties();
  if (normal.length !== (scoped ? 2 : 6)) throw Error("missing controls");
  reflow();
  document.documentElement.style.fontSize = "200%";
  const resized = properties();
  reflow();
  if (scoped && getComputedStyle(find(".panel")).position !== "fixed") throw Error("overlay lost");
  if (!normal.every((item, i) => resized[i][2] === item[2] * 2)) throw Error("text resize ineffective");
  if (!enlarged) document.documentElement.style.removeProperty("font-size");
  return normal;
})

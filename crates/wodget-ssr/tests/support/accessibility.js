(async ({scoped, hydrated, snapshot, expect}) => {
  const find = s => document.querySelector(s);
  const deadline = performance.now() + 6000;
  if (expect) {
    while (find(expect[0])?.textContent.trim() !== expect[1]) {
      if (performance.now() > deadline) throw Error("expected " + expect + " in " + document.body.innerText);
      await new Promise(resolve => setTimeout(resolve, 15));
    }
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
  if (!scoped) return true;
  const properties = () => [".order", ".approve"].map(selector => {
    const el = find(selector);
    const style = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    if (rect.left < 0 || rect.right > innerWidth || rect.top < 0 || rect.bottom > innerHeight ||
        el.scrollWidth > el.clientWidth && style.display !== "inline") throw Error("clipped " + selector);
    return [style.color, style.backgroundColor, parseFloat(style.fontSize)];
  });
  const normal = properties();
  document.documentElement.style.fontSize = "200%";
  const resized = properties();
  if (document.documentElement.scrollWidth > innerWidth) throw Error("horizontal overflow");
  if (getComputedStyle(find(".panel")).position !== "fixed") throw Error("overlay lost");
  if (!normal.every((item, i) => resized[i][2] === item[2] * 2)) throw Error("text resize ineffective");
  return normal;
})

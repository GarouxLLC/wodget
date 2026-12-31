(async ({snapshot, hydrated, update}) => {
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
  return ["kwd","krw","eur","usd","jpy","clf","xxx","constant","code","zone"]
    .map(name => document.querySelector("." + name).textContent.trim());
})

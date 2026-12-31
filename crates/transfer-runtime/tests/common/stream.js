// Parser-blocking fixture script. The server withholds the end of the
// document until this unbound launcher receives both native activations.
(() => {
  const button = document.querySelector("main button");
  const data = document.documentElement.dataset;
  const pause = () => new Promise(resolve => setTimeout(resolve, 10));
  let keys = 0, pointers = 0;
  button.addEventListener("click", event => {
    if (!event.isTrusted || document.readyState !== "loading") return;
    if (event.detail) pointers++;
    else keys++;
  });
  (async () => {
    button.focus();
    data.testKey = "Enter";
    while (data.testKey) await pause();
    const rect = button.getBoundingClientRect();
    data.testClick = JSON.stringify([rect.x + 4, rect.y + 4]);
    while (data.testClick) await pause();
    data.streamInputs = keys === 1 && pointers === 1 &&
      !document.querySelector("input,.wodget-picker") ? "pass" : "fail";
    await fetch("/stream-complete");
  })();
})();

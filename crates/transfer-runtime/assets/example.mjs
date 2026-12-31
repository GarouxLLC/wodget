import { bootstrap } from "./bootstrap.mjs";

const root = document.querySelector("main");
const output = root.querySelector("section");
async function start() {
  const [pins, module, image] = await Promise.all([
    fetch("pins.json").then(r => r.json()),
    fetch("helper.wasm").then(r => r.arrayBuffer()),
    fetch("actor.bin").then(r => r.arrayBuffer())
  ]);
  const host = await bootstrap(pins, module, image, root, {
    prepare(text) {
      const paragraph = document.createElement("p");
      paragraph.textContent = text;
      return {apply() {
        if (output.childNodes.length !== 1 || !paragraph.isEqualNode(output.firstChild)) {
          output.replaceChildren(paragraph);
        }
        return 1;
      }};
    }
  }, "./shell.mjs");
  host.mount();
  window.addEventListener("pagehide", () => host.close(), {once:true});
}
window.addEventListener("pageshow", event => {
  if (event.persisted) location.reload();
});
start().catch(() => {
  output.textContent = "Selection is unavailable. Reload the page to try again.";
});

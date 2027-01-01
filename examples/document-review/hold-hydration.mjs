// Test-only host. Exercise the real strict replay decision before releasing
// either actor's host views. No private runtime or broker state is inspected.
import {mount} from "/dom-shell.mjs";
const root = document.getElementById("app");
const labels = ["Studio PDF", "Audit PDF"];
function inert() {
  return labels.every(label => root.querySelectorAll('[aria-label="' + label + '"]').length === 1)
      && !root.querySelector("iframe");
}
const accept = await new Promise(resolve => { window.releaseReview = resolve; });
try {
  window.reviewHandle = await mount(root, {
    config: "/manifest.json",
    disableAmbientFetch: true,
    confirmReplay() {
      window.inertAtConfirmation = inert();
      return accept;
    }
  });
  window.hydrationOutcome = "accepted";
} catch (error) {
  window.hydrationOutcome = error.message;
}

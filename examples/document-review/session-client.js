const reviewSession = new BroadcastChannel("review-session");
const reviewRetirement = new AbortController();
function retireReview() {
  if (reviewRetirement.signal.aborted) return;
  reviewSession.close();
  reviewRetirement.abort();
  window.dispatchEvent(new Event("wodget:revoke-views"));
  location.replace("about:blank");
}
const reviewGeneration = Number(document.querySelector('meta[name="review-generation"]')?.content
  ?? new URL(location.href).searchParams.get("review"));
reviewSession.onmessage = event => {
  // A delayed handoff may broadcast after its own generation has opened.
  if (event.data > reviewGeneration) retireReview();
};
navigator.serviceWorker.addEventListener("message", e => {
  if (e.data === "review-revoked") retireReview();
});

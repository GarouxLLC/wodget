navigator.serviceWorker.register("/session.js")
  .then(() => navigator.serviceWorker.ready)
  .then(() => {
    const channel = new BroadcastChannel("review-session");
    channel.postMessage(Number(document.querySelector('meta[name="review-generation"]').content));
    channel.close();
    location.replace("/");
  })
  .catch(() => {document.querySelector("p").textContent = "Local session unavailable.";});

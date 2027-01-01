// The demo's same-origin credential adapter is installed during local sign-in.
// Only these exact typed control endpoints use the application session.
const paths = new Set(["/api/dispatch","/api/actions","/api/attachment_status","/api/recover_attachment",
  "/api/cancel_attachment","/api/retry_attachment","/api/save_review","/api/approve_review"]);
self.addEventListener("fetch", event => {
  const r = event.request, url = new URL(r.url);
  // Observe retirement without altering the paired transport request.
  if (r.method === "POST" && url.origin === self.location.origin &&
      ["/documents/prepare?document_id=marsh", "/documents/confirm"].includes(url.pathname + url.search)) {
    event.respondWith((async () => {
      const client = await self.clients.get(event.clientId);
      const response = await fetch(r);
      if (response.status === 401) client?.postMessage("review-revoked");
      return response;
    })());
    return;
  }
  if (r.method === "POST" && url.origin === self.location.origin && !url.search &&
      paths.has(url.pathname) && r.headers.get("content-type") === "application/json") {
    event.respondWith((async () => {
      const client = await self.clients.get(event.clientId);
      const generation = client && new URL(client.url).searchParams.get("review");
      if (!generation) return Response.error();
      const headers = new Headers(r.headers);
      headers.set("X-Review-Generation",generation);
      const response = await fetch(new Request(r,{headers,credentials:"same-origin",redirect:"error"}));
      if (response.status === 401) client.postMessage("review-revoked");
      return response;
    })());
  }
});

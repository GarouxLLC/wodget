// Fixture chrome, never part of the Wodget runtime. Rust supplies closed routes.
// Only manipulate opaque host children. No reading form state or viewer events.
const routes = __FIXTURE_ROUTES__;
const app = document.getElementById("app");
let frame = null;

function sync() {
  const targets = app.querySelectorAll('[data-host="observe_r1"], [data-host="observe_r2"]');
  const target = targets.length === 1 ? targets[0] : null;
  if (frame && (!target || frame.parentNode !== target)) {
    frame.remove();
    frame = null;
  }
  if (target && !frame) {
    const route = routes[target.dataset.host];
    frame = document.createElement("iframe");
    frame.title = route.title;
    frame.referrerPolicy = "no-referrer";
    frame.className = "lab-preview";
    frame.src = route.preview;
    target.append(frame);
  }
  for (const host of app.querySelectorAll('[data-host="observe_links"]:empty')) {
    const route = routes[host.className];
    if (!route?.view) continue;
    for (const [key, label] of [["view", "Open in a new tab"], ["download", "Download PDF"]]) {
      const link = document.createElement("a");
      link.href = route[key];
      link.rel = "noopener noreferrer";
      link.target = "_blank";
      link.textContent = label;
      host.append(link);
    }
  }
}

const observer = new MutationObserver(sync);
observer.observe(app, { childList: true, subtree: true });
sync();

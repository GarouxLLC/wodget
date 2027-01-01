// A normal insert detaches a connected iframe and restarts its navigation.
// Only the adapter can retire a frame and release its Rust reservation.
const previewRetirements = new WeakMap();
function moveRenderedChild(parent, child, before) {
  if (child.isConnected) {
    if (child.parentNode === parent && (child === before || child.nextSibling === before)) return;
    if (parent.isConnected && typeof parent.moveBefore === "function") {
      parent.moveBefore(child, before);
      return;
    }
    for (const frame of child.querySelectorAll?.("iframe") ?? []) {
      previewRetirements.get(frame)?.();
    }
  }
  parent.insertBefore(child, before);
}

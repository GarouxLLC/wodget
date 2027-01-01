// CDP-only: fail one status update after the retained preview was patched.
(() => {
  window.acceptedFrame = document.querySelector("iframe");
  const node = document.querySelector(".status").firstChild;
  const original = Object.getOwnPropertyDescriptor(CharacterData.prototype, "data");
  Object.defineProperty(node, "data", {
    configurable: true,
    get: original.get,
    set(value) {
      delete this.data;
      window.failedPatch = true;
      throw Error("Synthetic commit failure");
    }
  });
  return true;
})()

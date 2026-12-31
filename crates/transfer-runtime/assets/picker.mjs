// One private control per adopted actor. Only the shell calls this factory.
(() => {
  const mounted = new WeakSet();
  let sequence = 0;
  document.currentScript.createPicker = function(root, config, open, remove, close) {
    if (mounted.has(root) || !root.isConnected || root.closest("form")) throw Error("TRANSFER_OWNER");
    const group = document.createElement("div");
    group.className = "wodget-picker";
    const make = (tag, label = "") => {
      const node = document.createElement(tag);
      if (tag === "button") node.type = "button";
      node.textContent = label;
      group.append(node);
      return node;
    };
    const prefix = "wodget-selection-" + ++sequence;
    const choose = make("button", config.label);
    const hint = make("p", (config.multiple ? "Choose up to " + config.max_files + " files" : "Choose one file") +
      " (" + config.media.join(", ") + "). Each file must contain 1 to " + config.max_file +
      " bytes. Up to " + config.max_bytes + " bytes including the previous selection.");
    const cancel = make("button", "Cancel selection");
    const list = make("ul");
    const status = make("p");
    hint.id = prefix + "-hint";
    status.id = prefix + "-status";
    status.setAttribute("role", "status");
    status.setAttribute("aria-atomic", "true");
    choose.setAttribute("aria-describedby", hint.id + " " + status.id);
    list.setAttribute("aria-label", "Selected files");
    cancel.hidden = true;
    let active = null, closed = false;
    function announce(text, error = false) {
      if (error) {
        choose.setAttribute("aria-invalid", "true");
        choose.setAttribute("aria-errormessage", status.id);
      } else {
        choose.removeAttribute("aria-invalid");
        choose.removeAttribute("aria-errormessage");
      }
      status.textContent = text;
    }
    function reset() {
      if (active) {
        active.listeners.abort();
        active.input.value = "";
        active.input.remove();
        active = null;
      }
      cancel.hidden = true;
      choose.disabled = false;
    }
    function rows(items) {
      const nodes = items.map((item, index) => {
        const li = document.createElement("li");
        const label = item.name ?? "File " + (index + 1);
        const name = document.createElement("bdi");
        name.textContent = label;
        li.append(name);
        if (item.size !== null) li.append(" (" + item.size + " bytes)");
        if (config.remove && item.selection_id !== null) {
          const button = document.createElement("button");
          button.type = "button";
          button.textContent = "Remove";
          button.setAttribute("aria-label", "Remove " + label + ", file " + (index + 1));
          button.addEventListener("click", event => {
            if (!event.isTrusted || active || closed || !list.contains(button)) return;
            const step = remove(item.selection_id);
            if (!step.live) return;
            if (step.status === "finished" && step.evidence?.tag === "Returned") {
              rows(step.selected);
              announce("File removed. " + step.selected.length + " selected.");
            } else {
              rows(step.selected);
              announce("Removal did not finish. Check your selection.", true);
            }
            const next = list.children[Math.min(index, list.children.length - 1)];
            (next?.querySelector("button") ?? choose).focus();
          });
          li.append(button);
        }
        return li;
      });
      list.replaceChildren(...nodes);
    }
    function update(result) {
      if (!result.live || closed) return;
      if (result.status === "open") {
        choose.disabled = true;
        cancel.hidden = false;
        announce("Waiting for file selection. Cancel to try again.");
        return;
      }
      if (["published", "cancelled", "failed", "rejected"].includes(result.status)) {
        reset();
        if (result.status === "published") {
          rows(result.selected);
          announce(result.selected.length + (result.selected.length === 1 ? " file selected." : " files selected."));
        } else if (result.status === "cancelled") {
          announce("Selection cancelled. Previous selection kept.");
        } else {
          announce("Selection failed. Check the file requirements and try again.", true);
        }
        choose.focus();
      }
      choose.disabled = !!active || !result.enabled;
    }
    function activate(event) {
      if (active || closed || !event.isTrusted || choose.parentNode !== group ||
          group.parentNode !== root || root.closest("form")) return;
      let finish;
      try { finish = open(event, choose); } catch { return; }
      if (!root.isConnected || group.parentNode !== root || choose.parentNode !== group || root.closest("form")) {
        close();
        return;
      }
      const input = document.createElement("input");
      const listeners = new AbortController();
      const request = {input, listeners, finish};
      active = request;
      function complete(data, files) {
        if (active !== request) return;
        if (!root.isConnected || group.parentNode !== root || input.parentNode !== group ||
            choose.parentNode !== group || root.closest("form")) {
          close();
          return;
        }
        reset();
        finish(data, files);
      }
      try {
        input.type = "file";
        input.hidden = true;
        input.multiple = config.multiple;
        input.accept = config.media.join(",");
        input.addEventListener("cancel", () => complete(null), {signal:listeners.signal});
        input.addEventListener("change", e => {
          if (!e.isTrusted || active !== request) return;
          let files, data;
          try {
            if (input.files.length <= 8) {
              files = Array.from(input.files);
              data = files.map(file => ({name:file.name, media:file.type, bytes:file.size}));
            }
          } catch { data = undefined; }
          complete(data, files);
        }, {signal:listeners.signal});
        group.append(input);
        cancel.focus();
        if (typeof input.showPicker === "function") input.showPicker();
        else input.click();
      } catch {
        complete(undefined);
      }
    }
    choose.addEventListener("click", activate);
    cancel.addEventListener("click", () => {
      const current = active;
      reset();
      current?.finish(null);
    });
    root.append(group);
    mounted.add(root);
    const watcher = new MutationObserver(() => {
      if (!closed && (!root.isConnected || group.parentNode !== root || choose.parentNode !== group)) close();
    });
    watcher.observe(document, {childList:true, subtree:true});
    return {update, destroy() {
      if (closed) return;
      closed = true;
      watcher.disconnect();
      reset();
      list.replaceChildren();
      group.remove();
      mounted.delete(root);
    }};
  };
})();

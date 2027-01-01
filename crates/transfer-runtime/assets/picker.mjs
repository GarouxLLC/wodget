// One private control per adopted actor. Only the shell calls this factory.
(() => {
  const mounted = new WeakSet();
  let sequence = 0;
  document.currentScript.createPicker = function(root, config, open, remove, close, upload, cancelTransfer, save) {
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
    const hint = make("p");
    const cancel = make("button", "Cancel selection");
    const list = make("ul");
    const status = make("p");
    let previousStatus, returnFocus;
    hint.id = prefix + "-hint";
    status.id = prefix + "-status";
    status.tabIndex = -1;
    status.setAttribute("role", "status");
    status.setAttribute("aria-atomic", "true");
    choose.setAttribute("aria-describedby", hint.id + " " + status.id);
    list.setAttribute("aria-label", "Selected files");
    cancel.hidden = true;
    let active = null, closed = false, removingIndex = null;
    const uploads = Object.entries(config.uploads ?? {}).map(([action, label]) => {
      const button = make("button", label);
      button.disabled = true;
      button.addEventListener("click", event => {
        if (active || closed || !event.isTrusted || button.parentNode !== group ||
            group.parentNode !== root || root.closest("form")) return;
        upload(event, button, action);
      });
      return {action, button};
    });
    if (!config.label) {
      choose.hidden = true;
      hint.hidden = true;
      list.hidden = true;
    }
    const download = config.save ? make("button",config.save) : null;
    download?.addEventListener("click", event => {
      if (!closed && !active && event.isTrusted && group.parentNode === root &&
          download.parentNode === group && !root.closest("form")) save(event,download);
    });
    const stop = uploads.length ? make("button", config.local ? "Cancel transfer" : "Cancel upload") : null;
    if (stop) {
      stop.hidden = true;
      stop.addEventListener("click", event => {
        if (!closed && event.isTrusted && !stop.hidden && group.parentNode === root &&
            stop.parentNode === group) cancelTransfer(event, stop);
      });
    }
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
    function focusAvailable(preferred) {
      const target = preferred && !preferred.disabled ? preferred :
        list.querySelector("button:enabled") ?? (choose.disabled ? status : choose);
      target.focus();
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
          button.disabled = !item.remove_enabled;
          button.setAttribute("aria-label", "Remove " + label + ", file " + (index + 1));
          button.addEventListener("click", event => {
            if (!event.isTrusted || active || closed || button.disabled || !list.contains(button)) return;
            removingIndex = index;
            try {
              remove(item.selection_id);
            } finally {
              removingIndex = null;
            }
          });
          li.append(button);
        }
        return li;
      });
      list.replaceChildren(...nodes);
    }
    function update(snapshot, notices, pending = false) {
      const restore = stop && document.activeElement === stop && !pending;
      if (stop) {
        if (pending && uploads.some(({button}) => button === document.activeElement)) {
          returnFocus = document.activeElement;
          stop.hidden = false;
          stop.focus();
        }
        stop.hidden = !pending;
      }
      if (download) download.disabled = !snapshot.canSave;
      if (!snapshot.live || closed) return;
      const {files, bytes, per_file} = snapshot.capacity;
      const items = snapshot.selected;
      const outcome = notices.find(n =>
        ["open", "published", "cancelled", "failed", "rejected"].includes(n.status))?.status;
      // Use the committed projection even for failed and cancelled handlers.
      // Disposal affects capacity, so use the final poll after acknowledgement.
      rows(items);
      for (const {action, button} of uploads) button.disabled = !snapshot.uploads.includes(action);
      if (restore) focusAvailable(returnFocus ?? uploads.find(item => !item.button.disabled)?.button);
      if (!pending) returnFocus = null;
      const committed = notices.findLast(n => n.announcement != null)?.announcement ?? snapshot.announcement;
      const changed = committed != null && previousStatus !== undefined && committed !== previousStatus;
      if (committed != null) previousStatus = committed;
      const canRemove = items.some(item => item.remove_enabled);
      if (!files) {
        hint.textContent = "No capacity for another selection. " +
          (canRemove ? "Remove a file to choose again." : "Restart this session to choose again.");
      } else {
        hint.textContent = (config.multiple ? "Choose up to " + files + (files === 1 ? " file" : " files") : "Choose one file") +
          " (" + config.media.join(", ") + "). Each file must contain 1 to " + per_file +
          " bytes. Up to " + bytes + " bytes available for this selection." +
          (canRemove ? " Remove files to free capacity." : "");
      }
      if (outcome === "open") {
        choose.disabled = true;
        cancel.hidden = false;
        announce("Waiting for file selection. Cancel to try again.");
        return;
      }
      if (outcome) reset();
      choose.disabled = !!active || !snapshot.enabled;
      if (removingIndex !== null) {
        if (notices.some(n => n.status === "finished" && n.evidence?.tag === "Returned")) {
          announce("File removed. " + items.length + " selected.");
        } else {
          announce("Removal did not finish. Check your selection.", true);
        }
        const next = list.children[Math.min(removingIndex, list.children.length - 1)];
        focusAvailable(next?.querySelector("button") ?? choose);
        return;
      }
      if (!outcome) {
        if (notices.some(n => n.phase === "recovery" || n.phase === "save" && n.evidence && n.announcement == null))
          announce("The view could not be updated. Check the result before trying again.");
        else if (changed || committed != null && notices.some(n => n.phase === "save")) announce(committed);
        return;
      }
      if (outcome === "published") {
        announce(items.length + (items.length === 1 ? " file selected." : " files selected.") +
          (files ? "" : " " + hint.textContent));
      } else if (outcome === "cancelled") {
        announce("Selection cancelled. " + items.length + " selected.");
      } else {
        announce("Selection failed. Check the file requirements and try again.", true);
      }
      focusAvailable(choose);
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

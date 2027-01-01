(() => {
  /*HOST*/
  try {
    mountHostView(document.createElement("div"), 1, "document_preview", {}, () => 1, 0);
  } catch (error) {
    return error.message === "MISSING_PREVIEW_FACTORY";
  }
  return false;
})()

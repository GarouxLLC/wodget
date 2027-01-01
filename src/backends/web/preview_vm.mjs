
viewFactories.push((el,adapter,cfg,lid,dispatch,actor) => {
  if (adapter === "document_preview")
    return documentPreview(actor,el, payload => dispatch(lid(),payload),cfg,() => el.isConnected);
});

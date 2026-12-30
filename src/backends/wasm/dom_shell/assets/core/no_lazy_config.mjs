
  if(['has_drag','has_canvas','has_canvas_board','has_document_editor','has_documents','has_force_graph','has_tile_map']
    .some(key=>config.dom_shell_features?.[key]) || Object.keys(runtimeRefs.adapters||{}).length)
    throw Error('ADAPTER_UNDECLARED: shell has no lazy adapters');

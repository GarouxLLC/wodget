  const syncHistoryDataset=counts=>Object.assign(el.dataset,counts);
  const clearHistory=()=>syncHistoryDataset(edit('reset'));
  clearHistory();
  const cloneBlock=block=>structuredClone(block);
  const cloneDoc=doc=>edit('document',doc);
  const flattenInlinesText=items=>edit('inline',{items}).text;
  const totalInlinesSelectionLen=items=>edit('inline',{items}).len;
  const computeStringSplice=(before,after)=>edit('splice',{before,after});
  const pushUndoEntry=entry=>syncHistoryDataset(edit('push',entry));
  const normalizeInlines=(items,id,prev)=>edit('normalize',{items,id,prev});


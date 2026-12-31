  const MAX_CAPTURE_UNITS=1048576,MAX_CAPTURE_ROWS=1024;
  function bind(root,decide){
    const journal=getRootJournal(root);
    if(journal.overflow){
      const err=Error('STRICT_HYDRATION_QUEUE_OVERFLOW: physical journal capacity exceeded');
      err.code='STRICT_HYDRATION_QUEUE_OVERFLOW';
      throw err;
    }
    journal.decide=decide;
  }

  function merge(journal,entry){
    const rows=Array.from(journal.edits.values());
    if(journal.decide){
      const {removed,input,change}=journal.decide(rows,entry);
      for(const index of removed)journal.edits.delete(rows[index].cid);
      entry.sawInput=input;
      entry.sawChange=change;
      return;
    }
    // Until a verified broker loads the live projection must be available
    // to a streaming swap, including the currently checked radio.
    const prev=journal.edits.get(entry.cid);
    if(prev){
      entry.sawInput ||= prev.sawInput;
      entry.sawChange ||= prev.sawChange;
      journal.edits.delete(prev.cid);
    }
    if(entry.groupName)for(const row of rows){
      if(row.groupName===entry.groupName && row.formScope===entry.formScope)journal.edits.delete(row.cid);
    }
  }

  function onUserInteraction(ev){
    if(replaying||!ev)return;
    const el=ev.target;
    if(!el||el.nodeType!==1||!['INPUT','TEXTAREA','SELECT'].includes(el.tagName))return;
    const cid=el.getAttribute('data-wodget-cid');
    const root=cid&&el.closest?.('[data-wodget-ssr="true"]');
    if(!root||root.dataset?.wodgetHydrated==='true'||root._wodgetStrictBound)return;
    const j=getRootJournal(root);
    if(j.overflow)return;
    const entry={cid,sawInput:ev.type==='input',sawChange:ev.type==='change'};
    let units=cid.length+16;
    if(el.tagName==='SELECT'){
      entry.kind='select';
      entry.multiple=el.multiple;
      entry.values=[];
      for(const option of el.selectedOptions){
        units+=option.value.length+8;
        if(units>MAX_CAPTURE_UNITS){j.overflow=true;return;}
        entry.values.push(option.value);
      }
    }else if(el.type==='radio'){
      if(!el.checked)return;
      entry.kind='radio';
      entry.checked=true;
      entry.groupName=el.getAttribute('name')||el.getAttribute('group')||'';
      entry.formScope=formScopeKey(el,root);
      units+=entry.groupName.length+entry.formScope.length;
    }else if(el.type==='checkbox'){
      entry.kind='checkbox';
      entry.checked=el.checked;
    }else{
      entry.kind='text';
      entry.value=el.value;
      units+=entry.value.length;
    }
    if(units>MAX_CAPTURE_UNITS){j.overflow=true;return;}
    entry.units=units;
    try{merge(j,entry);}catch{j.overflow=true;return;}
    for(const row of j.edits.values())units+=row.units;
    if(j.edits.size>=MAX_CAPTURE_ROWS||units>MAX_CAPTURE_UNITS){j.overflow=true;return;}
    j.edits.set(cid,entry);
  }


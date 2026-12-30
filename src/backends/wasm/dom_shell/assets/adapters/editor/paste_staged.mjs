  const readPaste=(e,body='',offsets={})=>{
    const dt=e.clipboardData;
    const types=Array.from(dt?.types||[]);
    const result=edit('paste',{editable:Boolean(current?.editable),body,...offsets,
      plain:types.includes('text/plain'),html:types.includes('text/html')?dt.getData('text/html'):'',
      data:dt?.getData('text/plain')||''});
    if(!result.reason)return result;
    sendEvent({tag:'Rejected',value:{reason:result.reason}});
    return null;
  };

  const applyPlainPasteToSimpleText=(container,oldText,applyNextText,onSplice)=>e=>{
    e.preventDefault();
    if(!live)return;
    const body=oldText();
    const offsets=getElementTextOffsets(container)||{start:body.length,end:body.length};
    const sample=readPaste(e,body,offsets);
    if(!sample)return;
    const {next:nextStr,caret}=sample;
    onSplice(offsets.start,sample.removed,sample.text,offsets,{start:caret,end:caret});

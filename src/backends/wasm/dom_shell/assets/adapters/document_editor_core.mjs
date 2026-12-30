
function createDocumentEditorCore(el, emit) {
  let live = true;
  let current = null;
  let docState = { blocks: [], outline: [] };
  let sequence = 0;
  let lastCommandSeq = -1;
  let activeBlockId = '';
  let pendingUpdateEvents = null;

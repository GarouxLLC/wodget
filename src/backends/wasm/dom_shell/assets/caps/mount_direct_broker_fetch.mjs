  function neutralMismatchReason(totalMatches,status,compPresent,completionKind) {
    return totalMatches === 0
        ? `neutral response (HTTP ${status}) matched 0 approved evaluator rules`
        : (totalMatches > 1
          ? `neutral response (HTTP ${status}) matched ${totalMatches} ambiguous evaluator rules`
          : (compPresent
            ? `capability completion (${completionKind}) violates approved neutral evaluator rule`
            : 'neutral failed completion cannot carry applied verdict'));
  }

  function reportResponseFailure(ef,route,receipt,message){
    if(!receipt)return;
    if(receipt.error)deliverError(ef.id,receipt.error.code,receipt.error.message);
    else if(receipt.kind==='failed')deliverError(ef.id,receipt.code,message);
    else deliverError(ef.id,route.kind==='mutation'?'unknown_completion':'protocol',message);
  }

  function acceptResponse(ef,route,receipt,expected,message='unexpected neutral completion'){
    if(receipt && receipt.kind===expected)return true;
    cancelBrokerEffect(ef.id);
    reportResponseFailure(ef,route,receipt,message);
    return false;
  }

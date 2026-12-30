
  async function evaluateNeutralResponse(route, resp, rawBytes, completionKind = null, completionPayload = null) {
    const opKind = (route && route.kind === 'mutation') ? 1 : ((route && route.kind === 'stream') ? 2 : 0);
    const uncertainSettled = opKind === 1 ? 2 : 1;
    if (
      !brokerEx
      || typeof brokerEx.broker_evaluate_neutral_response !== 'function'
      || typeof brokerEx.broker_input_ptr !== 'function'
    ) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: 'WASM_BROKER_REQUIRED: broker_evaluate_neutral_response export is missing',
      };
    }
    const rules = Array.isArray(route && route.neutral_responses) ? route.neutral_responses : [];
    const needsBodyHash = rules.some((r) => Boolean(r && typeof r.body_sha256 === 'string'));
    const bodyHash = needsBodyHash ? await sha256Hex(rawBytes) : null;
    const delegated = evaluateNeutralResponseViaBroker(
      route,
      rules,
      resp,
      bodyHash,
      completionKind,
      completionPayload,
    );
    if (delegated !== null) return delegated;
    return {
      matched: false,
      count: 0,
      evalTag: 2,
      verdictCode: 255,
      settledOutcome: uncertainSettled,
      reason: 'WASM_BROKER_REQUIRED: broker_evaluate_neutral_response failed closed',
    };
  }

  // Compatibility path for the pre-WHST seven-byte evaluator result.
  async function decideResponse(ef,route,resp,raw,kind=null,payload=null){
    const result=await evaluateNeutralResponse(route,resp,raw,kind,payload);
    const mutation=route.kind==='mutation';
    if(!result.matched)return {error:{code:mutation?'unknown_completion':'protocol',message:result.reason}};
    const rule=result.rule, completion=rule.completion;
    const verdict=result.verdict;
    const uncertain=result.evalTag===1 || verdict==='indeterminate';
    const failed=completion.tag==='failed';
    if(failed && verdict==='applied')return {error:{code:mutation?'unknown_completion':'protocol',
      message:'neutral failed completion cannot carry applied verdict'}};
    const code=completion.code || httpRefusalCode(resp.status);
    if(mutation && (uncertain || (failed && (result.settledOutcome===2 || !code)) ||
        (kind==='end' && result.settledOutcome===2)))return {error:{code:'unknown_completion',
      message:'neutral evaluator verdict indeterminate'}};
    const refused=!uncertain && verdict==='not_applied' && (completion.tag==='ok' || result.settledOutcome!==2);
    return {rule,kind:completion.tag,code:code||'unavailable',refused};
  }

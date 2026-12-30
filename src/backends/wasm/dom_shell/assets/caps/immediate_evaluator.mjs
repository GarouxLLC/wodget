  const MAX_NEUTRAL_BATCH_BYTES = 512 * 1024;
  const MAX_NEUTRAL_BATCH_RULES = 4096;

  function evaluateNeutralResponseViaBroker(route, rules, resp, bodyHash, completionKind, completionPayload) {
    if (
      !brokerEx
      || typeof brokerEx.broker_evaluate_neutral_response !== 'function'
      || typeof brokerEx.broker_input_ptr !== 'function'
    ) {
      return null;
    }
    const verdictMap = { applied: 0, not_applied: 1, indeterminate: 2 };
    const compTagMap = { ok: 0, failed: 1, end: 2 };
    const opKind = (route && route.kind === 'mutation') ? 1 : ((route && route.kind === 'stream') ? 2 : 0);
    const uncertainSettled = opKind === 1 ? 2 : 1;
    const status = Number(resp && resp.status);
    if (!Number.isInteger(status) || status < 0 || status > 65535) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: `neutral response (HTTP ${resp && resp.status}) matched 0 approved evaluator rules`,
      };
    }
    const compPresent = completionKind !== null && completionKind !== undefined;
    if (compPresent && (typeof completionKind !== 'string' || !Object.prototype.hasOwnProperty.call(compTagMap, completionKind))) {
      return {
        matched: false,
        count: 0,
        evalTag: 2,
        verdictCode: 255,
        settledOutcome: uncertainSettled,
        reason: `capability completion (${String(completionKind)}) violates approved neutral evaluator rule`,
      };
    }
    const encodedRules = [];
    const allReferencedHeaders = new Map();
    for (const r of rules) {
      if (!r || !Number.isInteger(r.status) || r.status < 0 || r.status > 65535) continue;
      const verdictValid = typeof r.verdict === 'string' && Object.prototype.hasOwnProperty.call(verdictMap, r.verdict);
      const compObjValid = Boolean(
        r.completion
        && typeof r.completion === 'object'
        && !Array.isArray(r.completion)
        && typeof r.completion.tag === 'string'
        && Object.prototype.hasOwnProperty.call(compTagMap, r.completion.tag)
      );
      const compVariantValid = !compObjValid
        || r.completion.variant === undefined
        || r.completion.variant === null
        || typeof r.completion.variant === 'string';
      const compCodeValid = !compObjValid
        || r.completion.code === undefined
        || r.completion.code === null
        || typeof r.completion.code === 'string';
      const compValid = compObjValid && compVariantValid && compCodeValid;
      const bodyHashValid = r.body_sha256 === undefined || r.body_sha256 === null || typeof r.body_sha256 === 'string';
      let headersValid = true;
      const encodedHdrs = [];
      let hdrsByteLen = 0;
      if (r.headers !== undefined && r.headers !== null) {
        if (typeof r.headers !== 'object' || Array.isArray(r.headers)) {
          headersValid = false;
        } else {
          for (const [hk, hv] of Object.entries(r.headers)) {
            if (typeof hv !== 'string') {
              headersValid = false;
              break;
            }
            const lk = String(hk).toLowerCase();
            if (lk === 'set-cookie') {
              headersValid = false;
              break;
            }
            if (!allReferencedHeaders.has(lk)) {
              allReferencedHeaders.set(lk, String(hk));
            }
            const lkBytes = enc.encode(lk);
            const hvBytes = enc.encode(hv);
            const pairLen = 8 + lkBytes.length + hvBytes.length;
            hdrsByteLen += pairLen;
            encodedHdrs.push({ lk, hv, lkBytes, hvBytes, byteLen: pairLen });
          }
        }
      }
      if (!headersValid) continue;
      const metadataValid = verdictValid && compValid && bodyHashValid;
      const hasRuleHash = typeof r.body_sha256 === 'string';
      const ruleHashLower = hasRuleHash ? r.body_sha256.toLowerCase() : '';
      const ruleHashBytes = hasRuleHash ? enc.encode(ruleHashLower) : new Uint8Array(0);
      const verdictByte = metadataValid ? verdictMap[r.verdict] : verdictMap.not_applied;
      const c = metadataValid ? r.completion : null;
      const compTagByte = c ? compTagMap[c.tag] : compTagMap.end;
      const hasVar = Boolean(c && typeof c.variant === 'string' && c.variant.length > 0);
      const varBytes = hasVar ? enc.encode(c.variant) : new Uint8Array(0);
      const codeBytes = (c && typeof c.code === 'string' && c.code.length > 0) ? enc.encode(c.code) : new Uint8Array(0);
      const byteLen = 24 + ruleHashBytes.length + hdrsByteLen + varBytes.length + codeBytes.length;
      encodedRules.push({
        rule: r,
        headers: encodedHdrs,
        metadataValid,
        hasRuleHash,
        ruleHashLower,
        ruleHashBytes,
        verdictByte,
        compTagByte,
        hasVar,
        varBytes,
        codeBytes,
        byteLen,
      });
    }

    const rawObsHeaders = collectObservedNeutralHeaders(resp && resp.headers, allReferencedHeaders);
    const allObsHeaderMap = new Map();
    for (const [lk, hv] of rawObsHeaders) {
      let maxReqValLen = -1;
      for (const item of encodedRules) {
        for (const h of item.headers) {
          if (h.lk === lk && h.hvBytes.length > maxReqValLen) {
            maxReqValLen = h.hvBytes.length;
          }
        }
      }
      if (maxReqValLen < 0) continue;
      const hvBytes = enc.encode(hv);
      // Guaranteed-unmatchable oversized observed headers (> max rule value len for lk)
      // can never equal any rule header and must not blow the wire frame or read_bytes budget.
      if (hvBytes.length > maxReqValLen) continue;
      const lkBytes = enc.encode(lk);
      allObsHeaderMap.set(lk, { lk, hv, lkBytes, hvBytes, byteLen: 8 + lkBytes.length + hvBytes.length });
    }

    const hasObsHash = bodyHash !== null && bodyHash !== undefined;
    const obsHashLower = hasObsHash ? String(bodyHash).toLowerCase() : '';
    const obsHashBytes = hasObsHash ? enc.encode(obsHashLower) : new Uint8Array(0);

    let obsCompTag = 0;
    let obsVariantOrCode = '';
    if (compPresent) {
      obsCompTag = compTagMap[completionKind];
      if (completionKind === 'ok') {
        let val = completionPayload;
        if (typeof val === 'string') {
          try { val = JSON.parse(val); } catch { val = null; }
        }
        if (val && typeof val === 'object' && typeof val.tag === 'string') {
          obsVariantOrCode = val.tag;
        }
      } else if (completionKind === 'failed') {
        obsVariantOrCode = typeof completionPayload === 'string' ? completionPayload : '';
      }
    }
    const rawObsCompBytes = obsVariantOrCode.length > 0 ? enc.encode(obsVariantOrCode) : new Uint8Array(0);
    const baseWireBytes = 27 + obsHashBytes.length;
    const baseFailureCode = (completionKind === 'failed' && typeof completionPayload === 'string' && completionPayload.length > 0)
      || httpRefusalCode(status) !== null;

    let totalMatches = 0;
    let firstMatch = null;
    let batchStart = 0;
    do {
      let batchEnd = batchStart;
      let batchBytes = baseWireBytes;
      const batchObsHeaderKeys = new Set();
      const batchObsHeaders = [];
      let batchMaxCompBytes = -1;
      while (batchEnd < encodedRules.length && (batchEnd - batchStart) < MAX_NEUTRAL_BATCH_RULES) {
        const item = encodedRules[batchEnd];
        let addedObsBytes = 0;
        let addedObsCount = 0;
        let seenNewKeys = null;
        for (const h of item.headers) {
          const oh = allObsHeaderMap.get(h.lk);
          if (oh && oh.hvBytes.length <= h.hvBytes.length && !batchObsHeaderKeys.has(h.lk)) {
            if (!seenNewKeys) seenNewKeys = new Set();
            if (!seenNewKeys.has(h.lk)) {
              seenNewKeys.add(h.lk);
              addedObsCount += 1;
              addedObsBytes += oh.byteLen;
            }
          }
        }
        let nextMaxCompBytes = batchMaxCompBytes;
        if (compPresent && obsCompTag === 0 && item.compTagByte === 0 && item.hasVar && item.varBytes.length > nextMaxCompBytes) {
          nextMaxCompBytes = item.varBytes.length;
        } else if (compPresent && obsCompTag === 1 && item.compTagByte === 1 && item.codeBytes.length > nextMaxCompBytes) {
          nextMaxCompBytes = item.codeBytes.length;
        }
        const compWireAdd = (rawObsCompBytes.length > 0 && rawObsCompBytes.length <= nextMaxCompBytes)
          ? rawObsCompBytes.length
          : 0;
        const nextBytes = batchBytes + item.byteLen + addedObsBytes;
        const nextObsCount = batchObsHeaders.length + addedObsCount;
        if (batchEnd > batchStart && (nextBytes + compWireAdd > MAX_NEUTRAL_BATCH_BYTES || nextObsCount > MAX_NEUTRAL_BATCH_RULES)) {
          break;
        }
        batchBytes = nextBytes;
        batchMaxCompBytes = nextMaxCompBytes;
        if (seenNewKeys) {
          for (const lk of seenNewKeys) {
            batchObsHeaderKeys.add(lk);
            batchObsHeaders.push(allObsHeaderMap.get(lk));
          }
        }
        batchEnd += 1;
      }
      const batchObsCompBytes = (rawObsCompBytes.length > 0 && rawObsCompBytes.length <= batchMaxCompBytes)
        ? rawObsCompBytes
        : new Uint8Array(0);
      batchBytes += batchObsCompBytes.length;

      const batchLen = batchEnd - batchStart;
      let matchedRuleHasCode = false;
      if (!compPresent) {
        let candCount = 0;
        let candItem = null;
        for (let bi = batchStart; bi < batchEnd; bi += 1) {
          const item = encodedRules[bi];
          const r = item.rule;
          if (r.status !== status) continue;
          if (item.hasRuleHash && (!hasObsHash || obsHashLower !== item.ruleHashLower)) continue;
          let hdrsOk = true;
          for (const h of item.headers) {
            const obsH = allObsHeaderMap.get(h.lk);
            if (!obsH || obsH.hv !== h.hv) {
              hdrsOk = false;
              break;
            }
          }
          if (!hdrsOk) continue;
          candCount += 1;
          candItem = item;
        }
        if (
          candCount === 1
          && candItem
          && candItem.metadataValid
          && candItem.rule.completion
          && typeof candItem.rule.completion.code === 'string'
          && candItem.rule.completion.code.length > 0
        ) {
          matchedRuleHasCode = true;
        }
      }
      const hasFailureCode = baseFailureCode || matchedRuleHasCode;

      const w = new BW(Math.max(256, batchBytes));
      w.u32(batchLen);
      for (let bi = batchStart; bi < batchEnd; bi += 1) {
        const item = encodedRules[bi];
        w.u32(item.rule.status);
        w.u8(item.hasRuleHash ? 1 : 0);
        w.bytes(item.ruleHashBytes);
        w.u32(item.headers.length);
        for (const h of item.headers) {
          w.bytes(h.lkBytes);
          w.bytes(h.hvBytes);
        }
        w.u8(item.verdictByte);
        w.u8(item.compTagByte);
        w.u8(item.hasVar ? 1 : 0);
        w.bytes(item.varBytes);
        w.bytes(item.codeBytes);
      }

      w.u32(status);
      w.u8(hasObsHash ? 1 : 0);
      w.bytes(obsHashBytes);
      w.u32(batchObsHeaders.length);
      for (const oh of batchObsHeaders) {
        w.bytes(oh.lkBytes);
        w.bytes(oh.hvBytes);
      }

      w.u8(compPresent ? 1 : 0);
      w.u8(obsCompTag);
      w.bytes(batchObsCompBytes);

      w.u8(opKind);
      w.u8(1); // dispatched
      w.u8(0); // TransportError::None
      w.u8(hasFailureCode ? 1 : 0);

      let brRes;
      try {
        const batchPayload = w.out();
        if (
          batchPayload.length > 1024 * 1024
          && typeof brokerEx.broker_neutral_input_ptr === 'function'
        ) {
          const ptr = brokerEx.broker_neutral_input_ptr(batchPayload.length) >>> 0;
          if (ptr === 0) {
            const err = new Error(`CAP_INPUT_BUDGET_EXCEEDED: broker_neutral_input_ptr(${batchPayload.length}) failed`);
            err.code = 'budget';
            throw err;
          }
          new Uint8Array(brokerEx.memory.buffer, ptr, batchPayload.length).set(batchPayload);
          const rc = brokerEx.broker_evaluate_neutral_response(batchPayload.length);
          const op = brokerEx.broker_output_ptr() >>> 0;
          const ol = brokerEx.broker_output_len() >>> 0;
          const out = new Uint8Array(ol);
          if (ol) out.set(new Uint8Array(brokerEx.memory.buffer, op, ol));
          brRes = { rc, out };
        } else {
          brRes = callWasm(brokerEx, 'broker', 'broker_evaluate_neutral_response', batchPayload);
        }
      } catch (err) {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation failed (${String(err && err.message || err)})`,
        };
      }
      if (brRes.rc < 0 || brRes.out.length !== 7) {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation failed (rc=${brRes.rc})`,
        };
      }
      const br = new BR(brRes.out);
      const evalTag = br.u8v();
      const idxOrCount = br.u32();
      const verdictCode = br.u8v();
      const settledOutcome = br.u8v();
      if ((evalTag === 0 || evalTag === 1) && idxOrCount < batchLen) {
        totalMatches += 1;
        if (totalMatches === 1) {
          firstMatch = {
            globalIdx: batchStart + idxOrCount,
            evalTag,
            verdictCode,
            settledOutcome,
            valid: true,
          };
        } else {
          firstMatch = null;
        }
      } else if (evalTag === 2) {
        if (idxOrCount > 0) {
          totalMatches += idxOrCount;
          firstMatch = null;
        }
      } else {
        return {
          matched: false,
          count: 0,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: `verified broker neutral response evaluation returned invalid tag (${evalTag})`,
        };
      }
      batchStart = batchEnd;
    } while (batchStart < encodedRules.length);

    if (totalMatches === 1 && firstMatch && firstMatch.valid && firstMatch.globalIdx < encodedRules.length) {
      const matchedItem = encodedRules[firstMatch.globalIdx];
      if (!matchedItem.metadataValid) {
        return {
          matched: false,
          count: 1,
          rule: matchedItem.rule,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: 'neutral evaluator rule has invalid verdict or completion tag',
        };
      }
      const canonicalVerdict = firstMatch.evalTag === 1
        ? 'indeterminate'
        : (firstMatch.verdictCode === 0
          ? 'applied'
          : (firstMatch.verdictCode === 1
            ? 'not_applied'
            : (firstMatch.verdictCode === 2 ? 'indeterminate' : null)));
      if (!canonicalVerdict || matchedItem.rule.verdict !== canonicalVerdict) {
        return {
          matched: false,
          count: 1,
          rule: matchedItem.rule,
          evalTag: 2,
          verdictCode: 255,
          settledOutcome: uncertainSettled,
          reason: 'neutral evaluator verdict mismatch with verified broker',
        };
      }
      return {
        matched: true,
        rule: matchedItem.rule,
        verdict: canonicalVerdict,
        evalTag: firstMatch.evalTag,
        verdictCode: firstMatch.verdictCode,
        settledOutcome: firstMatch.settledOutcome,
      };
    }
    return {
      matched: false,
      count: totalMatches,
      evalTag: 2,
      verdictCode: 255,
      settledOutcome: uncertainSettled,
      reason: neutralMismatchReason(totalMatches,status,compPresent,completionKind),
    };
  }


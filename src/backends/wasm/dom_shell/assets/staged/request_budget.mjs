  // Lowering checks ordinary requests. Credentialed requests defer the
  // check until the provider's header names have passed preflight. Only
  // the URL and byte measurements cross this boundary before acquisition.
  function checkRequestByteBudget(canonical,route,prepared) {
    const limit=route.request_bytes;
    const fits=n=>Number.isInteger(n) && n>=0 && n<=0xffffffff;
    if (!fits(limit)) return false;
    if (!prepared) return canonical._budgetChecked===true;
    const {url,wireReq}=canonical;
    let headers=0,fields=0;
    for (const [name,value] of Object.entries(prepared.existing))
      headers+=enc.encode(name).byteLength+enc.encode(value).byteLength;
    for (const field of wireReq.fields) fields+=field.value.byteLength;
    const body=wireReq.body.byteLength;
    if (!fits(headers) || !fits(fields) || !fits(body)) return false;

    const w=new BW(32+url.length);
    w.u8(0x80|transportKindCode(route));
    w.u8(route.local_only?1:0);
    w.u8(route.stream_limits?1:0);
    w.u8(1);
    w.u32(limit);
    w.str(url);
    w.u32(headers);
    w.u32(fields);
    w.u32(body);
    const {rc,out}=callBrokerTransport('broker_check_request_budget',w.out());
    if (rc!==1 || out?.length!==6 || out[0]!==1 || out[5]>1) return false;
    prepared.policy.baseRequestBytes=new DataView(out.buffer,out.byteOffset,6).getUint32(1,true);
    prepared.policy.maxRequestBytes=limit;
    prepared.policy.unboundedCompleteNeutral=out[5]===1;
    return true;
  }


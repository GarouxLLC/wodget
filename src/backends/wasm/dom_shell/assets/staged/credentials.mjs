  function credentialFailure(code,message,blocked=true) {
    return {ok:false,code,message,blocked};
  }

  function getDeclaredCredentialHeaders(route) {
    const headers=route?.credential_headers;
    return headers && typeof headers==='object' && Object.keys(headers).length ? headers : null;
  }

  // Snapshot public facts once. Rust checks the declaration, provider
  // conflicts and origin policy before any credential callback runs.
  function prepareCredentials(route,canonical) {
    const headers=getDeclaredCredentialHeaders(route);
    if (!headers) return null;
    const declared=Object.entries(headers);
    if (declared.some(([,n])=>!Number.isInteger(n) || n<=0 || n>0xffffffff))
      return credentialFailure('denied','CREDENTIAL_HEADERS_INVALID: malformed route credential_headers declaration');
    const existing=Object.create(null);
    for (const [name,value] of extractRawHeaderPairs(canonical.init.headers))
      existing[name.toLowerCase()]=value;
    let url;
    try {url=new URL(canonical.url);} catch {}
    const {origin,destination}=route;
    const policy={
      originMatchesDest:!!url && origin===destination && url.origin===origin,
      isCanonicalTransport:isAllowedCredentialOrigin(url),
      planDigest:typeof route.plan_digest==='string'?route.plan_digest:'',
      declared,existingHeaderNames:Object.keys(existing),
    };
    const check=brokerValidateCredentials({...policy,unboundedCompleteNeutral:true});
    if (!check.ok) {
      // Preserve the provider-specific diagnostic after a Rust conflict.
      if (check.message===mapBrokerCredError(6).message) {
        const name=policy.existingHeaderNames.find(key=>Object.hasOwn(headers,key));
        if (name) return credentialFailure('denied',
          'CREDENTIAL_HEADER_OVERRIDE: provider or actor attempted to supply host-owned credential header '+name);
      }
      return check;
    }
    return {ok:true,policy,existing,origin,destination};
  }

  function isPlainMap(value) {
    const proto=Object.getPrototypeOf(value);
    return proto===Object.prototype || proto===null;
  }

  function readCredentialPairs(req,supplied) {
    if (supplied==null && hostCredentialsInput!==null) {
      if (typeof hostCredentialsInput!=='object' || Array.isArray(hostCredentialsInput))
        return credentialFailure('auth_required','CREDENTIAL_MISSING: host credentials map is invalid');
      if (!isPlainMap(hostCredentialsInput))
        return credentialFailure('auth_required','CREDENTIAL_MISSING: host credentials map must be a plain object');
      if (Object.hasOwn(hostCredentialsInput,req.planDigest)) supplied=hostCredentialsInput[req.planDigest];
    }
    if (!supplied || typeof supplied!=='object' || Array.isArray(supplied))
      return credentialFailure('auth_required','CREDENTIAL_MISSING: required host credential headers were not supplied');
    if (!isPlainMap(supplied))
      return credentialFailure('denied','CREDENTIAL_INVALID: supplied credentials must be a plain object');

    // Never call a supplied getter. Keep every normalized name in order,
    // including duplicates, for the broker's injection check.
    const pairs=[];
    for (const key of Reflect.ownKeys(supplied)) {
      if (typeof key!=='string')
        return credentialFailure('denied','CREDENTIAL_INVALID: non-string credential header key rejected');
      const desc=Object.getOwnPropertyDescriptor(supplied,key);
      if (!desc?.enumerable || !Object.hasOwn(desc,'value'))
        return credentialFailure('denied','CREDENTIAL_INVALID: non-data or non-enumerable credential header property rejected');
      if (typeof desc.value!=='string')
        return credentialFailure('denied','CREDENTIAL_INVALID_VALUE: malformed credential header value');
      pairs.push([key.toLowerCase(),desc.value]);
    }
    return {ok:true,pairs};
  }

  async function resolveCredentials(ef,route,canonical,signal,live,prepared) {
    if (!prepared) return {ok:true,init:canonical.init};
    const {policy,existing,origin,destination}=prepared;
    const req=Object.freeze({
      planDigest:policy.planDigest,operation:ef.op,binding:route.binding||'',
      exportId:route.export||null,origin,destination,signal,
      headers:Object.freeze(Object.assign(Object.create(null),Object.fromEntries(policy.declared))),
    });
    let supplied;
    if (hostGetCredentials) {
      try {supplied=await hostGetCredentials(req);}
      catch {
        if (!live()) return {cancelled:true};
        return credentialFailure('auth_required','CREDENTIAL_PROVIDER_ERROR: host credential provider rejected credential acquisition',false);
      }
      if (!live()) return {cancelled:true};
    }
    const result=readCredentialPairs(req,supplied);
    if (!live()) return {cancelled:true};
    if (!result.ok) return result;

    const {wireReq,url}=canonical;
    const body=wireReq?.body?.byteLength || 0;
    let http=enc.encode(url).byteLength, fields=0;
    for (const [k,v] of Object.entries(existing)) http+=enc.encode(k).byteLength+enc.encode(v).byteLength;
    for (const f of wireReq?.fields || []) fields+=f.value?.byteLength || 0;
    const baseRequestBytes=body+Math.max(http,fields);
    const limit=route.request_bytes;
    const bounded=Number.isFinite(limit) && limit>0;
    if (baseRequestBytes>0xffffffff || (bounded && (!Number.isInteger(limit) || limit>0xffffffff)))
      return {ok:false,...mapBrokerCredError(10)};
    const approved=brokerValidateCredentials({
      ...policy,checkInjection:true,
      existingHeaderNames:[...getFixedRouteHeaderNames(route),...policy.existingHeaderNames],
      suppliedPairs:result.pairs.map(([name,value])=>[name,redactCredentialValueMask(value)]),
      baseRequestBytes,maxRequestBytes:bounded?limit:0,unboundedCompleteNeutral:!bounded,
    });
    if (!approved.ok) return approved;

    // Only the synchronous post-Issue path can form the outbound request.
    return {ok:true,materialize() {
      const headers=Object.assign(Object.create(null),existing);
      for (const [k,v] of result.pairs) headers[k]=v;
      const init={...canonical.init,headers};
      if (!checkRequestByteBudget({wireReq,url,init},route)) return {ok:false,...mapBrokerCredError(10)};
      return {ok:true,init};
    }};
  }

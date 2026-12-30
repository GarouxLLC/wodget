  function resolveAuthoritativeWasmSpec(bindingName,opName,capSpec){
    const raw=capSpec?.bytes,url=capSpec?.url||capSpec?.wasmUrl||raw;
    const imports=Array.isArray(capSpec?.allowedImports)?capSpec.allowedImports.map(String):null;
    const approved=(config.capabilities?.approved||[]).map(({binding,operations,trust,source_digest,allowed_imports})=>
      ({binding,operations,trust,source_digest,allowed_imports}));
    const w=new BW();
    w.str(JSON.stringify({binding:bindingName,op:opName,digest:capSpec?.expectedDigest||'',
      imports,defaults:DEFAULT_WASM_CAP_IMPORTS,approved}));
    const bytes=w.out();
    const step=new HostChannel(brokerEx,{calls:0,copied:0});
    const r=step.request(CAPABILITY_PLAN,bytes.length,(_,a,p)=>a.set(bytes,p));
    guard(r.tag===WORK);
    const spec=JSON.parse(r.s());
    r.end();
    if(spec.error)throw Object.assign(Error(spec.error+': '+spec.reason),{code:spec.error});
    spec.inMemoryBytes=(raw instanceof Uint8Array||raw instanceof ArrayBuffer)?raw:null;
    spec.capUrl=typeof url==='string'&&url?url:null;
    return spec;
  }


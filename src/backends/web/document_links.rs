//! Document links reuse actor-granted, admitted navigation codecs. A document
//! target does not confer an additional grant or accept arbitrary URL strings.
pub(crate) const SOURCE: &str = r#"
const documentLinkPolicies=new WeakMap();
function documentLinkPolicy(actor){
 if(documentLinkPolicies.has(actor))return documentLinkPolicies.get(actor);
 const granted=[];
 for(const name of actor.config.uses){const binding=program.providers[name],spec=program.policy.operations[name];
  if(spec?.kind==='mutation'&&binding?.transport==='host'&&['external_open','history_push','history_replace'].includes(binding.adapter))granted.push(operation(actor,name,'mutation'));
 }
 const external=href=>{for(const op of granted)if(op.provider.adapter==='external_open')try{if(externalUrl(op.provider.configuration,href)===href)return {href,op,argument:href};}catch{}return null;};
 const parameters=value=>new Map(Object.entries(value.value||{}).filter(([,v])=>v!==null).map(([key,v])=>[key,String(v)]));
 const equal=(a,b)=>a.size===b.size&&[...a].every(([key,value])=>b.get(key)===value);
 const route=(name,params)=>{let result=null;
  for(const op of granted)if(['history_push','history_replace'].includes(op.provider.adapter))try{
   const plan=op.provider.configuration,spec=plan.routes.find(r=>r.tag===name);if(!spec)continue;const payload={},known=new Set();
   for(const segment of spec.segments)if(segment.field!==null){known.add(segment.field);if(!params.has(segment.field))throw Error();payload[segment.field]=params.get(segment.field);}
   for(const field of Object.values(spec.query)){known.add(field.field);const raw=params.get(field.field);payload[field.field]=raw===undefined?null:field.kind==='text'?raw:JSON.parse(raw);}
   if([...params.keys()].some(key=>!known.has(key)))continue;
   const value={tag:name,value:spec.payload?payload:null};if(!equal(parameters(value),params))continue;
   const href=routeEncode(plan,value);if(result&&result.href!==href)return null;result={href,op,argument:value};
  }catch{}return result;
 };
 const routeTarget=href=>{let result=null;const local=typeof applicationPrefix==='string'?(href.startsWith(applicationPrefix+'/')?href.slice(applicationPrefix.length):null):href;if(local===null)return null;
  for(const op of granted)if(['history_push','history_replace'].includes(op.provider.adapter))try{const value=routeParse(op.provider.configuration,local);if(!value||routeEncode(op.provider.configuration,value)!==href)continue;const candidate={name:value.tag,parameters:parameters(value)};if(result&&(result.name!==candidate.name||!equal(result.parameters,candidate.parameters)))return null;result=candidate;}catch{}return result;
 };
 const policy=Object.freeze({allowsExternal:href=>!!external(href),allowsRoute:(name,params)=>!!route(name,params),routeHref:(name,params)=>route(name,params)?.href??null,routeTarget,
  resolve:target=>target.tag==='External'?external(target.value.href):target.tag==='Route'?route(target.value.name,new Map(target.value.parameters.map(p=>[p.name,p.value]))):null});
 documentLinkPolicies.set(actor,policy);return policy;
}
"#;

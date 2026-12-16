/// Records, scalars and unions share one type-name namespace, and the runtime
/// decides what a named type is by probing these tables. A plain object would
/// answer such a probe with an inherited `Object.prototype` member for names
/// like `valueOf` or `toString`, so the tables are rebuilt without a prototype
/// immediately after `program` is defined, before any runtime code reads them.
pub(crate) const TYPE_TABLES: &str = "for(const table of ['records','scalars','unions'])if(program[table])program[table]=Object.assign(Object.create(null),program[table]);";
pub(crate) const SOURCE: &str = r#"
// The admitted build plan explicitly selects application value behavior.
// Importing or upgrading a provider contract cannot relax unrelated values.
const completeValues=program.valueProfile==='complete';
const own=(o,k)=>{const d=Object.getOwnPropertyDescriptor(o,k);if(!d||!Object.hasOwn(d,'value'))fail('VALUE_REJECTED');return d.value;};
function typed(v,t,depth=0,budget={n:0},bounded=false){
  const complete=completeValues&&!bounded&&!budget.bounded;
  if(depth>(complete?__IFC_LIMIT_complete_value_depth__:__IFC_LIMIT_value_depth__)||(!complete&&++budget.n>__IFC_LIMIT_value_nodes__))fail('VALUE_REJECTED');
  if(t==='document'||t==='document_value'||t==='doc_text'){if(!budget.actor)fail('DOCUMENT_OWNER');return contentCheck(budget.actor,v,t);}
  if(!t.option&&contentBranded(v))fail('DOCUMENT_TYPE');
  if(t.elementref){if(!budget.actor)fail('REFERENCE_LOCAL_ONLY');const value=referenceType(v,t.elementref);referenceMeta(budget.actor,value,true);return value;}
  // A branded handle must not be accepted structurally as an empty record or
  // patch. Optional wrappers delegate to their concrete inner type below.
  if(!t.option&&referenceBrands.has(v))fail('REFERENCE_LOCAL_ONLY');
  if(!t.option&&typeof v==='string'){if(!v.isWellFormed()||(!complete&&(budget.bytes=(budget.bytes||0)+new TextEncoder().encode(v).length)>__IFC_LIMIT_value_bytes__))fail('VALUE_REJECTED');}
  if(t.record&&Object.hasOwn(program.scalars,t.record)){const out=scalarParse(t.record,v);if(out===null)fail('VALUE_REJECTED');return out;}
  if(t==='text'){if(typeof v!=='string'||(!complete&&new TextEncoder().encode(v).length>__IFC_LIMIT_text_bytes__))fail('VALUE_REJECTED');return v;}
  if(t==='number'){if(typeof v!=='number'||!Number.isFinite(v))fail('VALUE_REJECTED');return v;}
  if(t==='bool'){if(typeof v!=='boolean')fail('VALUE_REJECTED');return v;}
  if(t==='null'){if(v!==null)fail('VALUE_REJECTED');return null;}
  if(t.form||t.submission||t.issue||t.flags)return formShape(v,t,depth,budget);
  if(t.option)return v===null?null:typed(v,t.option,depth+1,budget,bounded);
  if(t.patch){const fields=program.records[t.patch.record];if(!fields||!v||typeof v!=='object'||Array.isArray(v))fail('VALUE_REJECTED');const out={};for(const k of Object.keys(v)){if(!Object.hasOwn(fields,k))fail('VALUE_REJECTED');Object.defineProperty(out,k,{value:typed(own(v,k),fields[k],depth+1,budget,bounded),enumerable:true});}return harden(out);}
  if(t.outcome||t.snapshot){if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2)fail('VALUE_REJECTED');const tag=own(v,'tag'),variants=t.snapshot?{Pending:'null',Ready:t.snapshot,Failed:{record:'HostProblem'},Cancelled:'null'}:{Returned:t.outcome,Failed:{record:'HostProblem'},Unknown:{record:'RequestReceipt'},Cancelled:'null'};if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('VALUE_REJECTED');return harden({tag,value:typed(own(v,'value'),variants[tag],depth+1,budget,bounded)});}
  if(t.queryentry){if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==11)fail('VALUE_REJECTED');const fields={key:'text',data:{option:t.queryentry},settled:{snapshot:t.queryentry},status:'text',error:{option:'text'},pending:'bool',initial_loading:'bool',refreshing:'bool',appending:'bool',complete:'bool',capped:'bool'},out={};for(const [k,type]of Object.entries(fields))out[k]=typed(own(v,k),type,depth+1,budget,bounded);return harden(out);}
  if(t.list){if(!Array.isArray(v)||(!complete&&v.length>__IFC_LIMIT_list_items__))fail('VALUE_REJECTED');const out=[];for(let i=0;i<v.length;i++)out.push(typed(own(v,String(i)),t.list,depth+1,budget,bounded));return harden(out);}
  if(t.record&&Object.hasOwn(program.unions,t.record)){
    if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length!==2)fail('VALUE_REJECTED');
    const tag=own(v,'tag'),variants=program.unions[t.record];if(typeof tag!=='string'||!Object.hasOwn(variants,tag))fail('VALUE_REJECTED');
    return harden({tag,value:typed(own(v,'value'),variants[tag],depth+1,budget,bounded)});
  }
  if(t.record){const fields=program.records[t.record];if(!v||Array.isArray(v)||typeof v!=='object'||Object.keys(v).length!==Object.keys(fields).length)fail('VALUE_REJECTED');const out={};for(const [k,type]of Object.entries(fields))Object.defineProperty(out,k,{value:typed(own(v,k),type,depth+1,budget,bounded),enumerable:true});return harden(out);}
  fail('TYPE_DENIED');
}
function typedLocal(a,v,t){return typed(v,t,0,{n:0,actor:a});}
function patchChanges(t,before,edited,actor=null){
 before=typed(before,t,0,{n:0,actor});edited=typed(edited,t,0,{n:0,actor});if(!t.record||!program.records[t.record])fail('TYPE_DENIED');
 let work=0;function equal(a,b){if(!completeValues&&++work>__IFC_LIMIT_value_nodes__)fail('VALUE_REJECTED');if(a===b)return true;if(contentBranded(a)||contentBranded(b))return contentBranded(a)&&contentBranded(b)&&contentStore.equal(contentState(actor),a,b);if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false;const keys=Object.keys(a);return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&equal(own(a,k),own(b,k)));}
 const out={};for(const k of Object.keys(edited))if(!equal(own(before,k),own(edited,k)))Object.defineProperty(out,k,{value:own(edited,k),enumerable:true});return harden(out);
}
function values(raw,descriptors,budget={n:0},instances=null){
  if(!Array.isArray(raw)||raw.length!==descriptors.length)fail('DOM_SHAPE_CHANGED');
  if(!completeValues&&(budget.n+=raw.length)>__IFC_LIMIT_render_values__)fail('VALUE_REJECTED');
  return descriptors.map((d,i)=>{
    const v=own(raw,String(i));
    if(d.kind==='value')return typed(v,d.type,0,budget);
    if(d.kind==='scope'){if(!Array.isArray(v)||v.length!==2)fail('DOM_SHAPE_CHANGED');const path=typed(own(v,'0'),'text');if(instances?.get(path)?.id!==d.instance)fail('SCOPE_DENIED');return [path,values(own(v,'1'),d.body,budget,instances)];}
    if(d.kind==='if'){if(!Array.isArray(v)||v.length!==2||typeof own(v,'0')!=='boolean')fail('DOM_SHAPE_CHANGED');return [v[0],values(own(v,'1'),v[0]?d.yes:d.no,budget,instances)];}
    if(!Array.isArray(v)||(!completeValues&&v.length>__IFC_LIMIT_list_items__))fail('VALUE_REJECTED');
    const seen=new Set(),out=[];
    for(let i=0;i<v.length;i++){const row=own(v,String(i));if(!Array.isArray(row)||row.length!==2)fail('DOM_SHAPE_CHANGED');const key=typed(own(row,'0'),d.keyType);if(seen.has(key))fail('DUPLICATE_KEY');seen.add(key);out.push([key,values(own(row,'1'),d.body,budget,instances)]);}
    return out;
  });
}

"#;

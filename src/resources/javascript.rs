//! Pure cursor merge emitted by the web backend.
pub(crate) const SOURCE: &str = r#"
function queryMerge(old,page,key,maxItems,maxBytes,serialize=JSON.stringify){
 const seen=new Set(),positions=new Map(old.map((r,i)=>[JSON.stringify(r[key]),i])),out=old.slice();
 for(const row of page){const id=JSON.stringify(row[key]);if(seen.has(id))fail('PROTOCOL_ERROR');seen.add(id);if(positions.has(id))out[positions.get(id)]=row;else{positions.set(id,out.length);out.push(row);}}
 if(out.length>maxItems||new TextEncoder().encode(serialize(out)).length>maxBytes)fail('RESOURCE_BUDGET');return out;
}
"#;

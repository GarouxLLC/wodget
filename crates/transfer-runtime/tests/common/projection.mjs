function assert(ok) {if (!ok) throw Error("invalid projection");}
// Fixture-only consumer for the projection's closed p/text vocabulary.
export function applyFrame(bytes,count,staged,nodes,target,inspect){
  assert(bytes instanceof Uint8Array && Number.isSafeInteger(count) && count>=0);
  const d=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  const kinds=new Map();
  if(inspect && nodes)for(const [id,node] of nodes)kinds.set(id,node===target?"root":node.nodeType===3?"text":"p");
  function create(id,kind){
    assert(!kinds.has(id) && !Array.from(kinds.values()).includes(kind));
    kinds.set(id,kind);
  }
  let i=0;
  const u8=()=>d.getUint8(i++),u16=()=>{i+=2;return d.getUint16(i-2,true);},u32=()=>{i+=4;return d.getUint32(i-4,true);};
  const str=()=>{const n=u32(); i+=n;assert(i<=bytes.length);return new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(bytes.slice(i-n,i));};
  const text=()=>{const s=str();if(inspect)assert(inspect(s));return s;};
  if(!staged){assert(u32()===0x5746524d && u32()===count);}
  for(let j=0;j<count;j++){
    const tag=staged?u16():u8();
    let end;
    if(staged){const size=u32();end=i+size;assert(u32()===j);}
    const id=u32();
    assert(id!==0);
    if(inspect && tag<3)create(id,["root","p","text"][tag]);
    if(tag===0){assert(u32()===0 && str()==="main");if(!inspect)nodes.set(id,target);}
    else if(tag===1){assert(str()==="p" && u8()===0);if(!inspect)nodes.set(id,document.createElement("p"));}
    else if(tag===2){const value=text();if(!inspect)nodes.set(id,document.createTextNode(value));}
    else if(tag===3){if(inspect)assert(kinds.get(id)==="text");const value=text();if(!inspect)nodes.get(id).data=value;}
    else if(tag===8){const child=u32(),before=u32();if(inspect)assert(before===0 && ((kinds.get(id)==="root" && kinds.get(child)==="p")||(kinds.get(id)==="p"&&kinds.get(child)==="text")));if(!inspect)nodes.get(id).insertBefore(nodes.get(child),nodes.get(before)||null);}
    else throw Error("unexpected projection command "+tag);
    if(staged)assert(end===i,"frame length");
  }
  if(!staged){
    assert(u32()===0); // no effects
    assert(u32()<=3 && u32()===count && u32()===0 && u32()===0);
    const actions=u32(),renders=u32(),commits=u32();
    if(inspect)assert([actions,renders,commits].every(n=>n<=16));
  }
  assert(i===bytes.length);
  return count;
}

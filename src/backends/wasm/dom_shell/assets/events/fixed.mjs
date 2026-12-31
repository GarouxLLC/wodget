function dom{name}(lid,{args}){{
const b=new Uint8Array({pos}),v=new DataView(b.buffer);v.setUint32(1,lid,true);b[5]={tag};
{body}return b;}}

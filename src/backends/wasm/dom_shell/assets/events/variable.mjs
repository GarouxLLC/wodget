function dom{name}(lid,{args}){{
const w=new BW(128);w.u8(0);w.u32(lid);w.u8({tag});
{body}return w.out();}}

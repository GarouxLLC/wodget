class BW {{
  constructor(cap = 256) {{ this.b = new Uint8Array(cap); this.n = 0; }}
  grow(x) {{
    if (this.n + x <= this.b.length) return;
    let k = this.b.length * 2;
    while (k < this.n + x) k *= 2;
    const nb = new Uint8Array(k);
    nb.set(this.b.subarray(0, this.n));
    this.b = nb;
  }}
  u8(v) {{ this.grow(1); this.b[this.n++] = v & 255; }}
  u32(v) {{ this.grow(4); new DataView(this.b.buffer, this.n, 4).setUint32(0, v >>> 0, true); this.n += 4; }}
  i32(v) {{ this.grow(4); new DataView(this.b.buffer, this.n, 4).setInt32(0, v | 0, true); this.n += 4; }}
  f64(v) {{ this.grow(8); new DataView(this.b.buffer, this.n, 8).setFloat64(0, Number(v), true); this.n += 8; }}
  bytes(a) {{ this.u32(a.length); this.grow(a.length); this.b.set(a, this.n); this.n += a.length; }}
  str(s) {{ this.bytes(enc.encode(String(s ?? ''))); }}
  grant(g) {{
    this.u32(g.actor); this.u32(g.capability); this.u32(g.binding);
    this.u32(g.export); this.u32(g.plan); this.u8(g.kind);
  }}
  owner(o) {{
    this.u8(o.k);
    if (o.k === 1) {{ this.u32(o.actor); this.u32(o.inst); this.u32(o.gen); }}
    else if (o.k === 2) {{ this.grant(o.grant); this.u32(o.inst); this.u32(o.gen); this.u32(o.inv); }}
  }}
{request_writers}  out() {{ return this.b.subarray(0, this.n); }}
}}

class BR {{
  constructor(u8) {{ this.u8 = u8; this.dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength); this.o = 0; }}
  u8v() {{ return this.u8[this.o++]; }}
  u32() {{ const v = this.dv.getUint32(this.o, true); this.o += 4; return v; }}
{response_readers}  grant() {{ return {{ actor: this.u32(), capability: this.u32(), binding: this.u32(), export: this.u32(), plan: this.u32(), kind: this.u8v() }}; }}
  inv() {{ return {{ grant: this.grant(), inst: this.u32(), gen: this.u32(), inv: this.u32(), step: this.u32(), live: !!this.u8v(), issued: !!this.u8v() }}; }}
  obs() {{
    const t = this.u8v();
    if (t === 0 || t === 1 || t === 8 || t === 9) return {{ t }};
    if (t === 2) return {{ t, slot: this.u32() }};
    if (t === 3) return {{ t, call: this.inv(), slot: this.u32() }};
    if (t === 4) return {{ t, call: this.inv(), inst: this.u32(), gen: this.u32(), alive: !!this.u8v() }};
    return {{ t, inv: this.u32() }};
  }}
}}


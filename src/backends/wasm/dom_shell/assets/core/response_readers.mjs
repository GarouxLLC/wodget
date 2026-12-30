  bytes() { const n = this.u32(); const b = this.u8.slice(this.o, this.o + n); this.o += n; return b; }
  str() { const n = this.u32(); const s = dec.decode(this.u8.subarray(this.o, this.o + n)); this.o += n; return s; }
  grant() { return { actor: this.u32(), capability: this.u32(), binding: this.u32(), export: this.u32(), plan: this.u32(), kind: this.u8v() }; }
  inv() { return { grant: this.grant(), inst: this.u32(), gen: this.u32(), inv: this.u32(), step: this.u32(), live: !!this.u8v(), issued: !!this.u8v() }; }
  obs() {
    const t = this.u8v();
    if (t === 0 || t === 1 || t === 8 || t === 9) return { t };
    if (t === 2) return { t, slot: this.u32() };
    if (t === 3) return { t, call: this.inv(), slot: this.u32() };
    if (t === 4) return { t, call: this.inv(), inst: this.u32(), gen: this.u32(), alive: !!this.u8v() };
    return { t, inv: this.u32() };
  }

  bytes() { const n = this.u32(); const b = this.u8.slice(this.o, this.o + n); this.o += n; return b; }
  str() { const n = this.u32(); const s = dec.decode(this.u8.subarray(this.o, this.o + n)); this.o += n; return s; }

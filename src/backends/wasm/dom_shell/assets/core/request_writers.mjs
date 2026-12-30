  atoms(list) {
    this.u32(list.length);
    for (const a of list) {
      this.u8(a.tag);
      if (a.tag === 1) this.u8(a.handle ?? 3);
    }
  }
  req(r) {
    this.u32(r.origin); this.u8(r.method); this.u8(r.credentials);
    this.u32(r.fields.length);
    for (const f of r.fields) { this.u32(f.name); this.u8(f.channel); this.bytes(f.value); }
    this.u8(r.hasBody ? 1 : 0);
    this.bytes(r.body);
  }

  // Enter consumes the API slot. Dispose and the ambient probe use
  // only the observation tag. Local shells cannot open a network call.
  obs() {
    const t = this.u8v();
    return t === 2 ? { t, slot: this.u32() } : { t };
  }

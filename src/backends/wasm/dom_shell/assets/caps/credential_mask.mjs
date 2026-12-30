  // Produces a value-oblivious byte mask of identical length and printable-ASCII
  // validity (`FM-07` `supplied_value_equivalent`) so raw secret credential bytes
  // are never copied into WASM broker linear memory.
  function redactCredentialValueMask(val) {
    const raw = enc.encode(String(val));
    const mask = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) {
      const b = raw[i];
      mask[i] = (b >= 0x20 && b <= 0x7e) ? 0x41 : 0x00;
    }
    return mask;
  }


  const validateWirBytes = (bytes) => {
    if (!bytes) return;
    // The operator manifest and actor program must select the same value policy.
    if (bytes.byteLength < 8) {
      throw new Error('WIR header truncated');
    }
    const wirHeader = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const wirVersion = wirHeader.getUint32(4, true);
    const hasProfileByte = wirVersion === 6 || wirVersion === 8 || wirVersion === 9 || wirVersion >= 10;
    if (hasProfileByte && bytes.byteLength < 9) {
      throw new Error(`WIR v${wirVersion} profile header truncated`);
    }
    const profileTag = hasProfileByte ? wirHeader.getUint8(8) : 0;
    const wirValueProfile = profileTag === 0 ? 'bounded' : profileTag === 1 ? 'complete' : null;
    if (!wirValueProfile || wirValueProfile !== valueProfile) {
      throw new Error('WIR value profile differs from manifest');
    }
  };

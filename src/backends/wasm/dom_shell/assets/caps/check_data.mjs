
  function brokerCheckData(atoms) {
    const w = new BW(64 + atoms.length * 2);
    w.u32(DATA_CHECK_LIMIT);
    w.atoms(atoms);
    const r = callWasm(brokerEx, 'broker', 'broker_check_data', w.out());
    return r.rc === 1;
  }


        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `approved trust confined_wasm requires wasm capability for ${bindingName || ef.op}`);

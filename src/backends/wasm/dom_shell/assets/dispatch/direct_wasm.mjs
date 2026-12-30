        if (capSpec && capSpec.kind === 'wasm') {
          await runWasmCapability(ef, bindingName, capSpec, route, ctrl);
        }
        if (capSpec && capSpec.kind === 'js') {
          await runJsCapability(ef, bindingName, capSpec, route, ctrl);
        }
        if (capSpec && capSpec.kind === 'js') {
          await runJsCapability(ef, bindingName, capSpec, route, ctrl);
        } else {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `approved trust ${approvedTrust} requires js capability for ${bindingName || ef.op}`);
        }

    const hostOp = config.host_ops && Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)
      ? config.host_ops[ef.op]
      : null;
    if (hostOp) {
      const hostOpAllowed = brokerAdmitHostOp(ef.actor, ef.op);
      if (!hostOpAllowed) {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', 'host operation denied for actor');
        return;
      }
      await runHostOp(ef, hostOp, triggerEvent);
      return;
    }

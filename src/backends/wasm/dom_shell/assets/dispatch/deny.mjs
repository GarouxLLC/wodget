    stats.blockedAttacks += 1;
    deliverError(ef.id, 'denied', `undeclared operation ${ef.op}`);

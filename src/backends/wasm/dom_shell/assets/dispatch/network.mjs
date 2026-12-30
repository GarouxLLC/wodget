
    const bindingName = config.op_to_binding ? config.op_to_binding[ef.op] : undefined;
    const slot = config.op_to_slot ? config.op_to_slot[ef.op] : undefined;
    const route = slot !== undefined ? routes[slot] : null;
    const capSpec = capabilities[ef.op] || (bindingName ? capabilities[bindingName] : null);
    const approvedCaps = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved
      : [];
    const approvedCap = approvedCaps.find((c) =>
      (bindingName && c.binding === bindingName)
      || (Array.isArray(c.operations) && c.operations.includes(ef.op))
    ) || null;
    const approvedTrust = approvedCap ? approvedCap.trust : null;

    const ctrl = new AbortController();
    inFlightCtrl.set(ef.id, ctrl);
    try {{
      if (approvedTrust === 'confined_wasm') {{
{wasm}      }} else if (approvedTrust === 'confined_adapter') {{
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `confined_adapter is unsupported on WASM target (no JS confinement compartment) for ${{bindingName || ef.op}}`);
      }} else if (approvedTrust === 'trusted_host') {{
{js}      }} else if (approvedTrust === 'direct_broker' || (approvedTrust === null && route)) {{
{direct} else if (capSpec) {{
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `unsupported capability kind for ${{bindingName || ef.op}}`);
        }} else if (route) {{
          await runDirectBrokerFetch(ef, route, ctrl);
        }} else {{
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `undeclared operation ${{ef.op}}`);
        }}
      }} else {{
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `undeclared or unapproved operation ${{ef.op}}`);
      }}
    }} finally {{
      inFlightCtrl.delete(ef.id);
{settle}    }}

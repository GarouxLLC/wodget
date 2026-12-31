  function getFixedRouteHeaderNames(route) {
    const names = new Set();
    const fields = route && route.plan && Array.isArray(route.plan.fields) ? route.plan.fields : [];
    let expectName = true;
    for (const f of fields) {
      if (f && Number(f.channel) === 2) {
        if (expectName && typeof f.fixed === 'string' && f.fixed.length > 0) {
          names.add(f.fixed.toLowerCase());
        }
        expectName = !expectName;
      } else {
        expectName = true;
      }
    }
    return names;
  }


  function hasCompleteNeutralResponse(route) {
    return route && route.transport === 'neutral' && !route.local_only && !route.stream_limits && route.response_bytes === 0;
  }

  function getRouteResponseLimit(route) {
    if (hasCompleteNeutralResponse(route)) {
      return null;
    }
    const hasRouteLimit = Boolean(
      route && typeof route.response_bytes === 'number' && Number.isFinite(route.response_bytes) && route.response_bytes >= 0
    );
    const wireLimit = (
      route && route.wire_plan
      && typeof route.wire_plan.response_bytes === 'number'
      && Number.isFinite(route.wire_plan.response_bytes)
      && route.wire_plan.response_bytes > 0
    )
      ? route.wire_plan.response_bytes
      : null;
    if (hasRouteLimit && route.response_bytes > 0) {
      return wireLimit !== null ? Math.min(route.response_bytes, wireLimit) : route.response_bytes;
    }
    if (wireLimit !== null) {
      return wireLimit;
    }
    if (hasRouteLimit) {
      return route.response_bytes;
    }
    if (route && route.wire_plan && typeof route.wire_plan.response_bytes === 'number' && Number.isFinite(route.wire_plan.response_bytes) && route.wire_plan.response_bytes >= 0) {
      return route.wire_plan.response_bytes;
    }
    return null;
  }

  function getRouteMaxResponseHeaders(route) {
    if (route && typeof route.max_response_headers === 'number' && Number.isFinite(route.max_response_headers) && route.max_response_headers >= 0) {
      return route.max_response_headers;
    }
    return DEFAULT_MAX_RESPONSE_HEADERS;
  }



  const declaredIsolation = 'per_actor';
  if (config.actor_isolation !== declaredIsolation) rejectIsolation('WHST requires per_actor isolation');

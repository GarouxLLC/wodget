function validateIsolatedActorExports(ex, label, flags) {
  if (
    (flags & CAP_ISOLATED_BIND) === 0
    || typeof ex.actor_bind_isolated_actor !== 'function'
    || typeof ex.actor_deliver_store_update !== 'function'
    || typeof ex.actor_deliver_store_update_batch !== 'function'
    || typeof ex.actor_deliver_invalidation !== 'function'
  ) {
    incompatibleRuntime(`actor module (${label}) lacks required per-actor isolation capability (CAP_ISOLATED_BIND) or exports`);
  }
}

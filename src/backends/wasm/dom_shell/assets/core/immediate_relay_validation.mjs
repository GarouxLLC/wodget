function validateIsolatedBrokerExports(ex) {
  const required = ['broker_init_relays','broker_retire_actor'];
  if (requiredHostAbi === undefined) required.push(
    'broker_begin_relay_drain','broker_route_store_write_batch','broker_route_invalidation',
  );
  for (const fn of required) {
    if (typeof ex[fn] !== 'function') {
      incompatibleRuntime(`broker module missing required isolated relay export ${fn}`);
    }
  }
}


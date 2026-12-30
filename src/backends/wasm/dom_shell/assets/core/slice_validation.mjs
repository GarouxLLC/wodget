async function loadVerifiedBinaryResource(src, fetcher, expectedSha256 = null, cacheMode = 'no-store', expectedBytes = null) {
  const rawBytes = await loadBinaryResource(src, fetcher, cacheMode);
  const snapshot = new Uint8Array(rawBytes.byteLength);
  snapshot.set(rawBytes);
  if (expectedBytes !== null && expectedBytes !== undefined) {
    if (!Number.isInteger(expectedBytes) || expectedBytes <= 0 || snapshot.byteLength !== expectedBytes) {
      actorDigestMismatch(`byte length mismatch for ${typeof src === 'string' ? src : 'inline WIR slice'} (expected ${expectedBytes}, got ${snapshot.byteLength})`);
    }
  }
  if (expectedSha256) {
    if (typeof expectedSha256 !== 'string' || !SHA256_HEX_RE.test(expectedSha256)) {
      actorDigestMismatch(`invalid expected sha256 for ${typeof src === 'string' ? src : 'inline WIR slice'}`);
    }
    const actual = await sha256Hex(snapshot);
    if (actual !== expectedSha256) {
      actorDigestMismatch(`sha256 mismatch for ${typeof src === 'string' ? src : 'inline WIR slice'} (expected ${expectedSha256}, got ${actual})`);
    }
  }
  return snapshot;
}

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

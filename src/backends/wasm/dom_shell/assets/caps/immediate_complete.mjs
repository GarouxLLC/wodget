  function completeStream(id) {
    if (stats.disposed) return;
    const target = resolveEffectTarget(id);
    if (!target || !target.ex || target.faulted) {
      if(typeof releaseShellEffect==='function')releaseShellEffect(id);
      return;
    }
    if (typeof target.ex.actor_stream_complete === 'function') {
      try {
        const rc = target.ex.actor_stream_complete(target.localId >>> 0);
        if (rc === 0) {
          const op = target.ex.actor_output_ptr() >>> 0;
          const ol = target.ex.actor_output_len() >>> 0;
          if (ol > 0) {
            const out = new Uint8Array(ol);
            out.set(new Uint8Array(target.ex.memory.buffer, op, ol));
            applyFrame(out, null, false, target.actorIdx);
          }
        } else {
          recordError('actor_stream_complete', `actor_stream_complete rc=${rc} for effect ${id}`);
        }
      } catch (err) {
        if (isPerActor && target.actorIdx !== null) {
          isolateActorFault(target.actorIdx, 'actor_stream_complete', String(err && err.message || err));
        } else {
          throw err;
        }
      }
    }
    if(typeof releaseShellEffect==='function')releaseShellEffect(id);
  }


    if (adapter === 'session_info') return (async () => {
      if (hostEnv.session && typeof hostEnv.session.info === 'function') {
        deliverJson(ef.id, await hostEnv.session.info());
      } else {
        deliverJson(ef.id, { available: sessionStorage.getItem('interface-signed-out') !== 'yes', principal: 'user:local:synthetic-user', name: 'Synthetic member' });
      }
      return;
    })();
    if (adapter === 'session_end') return (async () => {
      if (hostEnv.session && typeof hostEnv.session.end === 'function') {
        await hostEnv.session.end();
      } else {
        sessionStorage.setItem('interface-signed-out', 'yes');
      }
      window.dispatchEvent(new Event("wodget:revoke-views"));
      deliverJson(ef.id, {});
      return;
    })();
  }

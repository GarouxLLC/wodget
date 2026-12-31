      cancelBrokerEffect(ef.id);
      const c = inFlightCtrl.get(ef.id); if (c) { c.abort(); inFlightCtrl.delete(ef.id); }
      const t = timers.get(ef.id); if (t) { clearTimeout(t); timers.delete(ef.id); }
      releaseShellEffect(ef.id);
      return;
    }
    if (ef.k === 3) {
      timers.set(ef.id, setTimeout(() => { timers.delete(ef.id); deliverJson(ef.id, 'null'); }, ef.ms));
      return;
    }

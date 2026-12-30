//! Timers, clock, keyboard shortcut, and visibility host-view adapters (`has_timers_shortcuts`).

pub(super) const HOST_VIEW_TIMERS_SHORTCUTS: &str = r#"
  viewFactories.push(mountTimedView);
  function mountTimedView(el,adapter,cfg,getLid,dispatchJsonEvent) {
    if (adapter === 'timer_countdown') {
      let handle = null, state = null, live = true;
      const clear = () => { if (handle !== null) { clearTimeout(handle); handle = null; } };
      const schedule = () => {
        clear();
        if (!live || !state || state.paused || state.fired) return;
        handle = setTimeout(() => {
          handle = null; if (!live || !state || state.paused || state.fired) return;
          state.remaining = 0; state.fired = true;
          dispatchJsonEvent(getLid(), { token: state.token });
        }, Math.max(0, Math.ceil(state.remaining)));
      };
      return {
        update(v) {
          const now = performance.now();
          if (state && state.token === v.token && state.milliseconds === v.milliseconds) {
            const rem = state.paused || state.fired ? state.remaining : Math.max(0, state.remaining - Math.max(0, now - state.at));
            state = { milliseconds: v.milliseconds, token: v.token, paused: !!v.paused, remaining: rem, at: now, fired: state.fired };
          } else {
            state = { milliseconds: v.milliseconds, token: v.token, paused: !!v.paused, remaining: Number(v.milliseconds) || 0, at: now, fired: false };
          }
          schedule();
        },
        dispose() { live = false; clear(); },
      };
    }
    if (adapter === 'timer_once') {
      let handle = null, lastTok = null, live = true;
      return {
        update(v) {
          if (!v || v.token === lastTok) return;
          lastTok = v.token; if (handle !== null) clearTimeout(handle);
          handle = setTimeout(() => { handle = null; if (live) dispatchJsonEvent(getLid(), {}); }, Math.max(0, Number(v.milliseconds) || 0));
        },
        dispose() { live = false; if (handle !== null) clearTimeout(handle); },
      };
    }
    if (adapter === 'shortcut') {
      let cur = { enabled: false };
      const onKey = (e) => {
        if (!cur.enabled || e.defaultPrevented || e.repeat || e.isComposing || !cfg) return;
        if (e.target && e.target.closest && e.target.closest('input,textarea,select,[contenteditable]')) return;
        if (e.key.toLowerCase() === String(cfg.key || '').toLowerCase() && !!e.ctrlKey === !!cfg.ctrl && !!e.altKey === !!cfg.alt && !!e.shiftKey === !!cfg.shift && !!e.metaKey === !!cfg.meta) {
          e.preventDefault(); stats.syncPreventCount += 1; dispatchJsonEvent(getLid(), {});
        }
      };
      document.addEventListener('keydown', onKey);
      return { update(v) { cur = v || { enabled: false }; }, dispose() { document.removeEventListener('keydown', onKey); } };
    }
    if (adapter === 'relative_clock') {
      let handle = null, live = true;
      return {
        update(v) {
          if (handle !== null) clearInterval(handle);
          const ms = Math.max(1000, Number(v && v.interval_ms) || 60000);
          queueMicrotask(() => { if (live) dispatchJsonEvent(getLid(), { now: Math.floor(Date.now() / 1000) }); });
          handle = setInterval(() => { if (live) dispatchJsonEvent(getLid(), { now: Math.floor(Date.now() / 1000) }); }, ms);
        },
        dispose() { live = false; if (handle !== null) clearInterval(handle); },
      };
    }
    if (adapter === 'visibility') {
      let live = true, current = null, observer = null, last = null;
      const restart = () => {
        if (observer) { observer.disconnect(); observer = null; }
        last = null;
        if (!live || !current || !current.enabled) return;
        const threshold = Number(current.threshold);
        if (!Number.isFinite(threshold) || threshold < 0 || threshold > 1) return;
        observer = new IntersectionObserver((entries) => {
          if (!live || !current || !current.enabled) return;
          for (const e of entries) {
            const visible = Boolean(e.isIntersecting && e.intersectionRatio >= threshold);
            if (visible !== last) {
              last = visible;
              dispatchJsonEvent(getLid(), { visible });
            }
          }
        }, { threshold });
        observer.observe(el);
      };
      return {
        update(v) {
          const next = v || { enabled: false, threshold: 0 };
          const changed = !current || current.enabled !== next.enabled || current.threshold !== next.threshold;
          current = next;
          if (changed) restart();
        },
        dispose() { live = false; if (observer) { observer.disconnect(); observer = null; } },
      };
    }
  }
"#;

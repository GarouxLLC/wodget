      const localXY = (e) => {
        const rect = canvas.getBoundingClientRect();
        return { x: e.clientX - rect.left, y: e.clientY - rect.top };
      };

      const resize = () => {
        if (!live) return;
        const rect = el.getBoundingClientRect();
        width = Math.max(320, Math.min(2400, Math.round(rect.width || el.clientWidth || 800)));
        height = Math.max(440, Math.min(1400, Math.round(rect.height || el.clientHeight || 440)));
        dpr = Math.min(2, window.devicePixelRatio || 1);
        canvas.width = Math.round(width * dpr);
        canvas.height = Math.round(height * dpr);
        schedule();
      };

      const onPointerDown = (e) => {
        if (e.button !== 0) return;
        canvas.focus({ preventScroll: true });
        const pt = localXY(e);
        const btn = hitBtn(pt.x, pt.y);
        if (btn) {
          zoomAt(btn === 'in' ? 1 : -1, width / 2, height / 2);
          return;
        }
        const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
        drag = { startX: pt.x, startY: pt.y, cx: c.x, cy: c.y, moved: false, pointerId: e.pointerId };
        canvas.style.cursor = 'grabbing';
        try { canvas.setPointerCapture(e.pointerId); } catch {}
      };

      const onPointerMove = (e) => {
        const pt = localXY(e);
        if (drag) {
          if (Math.hypot(pt.x - drag.startX, pt.y - drag.startY) > 4) drag.moved = true;
          const next = worldToLatLon(drag.cx - (pt.x - drag.startX), drag.cy - (pt.y - drag.startY), cam.zoom);
          cam.lat = next.lat;
          cam.lon = next.lon;
          schedule();
          return;
        }
        const btn = hitBtn(pt.x, pt.y);
        const hm = btn ? null : hitMarker(pt.x, pt.y);
        if (btn !== hoverBtn || hm !== hoverMarker) {
          hoverBtn = btn;
          hoverMarker = hm;
          canvas.style.cursor = (btn || hm) ? 'pointer' : 'grab';
          schedule();
        }
      };

      const onPointerUp = (e) => {
        if (!drag) return;
        const ds = drag;
        drag = null;
        try { canvas.releasePointerCapture(ds.pointerId); } catch {}
        const pt = localXY(e);
        if (!ds.moved) {
          const hit = hitMarker(pt.x, pt.y);
          if (hit) emitMap('select_marker', hit.id);
          else emitMap('clear', '');
        }
        const btn = hitBtn(pt.x, pt.y);
        const hm = btn ? null : hitMarker(pt.x, pt.y);
        canvas.style.cursor = (btn || hm) ? 'pointer' : 'grab';
        schedule();
      };

      const onPointerLeave = () => {
        if (!drag && (hoverMarker || hoverBtn)) {
          hoverMarker = null;
          hoverBtn = null;
          schedule();
        }
      };

      const onDblClick = (e) => {
        const pt = localXY(e);
        if (hitBtn(pt.x, pt.y)) return;
        zoomAt(1, pt.x, pt.y);
      };

      const onWheel = (e) => {
        e.preventDefault();
        stats.syncPreventCount += 1;
        const pt = localXY(e);
        const raw = -e.deltaY * 0.0025;
        const delta = raw > 0 ? clamp(raw, 0.35, 0.85) : clamp(raw, -0.85, -0.35);
        zoomAt(delta, pt.x, pt.y);
      };

      const onKeyDown = (e) => {
        if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(1, width / 2, height / 2);
        } else if (e.key === '-') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(-1, width / 2, height / 2);
        } else if (e.key === '0') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          fitView();
        } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          const step = 80;
          const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
          const dx = e.key === 'ArrowLeft' ? -step : (e.key === 'ArrowRight' ? step : 0);
          const dy = e.key === 'ArrowUp' ? -step : (e.key === 'ArrowDown' ? step : 0);
          const next = worldToLatLon(c.x + dx, c.y + dy, cam.zoom);
          cam.lat = next.lat;
          cam.lon = next.lon;
          schedule();
        }
      };

      canvas.addEventListener('pointerdown', onPointerDown);
      canvas.addEventListener('pointermove', onPointerMove);
      canvas.addEventListener('pointerup', onPointerUp);
      canvas.addEventListener('pointercancel', onPointerUp);
      canvas.addEventListener('pointerleave', onPointerLeave);
      canvas.addEventListener('dblclick', onDblClick);
      canvas.addEventListener('wheel', onWheel, { passive: false });
      canvas.addEventListener('keydown', onKeyDown);

      const ro = new ResizeObserver(resize);
      ro.observe(el);
      resize();

      return {
        update(next) {

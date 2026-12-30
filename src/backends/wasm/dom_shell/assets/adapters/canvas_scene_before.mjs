      const localXY = (e) => {
        const rect = canvas.getBoundingClientRect();
        return [e.clientX - rect.left, e.clientY - rect.top];
      };

      const onKeyDown = (e) => {
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          choose(active + (e.key === 'ArrowRight' ? 1 : -1));
        } else if (e.key === 'Enter') {
          choose(active);
        } else if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          const b = plotBounds();
          zoomAt(1.3, b.x0 + b.w / 2, b.y0 + b.h / 2);
        } else if (e.key === '-' || e.key === '_') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          const b = plotBounds();
          zoomAt(1 / 1.3, b.x0 + b.w / 2, b.y0 + b.h / 2);
        } else if (e.key === '0' || e.key === 'r' || e.key === 'R') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          resetCam();
        }
      };

      const onWheel = (e) => {
        e.preventDefault();
        stats.syncPreventCount += 1;
        const [sx, sy] = localXY(e);
        const unit = e.deltaMode === 1 ? 16 : (e.deltaMode === 2 ? 120 : 1);
        const dx = e.deltaX * unit;
        const dy = e.deltaY * unit;
        if (e.ctrlKey || e.metaKey) {
          const factor = Math.exp(-clamp(dy, -60, 60) * 0.01);
          zoomAt(factor, sx, sy);
        } else {
          const isTrackpadPan = e.deltaMode === 0 && cam.scale > 1.01 && (Math.abs(dx) > 0 || !Number.isInteger(e.deltaY) || Math.abs(dy) < 48);
          if (isTrackpadPan) {
            cam.tx -= dx;
            cam.ty -= dy;
            clampCam();
            schedule();
          } else {
            const factor = Math.exp(-clamp(dy, -160, 160) * 0.0022);
            zoomAt(factor, sx, sy);
          }
        }
      };

      const onPointerDown = (e) => {
        if (e.pointerType !== 'touch' && e.button !== 0) return;
        canvas.focus({ preventScroll: true });
        const [sx, sy] = localXY(e);
        if (e.pointerType === 'touch') {
          activePointers.set(e.pointerId, [sx, sy]);
          try { canvas.setPointerCapture(e.pointerId); } catch {}
          if (activePointers.size === 2) {
            const pts = Array.from(activePointers.values());
            drag = null;
            pinch = {
              dist: Math.hypot(pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]),
              mx: (pts[0][0] + pts[1][0]) / 2,
              my: (pts[0][1] + pts[1][1]) / 2,
            };
            return;
          }
        }
        drag = { sx, sy, tx: cam.tx, ty: cam.ty, moved: false, id: e.pointerId };
        canvas.style.cursor = 'grabbing';
        try { canvas.setPointerCapture(e.pointerId); } catch {}
      };

      const onPointerMove = (e) => {
        const [sx, sy] = localXY(e);
        pointer = [sx, sy];
        if (e.pointerType === 'touch' && activePointers.has(e.pointerId)) {
          activePointers.set(e.pointerId, [sx, sy]);
          if (pinch && activePointers.size >= 2) {
            const pts = Array.from(activePointers.values());
            const dist = Math.hypot(pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]);
            const mx = (pts[0][0] + pts[1][0]) / 2;
            const my = (pts[0][1] + pts[1][1]) / 2;
            cam.tx += mx - pinch.mx;
            cam.ty += my - pinch.my;
            if (pinch.dist > 4 && dist > 4) {
              zoomAt(dist / pinch.dist, mx, my);
            } else {
              clampCam();
              schedule();
            }
            pinch = { dist, mx, my };
            return;
          }
        }
        if (drag) {
          const dx = sx - drag.sx;
          const dy = sy - drag.sy;
          if (dx * dx + dy * dy > 16) drag.moved = true;
          if (drag.moved) {
            cam.tx = drag.tx + dx;
            cam.ty = drag.ty + dy;
            clampCam();
            schedule();
          }
          return;
        }
        const nextHover = findNearest(sx, sy, 22);
        if (nextHover !== hoverIdx) {
          hoverIdx = nextHover;
          canvas.style.cursor = hoverIdx >= 0 ? 'pointer' : (cam.scale > 1.02 ? 'grab' : 'crosshair');
          schedule();
        }
      };

      const onPointerUp = (e) => {
        if (e.pointerType === 'touch') {
          activePointers.delete(e.pointerId);
          if (activePointers.size < 2 && pinch) {
            pinch = null;
            try { canvas.releasePointerCapture(e.pointerId); } catch {}
            return;
          }
        }
        if (!drag) return;
        const wasMoved = drag.moved;
        const [sx, sy] = localXY(e);
        drag = null;
        try { canvas.releasePointerCapture(e.pointerId); } catch {}
        canvas.style.cursor = hoverIdx >= 0 ? 'pointer' : (cam.scale > 1.02 ? 'grab' : 'crosshair');
        suppressClickUntil = Date.now() + 80;
        if (!wasMoved) {
          const nearest = findNearest(sx, sy);
          if (nearest >= 0) choose(nearest);
        }
      };

      const onPointerLeave = () => {
        if (!drag && hoverIdx !== -1) {
          hoverIdx = -1;
          pointer = null;
          schedule();
        }
      };

      const onDblClick = () => {
        resetCam();
      };

      // Fallback for synthetic click events in headless tests without pointerdown/up
      const onClick = (e) => {
        if (Date.now() < suppressClickUntil) return;
        const [sx, sy] = localXY(e);
        const nearest = findNearest(sx, sy);
        if (nearest >= 0) choose(nearest);
      };

      canvas.addEventListener('keydown', onKeyDown);
      canvas.addEventListener('wheel', onWheel, { passive: false });
      canvas.addEventListener('pointerdown', onPointerDown);
      canvas.addEventListener('pointermove', onPointerMove);
      canvas.addEventListener('pointerup', onPointerUp);
      canvas.addEventListener('pointercancel', onPointerUp);
      canvas.addEventListener('pointerleave', onPointerLeave);
      canvas.addEventListener('dblclick', onDblClick);
      canvas.addEventListener('click', onClick);
      const ro = new ResizeObserver(() => schedule());
      ro.observe(el);

      return {
        update(v) {

//! Standalone lazy ES module Canvas host-view adapter (`adapters/canvas.mjs`,
//! gated by `has_canvas`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, hi-DPI Canvas 2D scatter plot with cursor-centered
//! wheel zoom, drag pan, hover crosshair & tooltip, smart label collision
//! avoidance, and keyboard selection.

pub(super) const ADAPTER_MODULE_JS: &str = r#"// Wodget lazy host-view adapter: canvas_points (OP_SYNC_HOST opaque container).
export function mountAdapter(el, hostCtx) {
      const { getLid, dispatchJsonEvent, stats } = hostCtx;
      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.className = 'wodget-canvas-points';
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Interactive point plot. Scroll to zoom, drag to pan, double-click to reset, or use left and right arrows to select a point.');
      canvas.style.width = '100%';
      canvas.style.height = '100%';
      canvas.style.minHeight = '260px';
      canvas.style.display = 'block';
      canvas.style.cursor = 'crosshair';
      canvas.style.touchAction = 'none';
      el.replaceChildren(canvas);
      const ctx = canvas.getContext('2d');
      let scene = { points: [], selected: '' };
      let active = 0;
      let live = true;
      let width = 640, height = 280, dpr = 1;
      let cam = { tx: 0, ty: 0, scale: 1 };
      let hoverIdx = -1;
      let pointer = null;
      let drag = null;
      let pinch = null;
      const activePointers = new Map();
      let suppressClickUntil = 0;
      let rafId = 0;

      const PAD = { l: 42, r: 22, t: 20, b: 32 };
      const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
      const isDark = () => !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);

      const plotBounds = () => ({
        x0: PAD.l,
        y0: PAD.t,
        w: Math.max(80, width - PAD.l - PAD.r),
        h: Math.max(80, height - PAD.t - PAD.b),
      });

      const dataToScreen = (dx, dy) => {
        const b = plotBounds();
        const nx = clamp(Number.isFinite(dx) ? dx : 0, 0, 100) / 100;
        const ny = clamp(Number.isFinite(dy) ? dy : 0, 0, 100) / 100;
        const bx = b.x0 + nx * b.w;
        const by = b.y0 + ny * b.h;
        return [
          b.x0 + (bx - b.x0) * cam.scale + cam.tx,
          b.y0 + (by - b.y0) * cam.scale + cam.ty,
        ];
      };

      const screenToData = (sx, sy) => {
        const b = plotBounds();
        const bx = b.x0 + (sx - b.x0 - cam.tx) / cam.scale;
        const by = b.y0 + (sy - b.y0 - cam.ty) / cam.scale;
        return [
          ((bx - b.x0) / b.w) * 100,
          ((by - b.y0) / b.h) * 100,
        ];
      };

      const clampCam = () => {
        const b = plotBounds();
        const minTx = Math.min(0, b.w * (1 - cam.scale));
        const minTy = Math.min(0, b.h * (1 - cam.scale));
        cam.tx = clamp(cam.tx, minTx - 24, 24);
        cam.ty = clamp(cam.ty, minTy - 24, 24);
      };

      const resetCam = () => {
        cam = { tx: 0, ty: 0, scale: 1 };
        schedule();
      };

      const zoomAt = (factor, sx, sy) => {
        const b = plotBounds();
        const nextScale = clamp(cam.scale * factor, 1, 8);
        const ratio = nextScale / cam.scale;
        const lx = sx - b.x0;
        const ly = sy - b.y0;
        cam.tx = lx - (lx - cam.tx) * ratio;
        cam.ty = ly - (ly - cam.ty) * ratio;
        cam.scale = nextScale;
        if (cam.scale <= 1.001) {
          cam.scale = 1;
          cam.tx = 0;
          cam.ty = 0;
        } else {
          clampCam();
        }
        schedule();
      };

      const roundRectPath = (x, y, w, h, r) => {
        const rr = Math.min(r, w / 2, h / 2);
        ctx.beginPath();
        ctx.moveTo(x + rr, y);
        ctx.arcTo(x + w, y, x + w, y + h, rr);
        ctx.arcTo(x + w, y + h, x, y + h, rr);
        ctx.arcTo(x, y + h, x, y, rr);
        ctx.arcTo(x, y, x + w, y, rr);
        ctx.closePath();
      };

      const findNearest = (sx, sy, maxRadius) => {
        const pts = scene.points || [];
        let nearest = -1, bestD2 = Infinity;
        for (let i = 0; i < pts.length; i++) {
          const [px, py] = dataToScreen(pts[i].x, pts[i].y);
          const d2 = (sx - px) * (sx - px) + (sy - py) * (sy - py);
          if (d2 < bestD2) { bestD2 = d2; nearest = i; }
        }
        if (nearest >= 0 && maxRadius !== undefined && bestD2 > maxRadius * maxRadius) return -1;
        return nearest;
      };

      const draw = () => {
        rafId = 0;
        if (!live || !ctx) return;
        const cw = Math.max(200, Math.min(2048, el.clientWidth || 640));
        const ch = Math.max(260, Math.min(1024, el.clientHeight || 280));
        dpr = clamp(window.devicePixelRatio || 1, 1, 2);
        if (width !== cw || height !== ch || canvas.width !== Math.round(cw * dpr) || canvas.height !== Math.round(ch * dpr)) {
          width = cw;
          height = ch;
          canvas.width = Math.round(cw * dpr);
          canvas.height = Math.round(ch * dpr);
        }
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        const dark = isDark();
        const theme = dark ? {
          bg: '#0f172a',
          plotBg: '#131d33',
          grid: 'rgba(148,163,184,0.14)',
          quadrant: 'rgba(148,163,184,0.32)',
          border: 'rgba(148,163,184,0.28)',
          tick: '#94a3b8',
          point: '#2dd4bf',
          pointHover: '#38bdf8',
          pointSel: '#60a5fa',
          pointStroke: '#0f172a',
          haloSel: 'rgba(96,165,250,0.26)',
          haloHover: 'rgba(56,189,248,0.22)',
          label: '#e2e8f0',
          labelBg: 'rgba(15,23,42,0.82)',
          crosshair: 'rgba(56,189,248,0.45)',
          tipBg: 'rgba(15,23,42,0.95)',
          tipBorder: 'rgba(148,163,184,0.35)',
          tipTitle: '#f8fafc',
          tipMeta: '#cbd5e1',
          hudBg: 'rgba(15,23,42,0.78)',
          hudText: '#94a3b8',
        } : {
          bg: '#f7faf8',
          plotBg: '#ffffff',
          grid: '#e6efe9',
          quadrant: '#c7dbd0',
          border: '#cfdcd4',
          tick: '#52665c',
          point: '#12786a',
          pointHover: '#0284c7',
          pointSel: '#1d4ed8',
          pointStroke: '#ffffff',
          haloSel: 'rgba(29,78,216,0.18)',
          haloHover: 'rgba(2,132,199,0.18)',
          label: '#172921',
          labelBg: 'rgba(255,255,255,0.86)',
          crosshair: 'rgba(18,120,106,0.42)',
          tipBg: 'rgba(18,32,26,0.94)',
          tipBorder: 'rgba(255,255,255,0.18)',
          tipTitle: '#ffffff',
          tipMeta: '#cbd5e1',
          hudBg: 'rgba(255,255,255,0.88)',
          hudText: '#4b6156',
        };

        const b = plotBounds();
        ctx.fillStyle = theme.bg;
        ctx.fillRect(0, 0, width, height);

        ctx.fillStyle = theme.plotBg;
        roundRectPath(b.x0, b.y0, b.w, b.h, 8);
        ctx.fill();

        // Clipped plot region (grid + crosshair + points + non-overlapping labels)
        ctx.save();
        roundRectPath(b.x0, b.y0, b.w, b.h, 8);
        ctx.clip();

        const step = cam.scale >= 3.5 ? 10 : (cam.scale >= 1.8 ? 20 : 25);
        for (let v = 0; v <= 100; v += step) {
          const [gx] = dataToScreen(v, 0);
          const [, gy] = dataToScreen(0, v);
          const isMid = v === 50;
          ctx.strokeStyle = isMid ? theme.quadrant : theme.grid;
          ctx.lineWidth = isMid ? 1.25 : 1;
          ctx.setLineDash(isMid ? [4, 4] : []);
          if (gx >= b.x0 && gx <= b.x0 + b.w) {
            ctx.beginPath(); ctx.moveTo(Math.round(gx) + 0.5, b.y0); ctx.lineTo(Math.round(gx) + 0.5, b.y0 + b.h); ctx.stroke();
          }
          if (gy >= b.y0 && gy <= b.y0 + b.h) {
            ctx.beginPath(); ctx.moveTo(b.x0, Math.round(gy) + 0.5); ctx.lineTo(b.x0 + b.w, Math.round(gy) + 0.5); ctx.stroke();
          }
        }
        ctx.setLineDash([]);

        const pts = scene.points || [];
        const hoveredPt = (hoverIdx >= 0 && hoverIdx < pts.length) ? pts[hoverIdx] : null;
        if (hoveredPt) {
          const [hx, hy] = dataToScreen(hoveredPt.x, hoveredPt.y);
          ctx.strokeStyle = theme.crosshair;
          ctx.lineWidth = 1;
          ctx.setLineDash([4, 4]);
          ctx.beginPath(); ctx.moveTo(hx, b.y0); ctx.lineTo(hx, b.y0 + b.h); ctx.stroke();
          ctx.beginPath(); ctx.moveTo(b.x0, hy); ctx.lineTo(b.x0 + b.w, hy); ctx.stroke();
          ctx.setLineDash([]);
        }

        // Draw points (non-selected first, then hovered, then selected on top)
        const drawOrder = [];
        for (let i = 0; i < pts.length; i++) {
          const isSel = pts[i].id === scene.selected;
          const isHov = i === hoverIdx;
          drawOrder.push({ i, p: pts[i], isSel, isHov, prio: isSel ? 2 : (isHov ? 1 : 0) });
        }
        drawOrder.sort((a, c) => a.prio - c.prio);

        for (const item of drawOrder) {
          const [x, y] = dataToScreen(item.p.x, item.p.y);
          if (x < b.x0 - 20 || x > b.x0 + b.w + 20 || y < b.y0 - 20 || y > b.y0 + b.h + 20) continue;
          if (item.isSel) {
            ctx.beginPath(); ctx.arc(x, y, 15, 0, Math.PI * 2); ctx.fillStyle = theme.haloSel; ctx.fill();
          } else if (item.isHov) {
            ctx.beginPath(); ctx.arc(x, y, 13, 0, Math.PI * 2); ctx.fillStyle = theme.haloHover; ctx.fill();
          }
          ctx.beginPath();
          ctx.arc(x, y, item.isSel ? 7.5 : (item.isHov ? 7 : 5.5), 0, Math.PI * 2);
          ctx.fillStyle = item.isSel ? theme.pointSel : (item.isHov ? theme.pointHover : theme.point);
          ctx.fill();
          ctx.strokeStyle = theme.pointStroke;
          ctx.lineWidth = 2;
          ctx.stroke();
        }

        // Smart non-overlapping labels (selected & hovered always placed first)
        const placed = [];
        const labelOrder = drawOrder.slice().reverse();
        for (const item of labelOrder) {
          const [x, y] = dataToScreen(item.p.x, item.p.y);
          if (x < b.x0 - 4 || x > b.x0 + b.w + 4 || y < b.y0 - 4 || y > b.y0 + b.h + 4) continue;
          ctx.font = (item.isSel || item.isHov) ? '700 11.5px system-ui, sans-serif' : '500 11px system-ui, sans-serif';
          const textW = ctx.measureText(item.p.label).width;
          const placeLeft = x + 12 + textW + 6 > b.x0 + b.w;
          const lx = placeLeft ? (x - 11 - textW) : (x + 11);
          const ly = y - 7;
          const box = { x0: lx - 3, y0: ly - 2, x1: lx + textW + 3, y1: ly + 15 };
          let overlaps = false;
          if (!item.isSel && !item.isHov) {
            for (const o of placed) {
              if (!(box.x1 < o.x0 || box.x0 > o.x1 || box.y1 < o.y0 || box.y0 > o.y1)) {
                overlaps = true;
                break;
              }
            }
          }
          if (overlaps) continue;
          placed.push(box);
          ctx.fillStyle = theme.labelBg;
          roundRectPath(box.x0, box.y0, box.x1 - box.x0, box.y1 - box.y0, 4);
          ctx.fill();
          ctx.fillStyle = item.isSel ? theme.pointSel : theme.label;
          ctx.textAlign = 'left';
          ctx.textBaseline = 'middle';
          ctx.fillText(item.p.label, lx, y);
        }

        // Floating hover tooltip card
        if (hoveredPt) {
          const [hx, hy] = dataToScreen(hoveredPt.x, hoveredPt.y);
          const title = String(hoveredPt.label || hoveredPt.id);
          const meta = 'X: ' + Number(hoveredPt.x).toFixed(1) + '  ·  Y: ' + Number(hoveredPt.y).toFixed(1);
          ctx.font = '700 12px system-ui, sans-serif';
          const tw1 = ctx.measureText(title).width;
          ctx.font = '500 11px system-ui, sans-serif';
          const tw2 = ctx.measureText(meta).width;
          const cardW = Math.max(tw1, tw2) + 20;
          const cardH = 42;
          let tx = hx + 14;
          let ty = hy - cardH - 10;
          if (tx + cardW > b.x0 + b.w - 6) tx = hx - cardW - 14;
          if (tx < b.x0 + 6) tx = b.x0 + 6;
          if (ty < b.y0 + 6) ty = hy + 14;
          if (ty + cardH > b.y0 + b.h - 6) ty = b.y0 + b.h - cardH - 6;
          ctx.fillStyle = theme.tipBg;
          roundRectPath(tx, ty, cardW, cardH, 7);
          ctx.fill();
          ctx.strokeStyle = theme.tipBorder;
          ctx.lineWidth = 1;
          ctx.stroke();
          ctx.textAlign = 'left';
          ctx.textBaseline = 'top';
          ctx.font = '700 12px system-ui, sans-serif';
          ctx.fillStyle = theme.tipTitle;
          ctx.fillText(title, tx + 10, ty + 8);
          ctx.font = '500 11px system-ui, sans-serif';
          ctx.fillStyle = theme.tipMeta;
          ctx.fillText(meta, tx + 10, ty + 24);
        }

        // Subtle zoom/hint HUD pill
        const hudText = cam.scale > 1.02
          ? (cam.scale.toFixed(1) + '× zoom · drag pan · dbl-click reset')
          : 'Scroll zoom · Drag pan · Hover inspect';
        ctx.font = '500 10.5px system-ui, sans-serif';
        const hudW = ctx.measureText(hudText).width + 14;
        const hudX = b.x0 + b.w - hudW - 8;
        const hudY = b.y0 + b.h - 24;
        ctx.fillStyle = theme.hudBg;
        roundRectPath(hudX, hudY, hudW, 18, 9);
        ctx.fill();
        ctx.fillStyle = theme.hudText;
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.fillText(hudText, hudX + 7, hudY + 9);

        ctx.restore();

        // Plot border & axis tick labels
        ctx.strokeStyle = theme.border;
        ctx.lineWidth = 1;
        roundRectPath(b.x0, b.y0, b.w, b.h, 8);
        ctx.stroke();

        ctx.font = '500 10.5px system-ui, sans-serif';
        ctx.fillStyle = theme.tick;
        for (let v = 0; v <= 100; v += step) {
          const [gx] = dataToScreen(v, 0);
          const [, gy] = dataToScreen(0, v);
          if (gx >= b.x0 - 2 && gx <= b.x0 + b.w + 2) {
            ctx.textAlign = 'center';
            ctx.textBaseline = 'top';
            ctx.fillText(String(v), gx, b.y0 + b.h + 6);
          }
          if (gy >= b.y0 - 2 && gy <= b.y0 + b.h + 2) {
            ctx.textAlign = 'right';
            ctx.textBaseline = 'middle';
            ctx.fillText(String(v), b.x0 - 7, gy);
          }
        }
      };

      const schedule = () => {
        if (!live || rafId) return;
        rafId = requestAnimationFrame(draw);
      };

      const choose = (idx) => {
        if (!live || !scene.points || !scene.points.length) return;
        active = (idx + scene.points.length) % scene.points.length;
        dispatchJsonEvent(getLid(), { id: scene.points[active].id });
      };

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
          scene = v || { points: [], selected: '' };
          active = Math.max(0, (scene.points || []).findIndex((p) => p.id === scene.selected));
          if (hoverIdx >= (scene.points || []).length) hoverIdx = -1;
          draw();
        },
        dispose() {
          live = false;
          if (rafId) cancelAnimationFrame(rafId);
          ro.disconnect();
          canvas.removeEventListener('keydown', onKeyDown);
          canvas.removeEventListener('wheel', onWheel);
          canvas.removeEventListener('pointerdown', onPointerDown);
          canvas.removeEventListener('pointermove', onPointerMove);
          canvas.removeEventListener('pointerup', onPointerUp);
          canvas.removeEventListener('pointercancel', onPointerUp);
          canvas.removeEventListener('pointerleave', onPointerLeave);
          canvas.removeEventListener('dblclick', onDblClick);
          canvas.removeEventListener('click', onClick);
          canvas.remove();
        },
      };
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('canvas_points', { mountAdapter });
"#;

//! Canvas host-view adapter chunk (`has_canvas`).

pub(super) const HOST_VIEW_CANVAS: &str = r#"
    if (adapter === 'canvas_points') {
      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Point plot. Use left and right arrows to select a point.');
      canvas.style.width = '100%'; canvas.style.height = '260px'; canvas.style.display = 'block'; canvas.style.cursor = 'pointer';
      el.replaceChildren(canvas);
      const ctx = canvas.getContext('2d');
      let scene = { points: [], selected: '' }, active = 0, live = true;
      const pos = (p) => [28 + Math.min(100, Math.max(0, p.x)) * (canvas.width - 56) / 100, 24 + Math.min(100, Math.max(0, p.y)) * (canvas.height - 48) / 100];
      const draw = () => {
        if (!live || !ctx) return;
        canvas.width = Math.max(200, Math.min(2048, el.clientWidth || 640)); canvas.height = 260;
        ctx.fillStyle = '#edf4ee'; ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.strokeStyle = '#d3e3d8'; ctx.lineWidth = 1;
        for (let g = 1; g < 5; g++) {
          const gx = (canvas.width * g) / 5, gy = (canvas.height * g) / 5;
          ctx.beginPath(); ctx.moveTo(gx, 0); ctx.lineTo(gx, canvas.height); ctx.stroke();
          ctx.beginPath(); ctx.moveTo(0, gy); ctx.lineTo(canvas.width, gy); ctx.stroke();
        }
        ctx.font = '600 12px system-ui, sans-serif';
        for (const p of scene.points || []) {
          const [x, y] = pos(p), sel = p.id === scene.selected;
          if (sel) { ctx.beginPath(); ctx.arc(x, y, 13, 0, Math.PI * 2); ctx.fillStyle = 'rgba(29,78,216,0.18)'; ctx.fill(); }
          ctx.beginPath(); ctx.arc(x, y, sel ? 8 : 6, 0, Math.PI * 2); ctx.fillStyle = sel ? '#1d4ed8' : '#1b5e44'; ctx.fill();
          ctx.strokeStyle = '#ffffff'; ctx.lineWidth = 2; ctx.stroke();
          const rightEdge = x > canvas.width - 135;
          ctx.textAlign = rightEdge ? 'right' : 'left';
          ctx.fillStyle = '#162620'; ctx.fillText(p.label, rightEdge ? x - 12 : x + 12, y + 4);
        }
      };
      const choose = (idx) => {
        if (!live || !scene.points || !scene.points.length) return;
        active = (idx + scene.points.length) % scene.points.length;
        dispatchJsonEvent(getLid(), { id: scene.points[active].id });
      };
      canvas.addEventListener('keydown', (e) => {
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { e.preventDefault(); stats.syncPreventCount += 1; choose(active + (e.key === 'ArrowRight' ? 1 : -1)); }
        else if (e.key === 'Enter') choose(active);
      });
      canvas.addEventListener('click', (e) => {
        const rect = canvas.getBoundingClientRect(), x = (e.clientX - rect.left) * canvas.width / rect.width, y = (e.clientY - rect.top) * canvas.height / rect.height;
        let nearest = -1, dist = Infinity;
        (scene.points || []).forEach((p, i) => { const [px, py] = pos(p), d = (x - px) ** 2 + (y - py) ** 2; if (d < dist) { dist = d; nearest = i; } });
        if (nearest >= 0) choose(nearest);
      });
      const ro = new ResizeObserver(draw); ro.observe(el);
      return {
        update(v) { scene = v || { points: [], selected: '' }; active = Math.max(0, (scene.points || []).findIndex((p) => p.id === scene.selected)); draw(); },
        dispose() { live = false; ro.disconnect(); canvas.remove(); },
      };
    }
"#;

//! Standalone lazy ES module Force-Directed Graph host-view adapter
//! (`adapters/force-graph.mjs`, gated by `has_force_graph`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, owned Canvas 2D rendering with Velocity-Verlet physics,
//! pointer drag-to-pin, double-click unpin, cursor-centered wheel zoom, canvas
//! pan, hover inspection, and keyboard navigation.

pub(super) const ADAPTER_MODULE_JS: &str = r#"// Wodget lazy host-view adapter: force_graph (OP_SYNC_HOST opaque container).
export function mountAdapter(el, hostCtx) {
      const { getLid, dispatchJsonEvent, stats } = hostCtx;
      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.className = 'wodget-force-graph-canvas';
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Interactive force-directed graph. Drag nodes to pin, scroll to zoom, drag background to pan, or use arrow keys to select nodes.');
      canvas.style.width = '100%';
      canvas.style.height = '100%';
      canvas.style.minHeight = '540px';
      canvas.style.display = 'block';
      canvas.style.cursor = 'grab';
      canvas.style.touchAction = 'none';
      el.replaceChildren(canvas);
      const ctx = canvas.getContext('2d');

      const PALETTE = {
        core: '#2563eb',
        edge: '#0d9488',
        data: '#d97706',
        security: '#dc2626',
        ai: '#7c3aed',
        compute: '#0284c7',
        storage: '#059669',
        research: '#4f46e5',
        systems: '#0891b2',
        product: '#ea580c',
        ops: '#be123c',
        default: '#334155',
      };
      const groupColor = (g) => {
        const key = String(g || '').toLowerCase();
        if (PALETTE[key]) return PALETTE[key];
        const keys = ['core', 'edge', 'data', 'security', 'ai', 'compute', 'storage', 'product'];
        let h = 0;
        for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) | 0;
        return PALETTE[keys[Math.abs(h) % keys.length]];
      };

      let scene = {
        nodes: [], links: [], selected_node: '', selected_link: '',
        charge: -340, link_distance: 105, gravity: 0.045, collision: 10,
        show_labels: true, show_arrows: true, paused: false, command: '', command_seq: 0,
      };
      let simNodes = [];
      let nodeMap = new Map();
      let simLinks = [];
      let degreeMap = new Map();
      let live = true;
      let alpha = 0.9;
      let rafId = 0;
      let lastCmdSeq = -1;
      let activeIdx = 0;
      let width = 880, height = 560, dpr = 1;
      let cam = { tx: 440, ty: 280, scale: 1 };
      let initializedCam = false;

      let hoverNode = null;
      let hoverLink = null;
      let pointerPos = { x: 0, y: 0 };
      let dragState = null;

      const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
      const screenToWorld = (sx, sy) => ({
        x: (sx - cam.tx) / cam.scale,
        y: (sy - cam.ty) / cam.scale,
      });

      const syncTelemetry = () => {
        let pinnedCount = 0;
        for (const n of simNodes) if (n.pinned) pinnedCount++;
        canvas.dataset.nodes = String(simNodes.length);
        canvas.dataset.links = String(simLinks.length);
        canvas.dataset.pinned = String(pinnedCount);
        canvas.dataset.zoom = String(Math.round(cam.scale * 100));
        canvas.dataset.tx = String(Math.round(cam.tx));
        canvas.dataset.ty = String(Math.round(cam.ty));
        canvas.dataset.alpha = alpha.toFixed(3);
      };

      const resize = () => {
        if (!live) return;
        const rect = el.getBoundingClientRect();
        const nextW = Math.max(320, Math.min(2400, Math.round(rect.width || el.clientWidth || 880)));
        const nextH = Math.max(420, Math.min(1400, Math.round(rect.height || el.clientHeight || 560)));
        dpr = Math.min(2, window.devicePixelRatio || 1);
        if (!initializedCam) {
          cam.tx = nextW / 2;
          cam.ty = nextH / 2;
          initializedCam = true;
        } else if (nextW !== width || nextH !== height) {
          cam.tx += (nextW - width) / 2;
          cam.ty += (nextH - height) / 2;
        }
        width = nextW;
        height = nextH;
        canvas.width = Math.round(width * dpr);
        canvas.height = Math.round(height * dpr);
        schedule();
      };

      const fitView = () => {
        if (!simNodes.length) {
          cam = { tx: width / 2, ty: height / 2, scale: 1 };
          schedule();
          return;
        }
        let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
        for (const n of simNodes) {
          const pad = (n.radius || 14) + 26;
          if (n.x - pad < minX) minX = n.x - pad;
          if (n.x + pad > maxX) maxX = n.x + pad;
          if (n.y - pad < minY) minY = n.y - pad;
          if (n.y + pad > maxY) maxY = n.y + pad;
        }
        const bw = Math.max(240, maxX - minX);
        const bh = Math.max(200, maxY - minY);
        const scale = clamp(Math.min((width - 96) / bw, (height - 104) / bh), 0.38, 1.18);
        cam.scale = scale;
        cam.tx = width / 2 - ((minX + maxX) / 2) * scale;
        cam.ty = height / 2 - ((minY + maxY) / 2) * scale;
        schedule();
      };

      const zoomAt = (factor, sx, sy) => {
        const before = screenToWorld(sx, sy);
        cam.scale = clamp(cam.scale * factor, 0.3, 3.5);
        cam.tx = sx - before.x * cam.scale;
        cam.ty = sy - before.y * cam.scale;
        schedule();
      };

      const linkControlPoint = (l) => {
        const a = l.a, b = l.b;
        const mx = (a.x + b.x) / 2, my = (a.y + b.y) / 2;
        const dx = b.x - a.x, dy = b.y - a.y;
        const dist = Math.hypot(dx, dy) || 1;
        const curve = Math.min(28, dist * 0.11) * (l.curveSign || 1);
        return { cx: mx - (dy / dist) * curve, cy: my + (dx / dist) * curve };
      };

      const stepPhysics = () => {
        const nCount = simNodes.length;
        if (!nCount) return;
        const charge = clamp(Number(scene.charge) || -340, -1400, -30);
        const linkDist = clamp(Number(scene.link_distance) || 105, 35, 280);
        const gravity = clamp(Number(scene.gravity) || 0.045, 0.005, 0.25);
        const colPad = clamp(Number(scene.collision) || 10, 0, 48);

        // 1. Many-body repulsion + collision separation
        for (let i = 0; i < nCount; i++) {
          const a = simNodes[i];
          for (let j = i + 1; j < nCount; j++) {
            const b = simNodes[j];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let distSq = dx * dx + dy * dy;
            if (distSq < 0.25) {
              dx = ((i % 7) - 3) * 0.4 + 0.17;
              dy = ((j % 5) - 2) * 0.4 - 0.13;
              distSq = dx * dx + dy * dy;
            }
            const dist = Math.sqrt(distSq);
            const force = (charge * 26 * alpha) / (distSq + 420);
            const fx = (dx / dist) * force;
            const fy = (dy / dist) * force;
            if (!a.pinned) { a.vx += fx; a.vy += fy; }
            if (!b.pinned) { b.vx -= fx; b.vy -= fy; }

            const minDist = (a.radius || 14) + (b.radius || 14) + colPad + 16;
            if (dist < minDist) {
              const push = ((minDist - dist) / dist) * 0.65;
              const px = dx * push, py = dy * push;
              if (!a.pinned && !b.pinned) {
                a.x -= px * 0.5; a.y -= py * 0.5;
                b.x += px * 0.5; b.y += py * 0.5;
              } else if (!a.pinned) {
                a.x -= px; a.y -= py;
              } else if (!b.pinned) {
                b.x += px; b.y += py;
              }
            }
          }
        }

        // 2. Spring link forces
        for (const l of simLinks) {
          const a = l.a, b = l.b;
          const dx = b.x - a.x, dy = b.y - a.y;
          const dist = Math.hypot(dx, dy) || 0.001;
          const wBoost = 1 + Math.min(0.45, (Number(l.weight) || 1) * 0.025);
          const stretch = (dist - linkDist) * 0.022 * wBoost * alpha;
          const fx = (dx / dist) * stretch;
          const fy = (dy / dist) * stretch;
          if (!a.pinned) { a.vx += fx; a.vy += fy; }
          if (!b.pinned) { b.vx -= fx; b.vy -= fy; }
        }

        // 3. Center gravity + damped Verlet integration
        for (const n of simNodes) {
          if (n.pinned) { n.vx = 0; n.vy = 0; continue; }
          n.vx += (-n.x) * (gravity * 0.35) * alpha;
          n.vy += (-n.y) * (gravity * 0.35) * alpha;
          n.vx *= 0.78;
          n.vy *= 0.78;
          n.vx = clamp(n.vx, -24, 24);
          n.vy = clamp(n.vy, -24, 24);
          n.x += n.vx;
          n.y += n.vy;
        }
      };

      const draw = () => {
        if (!live || !ctx) return;
        ctx.save();
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        // Background
        ctx.fillStyle = '#f8fafc';
        ctx.fillRect(0, 0, width, height);

        // Subtle world-aligned architectural dot grid
        const gridStep = 36 * cam.scale;
        if (gridStep >= 14) {
          ctx.fillStyle = '#cbd5e1';
          const ox = ((cam.tx % gridStep) + gridStep) % gridStep;
          const oy = ((cam.ty % gridStep) + gridStep) % gridStep;
          for (let gx = ox; gx < width; gx += gridStep) {
            for (let gy = oy; gy < height; gy += gridStep) {
              ctx.fillRect(gx - 0.75, gy - 0.75, 1.5, 1.5);
            }
          }
        }

        // Hover neighborhood set
        let hoverNeighbors = null;
        if (hoverNode) {
          hoverNeighbors = new Set([hoverNode.id]);
          for (const l of simLinks) {
            if (l.a.id === hoverNode.id) hoverNeighbors.add(l.b.id);
            else if (l.b.id === hoverNode.id) hoverNeighbors.add(l.a.id);
          }
        }

        // World transform
        ctx.save();
        ctx.translate(cam.tx, cam.ty);
        ctx.scale(cam.scale, cam.scale);

        // Draw links
        for (const l of simLinks) {
          const isHoverEdge = hoverLink && hoverLink.id === l.id;
          const isHoverIncident = hoverNode && (l.a.id === hoverNode.id || l.b.id === hoverNode.id);
          const isSel = l.id === scene.selected_link;
          const isDim = (hoverNode && !isHoverIncident) || (hoverLink && !isHoverEdge) || (l.dimmed && !isHoverIncident && !isSel);
          const isHi = isHoverEdge || isHoverIncident || isSel || l.highlighted;

          const { cx, cy } = linkControlPoint(l);
          ctx.beginPath();
          ctx.moveTo(l.a.x, l.a.y);
          ctx.quadraticCurveTo(cx, cy, l.b.x, l.b.y);

          const baseW = clamp(1.1 + Math.sqrt(Math.max(1, Number(l.weight) || 1)) * 0.55, 1.1, 5.2);
          ctx.lineWidth = isHi ? Math.max(2.4, baseW + 0.9) : baseW;
          if (isSel || isHoverEdge) {
            ctx.strokeStyle = '#0f172a';
            ctx.globalAlpha = 0.95;
          } else if (isHi) {
            ctx.strokeStyle = groupColor(l.a.group);
            ctx.globalAlpha = 0.82;
          } else if (isDim) {
            ctx.strokeStyle = '#94a3b8';
            ctx.globalAlpha = 0.14;
          } else {
            ctx.strokeStyle = '#94a3b8';
            ctx.globalAlpha = 0.48;
          }
          ctx.stroke();

          // Optional directional arrowhead near target node perimeter
          if (scene.show_arrows && !isDim) {
            const tx = l.b.x - cx, ty = l.b.y - cy;
            const tLen = Math.hypot(tx, ty) || 1;
            const ux = tx / tLen, uy = ty / tLen;
            const tipX = l.b.x - ux * ((l.b.radius || 14) + 3);
            const tipY = l.b.y - uy * ((l.b.radius || 14) + 3);
            const sz = isHi ? 7.5 : 5.5;
            ctx.beginPath();
            ctx.moveTo(tipX, tipY);
            ctx.lineTo(tipX - ux * sz - uy * sz * 0.55, tipY - uy * sz + ux * sz * 0.55);
            ctx.lineTo(tipX - ux * sz + uy * sz * 0.55, tipY - uy * sz - ux * sz * 0.55);
            ctx.closePath();
            ctx.fillStyle = ctx.strokeStyle;
            ctx.fill();
          }
        }
        ctx.globalAlpha = 1;

        // Draw nodes
        for (const n of simNodes) {
          const isSel = n.id === scene.selected_node;
          const isHover = hoverNode && hoverNode.id === n.id;
          const isHoverNb = hoverNeighbors && hoverNeighbors.has(n.id);
          const isDim = (hoverNode && !isHoverNb) || (hoverLink && hoverLink.a.id !== n.id && hoverLink.b.id !== n.id) || (n.dimmed && !isHover && !isSel && !isHoverNb);
          const col = groupColor(n.group);
          const r = clamp(Number(n.radius) || 14, 7, 34);

          ctx.globalAlpha = isDim ? 0.18 : 1;

          // Selection / highlight glow halo
          if (isSel || isHover || n.highlighted) {
            ctx.beginPath();
            ctx.arc(n.x, n.y, r + (isSel ? 8 : 6), 0, Math.PI * 2);
            ctx.fillStyle = col;
            ctx.globalAlpha = isSel ? 0.24 : 0.16;
            ctx.fill();
            ctx.globalAlpha = isDim ? 0.18 : 1;
          }

          // Node fill circle
          ctx.beginPath();
          ctx.arc(n.x, n.y, r, 0, Math.PI * 2);
          ctx.fillStyle = col;
          ctx.fill();

          // Outer ring
          ctx.lineWidth = isSel ? 3.2 : (n.pinned ? 2.6 : 1.8);
          ctx.strokeStyle = isSel ? '#0f172a' : (n.pinned ? '#f59e0b' : '#ffffff');
          ctx.stroke();

          // Pin badge dot on top-right when pinned
          if (n.pinned && !isDim) {
            ctx.beginPath();
            ctx.arc(n.x + r * 0.72, n.y - r * 0.72, 4.2, 0, Math.PI * 2);
            ctx.fillStyle = '#f59e0b';
            ctx.fill();
            ctx.lineWidth = 1.5;
            ctx.strokeStyle = '#ffffff';
            ctx.stroke();
          }

          // Node label (shown when enabled or highlighted/zoomed)
          if ((scene.show_labels && (cam.scale >= 0.78 || r >= 18 || isSel || isHover || n.highlighted)) || isSel || isHover) {
            const label = String(n.label || n.id);
            ctx.font = (isSel || isHover ? '700 ' : '600 ') + '10.5px Inter, system-ui, sans-serif';
            ctx.textAlign = 'center';
            ctx.textBaseline = 'top';
            const ly = n.y + r + 4;
            const tw = ctx.measureText(label).width;
            ctx.fillStyle = 'rgba(248, 250, 252, 0.88)';
            ctx.fillRect(n.x - tw / 2 - 3.5, ly - 1, tw + 7, 13.5);
            ctx.fillStyle = isSel ? '#0f172a' : '#1e293b';
            ctx.fillText(label, n.x, ly);
          }
        }
        ctx.globalAlpha = 1;
        ctx.restore();

        // Bottom-left floating HUD strip
        let pinnedCount = 0;
        for (const n of simNodes) if (n.pinned) pinnedCount++;
        const simLabel = scene.paused ? 'Paused' : (alpha > 0.015 ? 'Simulating' : 'Settled');
        const hudText = Math.round(cam.scale * 100) + '% · ' + simLabel + ' · ' + simNodes.length + ' nodes · ' + simLinks.length + ' links' + (pinnedCount ? ' · ' + pinnedCount + ' pinned' : '') + '  |  Drag node to pin · Dbl-click unpin · Scroll zoom · Drag bg pan';
        ctx.font = '500 11.5px Inter, system-ui, sans-serif';
        const hudW = Math.min(width - 24, ctx.measureText(hudText).width + 22);
        ctx.fillStyle = 'rgba(15, 23, 42, 0.86)';
        ctx.fillRect(12, height - 34, hudW, 24);
        ctx.fillStyle = '#f8fafc';
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.fillText(hudText, 22, height - 22, width - 44);

        // Hover floating tooltip card
        if (hoverNode || hoverLink) {
          const title = hoverNode ? hoverNode.label : (hoverLink.label || (hoverLink.a.label + ' -> ' + hoverLink.b.label));
          const sub = hoverNode
            ? ('Group: ' + hoverNode.group + ' · Degree: ' + (degreeMap.get(hoverNode.id) || 0) + ' · Weight: ' + hoverNode.weight + (hoverNode.pinned ? ' · Pinned (dbl-click to release)' : ' · Drag to pin'))
            : (hoverLink.a.label + ' -> ' + hoverLink.b.label + ' · Weight: ' + hoverLink.weight + ' · Click to inspect');
          ctx.font = '700 12.5px Inter, system-ui, sans-serif';
          const w1 = ctx.measureText(title).width;
          ctx.font = '500 11px Inter, system-ui, sans-serif';
          const w2 = ctx.measureText(sub).width;
          const bw = Math.min(width - 24, Math.max(w1, w2) + 24);
          const bh = 46;
          const bx = clamp(pointerPos.x + 14, 12, width - bw - 12);
          const by = clamp(pointerPos.y - bh - 12, 12, height - bh - 44);
          ctx.fillStyle = 'rgba(15, 23, 42, 0.94)';
          ctx.fillRect(bx, by, bw, bh);
          ctx.strokeStyle = hoverNode ? groupColor(hoverNode.group) : '#38bdf8';
          ctx.lineWidth = 1.5;
          ctx.strokeRect(bx, by, bw, bh);
          ctx.textAlign = 'left';
          ctx.textBaseline = 'top';
          ctx.font = '700 12.5px Inter, system-ui, sans-serif';
          ctx.fillStyle = '#ffffff';
          ctx.fillText(title, bx + 12, by + 8, bw - 24);
          ctx.font = '500 11px Inter, system-ui, sans-serif';
          ctx.fillStyle = '#cbd5e1';
          ctx.fillText(sub, bx + 12, by + 26, bw - 24);
        }

        ctx.restore();
        syncTelemetry();
      };

      const frame = () => {
        rafId = 0;
        if (!live) return;
        if (!scene.paused && alpha > 0.004) {
          stepPhysics();
          if (!dragState || dragState.mode !== 'node') {
            alpha *= 0.982;
          }
        }
        draw();
        if (!scene.paused && (alpha > 0.004 || (dragState && dragState.mode === 'node'))) {
          rafId = requestAnimationFrame(frame);
        }
      };

      const schedule = () => {
        if (!live) return;
        if (!rafId) rafId = requestAnimationFrame(frame);
      };

      const hitTestNode = (sx, sy) => {
        const w = screenToWorld(sx, sy);
        for (let i = simNodes.length - 1; i >= 0; i--) {
          const n = simNodes[i];
          const r = clamp(Number(n.radius) || 14, 7, 34) + 5 / cam.scale;
          const dx = w.x - n.x, dy = w.y - n.y;
          if (dx * dx + dy * dy <= r * r) return n;
        }
        return null;
      };

      const hitTestLink = (sx, sy) => {
        const w = screenToWorld(sx, sy);
        const tol = 8 / cam.scale;
        let best = null, bestDist = tol;
        for (const l of simLinks) {
          const { cx, cy } = linkControlPoint(l);
          // Sample 8 points along quadratic Bezier for fast exact hit test
          for (let s = 1; s < 8; s++) {
            const t = s / 8, mt = 1 - t;
            const px = mt * mt * l.a.x + 2 * mt * t * cx + t * t * l.b.x;
            const py = mt * mt * l.a.y + 2 * mt * t * cy + t * t * l.b.y;
            const d = Math.hypot(w.x - px, w.y - py);
            if (d < bestDist) { bestDist = d; best = l; }
          }
        }
        return best;
      };

      const emitEvent = (payload) => {
        if (!live) return;
        dispatchJsonEvent(getLid(), payload);
      };

      const localXY = (e) => {
        const rect = canvas.getBoundingClientRect();
        return { x: e.clientX - rect.left, y: e.clientY - rect.top };
      };

      const onPointerDown = (e) => {
        if (e.button !== 0) return;
        canvas.focus({ preventScroll: true });
        const pt = localXY(e);
        pointerPos = pt;
        const hit = hitTestNode(pt.x, pt.y);
        if (hit) {
          dragState = {
            mode: 'node', node: hit, startX: pt.x, startY: pt.y, moved: false,
            wasPinned: !!hit.pinned, pointerId: e.pointerId,
          };
          hit.pinned = true;
          alpha = Math.max(alpha, 0.45);
          canvas.style.cursor = 'grabbing';
        } else {
          dragState = {
            mode: 'pan', startX: pt.x, startY: pt.y,
            camTx: cam.tx, camTy: cam.ty, moved: false, pointerId: e.pointerId,
          };
          canvas.style.cursor = 'grabbing';
        }
        try { canvas.setPointerCapture(e.pointerId); } catch {}
        schedule();
      };

      const onPointerMove = (e) => {
        const pt = localXY(e);
        pointerPos = pt;
        if (dragState) {
          const dist = Math.hypot(pt.x - dragState.startX, pt.y - dragState.startY);
          if (dist > 4) dragState.moved = true;
          if (dragState.mode === 'node') {
            const w = screenToWorld(pt.x, pt.y);
            dragState.node.x = w.x;
            dragState.node.y = w.y;
            dragState.node.vx = 0;
            dragState.node.vy = 0;
            alpha = Math.max(alpha, 0.4);
          } else if (dragState.mode === 'pan') {
            cam.tx = dragState.camTx + (pt.x - dragState.startX);
            cam.ty = dragState.camTy + (pt.y - dragState.startY);
          }
          schedule();
          return;
        }
        const hn = hitTestNode(pt.x, pt.y);
        const hl = hn ? null : hitTestLink(pt.x, pt.y);
        if (hn !== hoverNode || hl !== hoverLink) {
          hoverNode = hn;
          hoverLink = hl;
          canvas.style.cursor = (hn || hl) ? 'pointer' : 'grab';
          schedule();
        } else if (hn || hl) {
          schedule();
        }
      };

      const onPointerUp = (e) => {
        if (!dragState) return;
        const ds = dragState;
        dragState = null;
        try { canvas.releasePointerCapture(ds.pointerId); } catch {}
        const pt = localXY(e);
        if (ds.mode === 'node') {
          if (ds.moved) {
            ds.node.pinned = true;
            emitEvent({
              kind: 'pin_node', node_id: ds.node.id, link_id: '',
              x: Math.round(ds.node.x), y: Math.round(ds.node.y), pinned: true,
            });
          } else {
            ds.node.pinned = ds.wasPinned;
            activeIdx = Math.max(0, simNodes.indexOf(ds.node));
            emitEvent({
              kind: 'select_node', node_id: ds.node.id, link_id: '',
              x: Math.round(ds.node.x), y: Math.round(ds.node.y), pinned: !!ds.node.pinned,
            });
          }
        } else if (!ds.moved) {
          const hl = hitTestLink(pt.x, pt.y);
          if (hl) {
            emitEvent({
              kind: 'select_link', node_id: '', link_id: hl.id, x: 0, y: 0, pinned: false,
            });
          } else {
            emitEvent({
              kind: 'clear', node_id: '', link_id: '', x: 0, y: 0, pinned: false,
            });
          }
        }
        canvas.style.cursor = hitTestNode(pt.x, pt.y) ? 'pointer' : 'grab';
        schedule();
      };

      const onDblClick = (e) => {
        const pt = localXY(e);
        const hit = hitTestNode(pt.x, pt.y);
        if (hit) {
          hit.pinned = false;
          alpha = Math.max(alpha, 0.78);
          emitEvent({
            kind: 'unpin_node', node_id: hit.id, link_id: '',
            x: Math.round(hit.x), y: Math.round(hit.y), pinned: false,
          });
          schedule();
        } else {
          fitView();
        }
      };

      const onWheel = (e) => {
        e.preventDefault();
        stats.syncPreventCount += 1;
        const pt = localXY(e);
        const factor = e.deltaY < 0 ? 1.14 : 1 / 1.14;
        zoomAt(factor, pt.x, pt.y);
      };

      const onPointerLeave = () => {
        if (!dragState && (hoverNode || hoverLink)) {
          hoverNode = null;
          hoverLink = null;
          schedule();
        }
      };

      const onKeyDown = (e) => {
        if (!simNodes.length) return;
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          activeIdx = (activeIdx + (e.key === 'ArrowRight' ? 1 : -1) + simNodes.length) % simNodes.length;
          const n = simNodes[activeIdx];
          emitEvent({
            kind: 'select_node', node_id: n.id, link_id: '',
            x: Math.round(n.x), y: Math.round(n.y), pinned: !!n.pinned,
          });
        } else if (e.key === 'Enter') {
          const n = simNodes[activeIdx];
          if (n) emitEvent({ kind: 'select_node', node_id: n.id, link_id: '', x: Math.round(n.x), y: Math.round(n.y), pinned: !!n.pinned });
        } else if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          zoomAt(1.18, width / 2, height / 2);
        } else if (e.key === '-') {
          e.preventDefault();
          zoomAt(1 / 1.18, width / 2, height / 2);
        } else if (e.key === '0') {
          e.preventDefault();
          fitView();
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
          const prev = scene;
          scene = next || scene;
          const prevMap = nodeMap;
          const nextNodes = [];
          const nextMap = new Map();
          let topologyChanged = (scene.nodes || []).length !== simNodes.length;

          for (let i = 0; i < (scene.nodes || []).length; i++) {
            const raw = scene.nodes[i];
            const existing = prevMap.get(raw.id);
            if (!existing) topologyChanged = true;
            const angle = (i / Math.max(1, (scene.nodes || []).length)) * Math.PI * 2;
            const node = existing ? {
              ...existing,
              label: raw.label,
              group: raw.group,
              radius: raw.radius,
              weight: raw.weight,
              highlighted: !!raw.highlighted,
              dimmed: !!raw.dimmed,
              pinned: !!raw.pinned,
            } : {
              id: raw.id,
              label: raw.label,
              group: raw.group,
              radius: raw.radius,
              weight: raw.weight,
              x: Number.isFinite(raw.x) && (raw.x !== 0 || raw.y !== 0) ? raw.x : Math.cos(angle) * 180,
              y: Number.isFinite(raw.y) && (raw.x !== 0 || raw.y !== 0) ? raw.y : Math.sin(angle) * 140,
              vx: 0,
              vy: 0,
              pinned: !!raw.pinned,
              highlighted: !!raw.highlighted,
              dimmed: !!raw.dimmed,
            };
            // Honor explicit actor-supplied pin coordinates when transitioning into pinned state
            if (existing && raw.pinned && !existing.pinned && (raw.x !== 0 || raw.y !== 0)) {
              node.x = raw.x;
              node.y = raw.y;
            }
            nextNodes.push(node);
            nextMap.set(node.id, node);
          }

          simNodes = nextNodes;
          nodeMap = nextMap;
          degreeMap = new Map();
          const pairCounts = new Map();
          const nextLinks = [];
          for (const raw of (scene.links || [])) {
            const a = nodeMap.get(raw.source);
            const b = nodeMap.get(raw.target);
            if (!a || !b || a === b) continue;
            const key = a.id < b.id ? (a.id + '|' + b.id) : (b.id + '|' + a.id);
            const seen = pairCounts.get(key) || 0;
            pairCounts.set(key, seen + 1);
            nextLinks.push({
              id: raw.id, a, b,
              weight: raw.weight,
              label: raw.label,
              highlighted: !!raw.highlighted,
              dimmed: !!raw.dimmed,
              curveSign: seen % 2 === 0 ? 1 : -1,
            });
            degreeMap.set(a.id, (degreeMap.get(a.id) || 0) + 1);
            degreeMap.set(b.id, (degreeMap.get(b.id) || 0) + 1);
          }
          if (nextLinks.length !== simLinks.length) topologyChanged = true;
          simLinks = nextLinks;

          const physicsChanged =
            prev.charge !== scene.charge ||
            prev.link_distance !== scene.link_distance ||
            prev.gravity !== scene.gravity ||
            prev.collision !== scene.collision;

          if (topologyChanged) {
            alpha = 0.95;
            // Warm-start 90 deterministic ticks synchronously so first paint is spacious & balanced
            if (!scene.paused) {
              for (let k = 0; k < 90; k++) { stepPhysics(); alpha *= 0.985; }
            }
            fitView();
          } else if (physicsChanged) {
            alpha = Math.max(alpha, 0.72);
          }

          const cmdSeq = Number(scene.command_seq) || 0;
          if (cmdSeq !== lastCmdSeq && scene.command) {
            lastCmdSeq = cmdSeq;
            const cmd = String(scene.command);
            if (cmd === 'reheat') {
              alpha = 0.95;
            } else if (cmd === 'fit') {
              fitView();
            } else if (cmd === 'zoom_in') {
              zoomAt(1.25, width / 2, height / 2);
            } else if (cmd === 'zoom_out') {
              zoomAt(1 / 1.25, width / 2, height / 2);
            } else if (cmd === 'unpin_all') {
              for (const n of simNodes) n.pinned = false;
              alpha = 0.88;
            } else if (cmd.startsWith('focus:')) {
              const target = nodeMap.get(cmd.slice(6));
              if (target) {
                cam.scale = Math.max(cam.scale, 1.35);
                cam.tx = width / 2 - target.x * cam.scale;
                cam.ty = height / 2 - target.y * cam.scale;
              }
            }
          }

          if (scene.selected_node) {
            const idx = simNodes.findIndex((n) => n.id === scene.selected_node);
            if (idx >= 0) activeIdx = idx;
          }
          schedule();
        },
        dispose() {
          live = false;
          if (rafId) cancelAnimationFrame(rafId);
          ro.disconnect();
          canvas.removeEventListener('pointerdown', onPointerDown);
          canvas.removeEventListener('pointermove', onPointerMove);
          canvas.removeEventListener('pointerup', onPointerUp);
          canvas.removeEventListener('pointercancel', onPointerUp);
          canvas.removeEventListener('pointerleave', onPointerLeave);
          canvas.removeEventListener('dblclick', onDblClick);
          canvas.removeEventListener('wheel', onWheel);
          canvas.removeEventListener('keydown', onKeyDown);
          canvas.remove();
        },
      };
}
const __wReg = globalThis[Symbol.for('wodget.lazyAdapterRegister.v1')];
if (typeof __wReg === 'function') __wReg('force_graph', { mountAdapter });
"#;

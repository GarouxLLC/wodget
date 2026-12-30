// Wodget lazy host-view adapter: canvas_board (OP_SYNC_HOST opaque container).
export function mountAdapter(el, hostCtx) {
      const { getLid, dispatchJsonEvent, recordError, stats } = hostCtx;
      const wrap = document.createElement('div');
      wrap.className = 'wodget-canvas-board-wrap';
      wrap.style.position = 'relative';
      wrap.style.width = '100%';
      wrap.style.height = '100%';
      wrap.style.minHeight = '460px';
      wrap.style.overflow = 'hidden';

      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.className = 'wodget-canvas-board';
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Interactive whiteboard canvas. Drag notes to move, drag selection corners to resize, double-click any box, title, or arrow to edit text directly in place, double-click empty space to add a sticky note, scroll to zoom, or press Delete to remove.');
      canvas.style.width = '100%';
      canvas.style.height = '100%';
      canvas.style.minHeight = '460px';
      canvas.style.display = 'block';
      canvas.style.cursor = 'grab';
      canvas.style.touchAction = 'none';
      wrap.append(canvas);
      el.replaceChildren(wrap);
      const ctx = canvas.getContext('2d');

      const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
      const isDark = () => !!(window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
      const safeColor = (c, fb) => (typeof c === 'string' && /^#[0-9a-fA-F]{3,8}$/.test(c)) ? c : fb;
      const GRID = 20;

      let scene = {
        nodes: [],
        edges: [],
        selected_id: '',
        selected_edge_id: '',
        tool: 'select',
        snap_grid: true,
        show_grid: true,
        command: '',
        command_seq: 0,
      };
      let live = true;
      let width = 880, height = 480, dpr = 1;
      let cam = { tx: 60, ty: 60, scale: 1 };
      let initializedCam = false;
      let lastCmdSeq = -1;
      let activeIdx = 0;
      let rafId = 0;
      let hoverId = '';
      let hoverEdgeId = '';
      let hoverHandle = null;
      let drag = null;
      let pinch = null;
      const activePointers = new Map();
      let activeEditor = null;
      let localRect = new Map();
      let nodeBodyTop = new Map();

      const worldToScreen = (wx, wy) => [wx * cam.scale + cam.tx, wy * cam.scale + cam.ty];
      const screenToWorld = (sx, sy) => [(sx - cam.tx) / cam.scale, (sy - cam.ty) / cam.scale];
      const snapVal = (v) => scene.snap_grid ? Math.round(v / GRID) * GRID : Math.round(v);

      const nodeRect = (n) => {
        const o = localRect.get(n.id);
        return o ? o : { x: n.x, y: n.y, w: n.w, h: n.h };
      };

      const isEditingTitle = (id) => !!(activeEditor && activeEditor.eventKind === 'edit_node_title' && activeEditor.nodeId === id);
      const isEditingBody = (id) => !!(activeEditor && activeEditor.eventKind === 'edit_node_body' && activeEditor.nodeId === id);
      const isEditingEdge = (id) => !!(activeEditor && activeEditor.eventKind === 'edit_edge_label' && activeEditor.edgeId === id);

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

      const wrapText = (text, maxW, maxLines) => {
        const raw = String(text || '').trim();
        if (!raw) return [];
        const words = raw.split(/\s+/);
        const lines = [];
        let line = '';
        for (const word of words) {
          const test = line ? (line + ' ' + word) : word;
          if (ctx.measureText(test).width <= maxW || !line) {
            line = test;
          } else {
            lines.push(line);
            line = word;
            if (lines.length >= maxLines) break;
          }
        }
        if (line && lines.length < maxLines) lines.push(line);
        if (lines.length === maxLines && words.length > 1) {
          const last = lines[maxLines - 1];
          if (ctx.measureText(last).width > maxW) {
            lines[maxLines - 1] = last.slice(0, Math.max(1, last.length - 3)) + '…';
          }
        }
        return lines;
      };

      const rectAnchor = (ax, ay, aw, ah, bx, by) => {
        const cx = ax + aw / 2, cy = ay + ah / 2;
        const dx = bx - cx, dy = by - cy;
        if (Math.abs(dx) < 0.001 && Math.abs(dy) < 0.001) return [cx, cy];
        const hw = aw / 2 + 2, hh = ah / 2 + 2;
        const sx = Math.abs(dx) > 0.001 ? hw / Math.abs(dx) : Infinity;
        const sy = Math.abs(dy) > 0.001 ? hh / Math.abs(dy) : Infinity;
        const t = Math.min(sx, sy);
        return [cx + dx * t, cy + dy * t];
      };

      const edgeGeometry = (edge, byId) => {
        const a = byId.get(edge.from_id);
        const b = byId.get(edge.to_id);
        if (!a || !b) return null;
        const ar = nodeRect(a);
        const br = nodeRect(b);
        const [x1, y1] = rectAnchor(ar.x, ar.y, ar.w, ar.h, br.x + br.w / 2, br.y + br.h / 2);
        const [x2, y2] = rectAnchor(br.x, br.y, br.w, br.h, ar.x + ar.w / 2, ar.y + ar.h / 2);
        const dx = x2 - x1, dy = y2 - y1;
        const dist = Math.hypot(dx, dy);
        if (dist < 4) return null;
        const bend = Math.min(48, dist * 0.18);
        const mx = (x1 + x2) / 2, my = (y1 + y2) / 2;
        const cx = mx + (-dy / dist) * bend * 0.28;
        const cy = my + (dx / dist) * bend * 0.28;
        const lx = 0.25 * x1 + 0.5 * cx + 0.25 * x2;
        const ly = 0.25 * y1 + 0.5 * cy + 0.25 * y2;
        return { x1, y1, x2, y2, cx, cy, lx, ly };
      };

      const drawCornerHandles = (r, nodeId) => {
        const corners = [
          ['nw', r.x, r.y],
          ['ne', r.x + r.w, r.y],
          ['sw', r.x, r.y + r.h],
          ['se', r.x + r.w, r.y + r.h],
        ];
        const activeCorner = (drag && drag.mode === 'resize' && drag.node.id === nodeId)
          ? drag.corner
          : (hoverHandle && hoverHandle.node.id === nodeId ? hoverHandle.corner : '');
        for (const [key, cx, cy] of corners) {
          const hot = key === activeCorner;
          ctx.fillStyle = hot ? '#2563eb' : '#ffffff';
          ctx.strokeStyle = '#2563eb';
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.arc(cx, cy, hot ? 5.5 : 4.2, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }
      };

      const hitTestHandle = (sx, sy) => {
        if (!scene.selected_id || scene.tool === 'pan' || scene.tool === 'sticky' || scene.tool === 'connect') return null;
        const n = (scene.nodes || []).find((nd) => nd.id === scene.selected_id);
        if (!n) return null;
        const r = nodeRect(n);
        const corners = [
          ['nw', r.x, r.y],
          ['ne', r.x + r.w, r.y],
          ['sw', r.x, r.y + r.h],
          ['se', r.x + r.w, r.y + r.h],
        ];
        for (const [corner, wx, wy] of corners) {
          const [hx, hy] = worldToScreen(wx, wy);
          if (Math.hypot(sx - hx, sy - hy) <= 10) return { node: n, corner };
        }
        return null;
      };

      const drawArrowGeom = (g, color, dashed, label, dark, selected, hovered, editingText) => {
        const { x1, y1, x2, y2, cx, cy, lx, ly } = g;
        ctx.save();
        if (selected) {
          ctx.strokeStyle = 'rgba(37,99,235,0.22)';
          ctx.lineWidth = 7;
          ctx.beginPath();
          ctx.moveTo(x1, y1);
          ctx.quadraticCurveTo(cx, cy, x2, y2);
          ctx.stroke();
        }
        ctx.strokeStyle = color;
        ctx.lineWidth = selected ? 2.8 : (hovered ? 2.5 : 2);
        if (dashed) ctx.setLineDash([6, 4]);
        ctx.beginPath();
        ctx.moveTo(x1, y1);
        ctx.quadraticCurveTo(cx, cy, x2, y2);
        ctx.stroke();
        ctx.setLineDash([]);

        const ang = Math.atan2(y2 - cy, x2 - cx);
        const head = selected ? 11 : 9;
        ctx.fillStyle = color;
        ctx.beginPath();
        ctx.moveTo(x2, y2);
        ctx.lineTo(x2 - head * Math.cos(ang - 0.42), y2 - head * Math.sin(ang - 0.42));
        ctx.lineTo(x2 - head * Math.cos(ang + 0.42), y2 - head * Math.sin(ang + 0.42));
        ctx.closePath();
        ctx.fill();

        if (selected) {
          ctx.fillStyle = '#ffffff';
          ctx.strokeStyle = '#2563eb';
          ctx.lineWidth = 2;
          ctx.beginPath();
          ctx.arc(x1, y1, 4, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }

        const isEd = typeof editingText === 'string';
        const displayLabel = isEd ? editingText : (label || (selected ? 'dbl-click to label' : ''));
        if (isEd || displayLabel) {
          ctx.font = (selected || isEd) ? '700 10.5px system-ui, sans-serif' : '600 10.5px system-ui, sans-serif';
          const tw = Math.max(isEd ? 92 : 0, ctx.measureText(displayLabel || ' ').width + 18);
          ctx.fillStyle = (selected || isEd)
            ? (dark ? 'rgba(30,58,138,0.95)' : '#eff6ff')
            : (dark ? 'rgba(15,23,42,0.92)' : 'rgba(255,255,255,0.94)');
          roundRectPath(lx - tw / 2, ly - 10, tw, 20, 10);
          ctx.fill();
          ctx.strokeStyle = (selected || isEd)
            ? '#2563eb'
            : (hovered ? color : (dark ? 'rgba(148,163,184,0.35)' : 'rgba(15,23,42,0.16)'));
          ctx.lineWidth = (selected || isEd) ? 1.5 : 1;
          ctx.stroke();
          if (!isEd) {
            ctx.fillStyle = selected
              ? (dark ? '#eff6ff' : '#1d4ed8')
              : (dark ? '#e2e8f0' : '#1e293b');
            ctx.textAlign = 'center';
            ctx.textBaseline = 'middle';
            ctx.fillText(displayLabel, lx, ly);
          }
        }
        ctx.restore();
      };

      const fitView = () => {
        const nodes = scene.nodes || [];
        if (!nodes.length) {
          cam = { tx: 60, ty: 60, scale: 1 };
          return;
        }
        let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
        for (const n of nodes) {
          const r = nodeRect(n);
          minX = Math.min(minX, r.x);
          minY = Math.min(minY, r.y);
          maxX = Math.max(maxX, r.x + r.w);
          maxY = Math.max(maxY, r.y + r.h);
        }
        const pad = 48;
        const bw = Math.max(120, maxX - minX);
        const bh = Math.max(120, maxY - minY);
        const s = clamp(Math.min((width - pad * 2) / bw, (height - pad * 2) / bh), 0.35, 1.45);
        cam.scale = s;
        cam.tx = (width - bw * s) / 2 - minX * s;
        cam.ty = (height - bh * s) / 2 - minY * s;
      };

      const zoomAt = (factor, sx, sy) => {
        closeInlineEditor(true);
        const nextScale = clamp(cam.scale * factor, 0.25, 4);
        const ratio = nextScale / cam.scale;
        cam.tx = sx - (sx - cam.tx) * ratio;
        cam.ty = sy - (sy - cam.ty) * ratio;
        cam.scale = nextScale;
        schedule();
      };

      const hitTestNode = (sx, sy, framesOnly) => {
        const [wx, wy] = screenToWorld(sx, sy);
        const nodes = scene.nodes || [];
        for (let i = nodes.length - 1; i >= 0; i--) {
          const n = nodes[i];
          const isFrame = n.kind === 'frame';
          if (framesOnly === true && !isFrame) continue;
          if (framesOnly === false && isFrame) continue;
          const r = nodeRect(n);
          const topPad = isFrame ? 14 : 0;
          if (wx >= r.x && wx <= r.x + r.w && wy >= r.y - topPad && wy <= r.y + r.h) return n;
        }
        return null;
      };

      const hitTestEdge = (sx, sy) => {
        const [wx, wy] = screenToWorld(sx, sy);
        const nodes = scene.nodes || [];
        const byId = new Map();
        for (const n of nodes) byId.set(n.id, n);
        const tol = 11 / Math.max(0.35, cam.scale);
        let best = null;
        let bestDist = tol;
        for (const edge of scene.edges || []) {
          const g = edgeGeometry(edge, byId);
          if (!g) continue;
          const labelW = Math.max(36, (String(edge.label || '').length * 6.5 + 16));
          if (Math.abs(wx - g.lx) <= labelW / 2 + 4 && Math.abs(wy - g.ly) <= 13 / Math.max(0.5, cam.scale)) {
            return edge;
          }
          for (let s = 0; s <= 12; s++) {
            const t = s / 12, mt = 1 - t;
            const px = mt * mt * g.x1 + 2 * mt * t * g.cx + t * t * g.x2;
            const py = mt * mt * g.y1 + 2 * mt * t * g.cy + t * t * g.y2;
            const d = Math.hypot(wx - px, wy - py);
            if (d < bestDist) { bestDist = d; best = edge; }
          }
        }
        return best;
      };

      const hitTestAnyNode = (sx, sy) => hitTestNode(sx, sy, false) || hitTestNode(sx, sy, true);


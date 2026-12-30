      const closeInlineEditor = (commit) => {
        if (!activeEditor) return;
        const ed = activeEditor;
        activeEditor = null;
        const val = ed.el.value;
        ed.el.remove();
        if (commit && val !== ed.initial) {
          emitEvent({
            kind: ed.eventKind,
            node_id: ed.nodeId || '',
            edge_id: ed.edgeId || '',
            text_val: val,
            x: ed.x || 0,
            y: ed.y || 0,
          });
        }
        draw();
      };

      const openInlineEditor = (opts) => {
        closeInlineEditor(true);
        const input = document.createElement(opts.multiline ? 'textarea' : 'input');
        if (!opts.multiline) input.type = 'text';
        input.value = String(opts.initial || '');
        if (opts.placeholder) input.placeholder = opts.placeholder;
        input.setAttribute('aria-label', opts.ariaLabel || 'Edit text');
        input.spellcheck = false;

        const [sx, sy] = worldToScreen(opts.wx, opts.wy);
        input.style.position = 'absolute';
        input.style.left = sx + 'px';
        input.style.top = sy + 'px';
        input.style.width = Math.max(40, opts.ww) + 'px';
        input.style.height = Math.max(16, opts.wh) + 'px';
        input.style.transform = 'scale(' + cam.scale + ')';
        input.style.transformOrigin = 'top left';
        input.style.boxSizing = 'border-box';
        input.style.zIndex = '10';
        input.style.margin = '0';
        input.style.padding = '0';
        input.style.border = 'none';
        input.style.outline = 'none';
        input.style.boxShadow = 'none';
        input.style.background = 'transparent';
        input.style.fontFamily = 'system-ui, sans-serif';
        input.style.fontSize = opts.fontSize || '12px';
        input.style.fontWeight = opts.fontWeight || '400';
        input.style.lineHeight = opts.lineHeight || '16px';
        input.style.color = opts.fg || '#1e293b';
        input.style.caretColor = opts.caret || opts.fg || '#2563eb';
        input.style.textAlign = opts.align || 'left';
        input.style.overflow = 'hidden';
        if (opts.multiline) input.style.resize = 'none';

        activeEditor = {
          el: input,
          eventKind: opts.eventKind,
          nodeId: opts.nodeId || '',
          edgeId: opts.edgeId || '',
          x: opts.x || 0,
          y: opts.y || 0,
          initial: String(opts.initial || ''),
        };

        input.addEventListener('keydown', (e) => {
          e.stopPropagation();
          if (e.key === 'Escape') {
            e.preventDefault();
            closeInlineEditor(false);
            canvas.focus({ preventScroll: true });
          } else if (e.key === 'Enter' && (!opts.multiline || e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            closeInlineEditor(true);
            canvas.focus({ preventScroll: true });
          }
        });
        input.addEventListener('input', () => {
          if (opts.redrawOnInput) schedule();
        });
        input.addEventListener('pointerdown', (e) => e.stopPropagation());
        input.addEventListener('dblclick', (e) => e.stopPropagation());
        input.addEventListener('blur', () => {
          closeInlineEditor(true);
        });

        wrap.append(input);
        draw();
        input.focus({ preventScroll: true });
        try {
          const end = input.value.length;
          input.setSelectionRange(end, end);
        } catch {}
      };

      const openNodeEditor = (n, clickWy) => {
        const r = nodeRect(n);
        const dark = isDark();
        if (n.kind === 'frame') {
          openInlineEditor({
            multiline: false,
            wx: r.x + 22,
            wy: r.y - 10,
            ww: Math.max(120, r.w - 36),
            wh: 18,
            fontSize: '12px',
            fontWeight: '700',
            lineHeight: '18px',
            fg: '#ffffff',
            caret: '#ffffff',
            initial: n.title,
            placeholder: 'Frame title',
            ariaLabel: 'Edit frame title',
            eventKind: 'edit_node_title',
            nodeId: n.id,
            x: Math.round(r.x),
            y: Math.round(r.y),
            redrawOnInput: true,
          });
          return;
        }
        const isSticky = n.kind !== 'card';
        const padX = isSticky ? 12 : 16;
        const titleTop = isSticky ? (r.y + 15) : (r.y + 12);
        const bodyTop = nodeBodyTop.get(n.id) || (titleTop + 21);
        const editTitle = clickWy === undefined || clickWy < bodyTop - 2;
        const titleFg = isSticky ? '#1e293b' : (dark ? '#f8fafc' : '#14221c');
        const bodyFg = isSticky ? '#334155' : (dark ? '#cbd5e1' : '#475b52');
        if (editTitle) {
          openInlineEditor({
            multiline: false,
            wx: r.x + padX,
            wy: titleTop,
            ww: Math.max(60, r.w - padX * 2),
            wh: 20,
            fontSize: '13px',
            fontWeight: '700',
            lineHeight: '17px',
            fg: titleFg,
            caret: '#2563eb',
            initial: n.title,
            placeholder: 'Title',
            ariaLabel: 'Edit box title',
            eventKind: 'edit_node_title',
            nodeId: n.id,
            x: Math.round(r.x),
            y: Math.round(r.y),
          });
        } else {
          openInlineEditor({
            multiline: true,
            wx: r.x + padX,
            wy: bodyTop - 1,
            ww: Math.max(60, r.w - padX * 2),
            wh: Math.max(36, r.y + r.h - bodyTop - 8),
            fontSize: '11.5px',
            fontWeight: '400',
            lineHeight: '16px',
            fg: bodyFg,
            caret: '#2563eb',
            initial: n.body,
            placeholder: 'Type note…',
            ariaLabel: 'Edit box body',
            eventKind: 'edit_node_body',
            nodeId: n.id,
            x: Math.round(r.x),
            y: Math.round(r.y),
          });
        }
      };

      const openEdgeEditor = (edge) => {
        const byId = new Map((scene.nodes || []).map((n) => [n.id, n]));
        const g = edgeGeometry(edge, byId);
        if (!g) return;
        const dark = isDark();
        const ww = 120;
        openInlineEditor({
          multiline: false,
          wx: g.lx - ww / 2,
          wy: g.ly - 8,
          ww,
          wh: 16,
          fontSize: '10.5px',
          fontWeight: '700',
          lineHeight: '16px',
          align: 'center',
          fg: dark ? '#eff6ff' : '#1d4ed8',
          caret: dark ? '#ffffff' : '#1d4ed8',
          initial: edge.label,
          placeholder: 'label',
          ariaLabel: 'Edit arrow label',
          eventKind: 'edit_edge_label',
          edgeId: edge.id,
          x: Math.round(g.lx),
          y: Math.round(g.ly),
          redrawOnInput: true,
        });
      };

      const cornerCursor = (corner) => (corner === 'nw' || corner === 'se') ? 'nwse-resize' : 'nesw-resize';

      const updateCursor = () => {
        if (drag) {
          if (drag.mode === 'resize') canvas.style.cursor = cornerCursor(drag.corner);
          else canvas.style.cursor = drag.mode === 'connect' ? 'crosshair' : 'grabbing';
          return;
        }
        if (hoverHandle) {
          canvas.style.cursor = cornerCursor(hoverHandle.corner);
          return;
        }
        const tool = scene.tool || 'select';
        if (tool === 'pan') canvas.style.cursor = 'grab';
        else if (tool === 'sticky' || tool === 'connect') canvas.style.cursor = 'crosshair';
        else if (hoverEdgeId) canvas.style.cursor = 'pointer';
        else canvas.style.cursor = hoverId ? 'move' : 'grab';
      };

      const draw = () => {
        rafId = 0;
        if (!live || !ctx) return;
        const cw = Math.max(280, Math.min(2400, wrap.clientWidth || el.clientWidth || 880));
        const ch = Math.max(360, Math.min(1400, wrap.clientHeight || el.clientHeight || 480));
        dpr = clamp(window.devicePixelRatio || 1, 1, 2);
        if (width !== cw || height !== ch || canvas.width !== Math.round(cw * dpr) || canvas.height !== Math.round(ch * dpr)) {
          width = cw;
          height = ch;
          canvas.width = Math.round(cw * dpr);
          canvas.height = Math.round(ch * dpr);
          if (!initializedCam && (scene.nodes || []).length > 0) {
            fitView();
            initializedCam = true;
          }
        }
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        const dark = isDark();
        ctx.fillStyle = dark ? '#0b1220' : '#f4f6f4';
        ctx.fillRect(0, 0, width, height);

        if (scene.show_grid) {
          const step = cam.scale < 0.55 ? GRID * 2 : GRID;
          const [wx0, wy0] = screenToWorld(0, 0);
          const [wx1, wy1] = screenToWorld(width, height);
          const gx0 = Math.floor(wx0 / step) * step;
          const gy0 = Math.floor(wy0 / step) * step;
          ctx.fillStyle = dark ? 'rgba(148,163,184,0.22)' : 'rgba(71,85,105,0.22)';
          const r = clamp(cam.scale * 1.15, 0.8, 1.8);
          for (let gx = gx0; gx <= wx1; gx += step) {
            const sx = gx * cam.scale + cam.tx;
            for (let gy = gy0; gy <= wy1; gy += step) {
              const sy = gy * cam.scale + cam.ty;
              ctx.fillRect(sx - r / 2, sy - r / 2, r, r);
            }
          }
        }

        ctx.save();
        ctx.translate(cam.tx, cam.ty);
        ctx.scale(cam.scale, cam.scale);

        const nodes = scene.nodes || [];
        const byId = new Map();
        for (const n of nodes) byId.set(n.id, n);

        // 1. Frames (underlay containers)
        for (const n of nodes) {
          if (n.kind !== 'frame') continue;
          const r = nodeRect(n);
          const accent = safeColor(n.color, '#12786a');
          const sel = n.id === scene.selected_id;
          const hov = n.id === hoverId;
          const edTitle = isEditingTitle(n.id);
          ctx.save();
          ctx.fillStyle = dark ? 'rgba(30,41,59,0.42)' : 'rgba(255,255,255,0.58)';
          roundRectPath(r.x, r.y, r.w, r.h, 14);
          ctx.fill();
          ctx.strokeStyle = sel ? '#2563eb' : (hov ? accent : (dark ? 'rgba(148,163,184,0.34)' : 'rgba(100,116,139,0.34)'));
          ctx.lineWidth = sel ? 2.5 : 1.5;
          ctx.setLineDash(sel ? [] : [8, 6]);
          ctx.stroke();
          ctx.setLineDash([]);

          ctx.font = '700 12px system-ui, sans-serif';
          const badgeText = edTitle ? (activeEditor.el.value || ' ') : String(n.title || n.id);
          const bw = Math.min(r.w - 20, Math.max(edTitle ? 136 : 0, ctx.measureText(badgeText).width + 24));
          ctx.fillStyle = (sel || edTitle) ? '#2563eb' : accent;
          roundRectPath(r.x + 12, r.y - 13, bw, 24, 12);
          ctx.fill();
          if (!edTitle) {
            ctx.fillStyle = '#ffffff';
            ctx.textAlign = 'left';
            ctx.textBaseline = 'middle';
            ctx.fillText(badgeText, r.x + 22, r.y - 1);
          }
          if (sel) drawCornerHandles(r, n.id);
          ctx.restore();
        }

        // 2. Connectors / arrows
        for (const edge of scene.edges || []) {
          const g = edgeGeometry(edge, byId);
          if (!g) continue;
          const isEdgeSel = edge.id === scene.selected_edge_id;
          const isEdgeHov = edge.id === hoverEdgeId;
          const edEdge = isEditingEdge(edge.id);
          const isLinkedSel = edge.from_id === scene.selected_id || edge.to_id === scene.selected_id;
          const col = (isEdgeSel || edEdge)
            ? '#2563eb'
            : (isEdgeHov ? '#0284c7' : (isLinkedSel ? '#2563eb' : (dark ? '#64748b' : '#475569')));
          drawArrowGeom(g, col, !!edge.dashed, edge.label, dark, isEdgeSel || edEdge, isEdgeHov, edEdge ? activeEditor.el.value : null);
        }

        // 3. Sticky notes & cards
        for (const n of nodes) {
          if (n.kind === 'frame') continue;
          const r = nodeRect(n);
          const sel = n.id === scene.selected_id;
          const hov = n.id === hoverId;
          const edTitle = isEditingTitle(n.id);
          const edBody = isEditingBody(n.id);
          const isConnectSrc = drag && drag.mode === 'connect' && drag.node.id === n.id;
          const isSticky = n.kind !== 'card';
          const fill = safeColor(n.color, isSticky ? '#fef08a' : '#12786a');

          ctx.save();
          ctx.shadowColor = dark ? 'rgba(0,0,0,0.45)' : 'rgba(15,23,42,0.14)';
          ctx.shadowBlur = sel ? 18 : 10;
          ctx.shadowOffsetY = sel ? 6 : 4;

          if (isSticky) {
            ctx.fillStyle = fill;
            roundRectPath(r.x, r.y, r.w, r.h, 8);
            ctx.fill();
            ctx.shadowColor = 'transparent';
            ctx.fillStyle = 'rgba(15,23,42,0.07)';
            roundRectPath(r.x, r.y, r.w, 8, 8);
            ctx.fill();
            ctx.strokeStyle = (sel || isConnectSrc || edTitle || edBody) ? '#2563eb' : (hov ? '#0f172a' : 'rgba(15,23,42,0.16)');
            ctx.lineWidth = (sel || isConnectSrc || edTitle || edBody) ? 2.5 : 1;
            roundRectPath(r.x, r.y, r.w, r.h, 8);
            ctx.stroke();

            ctx.fillStyle = '#1e293b';
            ctx.font = '700 13px system-ui, sans-serif';
            ctx.textAlign = 'left';
            ctx.textBaseline = 'top';
            const titleLines = wrapText(n.title || 'Untitled', r.w - 24, 2);
            let cy = r.y + 16;
            for (const line of titleLines) {
              if (!edTitle) ctx.fillText(line, r.x + 12, cy);
              cy += 17;
            }
            if (titleLines.length === 0) cy += 17;
            cy += 4;
            nodeBodyTop.set(n.id, cy);
            if (!edBody) {
              ctx.fillStyle = '#334155';
              ctx.font = '400 11.5px system-ui, sans-serif';
              const bodyMax = Math.max(1, Math.floor((r.y + r.h - cy - 8) / 16));
              const bodyLines = wrapText(n.body, r.w - 24, bodyMax);
              for (const line of bodyLines) {
                ctx.fillText(line, r.x + 12, cy);
                cy += 16;
              }
            }
          } else {
            ctx.fillStyle = dark ? '#162033' : '#ffffff';
            roundRectPath(r.x, r.y, r.w, r.h, 10);
            ctx.fill();
            ctx.shadowColor = 'transparent';
            ctx.fillStyle = fill;
            roundRectPath(r.x, r.y, 6, r.h, 6);
            ctx.fill();
            ctx.strokeStyle = (sel || isConnectSrc || edTitle || edBody) ? '#2563eb' : (hov ? fill : (dark ? 'rgba(148,163,184,0.28)' : '#d6dfd9'));
            ctx.lineWidth = (sel || isConnectSrc || edTitle || edBody) ? 2.5 : 1.25;
            roundRectPath(r.x, r.y, r.w, r.h, 10);
            ctx.stroke();

            ctx.fillStyle = dark ? '#f8fafc' : '#14221c';
            ctx.font = '700 13px system-ui, sans-serif';
            ctx.textAlign = 'left';
            ctx.textBaseline = 'top';
            const titleLines = wrapText(n.title || 'Card', r.w - 28, 2);
            let cy = r.y + 13;
            for (const line of titleLines) {
              if (!edTitle) ctx.fillText(line, r.x + 16, cy);
              cy += 17;
            }
            if (titleLines.length === 0) cy += 17;
            cy += 4;
            nodeBodyTop.set(n.id, cy);
            if (!edBody) {
              ctx.fillStyle = dark ? '#cbd5e1' : '#475b52';
              ctx.font = '400 11.5px system-ui, sans-serif';
              const bodyMax = Math.max(1, Math.floor((r.y + r.h - cy - 8) / 16));
              const bodyLines = wrapText(n.body, r.w - 28, bodyMax);
              for (const line of bodyLines) {
                ctx.fillText(line, r.x + 16, cy);
                cy += 16;
              }
            }
          }

          if (sel) drawCornerHandles(r, n.id);
          if ((scene.tool === 'connect' || (drag && drag.mode === 'connect')) && (hov || isConnectSrc)) {
            ctx.strokeStyle = '#2563eb';
            ctx.lineWidth = 2;
            ctx.beginPath();
            ctx.arc(r.x + r.w / 2, r.y + r.h / 2, 7, 0, Math.PI * 2);
            ctx.fillStyle = 'rgba(37,99,235,0.22)';
            ctx.fill();
            ctx.stroke();
          }
          ctx.restore();
        }

        if (drag && drag.mode === 'connect') {
          const ar = nodeRect(drag.node);
          const [sx, sy] = rectAnchor(ar.x, ar.y, ar.w, ar.h, drag.wx, drag.wy);
          const dx = drag.wx - sx, dy = drag.wy - sy, dist = Math.hypot(dx, dy);
          if (dist >= 4) {
            const bend = Math.min(48, dist * 0.18);
            const cx = (sx + drag.wx) / 2 + (-dy / dist) * bend * 0.28;
            const cy = (sy + drag.wy) / 2 + (dx / dist) * bend * 0.28;
            drawArrowGeom(
              { x1: sx, y1: sy, x2: drag.wx, y2: drag.wy, cx, cy, lx: (sx + drag.wx) / 2, ly: (sy + drag.wy) / 2 },
              '#2563eb', true, 'connect', dark, false, false, null
            );
          }
        }

        ctx.restore();

        const toolLabel = scene.tool === 'sticky'
          ? 'Sticky tool · Click canvas to drop a note'
          : (scene.tool === 'connect'
            ? 'Connect tool · Drag from one box to another'
            : (scene.tool === 'pan'
              ? 'Pan tool · Drag canvas to move viewport'
              : 'Dbl-click to edit · Drag corners to resize · Del to remove'));
        const hud = Math.round(cam.scale * 100) + '% · ' + toolLabel;
        ctx.font = '500 11px system-ui, sans-serif';
        const hudW = ctx.measureText(hud).width + 18;
        const hudX = Math.max(10, width - hudW - 12);
        const hudY = height - 30;
        ctx.fillStyle = dark ? 'rgba(15,23,42,0.88)' : 'rgba(255,255,255,0.92)';
        roundRectPath(hudX, hudY, hudW, 22, 11);
        ctx.fill();
        ctx.strokeStyle = dark ? 'rgba(148,163,184,0.28)' : 'rgba(15,23,42,0.12)';
        ctx.lineWidth = 1;
        ctx.stroke();
        ctx.fillStyle = dark ? '#cbd5e1' : '#334155';
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.fillText(hud, hudX + 9, hudY + 11);
      };

      const schedule = () => {
        if (!live || rafId) return;
        rafId = requestAnimationFrame(draw);
      };

      const localXY = (e) => {
        const r = canvas.getBoundingClientRect();
        return [e.clientX - r.left, e.clientY - r.top];
      };

      const onPointerDown = (e) => {
        if (e.pointerType !== 'touch' && e.button !== 0) return;
        closeInlineEditor(true);
        canvas.focus({ preventScroll: true });
        const [sx, sy] = localXY(e);
        if (e.pointerType === 'touch') {
          activePointers.set(e.pointerId, [sx, sy]);
          try { canvas.setPointerCapture(e.pointerId); } catch {}
          if (activePointers.size === 2) {
            const pts = Array.from(activePointers.values());
            drag = null;
            localRect.clear();
            pinch = {
              dist: Math.hypot(pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]),
              mx: (pts[0][0] + pts[1][0]) / 2,
              my: (pts[0][1] + pts[1][1]) / 2,
            };
            return;
          }
        }
        const [wx, wy] = screenToWorld(sx, sy);
        const tool = scene.tool || 'select';

        const handle = hitTestHandle(sx, sy);
        if (handle) {
          const r = nodeRect(handle.node);
          drag = {
            mode: 'resize',
            node: handle.node,
            corner: handle.corner,
            startX: sx,
            startY: sy,
            origX: r.x,
            origY: r.y,
            origW: r.w,
            origH: r.h,
            moved: false,
            id: e.pointerId,
          };
          try { canvas.setPointerCapture(e.pointerId); } catch {}
          updateCursor();
          schedule();
          return;
        }

        const hitTop = hitTestNode(sx, sy, false);
        const hitEdge = hitTop ? null : hitTestEdge(sx, sy);
        const hitFrame = (hitTop || hitEdge) ? null : hitTestNode(sx, sy, true);
        const hitNode = hitTop || hitFrame;

        if (tool === 'sticky') {
          emitEvent({
            kind: 'add_node',
            x: snapVal(wx - 90),
            y: snapVal(wy - 60),
          });
          return;
        }

        if (tool === 'connect' && hitNode) {
          drag = { mode: 'connect', node: hitNode, startX: sx, startY: sy, wx, wy, moved: false, id: e.pointerId };
          try { canvas.setPointerCapture(e.pointerId); } catch {}
          updateCursor();
          schedule();
          return;
        }

        if (tool !== 'pan' && hitEdge) {
          emitEvent({ kind: 'select_edge', edge_id: hitEdge.id, x: Math.round(wx), y: Math.round(wy) });
          return;
        }

        if (tool !== 'pan' && hitNode) {
          const r = nodeRect(hitNode);
          drag = {
            mode: 'node',
            node: hitNode,
            startX: sx,
            startY: sy,
            origX: r.x,
            origY: r.y,
            origW: r.w,
            origH: r.h,
            moved: false,
            id: e.pointerId,
          };
          try { canvas.setPointerCapture(e.pointerId); } catch {}
          updateCursor();
          schedule();
          return;
        }

        drag = {
          mode: 'pan',
          startX: sx,
          startY: sy,
          camTx: cam.tx,
          camTy: cam.ty,
          moved: false,
          id: e.pointerId,
        };
        try { canvas.setPointerCapture(e.pointerId); } catch {}
        updateCursor();
      };

      const onPointerMove = (e) => {
        const [sx, sy] = localXY(e);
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
              schedule();
            }
            pinch = { dist, mx, my };
            return;
          }
        }
        if (drag) {
          const dx = sx - drag.startX;
          const dy = sy - drag.startY;
          if (dx * dx + dy * dy > 9) drag.moved = true;
          if (drag.mode === 'resize') {
            const dw = dx / cam.scale;
            const dh = dy / cam.scale;
            const minW = drag.node.kind === 'frame' ? 180 : 110;
            const minH = drag.node.kind === 'frame' ? 120 : 72;
            let nx = drag.origX, ny = drag.origY, nw = drag.origW, nh = drag.origH;
            if (drag.corner === 'se' || drag.corner === 'ne') {
              nw = Math.max(minW, snapVal(drag.origW + dw));
            }
            if (drag.corner === 'sw' || drag.corner === 'nw') {
              const right = drag.origX + drag.origW;
              nx = Math.min(right - minW, snapVal(drag.origX + dw));
              nw = right - nx;
            }
            if (drag.corner === 'se' || drag.corner === 'sw') {
              nh = Math.max(minH, snapVal(drag.origH + dh));
            }
            if (drag.corner === 'ne' || drag.corner === 'nw') {
              const bottom = drag.origY + drag.origH;
              ny = Math.min(bottom - minH, snapVal(drag.origY + dh));
              nh = bottom - ny;
            }
            localRect.set(drag.node.id, { x: nx, y: ny, w: nw, h: nh });
            schedule();
          } else if (drag.mode === 'node') {
            const nx = snapVal(drag.origX + dx / cam.scale);
            const ny = snapVal(drag.origY + dy / cam.scale);
            localRect.set(drag.node.id, { x: nx, y: ny, w: drag.origW, h: drag.origH });
            schedule();
          } else if (drag.mode === 'pan') {
            cam.tx = drag.camTx + dx;
            cam.ty = drag.camTy + dy;
            schedule();
          } else if (drag.mode === 'connect') {
            const [wx, wy] = screenToWorld(sx, sy);
            drag.wx = wx;
            drag.wy = wy;
            const hit = hitTestAnyNode(sx, sy);
            hoverId = hit ? hit.id : '';
            hoverEdgeId = '';
            schedule();
          }
          return;
        }
        const nextHandle = hitTestHandle(sx, sy);
        const hitTop = nextHandle ? null : hitTestNode(sx, sy, false);
        const hitEdge = (nextHandle || hitTop) ? null : hitTestEdge(sx, sy);
        const hitFrame = (nextHandle || hitTop || hitEdge) ? null : hitTestNode(sx, sy, true);
        const nextHoverId = hitTop ? hitTop.id : (hitFrame ? hitFrame.id : '');
        const nextHoverEdge = hitEdge ? hitEdge.id : '';
        const handleChanged = (nextHandle ? nextHandle.corner + nextHandle.node.id : '') !== (hoverHandle ? hoverHandle.corner + hoverHandle.node.id : '');
        if (handleChanged || nextHoverId !== hoverId || nextHoverEdge !== hoverEdgeId) {
          hoverHandle = nextHandle;
          hoverId = nextHoverId;
          hoverEdgeId = nextHoverEdge;
          updateCursor();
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
        const d = drag;
        const [sx, sy] = localXY(e);
        drag = null;
        try { canvas.releasePointerCapture(e.pointerId); } catch {}
        updateCursor();

        if (d.mode === 'resize') {
          const rect = localRect.get(d.node.id);
          localRect.delete(d.node.id);
          if (d.moved && rect) {
            emitEvent({
              kind: 'resize_node',
              node_id: d.node.id,
              x: rect.x,
              y: rect.y,
              w: rect.w,
              h: rect.h,
            });
          }
          schedule();
        } else if (d.mode === 'node') {
          const rect = localRect.get(d.node.id);
          localRect.delete(d.node.id);
          if (d.moved && rect) {
            emitEvent({ kind: 'move_node', node_id: d.node.id, x: rect.x, y: rect.y, w: rect.w, h: rect.h });
          } else {
            emitEvent({ kind: 'select', node_id: d.node.id, x: Math.round(d.node.x), y: Math.round(d.node.y), w: Math.round(d.node.w), h: Math.round(d.node.h) });
          }
        } else if (d.mode === 'connect') {
          const hit = hitTestAnyNode(sx, sy);
          if (hit && hit.id !== d.node.id) {
            emitEvent({ kind: 'connect', node_id: d.node.id, target_id: hit.id, x: Math.round(hit.x), y: Math.round(hit.y) });
          } else if (!d.moved) {
            emitEvent({ kind: 'select', node_id: d.node.id, x: Math.round(d.node.x), y: Math.round(d.node.y) });
          }
          schedule();
        } else if (d.mode === 'pan') {
          if (!d.moved && scene.tool !== 'pan') {
            const [wx, wy] = screenToWorld(sx, sy);
            emitEvent({ kind: 'clear_selection', x: Math.round(wx), y: Math.round(wy) });
          }
        }
      };

      const onDblClick = (e) => {
        const [sx, sy] = localXY(e);
        if (hitTestHandle(sx, sy)) return;
        const [wx, wy] = screenToWorld(sx, sy);
        const hitTop = hitTestNode(sx, sy, false);
        if (hitTop) {
          emitEvent({ kind: 'select', node_id: hitTop.id, x: Math.round(hitTop.x), y: Math.round(hitTop.y) });
          openNodeEditor(hitTop, wy);
          return;
        }
        const hitEdge = hitTestEdge(sx, sy);
        if (hitEdge) {
          emitEvent({ kind: 'select_edge', edge_id: hitEdge.id, x: Math.round(wx), y: Math.round(wy) });
          openEdgeEditor(hitEdge);
          return;
        }
        const hitFrame = hitTestNode(sx, sy, true);
        if (hitFrame) {
          const r = nodeRect(hitFrame);
          if (wy <= r.y + 26) {
            emitEvent({ kind: 'select', node_id: hitFrame.id, x: Math.round(hitFrame.x), y: Math.round(hitFrame.y) });
            openNodeEditor(hitFrame, wy);
            return;
          }
        }
        emitEvent({ kind: 'add_node', x: snapVal(wx - 90), y: snapVal(wy - 60) });
      };

      const onWheel = (e) => {
        e.preventDefault();
        stats.syncPreventCount += 1;
        const [sx, sy] = localXY(e);
        const unit = e.deltaMode === 1 ? 16 : (e.deltaMode === 2 ? 120 : 1);
        const dx = e.deltaX * unit;
        const dy = e.deltaY * unit;
        if (e.ctrlKey || e.metaKey) {
          // Trackpad pinch / spread gesture (continuous deltaY)
          const factor = Math.exp(-clamp(dy, -60, 60) * 0.01);
          zoomAt(factor, sx, sy);
        } else {
          const isTrackpadPan = e.deltaMode === 0 && (Math.abs(dx) > 0 || !Number.isInteger(e.deltaY) || Math.abs(dy) < 48);
          if (isTrackpadPan) {
            closeInlineEditor(true);
            cam.tx -= dx;
            cam.ty -= dy;
            schedule();
          } else {
            const factor = Math.exp(-clamp(dy, -160, 160) * 0.0018);
            zoomAt(factor, sx, sy);
          }
        }
      };

      const onKeyDown = (e) => {
        if (activeEditor) return;
        const nodes = scene.nodes || [];
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          if (!nodes.length) return;
          activeIdx = (activeIdx + (e.key === 'ArrowRight' ? 1 : -1) + nodes.length) % nodes.length;
          const n = nodes[activeIdx];
          emitEvent({ kind: 'select', node_id: n.id, x: Math.round(n.x), y: Math.round(n.y) });
        } else if (e.key === 'Enter') {
          if (scene.selected_edge_id) {
            const edge = (scene.edges || []).find((ed) => ed.id === scene.selected_edge_id);
            if (edge) { e.preventDefault(); stats.syncPreventCount += 1; openEdgeEditor(edge); }
          } else if (scene.selected_id) {
            const n = nodes.find((nd) => nd.id === scene.selected_id);
            if (n) { e.preventDefault(); stats.syncPreventCount += 1; openNodeEditor(n); }
          }
        } else if (e.key === 'Delete' || e.key === 'Backspace') {
          if (scene.selected_edge_id) {
            e.preventDefault();
            stats.syncPreventCount += 1;
            emitEvent({ kind: 'delete_edge', edge_id: scene.selected_edge_id });
          } else if (scene.selected_id) {
            e.preventDefault();
            stats.syncPreventCount += 1;
            emitEvent({ kind: 'delete_node', node_id: scene.selected_id });
          }
        } else if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(1.2, width / 2, height / 2);
        } else if (e.key === '-' || e.key === '_') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(1 / 1.2, width / 2, height / 2);
        } else if (e.key === '0') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          closeInlineEditor(true);
          fitView();
          schedule();
        }
      };

      const onPointerLeave = () => {
        if (!drag && (hoverHandle || hoverId || hoverEdgeId)) {
          hoverHandle = null;
          hoverId = '';
          hoverEdgeId = '';
          updateCursor();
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
      const ro = new ResizeObserver(() => schedule());
      ro.observe(wrap);

      return {
        update(v) {

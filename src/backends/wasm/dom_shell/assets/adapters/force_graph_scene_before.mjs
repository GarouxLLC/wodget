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

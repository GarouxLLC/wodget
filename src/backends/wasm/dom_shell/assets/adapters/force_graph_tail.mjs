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

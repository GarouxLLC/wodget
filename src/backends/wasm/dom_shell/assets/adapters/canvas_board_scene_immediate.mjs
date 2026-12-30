          if (!v || typeof v !== 'object') return;
          const nodes = Array.isArray(v.nodes) ? v.nodes : [];
          const edges = Array.isArray(v.edges) ? v.edges : [];
          const ids = new Set();
          for (const n of nodes) {
            if (!n || typeof n.id !== 'string' || ids.has(n.id)) {
              recordError('DUPLICATE_KEY', 'canvas_board received duplicate or invalid node id');
              return;
            }
            if (!Number.isFinite(n.x) || !Number.isFinite(n.y) || !Number.isFinite(n.w) || !Number.isFinite(n.h) || n.w <= 0 || n.h <= 0) {
              recordError('VALUE_REJECTED', 'canvas_board received invalid node geometry');
              return;
            }
            ids.add(n.id);
          }
          const eids = new Set();
          for (const edge of edges) {
            if (!edge || typeof edge.id !== 'string' || eids.has(edge.id)) {
              recordError('DUPLICATE_KEY', 'canvas_board received duplicate or invalid edge id');
              return;
            }
            eids.add(edge.id);
          }
          scene = {
            nodes,
            edges,
            selected_id: String(v.selected_id || ''),
            selected_edge_id: String(v.selected_edge_id || ''),
            tool: String(v.tool || 'select'),
            snap_grid: !!v.snap_grid,
            show_grid: v.show_grid !== false,
            command: String(v.command || ''),
            command_seq: Number(v.command_seq) || 0,
          };
          activeIdx = Math.max(0, nodes.findIndex((n) => n.id === scene.selected_id));

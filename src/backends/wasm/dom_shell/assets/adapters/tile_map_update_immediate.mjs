          if (!next || typeof next !== 'object') return;
          const ids = new Set();
          const markers = Array.isArray(next.markers) ? next.markers : [];
          for (const m of markers) {
            if (!m || typeof m.id !== 'string' || ids.has(m.id)) {
              recordError('DUPLICATE_KEY', 'tile_map received duplicate or invalid marker id');
              return;
            }
            ids.add(m.id);
          }
          scene = next;
          if (!initializedCam) {
            cam.lat = clamp(Number.isFinite(scene.center_lat) ? scene.center_lat : 20, -MAX_LAT, MAX_LAT);
            cam.lon = wrapLon(Number.isFinite(scene.center_lon) ? scene.center_lon : 0);
            cam.zoom = clamp(Number.isFinite(scene.zoom) ? scene.zoom : 2, minZoom, maxZoom);
            initializedCam = true;
          }
          const cmdSeq = Number(scene.command_seq) || 0;
          if (cmdSeq !== lastCmdSeq && scene.command) {
            lastCmdSeq = cmdSeq;
            const cmd = String(scene.command);
            if (cmd === 'pan_to') {
              cam.lat = clamp(Number.isFinite(scene.center_lat) ? scene.center_lat : cam.lat, -MAX_LAT, MAX_LAT);
              cam.lon = wrapLon(Number.isFinite(scene.center_lon) ? scene.center_lon : cam.lon);
              cam.zoom = clamp(Number.isFinite(scene.zoom) ? scene.zoom : cam.zoom, minZoom, maxZoom);

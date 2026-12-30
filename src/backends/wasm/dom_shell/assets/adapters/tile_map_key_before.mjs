      let scene = {
        center_lat: 20, center_lon: 0, zoom: clamp(2, minZoom, maxZoom),
        markers: [], arcs: [], selected_id: '', show_labels: true, command: '', command_seq: 0,
      };
      let cam = { lat: 20, lon: 0, zoom: clamp(2, minZoom, maxZoom) };
      let initializedCam = false;
      let lastCmdSeq = -1;
      let width = 800, height = 440, dpr = 1;
      let live = true;
      let rafId = 0;
      let tilesLoaded = 0;
      let hoverMarker = null;
      let hoverBtn = null;
      let drag = null;

      const tileCache = new Map();
      const clearCache = () => {
        for (const e of tileCache.values()) {
          e.disposed = true;
          e.img.onload = null;
          e.img.onerror = null;
          e.img.src = '';
        }
        tileCache.clear();
      };

      const getTile = (z, x, y) => {

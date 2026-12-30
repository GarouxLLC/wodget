      const attribution = typeof conf.attribution === 'string' ? conf.attribution : '';

      const canvas = document.createElement('canvas');
      canvas.tabIndex = 0;
      canvas.className = 'wodget-tile-map-canvas';
      canvas.setAttribute('aria-label', el.getAttribute('aria-label') || 'Interactive tile map. Drag to pan, scroll or use +/- to zoom, click markers to inspect.');
      canvas.style.width = '100%';
      canvas.style.height = '100%';
      canvas.style.minHeight = '440px';
      canvas.style.display = 'block';
      canvas.style.cursor = 'grab';
      canvas.style.touchAction = 'none';
      el.replaceChildren(canvas);
      const ctx = canvas.getContext('2d');

      const MAX_LAT = 85.05112878;
      const TILE = 256;
      const MAX_CACHE = 256;

      const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
      const wrapLon = (lon) => {
        const w = ((lon + 180) % 360 + 360) % 360 - 180;
        return (w === -180 && lon > 0) ? 180 : w;
      };
      const safeColor = (c, fb) => (typeof c === 'string' && /^#[0-9a-fA-F]{3,8}$/.test(c)) ? c : fb;

      const latLonToWorld = (lat, lon, z) => {
        const s = TILE * Math.pow(2, z);
        const cLat = clamp(lat, -MAX_LAT, MAX_LAT);
        const rad = cLat * Math.PI / 180;
        return {
          x: ((lon + 180) / 360) * s,
          y: (0.5 - Math.log((1 + Math.sin(rad)) / (1 - Math.sin(rad))) / (4 * Math.PI)) * s,
        };
      };

      const worldToLatLon = (wx, wy, z) => {
        const s = TILE * Math.pow(2, z);
        const lon = wrapLon((wx / s) * 360 - 180);
        const n = Math.PI - (2 * Math.PI * wy) / s;
        return {
          lat: clamp((180 / Math.PI) * Math.atan(0.5 * (Math.exp(n) - Math.exp(-n))), -MAX_LAT, MAX_LAT),
          lon,
        };
      };


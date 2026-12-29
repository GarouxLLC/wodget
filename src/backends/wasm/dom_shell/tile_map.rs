//! Standalone lazy ES module Web Mercator (`EPSG:3857`) slippy-tile map
//! host-view adapter (`adapters/tile-map.mjs`, gated by `has_tile_map`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero `innerHTML`/`eval`,
//! policy-owned `tile_origin` and `tile_path_template` URL construction (strictly
//! clamped integer `{z}`, wrapped `{x}`, clamped `{y}` — never concatenating
//! actor text), bounded 256-entry LRU tile cache with parent-tile fallback,
//! HiDPI canvas, cursor-centered wheel zoom, drag-to-pan, double-click zoom,
//! on-canvas `+`/`-` controls, curved Bezier arcs, collision-aware label
//! placement, and bottom-right attribution pill.

pub(super) const ADAPTER_MODULE_JS: &str = r#"// Wodget lazy host-view adapter: tile_map (OP_SYNC_HOST opaque container).
export function mountAdapter(el, hostCtx) {
      const { cfg, getLid, dispatchJsonEvent, recordError, stats } = hostCtx;
      const conf = (cfg && typeof cfg === 'object') ? cfg : {};
      const originPrefix = (typeof conf.tile_origin === 'string' && conf.tile_origin !== "'self'")
        ? conf.tile_origin
        : '';
      const template = typeof conf.tile_path_template === 'string'
        ? conf.tile_path_template
        : '/{z}/{x}/{y}.png';
      const minZoom = Number.isInteger(conf.min_zoom) ? Math.max(0, Math.min(20, conf.min_zoom)) : 1;
      const maxZoom = Number.isInteger(conf.max_zoom) ? Math.max(minZoom, Math.min(20, conf.max_zoom)) : 16;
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

      const tileUrl = (iz, ix, iy) => {
        const z = Math.round(clamp(iz, minZoom, maxZoom));
        const n = Math.pow(2, z);
        const x = ((Math.trunc(ix) % n) + n) % n;
        const y = clamp(Math.trunc(iy), 0, n - 1);
        return originPrefix + template
          .replace(/\{z\}/g, String(z))
          .replace(/\{x\}/g, String(x))
          .replace(/\{y\}/g, String(y));
      };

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
        const key = z + '/' + x + '/' + y;
        const hit = tileCache.get(key);
        if (hit) {
          tileCache.delete(key);
          tileCache.set(key, hit);
          return hit;
        }
        if (tileCache.size >= MAX_CACHE) {
          const firstKey = tileCache.keys().next().value;
          const old = tileCache.get(firstKey);
          if (old) {
            old.disposed = true;
            old.img.onload = null;
            old.img.onerror = null;
            old.img.src = '';
          }
          tileCache.delete(firstKey);
        }
        const img = new Image();
        img.referrerPolicy = 'no-referrer';
        img.decoding = 'async';
        const entry = { img, status: 'loading', z, x, y, disposed: false };
        img.onload = () => {
          if (!live || entry.disposed) return;
          entry.status = 'loaded';
          tilesLoaded += 1;
          schedule();
        };
        img.onerror = () => {
          if (!live || entry.disposed) return;
          entry.status = 'error';
          schedule();
        };
        tileCache.set(key, entry);
        img.src = tileUrl(z, x, y);
        return entry;
      };

      const project = (lat, lon) => {
        const s = TILE * Math.pow(2, cam.zoom);
        const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
        const p = latLonToWorld(lat, lon, cam.zoom);
        let dx = p.x - c.x;
        if (dx > s / 2) dx -= s;
        else if (dx < -s / 2) dx += s;
        return { x: width / 2 + dx, y: height / 2 + (p.y - c.y) };
      };

      const screenToLatLon = (sx, sy) => {
        const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
        return worldToLatLon(c.x + (sx - width / 2), c.y + (sy - height / 2), cam.zoom);
      };

      const zoomBtns = () => ({
        in: { x: width - 42, y: 14, w: 30, h: 30 },
        out: { x: width - 42, y: 48, w: 30, h: 30 },
      });

      const hitBtn = (px, py) => {
        const b = zoomBtns();
        if (px >= b.in.x && px <= b.in.x + b.in.w && py >= b.in.y && py <= b.in.y + b.in.h) return 'in';
        if (px >= b.out.x && px <= b.out.x + b.out.w && py >= b.out.y && py <= b.out.y + b.out.h) return 'out';
        return null;
      };

      const zoomAt = (delta, sx, sy) => {
        const nextZ = clamp(cam.zoom + delta, minZoom, maxZoom);
        if (Math.abs(nextZ - cam.zoom) < 1e-6) return;
        const anchor = screenToLatLon(sx, sy);
        cam.zoom = nextZ;
        const aw = latLonToWorld(anchor.lat, anchor.lon, cam.zoom);
        const next = worldToLatLon(aw.x - (sx - width / 2), aw.y - (sy - height / 2), cam.zoom);
        cam.lat = next.lat;
        cam.lon = next.lon;
        schedule();
      };

      const fitView = () => {
        const all = (scene.markers || []).filter((m) => Number.isFinite(m.lat) && Number.isFinite(m.lon));
        const active = all.filter((m) => !m.dimmed);
        const list = active.length ? active : all;
        if (!list.length) {
          cam.lat = clamp(Number.isFinite(scene.center_lat) ? scene.center_lat : 20, -MAX_LAT, MAX_LAT);
          cam.lon = wrapLon(Number.isFinite(scene.center_lon) ? scene.center_lon : 0);
          cam.zoom = clamp(Number.isFinite(scene.zoom) ? scene.zoom : 2, minZoom, maxZoom);
          schedule();
          return;
        }
        if (list.length === 1) {
          cam.lat = clamp(list[0].lat, -MAX_LAT, MAX_LAT);
          cam.lon = wrapLon(list[0].lon);
          cam.zoom = clamp(Math.max(cam.zoom, 6), minZoom, maxZoom);
          schedule();
          return;
        }
        let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
        for (const m of list) {
          const w = latLonToWorld(m.lat, m.lon, 0);
          if (w.x < minX) minX = w.x;
          if (w.x > maxX) maxX = w.x;
          if (w.y < minY) minY = w.y;
          if (w.y > maxY) maxY = w.y;
        }
        const sx = Math.max(1e-4, maxX - minX);
        const sy = Math.max(1e-4, maxY - minY);
        const zx = Math.log2(Math.max(1, (width - 96) / sx));
        const zy = Math.log2(Math.max(1, (height - 96) / sy));
        cam.zoom = clamp(Math.floor(Math.min(zx, zy) * 4) / 4, minZoom, Math.min(maxZoom, 14));
        const mid = worldToLatLon((minX + maxX) / 2, (minY + maxY) / 2, 0);
        cam.lat = mid.lat;
        cam.lon = mid.lon;
        schedule();
      };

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

      const syncTelemetry = () => {
        canvas.dataset.zoom = cam.zoom.toFixed(2);
        canvas.dataset.markers = String((scene.markers || []).length);
        canvas.dataset.tilesLoaded = String(tilesLoaded);
        canvas.dataset.centerLat = cam.lat.toFixed(4);
        canvas.dataset.centerLon = cam.lon.toFixed(4);
      };

      const draw = (now) => {
        if (!live || !ctx) return false;
        ctx.save();
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

        // 1. Ocean/grid fallback background
        ctx.fillStyle = '#cfe3f4';
        ctx.fillRect(0, 0, width, height);

        const tz = Math.round(clamp(cam.zoom, minZoom, maxZoom));
        const nTiles = Math.pow(2, tz);
        const tilePx = TILE * Math.pow(2, cam.zoom - tz);
        const cWorld = latLonToWorld(cam.lat, cam.lon, cam.zoom);
        const leftW = cWorld.x - width / 2;
        const topW = cWorld.y - height / 2;
        const xStart = Math.floor(leftW / tilePx);
        const xEnd = Math.floor((leftW + width) / tilePx);
        const yStart = Math.max(0, Math.floor(topW / tilePx));
        const yEnd = Math.min(nTiles - 1, Math.floor((topW + height) / tilePx));

        ctx.strokeStyle = 'rgba(100, 136, 168, 0.22)';
        ctx.lineWidth = 1;
        for (let gx = xStart; gx <= xEnd + 1; gx++) {
          const sx = Math.floor(gx * tilePx - leftW) + 0.5;
          ctx.beginPath(); ctx.moveTo(sx, 0); ctx.lineTo(sx, height); ctx.stroke();
        }
        for (let gy = yStart; gy <= yEnd + 1; gy++) {
          const sy = Math.floor(gy * tilePx - topW) + 0.5;
          ctx.beginPath(); ctx.moveTo(0, sy); ctx.lineTo(width, sy); ctx.stroke();
        }

        // Slippy tiles with smooth parent-tile fallback
        for (let ty = yStart; ty <= yEnd; ty++) {
          for (let tx = xStart; tx <= xEnd; tx++) {
            const wx = ((tx % nTiles) + nTiles) % nTiles;
            const dx = tx * tilePx - leftW;
            const dy = ty * tilePx - topW;
            const rx = Math.floor(dx);
            const ry = Math.floor(dy);
            const rw = Math.ceil(dx + tilePx) - rx;
            const rh = Math.ceil(dy + tilePx) - ry;
            const entry = getTile(tz, wx, ty);
            if (entry.status === 'loaded' && entry.img.naturalWidth > 0) {
              ctx.drawImage(entry.img, rx, ry, rw, rh);
            } else {
              for (let dz = 1; dz <= Math.min(4, tz - minZoom); dz++) {
                const div = Math.pow(2, dz);
                const pz = tz - dz;
                const px = Math.floor(wx / div);
                const py = Math.floor(ty / div);
                const anc = tileCache.get(pz + '/' + px + '/' + py);
                if (anc && anc.status === 'loaded' && anc.img.naturalWidth > 0) {
                  const subX = wx - px * div;
                  const subY = ty - py * div;
                  const sw = anc.img.naturalWidth / div;
                  const sh = anc.img.naturalHeight / div;
                  ctx.drawImage(anc.img, subX * sw, subY * sh, sw, sh, rx, ry, rw, rh);
                  break;
                }
              }
            }
          }
        }

        // 2. Curved Bezier arcs with white outer halo, directional arrowhead, and HQ anchor dot
        const worldSize = TILE * Math.pow(2, cam.zoom);
        for (const arc of (scene.arcs || [])) {
          if (!Number.isFinite(arc.from_lat) || !Number.isFinite(arc.from_lon) || !Number.isFinite(arc.to_lat) || !Number.isFinite(arc.to_lon)) continue;
          const a = project(arc.from_lat, arc.from_lon);
          const b = project(arc.to_lat, arc.to_lon);
          let bx = b.x;
          if (bx - a.x > worldSize / 2) bx -= worldSize;
          else if (bx - a.x < -worldSize / 2) bx += worldSize;
          const dx = bx - a.x, dy = b.y - a.y;
          const dist = Math.hypot(dx, dy);
          if (dist < 2) continue;
          const lift = Math.min(64, Math.max(12, dist * 0.22));
          const nx = -dy / dist, ny = dx / dist;
          const sign = ny <= 0 ? 1 : -1;
          const cx = (a.x + bx) / 2 + nx * lift * sign;
          const cy = (a.y + b.y) / 2 + ny * lift * sign;
          const col = safeColor(arc.color, '#2563eb');

          ctx.save();
          ctx.beginPath();
          ctx.moveTo(a.x, a.y);
          ctx.quadraticCurveTo(cx, cy, bx, b.y);
          ctx.strokeStyle = 'rgba(255, 255, 255, 0.88)';
          ctx.lineWidth = 4.6;
          ctx.lineCap = 'round';
          ctx.stroke();

          ctx.beginPath();
          ctx.moveTo(a.x, a.y);
          ctx.quadraticCurveTo(cx, cy, bx, b.y);
          ctx.strokeStyle = col;
          ctx.lineWidth = 2.2;
          if (arc.dashed) ctx.setLineDash([6, 4]);
          ctx.stroke();
          ctx.setLineDash([]);

          const tx = bx - cx, ty = b.y - cy;
          const tLen = Math.hypot(tx, ty) || 1;
          const ux = tx / tLen, uy = ty / tLen;
          const tipX = bx - ux * 10, tipY = b.y - uy * 10;
          const sz = 7.5;
          ctx.beginPath();
          ctx.moveTo(tipX, tipY);
          ctx.lineTo(tipX - ux * sz - uy * sz * 0.55, tipY - uy * sz + ux * sz * 0.55);
          ctx.lineTo(tipX - ux * sz + uy * sz * 0.55, tipY - uy * sz - ux * sz * 0.55);
          ctx.closePath();
          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 2.2;
          ctx.stroke();
          ctx.fillStyle = col;
          ctx.fill();

          ctx.beginPath();
          ctx.arc(a.x, a.y, 4, 0, Math.PI * 2);
          ctx.fillStyle = col;
          ctx.fill();
          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 2;
          ctx.stroke();
          ctx.restore();
        }

        // 3. Markers (dimmed at 0.28 alpha, active on top, hovered, selected topmost)
        const markers = (scene.markers || []).filter((m) => Number.isFinite(m.lat) && Number.isFinite(m.lon));
        const projected = markers.map((m) => ({
          m,
          pt: project(m.lat, m.lon),
          r: clamp(Number.isFinite(m.radius) ? m.radius : 7, 4, 24),
        }));
        const selItem = projected.find((it) => it.m.id === scene.selected_id) || null;
        const hovItem = hoverMarker ? (projected.find((it) => it.m.id === hoverMarker.id) || null) : null;
        const dimmed = [];
        const active = [];
        for (const it of projected) {
          if (it === selItem || it === hovItem) continue;
          if (it.m.dimmed) dimmed.push(it);
          else active.push(it);
        }

        const drawMarker = (it, alpha, isSel, isHov) => {
          const col = safeColor(it.m.color, '#2563eb');
          ctx.save();
          ctx.globalAlpha = alpha;
          if (isSel) {
            const pulse = 0.5 + 0.5 * Math.sin((now || 0) * 0.005);
            ctx.beginPath();
            ctx.arc(it.pt.x, it.pt.y, it.r + 5 + pulse * 4, 0, Math.PI * 2);
            ctx.strokeStyle = 'rgba(15, 23, 42, ' + (0.48 - pulse * 0.28).toFixed(3) + ')';
            ctx.lineWidth = 2.2;
            ctx.stroke();

            ctx.beginPath();
            ctx.arc(it.pt.x, it.pt.y, it.r + 3.5, 0, Math.PI * 2);
            ctx.strokeStyle = '#0f172a';
            ctx.lineWidth = 2.2;
            ctx.stroke();
          } else if (isHov) {
            ctx.beginPath();
            ctx.arc(it.pt.x, it.pt.y, it.r + 4, 0, Math.PI * 2);
            ctx.strokeStyle = 'rgba(15, 23, 42, 0.82)';
            ctx.lineWidth = 2;
            ctx.stroke();
          }
          ctx.beginPath();
          ctx.arc(it.pt.x, it.pt.y, it.r, 0, Math.PI * 2);
          ctx.fillStyle = col;
          ctx.fill();
          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 2.5;
          ctx.stroke();
          ctx.restore();
        };

        for (const it of dimmed) drawMarker(it, 0.28, false, false);
        for (const it of active) drawMarker(it, 1, false, false);
        if (hovItem && hovItem !== selItem) drawMarker(hovItem, 1, false, true);
        if (selItem) drawMarker(selItem, 1, true, false);

        // Collision-aware label pills
        const placed = [];
        const pad = 4;
        const overlaps = (b) => placed.some((p) => !(b.x2 + pad < p.x1 || b.x1 - pad > p.x2 || b.y2 + pad < p.y1 || b.y1 - pad > p.y2));
        const drawLabel = (it, dark, force) => {
          const text = String(it.m.label || it.m.id || '');
          if (!text) return false;
          if (it.pt.x < -20 || it.pt.x > width + 20 || it.pt.y < -20 || it.pt.y > height + 20) return false;
          ctx.font = (dark ? '700 ' : '600 ') + '11.5px Inter, system-ui, sans-serif';
          const tw = ctx.measureText(text).width;
          const bw = Math.min(220, tw + 14);
          const bh = 20;
          let bx = it.pt.x + it.r + 7;
          if (bx + bw > width - 52) bx = it.pt.x - it.r - 7 - bw;
          bx = clamp(bx, 8, Math.max(8, width - bw - 52));
          const by = clamp(it.pt.y - bh / 2, 8, Math.max(8, height - bh - 38));
          const box = { x1: bx, y1: by, x2: bx + bw, y2: by + bh };
          if (!force && overlaps(box)) return false;
          roundRectPath(bx, by, bw, bh, 6);
          ctx.fillStyle = dark ? 'rgba(15, 23, 42, 0.94)' : 'rgba(255, 255, 255, 0.92)';
          ctx.fill();
          ctx.strokeStyle = dark ? 'rgba(255, 255, 255, 0.22)' : 'rgba(15, 23, 42, 0.16)';
          ctx.lineWidth = 1;
          ctx.stroke();
          ctx.fillStyle = dark ? '#ffffff' : '#0f172a';
          ctx.textAlign = 'left';
          ctx.textBaseline = 'middle';
          ctx.fillText(text, bx + 7, by + bh / 2, bw - 14);
          placed.push(box);
          return true;
        };

        if (hovItem) drawLabel(hovItem, true, true);
        if (selItem && selItem !== hovItem) drawLabel(selItem, true, true);
        if (scene.show_labels) {
          const ordered = [...active].sort((a, b) => b.r - a.r);
          for (const it of ordered) drawLabel(it, false, false);
        }

        // On-canvas +/- zoom overlay controls
        const btns = zoomBtns();
        const drawBtn = (rect, sym, disabled, hovered) => {
          roundRectPath(rect.x, rect.y, rect.w, rect.h, 7);
          ctx.fillStyle = (hovered && !disabled) ? 'rgba(241, 245, 249, 0.98)' : 'rgba(255, 255, 255, 0.94)';
          ctx.fill();
          ctx.strokeStyle = 'rgba(15, 23, 42, 0.22)';
          ctx.lineWidth = 1;
          ctx.stroke();
          ctx.strokeStyle = disabled ? 'rgba(100, 116, 139, 0.45)' : '#0f172a';
          ctx.lineWidth = 2;
          ctx.lineCap = 'round';
          const mx = rect.x + rect.w / 2, my = rect.y + rect.h / 2;
          ctx.beginPath();
          ctx.moveTo(mx - 5, my);
          ctx.lineTo(mx + 5, my);
          if (sym === '+') {
            ctx.moveTo(mx, my - 5);
            ctx.lineTo(mx, my + 5);
          }
          ctx.stroke();
        };
        drawBtn(btns.in, '+', cam.zoom >= maxZoom - 1e-6, hoverBtn === 'in');
        drawBtn(btns.out, '-', cam.zoom <= minZoom + 1e-6, hoverBtn === 'out');

        // 4. Bottom-right attribution pill
        const attrText = (attribution ? attribution + ' · ' : '') + 'z=' + cam.zoom.toFixed(1);
        ctx.font = '500 11px Inter, system-ui, sans-serif';
        const aw = Math.min(width - 24, ctx.measureText(attrText).width + 18);
        const ah = 22;
        const ax = width - aw - 10;
        const ay = height - ah - 8;
        roundRectPath(ax, ay, aw, ah, 6);
        ctx.fillStyle = 'rgba(15, 23, 42, 0.82)';
        ctx.fill();
        ctx.fillStyle = '#f8fafc';
        ctx.textAlign = 'left';
        ctx.textBaseline = 'middle';
        ctx.fillText(attrText, ax + 9, ay + ah / 2, aw - 18);

        ctx.restore();
        syncTelemetry();
        return !!(selItem && selItem.pt.x >= -40 && selItem.pt.x <= width + 40 && selItem.pt.y >= -40 && selItem.pt.y <= height + 40);
      };

      const frame = (now) => {
        rafId = 0;
        if (!live) return;
        if (draw(now) && !rafId) {
          rafId = requestAnimationFrame(frame);
        }
      };

      const schedule = () => {
        if (!live) return;
        if (!rafId) rafId = requestAnimationFrame(frame);
      };

      const hitMarker = (px, py) => {
        const list = (scene.markers || []).filter((m) => Number.isFinite(m.lat) && Number.isFinite(m.lon));
        const ordered = [];
        for (const m of list) if (m.id === scene.selected_id) ordered.push(m);
        for (const m of list) if (m.id !== scene.selected_id && !m.dimmed) ordered.push(m);
        for (const m of list) if (m.id !== scene.selected_id && m.dimmed) ordered.push(m);
        for (const m of ordered) {
          const pt = project(m.lat, m.lon);
          const r = Math.max(10, clamp(Number.isFinite(m.radius) ? m.radius : 7, 4, 24) + 5);
          if (Math.hypot(px - pt.x, py - pt.y) <= r) return m;
        }
        return null;
      };

      const emitMap = (kind, markerId) => {
        if (!live) return;
        dispatchJsonEvent(getLid(), {
          kind,
          marker_id: markerId,
          center_lat: Number(cam.lat.toFixed(5)),
          center_lon: Number(cam.lon.toFixed(5)),
          zoom: Number(cam.zoom.toFixed(2)),
        });
      };

      const localXY = (e) => {
        const rect = canvas.getBoundingClientRect();
        return { x: e.clientX - rect.left, y: e.clientY - rect.top };
      };

      const resize = () => {
        if (!live) return;
        const rect = el.getBoundingClientRect();
        width = Math.max(320, Math.min(2400, Math.round(rect.width || el.clientWidth || 800)));
        height = Math.max(440, Math.min(1400, Math.round(rect.height || el.clientHeight || 440)));
        dpr = Math.min(2, window.devicePixelRatio || 1);
        canvas.width = Math.round(width * dpr);
        canvas.height = Math.round(height * dpr);
        schedule();
      };

      const onPointerDown = (e) => {
        if (e.button !== 0) return;
        canvas.focus({ preventScroll: true });
        const pt = localXY(e);
        const btn = hitBtn(pt.x, pt.y);
        if (btn) {
          zoomAt(btn === 'in' ? 1 : -1, width / 2, height / 2);
          return;
        }
        const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
        drag = { startX: pt.x, startY: pt.y, cx: c.x, cy: c.y, moved: false, pointerId: e.pointerId };
        canvas.style.cursor = 'grabbing';
        try { canvas.setPointerCapture(e.pointerId); } catch {}
      };

      const onPointerMove = (e) => {
        const pt = localXY(e);
        if (drag) {
          if (Math.hypot(pt.x - drag.startX, pt.y - drag.startY) > 4) drag.moved = true;
          const next = worldToLatLon(drag.cx - (pt.x - drag.startX), drag.cy - (pt.y - drag.startY), cam.zoom);
          cam.lat = next.lat;
          cam.lon = next.lon;
          schedule();
          return;
        }
        const btn = hitBtn(pt.x, pt.y);
        const hm = btn ? null : hitMarker(pt.x, pt.y);
        if (btn !== hoverBtn || hm !== hoverMarker) {
          hoverBtn = btn;
          hoverMarker = hm;
          canvas.style.cursor = (btn || hm) ? 'pointer' : 'grab';
          schedule();
        }
      };

      const onPointerUp = (e) => {
        if (!drag) return;
        const ds = drag;
        drag = null;
        try { canvas.releasePointerCapture(ds.pointerId); } catch {}
        const pt = localXY(e);
        if (!ds.moved) {
          const hit = hitMarker(pt.x, pt.y);
          if (hit) emitMap('select_marker', hit.id);
          else emitMap('clear', '');
        }
        const btn = hitBtn(pt.x, pt.y);
        const hm = btn ? null : hitMarker(pt.x, pt.y);
        canvas.style.cursor = (btn || hm) ? 'pointer' : 'grab';
        schedule();
      };

      const onPointerLeave = () => {
        if (!drag && (hoverMarker || hoverBtn)) {
          hoverMarker = null;
          hoverBtn = null;
          schedule();
        }
      };

      const onDblClick = (e) => {
        const pt = localXY(e);
        if (hitBtn(pt.x, pt.y)) return;
        zoomAt(1, pt.x, pt.y);
      };

      const onWheel = (e) => {
        e.preventDefault();
        stats.syncPreventCount += 1;
        const pt = localXY(e);
        const raw = -e.deltaY * 0.0025;
        const delta = raw > 0 ? clamp(raw, 0.35, 0.85) : clamp(raw, -0.85, -0.35);
        zoomAt(delta, pt.x, pt.y);
      };

      const onKeyDown = (e) => {
        if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(1, width / 2, height / 2);
        } else if (e.key === '-') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          zoomAt(-1, width / 2, height / 2);
        } else if (e.key === '0') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          fitView();
        } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          e.preventDefault();
          stats.syncPreventCount += 1;
          const step = 80;
          const c = latLonToWorld(cam.lat, cam.lon, cam.zoom);
          const dx = e.key === 'ArrowLeft' ? -step : (e.key === 'ArrowRight' ? step : 0);
          const dy = e.key === 'ArrowUp' ? -step : (e.key === 'ArrowDown' ? step : 0);
          const next = worldToLatLon(c.x + dx, c.y + dy, cam.zoom);
          cam.lat = next.lat;
          cam.lon = next.lon;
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

      const ro = new ResizeObserver(resize);
      ro.observe(el);
      resize();

      return {
        update(next) {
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
            } else if (cmd === 'zoom_in') {
              zoomAt(1, width / 2, height / 2);
            } else if (cmd === 'zoom_out') {
              zoomAt(-1, width / 2, height / 2);
            } else if (cmd === 'fit_view') {
              fitView();
            }
          }
          schedule();
        },
        dispose() {
          live = false;
          if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
          ro.disconnect();
          clearCache();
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
if (typeof __wReg === 'function') __wReg('tile_map', { mountAdapter });
"#;

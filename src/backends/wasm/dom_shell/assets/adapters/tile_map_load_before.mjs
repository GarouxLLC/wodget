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

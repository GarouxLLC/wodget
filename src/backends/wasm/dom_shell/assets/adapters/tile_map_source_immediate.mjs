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


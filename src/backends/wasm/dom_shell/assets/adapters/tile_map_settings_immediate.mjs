      const originPrefix = (typeof conf.tile_origin === 'string' && conf.tile_origin !== "'self'")
        ? conf.tile_origin
        : '';
      const template = typeof conf.tile_path_template === 'string'
        ? conf.tile_path_template
        : '/{z}/{x}/{y}.png';
      const minZoom = Number.isInteger(conf.min_zoom) ? Math.max(0, Math.min(20, conf.min_zoom)) : 1;
      const maxZoom = Number.isInteger(conf.max_zoom) ? Math.max(minZoom, Math.min(20, conf.max_zoom)) : 16;

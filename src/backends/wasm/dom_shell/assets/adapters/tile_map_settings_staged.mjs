      const tiles=hostCtx.decide('map.settings',conf);
      if(!tiles)throw Error('invalid tile source');
      const {minZoom,maxZoom}=tiles;

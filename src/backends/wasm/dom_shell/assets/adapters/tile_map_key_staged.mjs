        // Paint may reuse a live image. Only a miss can authorize a new load.
        const cached=tileCache.get(z+'/'+x+'/'+y);
        if(cached){
          tileCache.delete(cached.key);
          tileCache.set(cached.key,cached);
          return cached;
        }
        const {key,url}=hostCtx.decide('map.tile',{tiles,z,x,y});

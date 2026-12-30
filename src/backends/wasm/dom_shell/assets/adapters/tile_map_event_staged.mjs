      const emitMap=(kind,markerId)=>{
        if(!live)return;
        const event=hostCtx.decide('map.action',{kind,markerId,markers:scene.markers.map(m=>m.id),
          lat:Number(cam.lat.toFixed(5)),lon:Number(cam.lon.toFixed(5)),zoom:Number(cam.zoom.toFixed(2))});
        if(event)dispatchJsonEvent(getLid(),event);
      };


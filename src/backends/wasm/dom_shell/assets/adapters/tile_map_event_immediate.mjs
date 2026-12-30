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


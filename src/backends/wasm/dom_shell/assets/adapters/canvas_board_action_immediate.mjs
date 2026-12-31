      const emitEvent = (payload) => {
        if (!live) return;
        dispatchJsonEvent(getLid(), Object.assign({
          kind: '',
          node_id: '',
          target_id: '',
          edge_id: '',
          text_val: '',
          x: 0,
          y: 0,
          w: 0,
          h: 0,
          zoom: Number(cam.scale.toFixed(2)),
        }, payload));
      };


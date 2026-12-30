      const emitEvent=payload=>{
        if(!live)return;
        const event=hostCtx.decide('board.action',{payload,zoom:Number(cam.scale.toFixed(2)),
          nodes:scene.nodes.map(n=>n.id),edges:scene.edges.map(e=>e.id),snap:scene.snap_grid});
        if(event)dispatchJsonEvent(getLid(),event);
      };


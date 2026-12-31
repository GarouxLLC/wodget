      const choose=idx=>{
        if(!live)return;
        const result=hostCtx.decide('point.choose',{idx,points:scene.points});
        if(!result)return;
        active=result.index;
        dispatchJsonEvent(getLid(),result.event);
      };


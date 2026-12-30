      const emitEvent=payload=>{
        if(!live)return;
        const event=hostCtx.decide('graph.action',{payload,nodes:simNodes.map(n=>n.id),links:simLinks.map(l=>l.id)});
        if(event)dispatchJsonEvent(getLid(),event);
      };


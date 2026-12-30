          const result=hostCtx.decide('graph.scene',next||scene);
          if(result.error){hostCtx.recordError(result.error,result.message);return;}
          const prev=scene;
          scene=result.scene;
          scene.links=result.links;

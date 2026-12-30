          const result=hostCtx.decide('board.scene',v);
          if(result.error){recordError(result.error,result.message);return;}
          scene=result.scene;
          const {nodes,edges}=scene;
          activeIdx=result.active;

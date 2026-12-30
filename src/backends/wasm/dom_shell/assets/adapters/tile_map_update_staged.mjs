          const result=hostCtx.decide('map.scene',{scene:next,cam,initializedCam,minZoom,maxZoom,lastCmdSeq});
          if(result.error){recordError(result.error,result.message);return;}
          scene=result.scene;
          Object.assign(cam,result.cam);
          initializedCam=true;
          const cmd=result.command;
          if(cmd){
            lastCmdSeq=result.seq;
            if(cmd==='pan_to'){
              // The camera is already updated above.

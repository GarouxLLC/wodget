          const next=hostCtx.decide('point.scene',{scene:v,hoverIdx});
          if(next.error){hostCtx.recordError(next.error,next.message);return;}
          scene=next.scene;
          active=next.active;
          hoverIdx=next.hover;

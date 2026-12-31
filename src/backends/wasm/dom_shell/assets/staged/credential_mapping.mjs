      const w=new BW();
      w.u8(CREDENTIAL_ERROR);
      w.u32(errCode);
      const result=observeFacts(w);
      const code=result.s(),message=result.s();
      result.end();
      return {ok:false,errCode,code,message,blocked:true};

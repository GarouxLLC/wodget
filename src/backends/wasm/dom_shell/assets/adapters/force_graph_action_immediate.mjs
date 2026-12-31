      const emitEvent = (payload) => {
        if (!live) return;
        dispatchJsonEvent(getLid(), payload);
      };


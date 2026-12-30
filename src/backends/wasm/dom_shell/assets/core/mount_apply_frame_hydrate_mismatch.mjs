      if (
        vfRes.rc === ERR_DOM_HYDRATION_MISMATCH
        && isHydrateFrame
        && hydrationGateActive
        && hydrationGateHold
        && typeof HydrationMismatchError === 'function'
      ) {
        const mismatchErr = new HydrationMismatchError(`SSR_HYDRATION_MISMATCH: structural DOM mismatch during hydration for actor ${frameActorIdx} (rc=${vfRes.rc}, opIdx=${failIdx})`);
        mismatchErr.brokerStatus = vfRes.rc;
        mismatchErr.failingIndex = failIdx;
        throw mismatchErr;
      }

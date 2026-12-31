          }
        }
      } else if (op === 5) {
        const id = r.u32(), el = nodes.get(id), k = r.str();
        if (el) {
          if (!canMutatePatchNode(el, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor RemoveAttr denied');
          } else if (k === 'style') clearInlineStyle(el);
          else if (k === 'native:range') el._rangePlan = null;
          else if (k === 'multiple') { el.multiple = false; el.removeAttribute('multiple'); }
          else if (el.tagName === 'IMG' && k === 'src') syncImgSrc(el, null);
          else if ((strictHydrationHold || isHydrationGateBlocked()) && (k === 'aria-live' || k === 'role') && shouldDeferLiveWrite(el)) {
            const applyLiveRemoveAttr = () => {
              if (!stats.disposed && nodes.get(id) === el && canMutatePatchNode(el, expectedActorIdx)) {
                el.removeAttribute(k);
              }
            };
            queueDeferredDomOp(expectedActorIdx, applyLiveRemoveAttr, el, k);
          }

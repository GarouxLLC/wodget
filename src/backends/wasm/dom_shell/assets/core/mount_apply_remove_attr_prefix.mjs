          }
        }
      } else if (op === 5) {
        const el = nodes.get(r.u32()), k = r.str();
        if (el) {
          if (!canMutatePatchNode(el, expectedActorIdx)) {
            stats.blockedAttacks += 1;
            recordError('denied', 'cross-actor RemoveAttr denied');
          } else if (k === 'style') clearInlineStyle(el);
          else if (k === 'native:range') el._rangePlan = null;
          else if (k === 'multiple') { el.multiple = false; el.removeAttribute('multiple'); }
          else if (el.tagName === 'IMG' && k === 'src') syncImgSrc(el, null);

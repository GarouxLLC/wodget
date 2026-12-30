    if (el && el.nodeType === 1) {
      const cid = el.getAttribute && el.getAttribute('data-wodget-cid');
      if (cid && journal.edits.delete(cid)) {
        el.removeAttribute('data-wodget-cid');
      }
      if (el.tagName === 'INPUT' && el.type === 'radio') {
        const groupName = el.getAttribute('name') || el.getAttribute('group') || '';
        if (groupName) {
          const fScope = formScopeKey(el, root);
          for (const [k, existing] of Array.from(journal.edits.entries())) {
            if (existing.kind === 'radio' && existing.groupName === groupName && existing.formScope === fScope) {
              journal.edits.delete(k);
              if (root && root.querySelectorAll) {
                for (const cand of root.querySelectorAll('[data-wodget-cid]')) {
                  if (cand.getAttribute('data-wodget-cid') === k) {
                    cand.removeAttribute('data-wodget-cid');
                  }
                }
              }
            }
          }
        }
      }
    }

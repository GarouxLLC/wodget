
hostAdapters.document_preview = {
  validate() {},
  create(el,emit,scope) {
    // The compiler's template object identifies the surface, branch and
    // capability. Repeated instances of that object also need every row key.
    const keys = [];
    for (let p = scope.owner; p; p = p.parent) {
      if (p.rowKey !== undefined) keys.push(p.rowKey);
    }
    const view = documentPreview(scope.actor,el,emit,scope.configuration, value => {
      const now = scope.readCurrent();
      return !scope.signal.aborted && now?.id === value?.id && now?.revision === value?.revision;
    },scope.actor.preparation?.recovering===true,scope.site,keys);
    return {
      ...view,
      dispose() {
        // A keyed deletion or branch switch may precede a failing sibling
        // commit. Keep the accepted browsing context until that turn settles.
        try {
          if (scope.actor.preparation && !scope.actor.preparation.recovering) view.park();
        } finally {
          view.dispose();
        }
      }
    };
  }
};

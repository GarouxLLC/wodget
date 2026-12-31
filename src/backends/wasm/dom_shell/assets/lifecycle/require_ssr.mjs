  if (confirmReplay && !(rootEl.dataset && rootEl.dataset.wodgetSsr === 'true')) {
    throw new Error('SSR document required');
  }

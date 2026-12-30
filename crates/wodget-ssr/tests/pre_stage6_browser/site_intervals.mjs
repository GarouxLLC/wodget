// Read after the host signal. No changes to the host page or asset requests.
Promise.resolve((() => {
  const [nav] = performance.getEntriesByType('navigation');
  const resources = performance.getEntriesByType('resource')
    .filter(r => r.encodedBodySize > 0);
  const round = Math.round;
  return {
    document: round(nav.responseEnd),
    interactive: round(nav.domInteractive),
    load: round(nav.loadEventEnd),
    last: round(Math.max(...resources.map(r => r.responseEnd))),
    slowest: resources.sort((a,b) => b.duration - a.duration).slice(0,3)
      .map(r => [new URL(r.name).pathname, round(r.startTime), round(r.requestStart),
        round(r.responseStart), round(r.responseEnd)]),
  };
})())

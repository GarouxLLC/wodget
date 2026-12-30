(async () => {
  const root = document.querySelector('main');
  async function run(path, config) {
    const { mount } = await import(path);
    const hooks = [], snapshots = [];
    const app = await mount(root, { config, onFrameCommit: event => hooks.push(event) });
    function capture() {
      const snapshot = app.getStats();
      const { telemetry, frameApplyCount, domCommitCount, patchTotal, reconcileCount,
        actionsTotal, rendersTotal, stateCommitsTotal, vdomNodesLive } = snapshot;
      snapshots.push({ telemetry, atRead:telemetry.slice(), frameApplyCount, domCommitCount, patchTotal, reconcileCount,
        actionsTotal, rendersTotal, stateCommitsTotal, vdomNodesLive });
      if (frameApplyCount !== hooks.length) throw Error('missing publication');
    }
    capture();
    const [first, second] = root.querySelectorAll('button');
    for (const button of [first, second, second, first]) {
      button.click();
      capture();
    }
    if (first.textContent !== '2' || second.textContent !== '12') throw Error('clicks lost');
    if (snapshots[0].telemetry !== snapshots[4].telemetry ||
        snapshots[0].atRead[5] === snapshots[4].atRead[5]) throw Error('live telemetry');
    app.unmount();
    capture();
    if (snapshots.at(-1).vdomNodesLive || root.childNodes.length) throw Error('live after disposal');
    return { hooks, snapshots };
  }
  return [await run('/reference.mjs', '/reference.json'),
    await run('/dom-shell.mjs', '/manifest.json')];
})()

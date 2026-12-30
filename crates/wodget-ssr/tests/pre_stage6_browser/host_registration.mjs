(async () => {
  const {mount} = await import('/dom-shell.mjs');
  const root = document.querySelector('main');
  const base = await (await fetch('/manifest.json')).json();
  const config = () => ({
    ...base,
    host_ops: {
      watch: {adapter:'history_watch',kind:'stream'},
      load: {adapter:'session_info',kind:'query'},
    },
    actor_host_ops: [['watch'],['load','watch']],
  });
  let rejected = 0, frames = 0;
  const start = cfg => mount(root, {config:cfg,assetBase:location.origin+'/',onFrameCommit:()=>frames++});
  for (const edit of [
    cfg => cfg.actor_host_ops[1].push('load'),
    cfg => cfg.actor_host_ops[0].push('missing'),
    cfg => cfg.actor_host_ops.pop(),
    cfg => cfg.host_ops.watch.adapter = 'unknown',
    cfg => cfg.actor_host_ops[0][0] = 42,
    cfg => delete cfg.actor_host_ops,
  ]) {
    const bad = config();
    edit(bad);
    try {
      const app = await start(bad);
      app.unmount();
      throw Error('accepted malformed registration');
    } catch (e) {
      if (e.code !== 'HOST_GRANTS_INIT_FAILED') throw e;
      rejected++;
    }
    if (frames || root.childNodes.length) throw Error('registration leaked a frame');
  }
  const caller = config();
  const mounting = start(caller);
  caller.actor_host_ops[0].push('unknown');
  caller.host_ops.watch.adapter = 'changed';
  const app = await mounting;
  if (app.getStats().isolatedActorFaults) throw Error('registration failed');
  app.unmount();
  if (root.childNodes.length) throw Error('registration retained nodes');
  return {rejected,frames};
})()

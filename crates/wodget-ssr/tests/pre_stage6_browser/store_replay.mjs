(async () => {
  const { mount } = await import('/dom-shell.mjs');
  const html = await (await fetch('/fixture')).text();
  const results = [];
  for (const mode of ['valid', 'duplicate', 'changed', 'missing', 'split', 'across']) {
    const doc = new DOMParser().parseFromString(html, 'text/html');
    for (const module of doc.body.querySelectorAll('script[type=module]')) module.remove();
    const script = doc.querySelector('script[data-wodget-replay="a1"]');
    const replay = JSON.parse(script.textContent);
    const row = {kind:'store_update', store:'shared', field:'theme',
      value_json:'"light"', relay_seq:1, relay_batch:5, tx_id:9};
    const next = {...row, field:'count', value_json:'0', relay_seq:2};
    if (mode === 'changed') next.tx_id = 10;
    if (mode === 'missing') delete next.tx_id;
    replay.store_updates = [row, mode === 'duplicate' ? row : next];
    if (mode === 'split') replay.store_updates.splice(1, 0, {...row, relay_batch:6, relay_seq:3});
    if (mode === 'across') replay.entries.unshift(replay.store_updates.pop());
    script.textContent = JSON.stringify(replay);
    document.body.replaceChildren(...doc.body.childNodes);
    const root = document.querySelector('[data-wodget-ssr=true]');
    let confirmations = 0, frames = 0;
    try {
      const app = await mount(root, {config:'/manifest.json', onFrameCommit() { frames++; }, confirmReplay(receipt) {
        confirmations++;
        return receipt.consumed.filter(item => item.actor===1 && item.kind==='store_update').length===2;
      }});
      results.push({confirmations, hydrated:app.getStats().hydrated, text:root.querySelector('.first').textContent});
      app.unmount();
    } catch (err) {
      results.push({mode, confirmations, frames, error:String(err)});
    }
  }
  return results;
})()

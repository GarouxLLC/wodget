(async () => {
  const { mount } = await import('/dom-shell.mjs');
  const html = await (await fetch('/fixture')).text();
  const results = [];
  for (const invalid of [false, true]) {
    const doc = new DOMParser().parseFromString(html, 'text/html');
    for (const module of doc.body.querySelectorAll('script[type=module]')) module.remove();
    const script = doc.querySelector('script[data-wodget-replay="a1"]');
    const replay = JSON.parse(script.textContent);
    const row = {kind:'store_update', store:'shared', field:'theme',
      value_json:'"light"', relay_seq:1, relay_batch:5};
    replay.store_updates = [row, invalid ? row : {...row, field:'count', value_json:'0', relay_seq:2}];
    script.textContent = JSON.stringify(replay);
    document.body.replaceChildren(...doc.body.childNodes);
    const root = document.querySelector('[data-wodget-ssr=true]');
    let confirmations = 0;
    try {
      const app = await mount(root, {config:'/manifest.json', confirmReplay(receipt) {
        confirmations++;
        return receipt.consumed.filter(item => item.actor===1 && item.kind==='store_update').length===2;
      }});
      results.push({confirmations, hydrated:app.getStats().hydrated, text:root.querySelector('.first').textContent});
      app.unmount();
    } catch (err) {
      results.push({confirmations, error:String(err)});
    }
  }
  return results;
})()

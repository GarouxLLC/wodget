(async()=>{
    globalThis.paintRows=[];
    for(const k of [0,1]){
      const root=document.createElement('main');
      root.style.cssText='position:fixed;left:0;top:'+(k*100)+'px';
      document.body.append(root);
      const {mount}=await import(k?'/dom-shell.mjs':'/reference.mjs');
      const app=await mount(root,{config:k?'/manifest.json':'/reference.json'});
      const button=root.querySelector('button');
      if(button.getBoundingClientRect().height<=0)throw Error('hidden fixture');
      paintRows.push({app,root,button});
    }
    await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(()=>done())));
})()

(async()=>{
    for(let i=0;i<100;i++){
      for(const k of [i%2,1-i%2]){
        await new Promise(resolve=>requestAnimationFrame(()=>{
          performance.mark('whst'+k);
          paintRows[k].button.click();
          resolve();
        }));
      }
    }
    await new Promise(done=>requestAnimationFrame(()=>done()));
    performance.clearMarks('whst0');
    performance.clearMarks('whst1');
    return paintRows.map(row=>row.button.textContent);
})()

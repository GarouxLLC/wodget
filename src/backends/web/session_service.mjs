 if(adapter==='session_info'){
  return {available:sessionStorage.getItem('interface-signed-out')!=='yes',principal:'user:local:synthetic-user',name:'Synthetic member'};
 }
 if(adapter==='session_end'){
  sessionStorage.setItem('interface-signed-out','yes');
  window.dispatchEvent(new Event('wodget:revoke-views'));
  return {};
 }

//! Pure accounting decisions. No DOM, payload parsing or browser effects.
pub const SOURCE: &str = r#"
function createDocumentRetention(){
 const actors=new Map(),actorRoots=new Map(),roots=new Map(),backings=new Map();let bytes=0;
 const fail=code=>{throw Error(code);},identity=()=>Object.freeze({});
 const amount=n=>{if(!Number.isSafeInteger(n)||n<0)fail('Limit');return n;};
 const kind=k=>{if(k!=='document'&&k!=='text')fail('InvalidReservation');return k==='document';};
 function usage(a){const u=actors.get(a);if(!u)fail('Retired');return {...u};}
 function root(a,r){usage(a);const entry=roots.get(r);if(!entry)fail('Retired');if(entry.actor!==a)fail('Owner');return entry;}
 function entry(a,b){usage(a);const e=backings.get(b);if(!e)fail('Retired');if(e.actor!==a)fail('Owner');return e;}
 function capacity(a,total,documents,count){const old=usage(a);if(total>@ACTOR_BYTES@||documents>@ACTOR_DOCUMENTS@||count>@ACTOR_ROOTS@||bytes-old.bytes+total>@SESSION_BYTES@)fail('Limit');}
 function values(a,aliases){usage(a);if(!Array.isArray(aliases)||aliases.length>@ROOT_ALIASES@)fail('Limit');const set=new Set();for(const b of aliases){entry(a,b);set.add(b);}return set;}
 function drop(a,retained){const retired=[],u=actors.get(a);
  if(retained instanceof Set){for(const b of retained){const e=backings.get(b);e.roots--;if(e.roots===0){backings.delete(b);u.bytes-=e.bytes;u.documents-=e.document?1:0;bytes-=e.bytes;retired.push(b);}}}
  else {u.bytes-=retained.bytes;u.documents-=retained.document?1:0;bytes-=retained.bytes;}
  return retired;
 }
 function release(a,r){const e=root(a,r);roots.delete(r);actorRoots.get(a).delete(r);actors.get(a).roots--;return drop(a,e.retained);}
 return Object.freeze({
  actor(){const a=identity();actors.set(a,{bytes:0,documents:0,roots:0});actorRoots.set(a,new Set());return a;},
  usage,sessionBytes(){return bytes;},
  reserve(a,n,k){const old=usage(a),document=kind(k);amount(n);const total=amount(old.bytes+n);capacity(a,total,old.documents+(document?1:0),old.roots+1);
   const r=identity();roots.set(r,{actor:a,retained:{bytes:n,document}});actors.set(a,{bytes:total,documents:old.documents+(document?1:0),roots:old.roots+1});bytes+=n;actorRoots.get(a).add(r);return r;
  },
  admit(a,r,n,k){const e=root(a,r),document=kind(k);amount(n);const reservation=e.retained;
   if(reservation instanceof Set||reservation.document!==document||n>reservation.bytes)fail('InvalidReservation');
   const b=identity();backings.set(b,{actor:a,document,bytes:n,roots:1});e.retained=new Set([b]);actors.get(a).bytes-=reservation.bytes-n;bytes-=reservation.bytes-n;return b;
  },
  retain(a,aliases){const set=values(a,aliases),old=usage(a);capacity(a,old.bytes,old.documents,old.roots+1);
   const r=identity();for(const b of set)backings.get(b).roots++;roots.set(r,{actor:a,retained:set});actors.get(a).roots++;actorRoots.get(a).add(r);return r;
  },
  replace(a,r,aliases){const e=root(a,r),set=values(a,aliases);for(const b of set)backings.get(b).roots++;const old=e.retained;e.retained=set;return drop(a,old);},
  release,
  retire(a){usage(a);const retired=[];for(const r of actorRoots.get(a))retired.push(...release(a,r));actors.delete(a);actorRoots.delete(a);return retired;}
 });
}
"#;

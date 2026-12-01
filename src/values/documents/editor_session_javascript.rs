//! Web target for the editor's receipt protocol. Fingerprints are supplied by
//! the host's SHA-256 boundary; this state machine holds no document payloads.
pub const SOURCE: &str = r#"
function createDocumentEditorSession(input,incarnation,state=null){
 const u64=n=>{if(typeof n!=='string'||!/^(0|[1-9][0-9]*)$/.test(n)||BigInt(n)>18446744073709551615n)throw Error('schema');return BigInt(n);},id=s=>typeof s==='string'&&s.isWellFormed()&&s.length>0&&new TextEncoder().encode(s).length<=__IFC_LIMIT_editor_id_bytes__;
 const valid=i=>{if(!id(i.session_id)||!id(incarnation)||(i.ack_sequence===null)!==(i.ack_incarnation===null))throw Error('schema');u64(i.revision);u64(i.reset_epoch);if(i.ack_sequence!==null){u64(i.ack_sequence);if(!id(i.ack_incarnation))throw Error('schema');}};
 valid(input);let session=input.session_id,revision=input.revision,reset=input.reset_epoch,sequence=0n,acknowledged=0n,document=input.fingerprint,receipts=[];
 if(state)({session,revision,reset,sequence,acknowledged,document,receipts}=state);
 const same=(a,b)=>a.digest===b.digest&&a.bytes===b.bytes;
 return {sequence:()=>String(sequence),revision:()=>revision,resetEpoch:()=>reset,incarnation:()=>incarnation,session:()=>session,dirty:()=>sequence>acknowledged,
  fork:()=>createDocumentEditorSession(input,incarnation,{session,revision,reset,sequence,acknowledged,document,receipts:receipts.slice()}),
  edited(fingerprint=null){if(sequence===18446744073709551615n)throw Error('limit');sequence++;document=fingerprint;return String(sequence);},
  published(fingerprint,at=String(sequence)){const seq=u64(at);if(seq>sequence)throw Error('schema');if(seq===sequence)document=fingerprint;if(receipts.some(r=>r.sequence===seq))return;receipts.push({sequence:seq,document:fingerprint});if(receipts.length>__IFC_LIMIT_editor_receipts__)receipts.shift();},
  update(i,fresh){try{valid(i);}catch{return 'invalid_input';}const newSession=i.session_id!==session;if(!newSession&&u64(i.reset_epoch)<u64(reset))return 'invalid_input';
   if(newSession||u64(i.reset_epoch)>u64(reset)){if(fresh===incarnation||!id(fresh))return 'invalid_input';session=i.session_id;incarnation=fresh;revision=i.revision;reset=i.reset_epoch;sequence=0n;acknowledged=0n;document=i.fingerprint;receipts=[];return newSession?'session_changed':'explicit_reset';}
   if(i.ack_sequence!==null){if(i.ack_incarnation!==incarnation)return 'stale_owner';const seq=u64(i.ack_sequence);if(u64(i.revision)<=u64(revision)||seq<=acknowledged)return 'unchanged';if(seq>sequence)return 'invalid_ack';const receipt=receipts.find(r=>r.sequence===seq);if(!receipt)return 'ack_expired';if(!same(receipt.document,i.fingerprint))return 'invalid_ack';revision=i.revision;acknowledged=seq;return 'acknowledged';}
   if(u64(i.revision)<=u64(revision))return 'unchanged';if(document!==null&&same(document,i.fingerprint)){revision=i.revision;return 'unchanged';}if(sequence>acknowledged)return 'conflict';revision=i.revision;document=i.fingerprint;receipts=[];return 'replace';
  }
 };
}
"#;

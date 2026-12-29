//! Ordinary wire codec wrappers (retired built-in document/doc_text wire special cases).
pub(crate) const SOURCE: &str = r#"
function contentPlan(){return {special:false,bytes:__IFC_LIMIT_value_bytes__};}
function contentDecode(a,_h,raw,type,live=()=>a.live,_policy,parsed=undefined){
 if(!live())fail('CANCELLED');
 return typedLocal(a,wireDecode(parsed===undefined?wireParse(raw):parsed,type),type);
}
function contentEncode(_a,value,type){return wireEncode(value,type);}
function responseValue(_context,raw,type){return typed(wireDecode(wireParse(raw),type),type);}
"#;

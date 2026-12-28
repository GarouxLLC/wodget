//! Retired document-value handle retention stubs. Documents are ordinary Wodget
//! records; no actor-local handle store or retention table exists.
pub(crate) const SOURCE: &str = r#"
function contentBranded(){return false;}
function contentObserve(_a,_t,v){return v;}
function contentKey(_a,v){return JSON.stringify(v);}
function contentRelease(){}
function contentTransfer(){}
function contentDisposeScopes(){}
function contentRetain(){}
"#;

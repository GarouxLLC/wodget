//! Deterministic keyed-range plan. Web applies this plan to mounted ranges.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Patch {
    Remove {
        key: String,
    },
    Place {
        key: String,
        before: Option<String>,
        reuse: bool,
    },
}
pub fn reconcile(old: &[String], new: &[String]) -> Result<Vec<Patch>, &'static str> {
    if old.len() > crate::limits::list_items() || new.len() > crate::limits::list_items() {
        return Err("size");
    }
    let old_set: BTreeSet<_> = old.iter().collect();
    let new_set: BTreeSet<_> = new.iter().collect();
    if old_set.len() != old.len() || new_set.len() != new.len() {
        return Err("duplicate key");
    }
    if old == new {
        return Ok(Vec::new());
    }
    let mut out: Vec<_> = old
        .iter()
        .filter(|k| !new_set.contains(k))
        .map(|k| Patch::Remove { key: k.clone() })
        .collect();
    let order: Vec<_> = old.iter().filter(|k| new_set.contains(k)).collect();
    // Linked neighbors allow constant-count map operations per placement;
    // neither locating a key nor moving it scans or shifts the whole order.
    let mut links: BTreeMap<_, _> = order
        .iter()
        .enumerate()
        .map(|(i, key)| {
            (
                *key,
                (
                    i.checked_sub(1).map(|j| order[j]),
                    order.get(i + 1).copied(),
                ),
            )
        })
        .collect();
    let mut tail = order.last().copied();
    let mut before = None;
    for key in new.iter().rev() {
        let position = links.get(key).copied();
        let already = position.is_some_and(|(_, next)| next == before);
        if !already {
            if let Some((prev, next)) = position {
                if let Some(prev) = prev {
                    links.get_mut(prev).unwrap().1 = next;
                }
                if let Some(next) = next {
                    links.get_mut(next).unwrap().0 = prev;
                } else {
                    tail = prev;
                }
            }
            let prev = before.map_or(tail, |next| links[next].0);
            if let Some(prev) = prev {
                links.get_mut(prev).unwrap().1 = Some(key);
            }
            if let Some(next) = before {
                links.get_mut(next).unwrap().0 = Some(key);
            } else {
                tail = Some(key);
            }
            links.insert(key, (prev, before));
            out.push(Patch::Place {
                key: key.clone(),
                before: before.cloned(),
                reuse: old_set.contains(key),
            });
        }
        before = Some(key);
    }
    Ok(out)
}
/// Same closed operation vocabulary as the reference model; runtime keys retain number/text identity.
pub(crate) const SOURCE: &str = r#"
function keyPlan(old,next){
 if(new Set(old).size!==old.length||new Set(next).size!==next.length)fail('DUPLICATE_KEY');
 if(old.length===next.length&&old.every((key,i)=>key===next[i]))return [];
 const prior=new Set(old),wanted=new Set(next),order=old.filter(k=>wanted.has(k)),patches=old.filter(k=>!wanted.has(k)).map(key=>({kind:'remove',key}));
 const links=new Map(order.map((key,i)=>[key,{prev:i?order[i-1]:null,next:i+1<order.length?order[i+1]:null}]));
 let tail=order.length?order[order.length-1]:null;
 let before=null;
 for(let i=next.length-1;i>=0;i--){const key=next[i],link=links.get(key);
 if(!(link&&link.next===before)){
 if(link){if(link.prev!==null)links.get(link.prev).next=link.next;if(link.next!==null)links.get(link.next).prev=link.prev;else tail=link.prev;}
 const prev=before===null?tail:links.get(before).prev;
 if(prev!==null)links.get(prev).next=key;if(before!==null)links.get(before).prev=key;else tail=key;
 links.set(key,{prev,next:before});
 patches.push({kind:'place',key,before,reuse:prior.has(key)});
 }before=key;}
 return patches;
}
"#;

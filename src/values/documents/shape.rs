//! Bounded memoized schema planning for content response frames.
use crate::ast::{Program, Record, Type, Union};
use std::collections::{BTreeMap, BTreeSet};
pub fn contains(program: &Program, ty: &Type) -> Result<bool, String> {
    let (documents, texts) = slots(program, ty)?;
    Ok(documents != 0 || texts != 0)
}
struct Planner<'a> {
    records: BTreeMap<&'a str, &'a Record>,
    unions: BTreeMap<&'a str, &'a Union>,
    active: BTreeSet<String>,
    cache: BTreeMap<String, (usize, usize)>,
    work: usize,
}
impl Planner<'_> {
    fn slots(&mut self, ty: &Type, depth: usize) -> Result<(usize, usize), String> {
        self.work = self.work.saturating_add(1);
        if depth > crate::limits::document_schema_depth()
            || self.work > crate::limits::document_schema_work()
        {
            return Err("document schema work budget".into());
        }
        Ok(match ty {
            Type::Document | Type::DocumentValue => (1, 0),
            Type::DocText => (0, 1),
            Type::List(t) => {
                let (a, b) = self.slots(t, depth + 1)?;
                (
                    a.saturating_mul(crate::limits::list_items())
                        .min(crate::limits::content_slots()),
                    b.saturating_mul(crate::limits::list_items())
                        .min(crate::limits::content_slots()),
                )
            }
            Type::Option(t)
            | Type::Patch(t)
            | Type::Outcome(t)
            | Type::Snapshot(t)
            | Type::QueryEntry(t)
            | Type::Form(t)
            | Type::Submission(t)
            | Type::Issue(t)
            | Type::Flags(t) => self.slots(t, depth + 1)?,
            Type::Record(name) => {
                if let Some(v) = self.cache.get(name) {
                    return Ok(*v);
                }
                if !self.active.insert(name.clone()) {
                    return Err("recursive document schema".into());
                }
                let mut out = (0usize, 0usize);
                if let Some(r) = self.records.get(name.as_str()).copied() {
                    for f in &r.fields {
                        let (a, b) = self.slots(&f.ty, depth + 1)?;
                        out = (
                            out.0.saturating_add(a).min(crate::limits::content_slots()),
                            out.1.saturating_add(b).min(crate::limits::content_slots()),
                        );
                    }
                } else if let Some(u) = self.unions.get(name.as_str()).copied() {
                    for (_, payload) in &u.variants {
                        let t = payload.as_ref().unwrap_or(&Type::Null);
                        let (a, b) = self.slots(t, depth + 1)?;
                        out = (out.0.max(a), out.1.max(b));
                    }
                }
                self.active.remove(name);
                self.cache.insert(name.clone(), out);
                out
            }
            _ => (0, 0),
        })
    }
}
/// Declared slots determine frame allowance, independently of ordinary fields.
/// Actual decoded special fields are also capped at eight across the response.
fn slots(program: &Program, ty: &Type) -> Result<(usize, usize), String> {
    // Public codec callers may supply an unadmitted Program. Bound index
    // construction separately from visits reachable from this value's type,
    // which use the same accounting as contentPlan in the browser.
    if program.records.len().saturating_add(program.unions.len()) > crate::limits::schema_work() {
        return Err("document schema index budget".into());
    }
    let mut planner = Planner {
        records: program
            .records
            .iter()
            .map(|r| (r.name.as_str(), r))
            .collect(),
        unions: program
            .unions
            .iter()
            .map(|u| (u.name.as_str(), u))
            .collect(),
        active: BTreeSet::new(),
        cache: BTreeMap::new(),
        work: 0,
    };
    planner.slots(ty, 0)
}
pub fn frame_limit(program: &Program, ty: &Type) -> Result<usize, String> {
    let (documents, texts) = slots(program, ty)?;
    Ok(if documents == 0 && texts == 0 {
        crate::limits::value_bytes()
    } else {
        documents
            .saturating_mul(4)
            .saturating_add(texts)
            .saturating_add(2)
            .saturating_mul(1024 * 1024)
            .min(crate::limits::content_wire_bytes())
    })
}

//! Shared table construction for early stream validation and mount.
use super::*;
use crate::dom_broker::{DomSlotDecl, InitDomSlotsInput, is_valid_slot_name};
use crate::transport::JsonVal;
use actor_broker_checked::surfaces::MAX_SLOTS;
use std::collections::BTreeSet;

const PER_ACTOR: usize = 64;
pub(super) struct Table {
    pub slots: InitDomSlotsInput,
    pub names: Vec<String>,
    pub declared: usize,
}

#[derive(Debug, PartialEq)]
pub(super) enum Invalid {
    Wire(i32),
    Surface,
    Conflict,
}

impl From<i32> for Invalid {
    fn from(code: i32) -> Self {
        Self::Wire(code)
    }
}
impl From<()> for Invalid {
    fn from(_: ()) -> Self {
        Self::Surface
    }
}

pub(super) fn decode(bytes: &[u8]) -> Result<Table, Invalid> {
    let mut r = Reader(bytes);
    // An impossible actor count separates observations from the original
    // explicit slot declarations used by existing WHST callers.
    if r.u32()? != u32::MAX {
        return Ok(Table {
            slots: decode_init_dom_slots(bytes)?,
            names: Vec::new(),
            declared: 0,
        });
    }
    let actor_count = r.u32()? as usize;
    if actor_count == 0 || actor_count > crate::wire::MAX_VEC_LEN {
        return Err(Invalid::Surface);
    }
    let mut names = Vec::with_capacity(actor_count);
    for _ in 0..actor_count {
        names.push(r.text()?.to_owned());
    }
    let declarations = JsonVal::parse(r.text()?)?;
    r.end()?;
    let mut counts = vec![0usize; actor_count];
    let mut seen = BTreeSet::new();
    let mut slots = Vec::new();
    declarations.each(|row| {
        let name = row
            .get("slot_id")
            .and_then(JsonVal::text)
            .ok_or(Invalid::Surface)?;
        let owner = row
            .get("actor_idx")
            .and_then(JsonVal::uint)
            .ok_or(Invalid::Surface)? as usize;
        if !is_valid_slot_name(name)
            || owner >= actor_count
            || slots.len() == MAX_SLOTS
            || row
                .get("actor_name")
                .is_some_and(|n| n.text() != Some(names[owner].as_str()))
        {
            return Err(Invalid::Surface);
        }
        if !seen.insert(name.to_owned()) {
            return Err(Invalid::Conflict);
        }
        counts[owner] += 1;
        if counts[owner] > PER_ACTOR {
            return Err(Invalid::Surface);
        }
        slots.push(DomSlotDecl {
            slot_id: slots.len() + 1,
            actor_idx: owner,
            parent_slot: None,
            slot_name: name.to_owned(),
        });
        Ok(())
    })?;
    let declared = slots.len();
    for actor_idx in 0..actor_count {
        if slots.len() == MAX_SLOTS {
            break;
        }
        let slot_name = format!("a{actor_idx}");
        if !seen.contains(&slot_name) {
            slots.push(DomSlotDecl {
                slot_id: slots.len() + 1,
                actor_idx,
                parent_slot: None,
                slot_name,
            });
        }
    }
    Ok(Table {
        slots: InitDomSlotsInput {
            actor_count,
            slots,
            nested_pairs: Vec::new(),
        },
        names,
        declared,
    })
}

impl Table {
    pub fn observations(&self) -> Vec<u8> {
        if self.names.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        out.extend((self.declared as u32).to_le_bytes());
        out.extend((self.slots.slots.len() as u32).to_le_bytes());
        for slot in &self.slots.slots {
            out.extend((slot.slot_name.len() as u32).to_le_bytes());
            out.extend(slot.slot_name.as_bytes());
            out.extend((slot.actor_idx as u32).to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn table(json: &str) -> Result<Table, Invalid> {
        let mut data = vec![255; 4];
        data.extend(2u32.to_le_bytes());
        for text in ["first", "second", json] {
            data.extend((text.len() as u32).to_le_bytes());
            data.extend(text.as_bytes());
        }
        decode(&data)
    }
    #[test]
    fn explicit_names_win_and_slot_ids_are_dense() {
        let t=table(r#"[{"slot_id":"a1","actor_idx":0},{"slot_id":"bar","actor_idx":1,"actor_name":"second"}]"#).unwrap();
        assert_eq!(t.declared, 2);
        let rows = t
            .slots
            .slots
            .iter()
            .map(|s| (s.slot_id, s.slot_name.as_str(), s.actor_idx))
            .collect::<Vec<_>>();
        assert_eq!(rows, [(1, "a1", 0), (2, "bar", 1), (3, "a0", 0)]);
    }
    #[test]
    fn surface_validation_precedes_publication() {
        let row = r#"{"slot_id":"foo","actor_idx":0}"#;
        assert!(matches!(
            table(&format!("[{row},{row}]")),
            Err(Invalid::Conflict)
        ));
        for bad in [
            "null",
            "{}",
            r#"[{"slot_id":"7foo","actor_idx":0}]"#,
            r#"[{"slot_id":"a","actor_idx":2}]"#,
            r#"[{"slot_id":"f","actor_idx":0,"actor_name":"second"}]"#,
        ] {
            assert!(matches!(table(bad), Err(Invalid::Surface)));
        }
        let rows = (0..65)
            .map(|i| row.replace("foo", &format!("s{i}")))
            .collect::<Vec<_>>();
        assert!(table(&format!("[{}]", rows[..64].join(","))).is_ok());
        assert!(matches!(
            table(&format!("[{}]", rows.join(","))),
            Err(Invalid::Surface)
        ));
    }
}

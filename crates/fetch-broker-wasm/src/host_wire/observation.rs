//! Compare the browser's ordered DOM observations against the retained
//! inspection for this ticket. Nothing is published until ADOPT succeeds.
use super::*;
pub(super) fn observed(commands: &[u8], mut facts: Reader<'_>) -> Result<bool, i32> {
    let mut expected = Reader(commands);
    while !expected.0.is_empty() {
        let tag = expected.u16()?;
        let length = expected.u32()?;
        let mut row = Reader(expected.take(length as usize)?);
        row.u32()?; // patch index
        if row.u32()? != facts.u32()? {
            return Ok(false);
        }
        row.u32()?; // parent or actor
        match tag {
            14 | 17 => {
                if tag == 17 {
                    row.text()?;
                }
                let name = row.text()?;
                let children = row.u32()?;
                let actor = facts.text()?;
                let compartment = facts.text()?;
                if (tag == 14 || !actor.is_empty()) && name != actor
                    || !compartment.is_empty() && compartment != name
                    || facts.u32()? != children
                {
                    return Ok(false);
                }
            }
            15 => {
                row.u32()?; // child index
                let kind = row.byte()?;
                let value = row.text()?;
                let children = row.u32()?;
                let ty = facts.byte()?;
                let svg = facts.byte()?;
                let actual = facts.text()?;
                let raw = facts.u32()?;
                let normalized = facts.u32()?;
                let matches = match kind {
                    0 | 1 => {
                        ty == 1
                            && kind == svg
                            && value.eq_ignore_ascii_case(actual)
                            && (children == u32::MAX
                                || children == raw
                                || actual.eq_ignore_ascii_case("table") && children == normalized)
                    }
                    2 => ty == 3 && value == actual,
                    3 => ty == 8 && actual == "wte",
                    _ => false,
                };
                if !matches {
                    return Ok(false);
                }
            }
            _ => return Err(ERR_PROTOCOL),
        }
        row.end()?;
    }
    facts.end()?;
    Ok(true)
}

//! The browser verifies the bootstrap pins before evaluating any binary.
//! Reconcile the resulting module identities, WIR headers and export facts
//! once, before loading an actor program or admitting a mount.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn reject(out: &mut Vec<u8>, reason: &str) -> Result<u16, i32> {
    out.clear();
    out.extend((reason.len() as u32).to_le_bytes());
    out.extend(reason.as_bytes());
    Ok(REJECT)
}
const PROGRAM: u32 = 1;
const HYDRATE: u32 = 4;
const ISOLATED: u32 = 16;

fn check_profile(header: &[u8], profile: &str) -> Result<(), &'static str> {
    let version = u32::from_le_bytes(
        header
            .get(4..8)
            .and_then(|s| s.try_into().ok())
            .ok_or("WIR header truncated")?,
    );
    let tag = if version == 6 || version >= 8 {
        *header.get(8).ok_or("WIR profile header truncated")?
    } else {
        0
    };
    if !matches!((tag, profile), (0, "bounded") | (1, "complete")) {
        return Err("WIR value profile differs from manifest");
    }
    Ok(())
}

pub(super) fn plan(
    mut r: Reader<'_>,
    out: &mut Vec<u8>,
    accepted: &mut Option<Vec<String>>,
) -> Result<u16, i32> {
    if accepted.is_some() {
        return Err(ERR_PROTOCOL);
    }
    let profile = r.text()?;
    let hydrate = r.byte()? != 0;
    let count = r.u32()? as usize;
    if count == 0 || count > crate::wire::MAX_VEC_LEN {
        return Err(ERR_LIMIT_EXCEEDED);
    }
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pins = BTreeMap::new();
    let mut common = u32::MAX;
    out.extend(0_u32.to_le_bytes());
    for i in 0..count {
        let id = r.u32()?;
        let name = r.text()?;
        if id as usize != i || name.is_empty() || !seen.insert(name) || name != r.text()? {
            return reject(out, "invalid actor order or identity");
        }
        names.push(name.to_owned());
        let required = r.text()?.parse::<u32>();
        let Ok(required) = required else {
            return reject(out, "invalid required_capabilities");
        };
        let needs = r.byte()? != 0;
        for _ in 0..=u8::from(needs) {
            let resource = r.u32()?;
            let digest = r.text()?;
            let len = r.u32()?;
            if resource == 0
                || len == 0
                || digest.len() != 64
                || !digest.bytes().all(|x| x.is_ascii_hexdigit())
                || pins
                    .insert(resource, (digest, len))
                    .is_some_and(|prior| prior != (digest, len))
            {
                return reject(out, "inconsistent resource identity");
            }
        }
        let header_len = usize::from(r.byte()?);
        let header = r.take(header_len)?;
        if needs && let Err(reason) = check_profile(header, profile) {
            return reject(out, reason);
        }
        let abi = r.u32()?;
        let flags = r.u32()?;
        let memory = r.byte()? != 0;
        if !memory || abi != 1 {
            return reject(out, "WASM actor/broker ABI version mismatch");
        }
        let mask = required
            | ISOLATED
            | if hydrate { HYDRATE } else { 0 }
            | if needs { PROGRAM } else { 0 };
        if flags & mask != mask || (flags & PROGRAM != 0) != needs {
            return reject(
                out,
                "actor capabilities do not satisfy required_capabilities or program binding",
            );
        }
        for &(name, when) in ACTOR_EXPORTS {
            if r.byte()? == 0 {
                if when == 0 || mask & when != 0 {
                    return reject(out, &format!("actor module missing required export {name}"));
                }
                common &= !when;
            }
        }
        common &= flags;
        out.extend(flags.to_le_bytes());
        out.push(u8::from(needs));
    }
    r.end()?;
    out[..4].copy_from_slice(&common.to_le_bytes());
    *accepted = Some(names);
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_and_truncation() {
        for version in [5, 6, 7, 8, 9, 10, 11] {
            let mut bytes = [0, 0, 0, 0, version, 0, 0, 0, 1];
            let tagged = version == 6 || version >= 8;
            assert_eq!(check_profile(&bytes, "complete").is_ok(), tagged);
            assert_eq!(check_profile(&bytes[..8], "bounded").is_ok(), !tagged);
            bytes[8] = 0;
            assert!(check_profile(&bytes, "bounded").is_ok());
        }
    }
}

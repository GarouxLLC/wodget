//! Bounded JPEG marker/scan framing and dimension checks, not entropy decoding.
use super::{Dimensions, dimensions, error};
use crate::Diagnostic;

fn invalid() -> Diagnostic {
    error(
        "ASSET_FORMAT",
        "invalid or unsupported JPEG marker structure",
    )
}
pub(super) fn validate(bytes: &[u8]) -> Result<Dimensions, Diagnostic> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return Err(invalid());
    }
    let mut at = 2;
    let mut size = None;
    let mut components = Vec::new();
    let mut scanned = false;
    while at < bytes.len() {
        if bytes[at] != 0xff {
            return Err(invalid());
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or_else(invalid)?;
        at += 1;
        if marker == 0xd9 {
            return if scanned && at == bytes.len() {
                size.ok_or_else(invalid)
            } else {
                Err(invalid())
            };
        }
        let length = bytes.get(at..at + 2).ok_or_else(invalid)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        if length < 2 {
            return Err(invalid());
        }
        let segment = bytes.get(at + 2..at + length).ok_or_else(invalid)?;
        at += length;
        match marker {
            0xc0..=0xc2 => {
                if size.is_some() || segment.len() < 6 || segment[0] != 8 {
                    return Err(invalid());
                }
                let count = usize::from(segment[5]);
                if ![1, 3, 4].contains(&count) || segment.len() != 6 + count * 3 {
                    return Err(invalid());
                }
                size = Some(dimensions(
                    u32::from(u16::from_be_bytes([segment[3], segment[4]])),
                    u32::from(u16::from_be_bytes([segment[1], segment[2]])),
                )?);
                for component in segment[6..].as_chunks::<3>().0 {
                    if components.contains(&component[0])
                        || !(1..=4).contains(&(component[1] >> 4))
                        || !(1..=4).contains(&(component[1] & 15))
                        || component[2] > 3
                    {
                        return Err(invalid());
                    }
                    components.push(component[0]);
                }
            }
            0xda => {
                let count = usize::from(*segment.first().ok_or_else(invalid)?);
                if size.is_none()
                    || count == 0
                    || count > components.len()
                    || segment.len() != 4 + count * 2
                {
                    return Err(invalid());
                }
                let mut seen = Vec::new();
                for pair in segment[1..1 + count * 2].as_chunks::<2>().0 {
                    if !components.contains(&pair[0])
                        || seen.contains(&pair[0])
                        || pair[1] >> 4 > 3
                        || pair[1] & 15 > 3
                    {
                        return Err(invalid());
                    }
                    seen.push(pair[0]);
                }
                let start = at;
                loop {
                    let byte = *bytes.get(at).ok_or_else(invalid)?;
                    if byte != 0xff {
                        at += 1;
                        continue;
                    }
                    match bytes.get(at + 1) {
                        Some(0 | 0xd0..=0xd7) => at += 2,
                        Some(_) => break,
                        None => return Err(invalid()),
                    }
                }
                if at == start {
                    return Err(invalid());
                }
                scanned = true;
            }
            0xdd if segment.len() == 2 => (),
            0xc4 | 0xdb | 0xe0..=0xef | 0xfe => (),
            _ => return Err(invalid()),
        }
    }
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Vec<u8> {
        vec![
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 2, 0, 3, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1, 0,
            0, 63, 0, 1, 0xff, 0, 2, 0xff, 0xd0, 3, 0xff, 0xd9,
        ]
    }
    #[test]
    fn bounded_marker_framing_and_entropy_stuffing() {
        let bytes = fixture();
        assert_eq!(
            validate(&bytes).unwrap(),
            Dimensions {
                width: 3,
                height: 2
            }
        );
        for end in 0..bytes.len() {
            assert!(validate(&bytes[..end]).is_err());
        }
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(validate(&trailing).is_err());
        let mut bad = bytes.clone();
        bad[10] = 0;
        assert_eq!(validate(&bad).unwrap_err().code, "ASSET_DIMENSIONS");
        let mut bad = bytes.clone();
        bad[4] = 0xff;
        assert!(validate(&bad).is_err());
        let mut bad = bytes.clone();
        bad[11] = 4;
        assert!(validate(&bad).is_err());
        let mut bad = bytes;
        bad[20] = 99;
        assert!(validate(&bad).is_err());
    }
}

//! Static RIFF WebP framing with VP8/VP8L/VP8X dimension agreement.
//! https://developers.google.com/speed/webp/docs/riff_container
use super::{Dimensions, dimensions, error};
use crate::Diagnostic;
fn invalid() -> Diagnostic {
    error(
        "ASSET_FORMAT",
        "invalid or unsupported static WebP structure",
    )
}
fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("checked four-byte slice"))
}
fn le24(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

pub(super) fn validate(bytes: &[u8]) -> Result<Dimensions, Diagnostic> {
    if bytes.len() < 12
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WEBP"
        || u64::from(le32(&bytes[4..8])) + 8 != bytes.len() as u64
    {
        return Err(invalid());
    }
    let mut at = 12;
    let mut canvas = None;
    let mut frame = None;
    let mut flags = 0;
    let mut chunks = std::collections::BTreeSet::new();
    while at < bytes.len() {
        let header = bytes.get(at..at + 8).ok_or_else(invalid)?;
        let kind = &header[..4];
        let length = le32(&header[4..]) as usize;
        let end = at
            .checked_add(8)
            .and_then(|n| n.checked_add(length))
            .ok_or_else(invalid)?;
        let payload = bytes.get(at + 8..end).ok_or_else(invalid)?;
        let padded = end.checked_add(length % 2).ok_or_else(invalid)?;
        if padded > bytes.len() || (length % 2 == 1 && bytes[end] != 0) {
            return Err(invalid());
        }
        if !chunks.insert(kind) {
            return Err(invalid());
        }
        match kind {
            b"VP8X" => {
                if at != 12
                    || payload.len() != 10
                    || payload[0] & 0xc3 != 0
                    || payload[1..4] != [0, 0, 0]
                {
                    return Err(invalid());
                }
                flags = payload[0];
                canvas = Some(dimensions(
                    le24(&payload[4..7]) + 1,
                    le24(&payload[7..10]) + 1,
                )?);
            }
            b"VP8 " => {
                if frame.is_some()
                    || payload.len() < 10
                    || payload[0] & 1 != 0
                    || (payload[0] >> 1) & 7 > 3
                    || payload[0] & 16 == 0
                    || payload[3..6] != [0x9d, 0x01, 0x2a]
                    || (le24(&payload[..3]) >> 5) as usize > payload.len() - 10
                {
                    return Err(invalid());
                }
                frame = Some(dimensions(
                    u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3fff),
                    u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3fff),
                )?);
            }
            b"VP8L" => {
                if frame.is_some() || payload.len() < 5 || payload[0] != 0x2f {
                    return Err(invalid());
                }
                let bits = le32(&payload[1..5]);
                if bits >> 29 != 0 || chunks.contains(b"ALPH".as_slice()) {
                    return Err(invalid());
                }
                frame = Some(dimensions(
                    (bits & 0x3fff) + 1,
                    ((bits >> 14) & 0x3fff) + 1,
                )?);
            }
            b"ALPH" => {
                if canvas.is_none() || frame.is_some() || flags & 16 == 0 || payload.is_empty() {
                    return Err(invalid());
                }
            }
            b"ICCP" => {
                if canvas.is_none() || frame.is_some() || flags & 32 == 0 || payload.is_empty() {
                    return Err(invalid());
                }
            }
            b"EXIF" => {
                if canvas.is_none() || frame.is_none() || flags & 8 == 0 {
                    return Err(invalid());
                }
            }
            b"XMP " => {
                if canvas.is_none() || frame.is_none() || flags & 4 == 0 {
                    return Err(invalid());
                }
            }
            b"ANIM" | b"ANMF" => return Err(invalid()),
            _ => {
                if canvas.is_none() {
                    return Err(invalid());
                }
            }
        }
        at = padded;
    }
    let size = frame.ok_or_else(invalid)?;
    if canvas.is_some_and(|canvas| canvas != size)
        || (flags & 32 != 0) != chunks.contains(b"ICCP".as_slice())
        || (flags & 8 != 0) != chunks.contains(b"EXIF".as_slice())
        || (flags & 4 != 0) != chunks.contains(b"XMP ".as_slice())
    {
        return Err(invalid());
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn container(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut result = b"RIFF\0\0\0\0WEBP".to_vec();
        for (kind, payload) in chunks {
            result.extend(*kind);
            result.extend((payload.len() as u32).to_le_bytes());
            result.extend(*payload);
            if payload.len() % 2 == 1 {
                result.push(0);
            }
        }
        let size = (result.len() - 8) as u32;
        result[4..8].copy_from_slice(&size.to_le_bytes());
        result
    }
    #[test]
    fn static_frames_require_exact_riff_lengths_and_agree_with_canvas() {
        let lossless = [0x2f, 2, 0x40, 0, 0];
        let bytes = container(&[(b"VP8L", &lossless)]);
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
        let canvas = [0, 0, 0, 0, 2, 0, 0, 1, 0, 0];
        assert!(validate(&container(&[(b"VP8X", &canvas), (b"VP8L", &lossless)])).is_ok());
        let mut wrong = canvas;
        wrong[4] = 3;
        assert!(validate(&container(&[(b"VP8X", &wrong), (b"VP8L", &lossless)])).is_err());
        let mut animation = canvas;
        animation[0] = 2;
        assert!(validate(&container(&[(b"VP8X", &animation), (b"VP8L", &lossless)])).is_err());
        let mut padded = bytes;
        *padded.last_mut().unwrap() = 1;
        assert!(validate(&padded).is_err());
        assert!(validate(&container(&[(b"VP8L", &lossless), (b"VP8L", &lossless)])).is_err());
        let lossy = [16, 0, 0, 0x9d, 1, 0x2a, 3, 0, 2, 0];
        assert_eq!(
            validate(&container(&[(b"VP8 ", &lossy)])).unwrap(),
            Dimensions {
                width: 3,
                height: 2
            }
        );
    }
}

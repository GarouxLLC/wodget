//! PNG chunk validation, without decompression or IO.
//! Layout: https://www.w3.org/TR/2025/REC-png-3-20250624/
use super::{Dimensions, dimensions, error};
use crate::Diagnostic;

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 {
                0xedb88320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
}
const CRC: [u32; 256] = crc_table();
fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc = CRC[((crc ^ u32::from(*byte)) & 255) as usize] ^ (crc >> 8);
    }
    !crc
}
fn invalid() -> Diagnostic {
    error("ASSET_FORMAT", "invalid PNG chunk structure or checksum")
}
fn u32_be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("checked four-byte slice"))
}

pub(super) fn validate(bytes: &[u8]) -> Result<Dimensions, Diagnostic> {
    if !bytes.starts_with(SIGNATURE) {
        return Err(invalid());
    }
    let mut at = SIGNATURE.len();
    let mut size = None;
    let mut color = 0;
    let mut depth = 0;
    let mut palette = false;
    let mut data = false;
    let mut data_bytes = 0usize;
    let mut data_closed = false;
    while at < bytes.len() {
        let prefix = bytes.get(at..at + 8).ok_or_else(invalid)?;
        let length = u32_be(&prefix[..4]) as usize;
        let kind = &prefix[4..];
        if !kind.iter().all(u8::is_ascii_alphabetic) || !kind[2].is_ascii_uppercase() {
            return Err(invalid());
        }
        let end = at
            .checked_add(12)
            .and_then(|v| v.checked_add(length))
            .ok_or_else(invalid)?;
        let chunk = bytes.get(at..end).ok_or_else(invalid)?;
        if checksum(&chunk[4..8 + length]) != u32_be(&chunk[8 + length..]) {
            return Err(invalid());
        }
        let payload = &chunk[8..8 + length];
        if size.is_none() && kind != b"IHDR" {
            return Err(invalid());
        }
        match kind {
            b"IHDR" => {
                if size.is_some() || length != 13 {
                    return Err(invalid());
                }
                size = Some(dimensions(u32_be(&payload[..4]), u32_be(&payload[4..8]))?);
                depth = payload[8];
                color = payload[9];
                let valid_depth = match color {
                    0 => [1, 2, 4, 8, 16].contains(&depth),
                    2 | 4 | 6 => [8, 16].contains(&depth),
                    3 => [1, 2, 4, 8].contains(&depth),
                    _ => false,
                };
                if !valid_depth || payload[10] != 0 || payload[11] != 0 || payload[12] > 1 {
                    return Err(invalid());
                }
            }
            b"PLTE" => {
                if palette
                    || data
                    || matches!(color, 0 | 4)
                    || length == 0
                    || length > 768
                    || !length.is_multiple_of(3)
                    || (color == 3 && length / 3 > (1usize << depth))
                {
                    return Err(invalid());
                }
                palette = true;
            }
            b"IDAT" => {
                if data_closed || (color == 3 && !palette) {
                    return Err(invalid());
                }
                data = true;
                data_bytes += length;
            }
            b"IEND" => {
                if length != 0 || !data || data_bytes == 0 || end != bytes.len() {
                    return Err(invalid());
                }
                return size.ok_or_else(invalid);
            }
            b"acTL" | b"fcTL" | b"fdAT" => {
                return Err(error(
                    "ASSET_FORMAT",
                    "animated PNG is outside the static image profile",
                ));
            }
            _ => {
                if kind[0].is_ascii_uppercase() {
                    return Err(invalid());
                }
                if data {
                    data_closed = true;
                }
            }
        }
        at = end;
    }
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut result = (data.len() as u32).to_be_bytes().to_vec();
        result.extend(kind);
        result.extend(data);
        result.extend(checksum(&result[4..]).to_be_bytes());
        result
    }
    fn image(width: u32, height: u32) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend(height.to_be_bytes());
        header.extend([8, 6, 0, 0, 0]);
        let mut result = SIGNATURE.to_vec();
        result.extend(chunk(b"IHDR", &header));
        // Structure-only fixture; decoder success is separately tested in Chromium.
        result.extend(chunk(b"IDAT", &[0x78, 0x9c, 0, 0]));
        result.extend(chunk(b"IEND", &[]));
        result
    }

    #[test]
    fn png_bounds_and_checksums_reject_before_delivery() {
        let original = image(240, 80);
        assert_eq!(
            super::super::validate_png(&original).unwrap(),
            Dimensions {
                width: 240,
                height: 80
            }
        );
        for (width, height) in [(0, 1), (1, 0), (16385, 1), (1, 16385), (10000, 4001)] {
            assert_eq!(
                super::super::validate_png(&image(width, height))
                    .unwrap_err()
                    .code,
                "ASSET_DIMENSIONS"
            );
        }
        for length in 0..original.len() {
            assert!(
                validate(&original[..length]).is_err(),
                "truncation at {length}"
            );
        }
        for index in 0..original.len() {
            let mut corrupt = original.clone();
            corrupt[index] ^= 1;
            assert!(validate(&corrupt).is_err(), "corruption at {index}");
        }
        let mut trailing = original.clone();
        trailing.push(0);
        assert!(validate(&trailing).is_err());
        assert_eq!(
            super::super::validate_png(&vec![0; crate::limits::asset_image_bytes() + 1])
                .unwrap_err()
                .code,
            "ASSET_SIZE"
        );
    }

    #[test]
    fn png_chunk_order_and_static_profile_are_closed() {
        let base = image(1, 1);
        let header = &base[8..33];
        let idat = chunk(b"IDAT", &[1]);
        let end = chunk(b"IEND", &[]);
        for middle in [
            [idat.clone(), chunk(b"tEXt", b"key\0value"), idat.clone()].concat(),
            [chunk(b"acTL", &[0; 8]), idat.clone()].concat(),
            [chunk(b"ABCD", &[]), idat.clone()].concat(),
            [header.to_vec(), idat.clone()].concat(),
            vec![],
        ] {
            let bad = [SIGNATURE.as_slice(), header, &middle, &end].concat();
            assert!(validate(&bad).is_err());
        }
        let valid = [
            SIGNATURE.as_slice(),
            header,
            &chunk(b"tEXt", b"key\0value"),
            &idat,
            &end,
        ]
        .concat();
        assert!(validate(&valid).is_ok());
    }
}

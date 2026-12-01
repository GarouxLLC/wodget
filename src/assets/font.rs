//! Font container checks only. Browser decoding is a separately tested boundary.
//! WOFF2: https://www.w3.org/TR/2024/REC-WOFF2-20240808/
//! SFNT: https://learn.microsoft.com/en-us/typography/opentype/spec/otff
use super::error;
use crate::Diagnostic;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FontFormat {
    Ttf,
    Woff2,
}
impl FontFormat {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Ttf => "font/ttf",
            Self::Woff2 => "font/woff2",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Ttf => "ttf",
            Self::Woff2 => "woff2",
        }
    }
}
fn invalid() -> Diagnostic {
    error("ASSET_FORMAT", "invalid or unsupported font container")
}
fn u16be(bytes: &[u8], at: usize) -> Result<usize, Diagnostic> {
    let b = bytes.get(at..at + 2).ok_or_else(invalid)?;
    Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
}
fn u32be(bytes: &[u8], at: usize) -> Result<usize, Diagnostic> {
    let b = bytes.get(at..at + 4).ok_or_else(invalid)?;
    Ok(u32::from_be_bytes(b.try_into().unwrap()) as usize)
}
fn span(bytes: &[u8], offset: usize, length: usize) -> Result<std::ops::Range<usize>, Diagnostic> {
    let end = offset.checked_add(length).ok_or_else(invalid)?;
    if end > bytes.len() {
        return Err(invalid());
    }
    Ok(offset..end)
}
fn tables(tags: &BTreeSet<[u8; 4]>) -> Result<(), Diagnostic> {
    if tags.contains(b"fvar") || tags.contains(b"SVG ") {
        return Err(error(
            "ASSET_FORMAT",
            "variable fonts and embedded SVG are outside the font profile",
        ));
    }
    if [
        b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"post",
    ]
    .iter()
    .any(|tag| !tags.contains(*tag))
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn validate(bytes: &[u8]) -> Result<FontFormat, Diagnostic> {
    if bytes.len() > crate::limits::asset_font_bytes() {
        return Err(error("ASSET_SIZE", "font exceeds 4 MiB encoded bytes"));
    }
    if bytes.starts_with(b"wOF2") {
        woff2(bytes)?;
        Ok(FontFormat::Woff2)
    } else if bytes.starts_with(&[0, 1, 0, 0]) {
        ttf(bytes)?;
        Ok(FontFormat::Ttf)
    } else {
        Err(invalid())
    }
}

fn ttf(bytes: &[u8]) -> Result<(), Diagnostic> {
    let count = u16be(bytes, 4)?;
    if count == 0 || count > crate::limits::asset_font_tables() {
        return Err(invalid());
    }
    let end = 12 + count * 16;
    let directory = bytes.get(12..end).ok_or_else(invalid)?;
    let power = 1usize << count.ilog2();
    if u16be(bytes, 6)? != power * 16
        || u16be(bytes, 8)? != count.ilog2() as usize
        || u16be(bytes, 10)? != count * 16 - power * 16
    {
        return Err(invalid());
    }
    let mut tags = BTreeSet::new();
    let mut ranges = Vec::new();
    let mut previous = None;
    for table in directory.as_chunks::<16>().0 {
        let tag: [u8; 4] = table[..4].try_into().unwrap();
        if previous.is_some_and(|previous| previous >= tag) || !tags.insert(tag) {
            return Err(invalid());
        }
        previous = Some(tag);
        let offset = u32be(table, 8)?;
        let length = u32be(table, 12)?;
        if offset < end || !offset.is_multiple_of(4) {
            return Err(invalid());
        }
        let range = span(bytes, offset, length)?;
        if !range.is_empty() {
            ranges.push(range);
        }
    }
    ranges.sort_by_key(|range| range.start);
    if ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(invalid());
    }
    if !tags.contains(b"glyf") || !tags.contains(b"loca") {
        return Err(invalid());
    }
    tables(&tags)
}

const TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern",
    b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty",
    b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];
fn base128(bytes: &[u8], at: &mut usize) -> Result<usize, Diagnostic> {
    let mut value = 0u32;
    for i in 0..5 {
        let byte = *bytes.get(*at).ok_or_else(invalid)?;
        *at += 1;
        if (i == 0 && byte == 0x80) || value & 0xfe000000 != 0 {
            return Err(invalid());
        }
        value = (value << 7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok(value as usize);
        }
    }
    Err(invalid())
}
fn woff2(bytes: &[u8]) -> Result<(), Diagnostic> {
    if bytes.len() < 48 || u32be(bytes, 8)? != bytes.len() || u16be(bytes, 14)? != 0 {
        return Err(invalid());
    }
    let flavor = bytes.get(4..8).ok_or_else(invalid)?;
    if flavor != [0, 1, 0, 0] && flavor != b"OTTO" {
        return Err(invalid());
    }
    let count = u16be(bytes, 12)?;
    if count == 0 || count > crate::limits::asset_font_tables() {
        return Err(invalid());
    }
    let mut at = 48;
    let mut tags = BTreeSet::new();
    let mut transformed_glyf = false;
    let mut previous = None;
    for _ in 0..count {
        let flags = *bytes.get(at).ok_or_else(invalid)?;
        at += 1;
        let tag = if flags & 63 == 63 {
            let value = bytes.get(at..at + 4).ok_or_else(invalid)?;
            at += 4;
            value.try_into().unwrap()
        } else {
            *TAGS[(flags & 63) as usize]
        };
        if !tags.insert(tag) {
            return Err(invalid());
        }
        let _original_length = base128(bytes, &mut at)?;
        let version = flags >> 6;
        let transformed = match &tag {
            b"glyf" | b"loca" => match version {
                0 => true,
                3 => false,
                _ => return Err(invalid()),
            },
            b"hmtx" => match version {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            },
            _ => {
                if version != 0 {
                    return Err(invalid());
                }
                false
            }
        };
        if transformed {
            let length = base128(bytes, &mut at)?;
            if &tag == b"loca" && (length != 0 || !transformed_glyf || previous != Some(*b"glyf")) {
                return Err(invalid());
            }
            if &tag == b"glyf" {
                transformed_glyf = true;
            }
        } else if &tag == b"loca" && transformed_glyf {
            return Err(invalid());
        }
        if transformed_glyf && previous == Some(*b"glyf") && &tag != b"loca" {
            return Err(invalid());
        }
        previous = Some(tag);
    }
    tables(&tags)?;
    if flavor == [0, 1, 0, 0] && (!tags.contains(b"glyf") || !tags.contains(b"loca")) {
        return Err(invalid());
    }
    if flavor == b"OTTO"
        && (!tags.contains(b"CFF ") || tags.contains(b"glyf") || tags.contains(b"loca"))
    {
        return Err(invalid());
    }
    let compressed = u32be(bytes, 20)?;
    if compressed == 0 {
        return Err(invalid());
    }
    let compressed_range = span(bytes, at, compressed)?;
    let mut end = compressed_range.end;
    for (offset_at, length_at) in [(28, 32), (40, 44)] {
        let offset = u32be(bytes, offset_at)?;
        let length = u32be(bytes, length_at)?;
        if offset == 0 {
            if length != 0 || (offset_at == 28 && u32be(bytes, 36)? != 0) {
                return Err(invalid());
            }
        } else {
            if offset < end
                || !offset.is_multiple_of(4)
                || length == 0
                || (offset_at == 28 && u32be(bytes, 36)? == 0)
            {
                return Err(invalid());
            }
            let range = span(bytes, offset, length)?;
            if offset - end > 3 || bytes[end..offset].iter().any(|byte| *byte != 0) {
                return Err(invalid());
            }
            end = range.end;
        }
    }
    if bytes.len() - end > 3 || bytes[end..].iter().any(|byte| *byte != 0) {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sfnt() -> Vec<u8> {
        let tags = [
            b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"name", b"post",
        ];
        let mut bytes = vec![0; 12 + tags.len() * 20];
        bytes[..4].copy_from_slice(&[0, 1, 0, 0]);
        bytes[4..6].copy_from_slice(&9u16.to_be_bytes());
        bytes[6..8].copy_from_slice(&128u16.to_be_bytes());
        bytes[8..10].copy_from_slice(&3u16.to_be_bytes());
        bytes[10..12].copy_from_slice(&16u16.to_be_bytes());
        for (i, tag) in tags.iter().enumerate() {
            let start = 12 + i * 16;
            bytes[start..start + 4].copy_from_slice(*tag);
            bytes[start + 8..start + 12]
                .copy_from_slice(&((12 + tags.len() * 16 + i * 4) as u32).to_be_bytes());
            bytes[start + 12..start + 16].copy_from_slice(&4u32.to_be_bytes());
        }
        bytes
    }
    fn woff() -> Vec<u8> {
        let mut bytes = vec![0; 48];
        bytes[..4].copy_from_slice(b"wOF2");
        bytes[4..8].copy_from_slice(&[0, 1, 0, 0]);
        let ids = [0u8, 1, 2, 3, 4, 5, 7, 10 | 192, 11 | 192];
        bytes[12..14].copy_from_slice(&(ids.len() as u16).to_be_bytes());
        bytes[16..20].copy_from_slice(&192u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_be_bytes());
        for id in ids {
            bytes.extend([id, 4]);
        }
        bytes.push(0);
        let length = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&length.to_be_bytes());
        bytes
    }
    #[test]
    fn cff_woff2_rejects_truetype_outline_tables() {
        for extra in [vec![], vec![10, 4, 1], vec![10 | 192, 4, 11 | 192, 4]] {
            let mut bytes = woff();
            bytes.truncate(48);
            bytes[4..8].copy_from_slice(b"OTTO");
            let count: u16 = if extra.is_empty() {
                8
            } else if extra.len() == 3 {
                9
            } else {
                10
            };
            bytes[12..14].copy_from_slice(&count.to_be_bytes());
            for id in [0, 1, 2, 3, 4, 5, 7, 13] {
                bytes.extend([id, 4]);
            }
            bytes.extend(&extra);
            bytes.push(0);
            let length = bytes.len() as u32;
            bytes[8..12].copy_from_slice(&length.to_be_bytes());
            assert_eq!(validate(&bytes).is_ok(), extra.is_empty());
        }
    }
    #[test]
    fn container_lengths_tables_and_offsets_are_bounded() {
        for (bytes, format) in [(sfnt(), FontFormat::Ttf), (woff(), FontFormat::Woff2)] {
            assert_eq!(validate(&bytes).unwrap(), format);
            for end in 0..bytes.len() {
                assert!(
                    validate(&bytes[..end]).is_err(),
                    "{format:?} truncated at {end}"
                );
            }
        }
        let mut bad = sfnt();
        bad[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate(&bad).is_err());
        let mut bad = sfnt();
        bad[28..32].copy_from_slice(b"fvar");
        assert!(validate(&bad).is_err());
        let mut bad = woff();
        bad[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate(&bad).is_err());
        let mut bad = woff();
        bad[28..32].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate(&bad).is_err());
        let mut bad = woff();
        bad[14] = 1;
        assert!(validate(&bad).is_err());
        for offset in 64u32..76 {
            let mut bad = woff();
            bad[28..32].copy_from_slice(&offset.to_be_bytes());
            bad[32..36].copy_from_slice(&1u32.to_be_bytes());
            bad[36..40].copy_from_slice(&1u32.to_be_bytes());
            assert!(validate(&bad).is_err());
        }
        for original in [sfnt(), woff()] {
            for index in 0..original.len() {
                let mut mutated = original.clone();
                mutated[index] ^= 0xff;
                let _ = validate(&mutated); // malformed containers must not panic
            }
        }
        assert_eq!(
            validate(&vec![0; crate::limits::asset_font_bytes() + 1])
                .unwrap_err()
                .code,
            "ASSET_SIZE"
        );
    }
    #[test]
    fn base128_rejects_overflow_noncanonical_and_truncated_values() {
        for value in [
            &[0x80, 1][..],
            &[0xff; 5],
            &[0x81],
            &[0x90, 0x80, 0x80, 0x80, 0],
        ] {
            assert!(base128(value, &mut 0).is_err());
        }
        assert_eq!(base128(&[0x81, 0], &mut 0).unwrap(), 128);
    }
}

//! Pure decisions over a single sample of browser control state.
use super::*;
use crate::transport::JsonVal;
use std::collections::BTreeSet;

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(bytes.iter().fold(0, |n, b| n * 10 + u32::from(*b - b'0')))
}

fn leap(y: u32) -> bool {
    y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400))
}

fn date(s: &[u8]) -> bool {
    let [a, b, c, d, b'-', e, f, b'-', g, h] = *s else {
        return false;
    };
    let (Some(y), Some(m @ 1..=12), Some(day)) =
        (digits(&[a, b, c, d]), digits(&[e, f]), digits(&[g, h]))
    else {
        return false;
    };
    let days = [
        31,
        28 + u32::from(leap(y)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    y > 0 && day > 0 && day <= days[m as usize - 1]
}

fn time(s: &[u8]) -> bool {
    let [h, i, b':', m, n, rest @ ..] = s else {
        return false;
    };
    if !matches!(digits(&[*h, *i]), Some(0..24)) || !matches!(digits(&[*m, *n]), Some(0..60)) {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let [b':', a, b, tail @ ..] = rest else {
        return false;
    };
    matches!(digits(&[*a, *b]), Some(0..60))
        && (tail.is_empty()
            || matches!(tail,[b'.',frac @ ..] if (1..=3).contains(&frac.len()) && digits(frac).is_some()))
}

fn valid(kind: &str, s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    match (kind, s.as_bytes()) {
        ("date", v) => date(v),
        ("time", v) => time(v),
        ("datetime-local", _) => s
            .split_once('T')
            .is_some_and(|(d, t)| date(d.as_bytes()) && time(t.as_bytes())),
        ("month", [a, b, c, d, b'-', e, f]) => {
            matches!(digits(&[*a, *b, *c, *d]), Some(1..))
                && matches!(digits(&[*e, *f]), Some(1..=12))
        }
        ("week", [a, b, c, d, b'-', b'W', e, f]) => {
            let (Some(year @ 1..), Some(week @ 1..)) =
                (digits(&[*a, *b, *c, *d]), digits(&[*e, *f]))
            else {
                return false;
            };
            let y = year - 1;
            let weekday = (365 * y + y / 4 - y / 100 + y / 400) % 7;
            week <= 52 + u32::from(weekday == 3 || (weekday == 2 && leap(year)))
        }
        ("week" | "month", _) => false,
        _ => true,
    }
}

fn draft(mut r: Reader<'_>) -> Result<bool, i32> {
    let kind = r.text()?;
    let limit = r.u32()? as i32;
    let bad = r.byte()? != 0;
    let finite = r.byte()? != 0;
    let value = r.text()?;
    r.end()?;
    Ok(value.len() <= 65536
        && (limit < 0 || value.encode_utf16().count() <= limit as usize)
        && !(kind == "number" && (bad || (!value.is_empty() && !finite)))
        && valid(kind, value))
}

fn issue(flags: u32, length: u32, min: i32) -> Option<&'static str> {
    if flags & 1 != 0 {
        return Some("composing");
    }
    if flags & 2 != 0 {
        return Some("invalid_draft");
    }
    if flags & 4 == 0 {
        return None;
    }
    if length > 0 && min > 0 && length < min as u32 {
        return Some("tooShort");
    }
    if flags & 8 == 0 {
        return None;
    }
    Some(
        VALIDITY_FLAGS
            .get((flags >> 4).trailing_zeros() as usize)
            .copied()
            .unwrap_or("invalid"),
    )
}

fn form(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<(), i32> {
    let start = out.len();
    out.extend([0; 4]);
    let mut count = 0u32;
    while !r.0.is_empty() {
        let index = r.u32()?;
        if let Some(code) = issue(r.u32()?, r.u32()?, r.u32()? as i32) {
            count += 1;
            out.extend(index.to_le_bytes());
            out.extend((code.len() as u32).to_le_bytes());
            out.extend(code.as_bytes());
        }
    }
    out[start..start + 4].copy_from_slice(&count.to_le_bytes());
    Ok(())
}

fn select(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<(), i32> {
    let multiple = r.byte()? != 0;
    let required = r.byte()? != 0;
    let value = r.text()?;
    let mut wanted = BTreeSet::new();
    if multiple
        && value.starts_with('[')
        && let Ok(items @ JsonVal::Array(_)) = JsonVal::parse(value)
    {
        items
            .each(|v| {
                wanted.insert(v.as_scalar_string().unwrap_or_else(|| match v {
                    JsonVal::Null => "null".into(),
                    JsonVal::Array(_) => String::new(),
                    _ => "[object Object]".into(),
                }));
                Ok::<_, ()>(())
            })
            .map_err(|_| ERR_PROTOCOL)?;
    } else if multiple && !value.is_empty() {
        wanted.extend(value.split(',').map(str::to_owned));
    }
    let mut found = BTreeSet::new();
    let mut matched = false;
    while !r.0.is_empty() {
        let key = r.text()?;
        let chosen = if multiple {
            if wanted.contains(key) {
                found.insert(key);
                true
            } else {
                false
            }
        } else {
            !matched && key == value
        };
        matched |= chosen;
        out.push(u8::from(chosen));
    }
    let missing = if multiple {
        found.len() != wanted.len()
    } else {
        !value.is_empty() && !matched
    };
    out.extend([
        u8::from(!multiple && !matched),
        u8::from(missing),
        u8::from(missing && required),
    ]);
    Ok(())
}

pub(super) fn event(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    if r.byte()? == DOM_PREFIX {
        let preferred = r.text()?;
        let host = r.text()?;
        r.end()?;
        let prefix = [preferred, host]
            .into_iter()
            .find(|s| wodget_dom_vocab::layout::is_valid_layout_slot_id(s))
            .unwrap_or("");
        out.extend((prefix.len() as u32).to_le_bytes());
        out.extend(prefix.as_bytes());
        return Ok(WORK);
    }
    let json = r.byte()? & 4 != 0;
    let kind = r.text()?;
    let nonempty = r.byte()? != 0;
    let finite = f64::from_le_bytes(r.number::<8>()?).is_finite();
    let multiple = r.byte()? != 0;
    let n = r.u32()?;
    let select = kind == "SELECT";
    let numeric = matches!(kind, "range" | "number") && finite;
    let mut indices = Vec::new();
    for i in 0..n {
        if r.byte()? == 0 && (indices.is_empty() || multiple && json) {
            indices.push(i)
        }
    }
    r.end()?;
    out.push(u8::from(
        json && if select {
            multiple
        } else {
            numeric && (kind == "range" || nonempty)
        },
    ));
    out.push(u8::from(kind == "range" && finite));
    out.extend((indices.len() as u32).to_le_bytes());
    for index in indices {
        out.extend(index.to_le_bytes())
    }
    Ok(WORK)
}

pub(super) fn decide(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<u16, i32> {
    match r.byte()? {
        CONTROL_DRAFT => out.push(u8::from(draft(r)?)),
        CONTROL_FORM => form(r, out)?,
        CONTROL_SELECT => select(r, out)?,
        CONTROL_RANGE => super::range::snap(r, out)?,
        _ => return Err(ERR_INVALID_TAG),
    }
    Ok(WORK)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_and_time_syntax() {
        for (kind, good, bad) in [
            ("date", "2000-02-29", "1900-02-29"),
            ("month", "0001-12", "0000-12"),
            ("time", "23:59:59.100", "24:00"),
            ("time", "00:00", "01:00:00.1234"),
            ("week", "2020-W53", "2021-W53"),
            ("datetime-local", "2004-02-29T12:03", "2004-02-29 12:03"),
        ] {
            assert!(valid(kind, good) && valid(kind, ""));
            assert!(!valid(kind, bad));
        }
    }
    #[test]
    fn issue_precedence_and_missing_selected_values() {
        assert_eq!(issue(31, 1, 2), Some("composing"));
        assert_eq!(issue(30, 1, 2), Some("invalid_draft"));
        assert_eq!(issue(28, 1, 2), Some("tooShort"));
        assert_eq!(issue(60, 2, 2), Some("valueMissing"));
        let mut input = vec![1, 1];
        for s in [r#"["a","c"]"#, "b", "a", "a"] {
            input.extend((s.len() as u32).to_le_bytes());
            input.extend(s.as_bytes());
        }
        let mut out = Vec::new();
        select(Reader(&input), &mut out).unwrap();
        assert_eq!(out, [0, 1, 1, 0, 1, 1]);
    }
}

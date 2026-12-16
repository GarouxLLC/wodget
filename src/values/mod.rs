//! Pure bounded scalar semantics. Exact numbers are canonical decimal strings in
//! language values; wire integers are decoded from their original JSON lexemes.
pub mod collections;
pub mod convert;
pub mod documents;
pub mod formatting;
pub(crate) mod javascript;
pub mod patches;
pub mod references;
pub mod wire;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scalar {
    /// An explicitly declared JSON value, stored as validated original JSON text.
    /// Numeric tokens are never converted through a floating point representation.
    Json,
    Text {
        max_utf8_bytes: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_utf16_units: Option<usize>,
    },
    Integer {
        bits: u8,
        signed: bool,
    },
    Decimal {
        precision: u16,
        scale: u16,
    },
    Date,
    Instant,
    Uuid,
    Enum {
        values: Vec<String>,
    },
}
impl Scalar {
    pub fn valid(&self) -> bool {
        match self {
            Self::Text {
                max_utf8_bytes,
                max_utf16_units,
            } => {
                *max_utf8_bytes > 0
                    && *max_utf8_bytes <= crate::limits::named_text_bytes()
                    && max_utf16_units
                        .is_none_or(|n| n > 0 && n <= crate::limits::named_text_bytes())
            }
            Self::Integer { bits, .. } => [8, 16, 32, 64].contains(bits),
            Self::Decimal { precision, scale } => {
                *precision > 0
                    && usize::from(*precision) <= crate::limits::decimal_precision()
                    && *scale <= *precision
            }
            Self::Enum { values } => {
                !values.is_empty()
                    && values.len() <= crate::limits::enum_members()
                    && values
                        .iter()
                        .all(|v| v.len() <= crate::limits::text_bytes())
                    && values
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == values.len()
            }
            _ => true,
        }
    }
    pub fn normalize(&self, s: &str) -> Option<String> {
        if !self.valid()
            || !matches!(self, Self::Json) && s.len() > crate::limits::named_text_bytes()
        {
            return None;
        }
        match self {
            Self::Json => wire::parse_tagged(s, usize::MAX, usize::MAX)
                .ok()
                .map(|_| s.to_owned()),
            Self::Text {
                max_utf8_bytes,
                max_utf16_units,
            } => (s.len() <= *max_utf8_bytes
                && max_utf16_units.is_none_or(|n| s.encode_utf16().count() <= n))
            .then(|| s.to_owned()),
            Self::Integer { bits, signed } => {
                let n = integer(s)?;
                let (min, max) = if *signed {
                    (-(1i128 << (*bits - 1)), (1i128 << (*bits - 1)) - 1)
                } else {
                    (0, (1i128 << *bits) - 1)
                };
                (n >= min && n <= max).then(|| n.to_string())
            }
            Self::Decimal { precision, scale } => {
                let n = decimal(s, *precision, *scale)?;
                Some(format_decimal(n, *scale))
            }
            Self::Date => date(s).map(|_| s.to_owned()),
            Self::Instant => instant(s),
            Self::Uuid => {
                let valid = s.len() == 36
                    && s.bytes().enumerate().all(|(i, c)| {
                        if [8, 13, 18, 23].contains(&i) {
                            c == b'-'
                        } else {
                            c.is_ascii_hexdigit()
                        }
                    });
                valid.then(|| s.to_ascii_lowercase())
            }
            Self::Enum { values } => values.iter().find(|v| *v == s).cloned(),
        }
    }
    pub fn add(&self, a: &str, b: &str) -> Option<String> {
        let a = self.normalize(a)?;
        let b = self.normalize(b)?;
        let s = match self {
            Self::Integer { .. } => integer(&a)?.checked_add(integer(&b)?)?.to_string(),
            Self::Decimal { precision, scale } => format_decimal(
                decimal(&a, *precision, *scale)? + decimal(&b, *precision, *scale)?,
                *scale,
            ),
            _ => return None,
        };
        self.normalize(&s)
    }
    pub fn compare(&self, a: &str, b: &str) -> Option<std::cmp::Ordering> {
        let a = self.normalize(a)?;
        let b = self.normalize(b)?;
        Some(match self {
            Self::Integer { .. } => integer(&a)?.cmp(&integer(&b)?),
            Self::Decimal { precision, scale } => {
                decimal(&a, *precision, *scale)?.cmp(&decimal(&b, *precision, *scale)?)
            }
            Self::Instant => instant_key(&a).cmp(&instant_key(&b)),
            _ => a.cmp(&b),
        })
    }
}
pub(crate) fn integer(s: &str) -> Option<i128> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty()
        || digits.len() > 38
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}
pub(crate) fn decimal(s: &str, precision: u16, scale: u16) -> Option<num_bigint::BigInt> {
    let (whole, fraction) = if scale == 0 {
        (s, "")
    } else {
        s.split_once('.')?
    };
    let digits = whole.strip_prefix('-').unwrap_or(whole);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || digits.len() > 1 && digits.starts_with('0')
        || fraction.len() != usize::from(scale)
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let magnitude = format!("{digits}{fraction}");
    if magnitude.trim_start_matches('0').len() > usize::from(precision) {
        return None;
    }
    format!("{whole}{fraction}").parse().ok()
}
pub(crate) fn format_decimal(n: num_bigint::BigInt, scale: u16) -> String {
    if scale == 0 {
        return n.to_string();
    }
    let digits = format!("{:0width$}", n.magnitude(), width = usize::from(scale) + 1);
    let at = digits.len() - usize::from(scale);
    format!(
        "{}{}.{}",
        if n.sign() == num_bigint::Sign::Minus {
            "-"
        } else {
            ""
        },
        &digits[..at],
        &digits[at..]
    )
}
pub(crate) fn leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}
pub(crate) fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 => {
            if leap(y) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    }
}
pub(crate) fn date(s: &str) -> Option<(i64, i64, i64)> {
    if s.len() != 10
        || !s.bytes().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
    {
        return None;
    }
    let y = s[..4].parse().ok()?;
    let m = s[5..7].parse().ok()?;
    let d = s[8..].parse().ok()?;
    (y >= 1 && (1..=12).contains(&m) && d >= 1 && d <= month_days(y, m)).then_some((y, m, d))
}
pub(crate) fn before_year(y: i64) -> i64 {
    let n = y - 1;
    365 * n + n / 4 - n / 100 + n / 400
}
pub(crate) fn instant(s: &str) -> Option<String> {
    if !(20..=35).contains(&s.len()) || !s.is_ascii() {
        return None;
    }
    let (y, m, d) = date(&s[..10])?;
    if &s[10..11] != "T" || &s[13..14] != ":" || &s[16..17] != ":" {
        return None;
    }
    let number = |s: &str| {
        if s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<i64>().ok()
        } else {
            None
        }
    };
    let h = number(&s[11..13])?;
    let min = number(&s[14..16])?;
    let sec = number(&s[17..19])?;
    if h > 23 || min > 59 || sec > 59 {
        return None;
    }
    let mut tail = &s[19..];
    let mut ms = 0;
    let mut extra = "";
    if let Some(f) = tail.strip_prefix('.') {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&n) {
            return None;
        }
        let digits = n.min(3);
        ms = number(&f[..digits])? * 10i64.pow((3 - digits) as u32);
        if n > 3 {
            extra = f[3..n].trim_end_matches('0');
        }
        tail = &f[n..];
    }
    let offset = if tail == "Z" {
        0
    } else {
        if tail.len() != 6 || !tail.starts_with(['+', '-']) || &tail[3..4] != ":" {
            return None;
        }
        let h = number(&tail[1..3])?;
        let m = number(&tail[4..])?;
        if h > 23 || m > 59 {
            return None;
        }
        (h * 60 + m) * if tail.starts_with('-') { -1 } else { 1 }
    };
    let days = before_year(y) + (1..m).map(|m| month_days(y, m)).sum::<i64>() + d - 1;
    let timestamp = ((days * 24 + h) * 60 + min - offset) * 60_000 + sec * 1000 + ms;
    if timestamp < 0 || timestamp >= before_year(10000) * 86_400_000 {
        return None;
    }
    let mut days = timestamp / 86_400_000;
    let mut low = 1;
    let mut high = 10000;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if before_year(mid) <= days {
            low = mid
        } else {
            high = mid
        }
    }
    days -= before_year(low);
    let mut month = 1;
    while days >= month_days(low, month) {
        days -= month_days(low, month);
        month += 1;
    }
    let time = timestamp % 86_400_000;
    Some(format!(
        "{low:04}-{month:02}-{:02}T{:02}:{:02}:{:02}.{:03}{extra}Z",
        days + 1,
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000
    ))
}
fn instant_key(s: &str) -> String {
    let fraction = &s[20..s.len() - 1];
    format!("{}.{fraction:0<9}Z", &s[..19])
}

pub fn scalar<'a>(p: &'a crate::ast::Program, t: &crate::ast::Type) -> Option<&'a Scalar> {
    if let crate::ast::Type::Record(n) = t {
        p.scalars
            .get(n)
            .or_else(|| crate::language::builtins::scalars_for(p).get(n))
            .or_else(|| crate::language::builtins::fallback_scalar(p, n))
    } else {
        None
    }
}
pub(crate) fn normalize(
    p: &crate::ast::Program,
    t: &crate::ast::Type,
    value: &str,
) -> Option<String> {
    if let crate::ast::Type::Record(name) = t
        && p.native_profile
        && crate::language::formatting::scalars().contains_key(name)
    {
        return crate::language::formatting::normalize(p, name, value);
    }
    scalar(p, t)?.normalize(value)
}
pub fn text_type(p: &crate::ast::Program, t: &crate::ast::Type) -> bool {
    *t == crate::ast::Type::Text || matches!(scalar(p, t), Some(Scalar::Text { .. }))
}
pub fn ordered(p: &crate::ast::Program, t: &crate::ast::Type) -> bool {
    match t {
        crate::ast::Type::Abstract(
            _,
            crate::ast::Constraint::Ordered | crate::ast::Constraint::Key,
        ) => true,
        crate::ast::Type::Text | crate::ast::Type::Number | crate::ast::Type::Bool => true,
        crate::ast::Type::List(t) => ordered(p, t),
        _ => scalar(p, t).is_some(),
    }
}

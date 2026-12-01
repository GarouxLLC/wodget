//! Deterministic UIX-13 presentation semantics. No locale, clock, timezone lookup
//! or IO occurs here. Tables are explicit immutable inputs to time/currency calls.
mod calendar;
mod javascript;
mod numeric;
pub mod pinned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use calendar::date;
/// Pure target routines; caller supplies the generated data artifact explicitly.
pub fn javascript() -> String {
    crate::limits::javascript(javascript::SOURCE)
}
pub use numeric::{bytes, decimal, integer, percent};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    InvalidInput,
    TooLarge,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "invalid_input",
            Self::TooLarge => "too_large",
        })
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

macro_rules! choices {
    ($name:ident {$($variant:ident),+}) => {
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name {$($variant),+}
    }
}
choices!(Grouping { Grouped, Plain });
choices!(Rounding {
    HalfEven,
    HalfUp,
    Down,
    Exact
});
choices!(ByteUnits { Binary, Decimal });
choices!(DateStyle {
    Short,
    Medium,
    Long,
    Iso
});
choices!(TimeStyle {
    Short,
    Seconds,
    H24
});
choices!(ElapsedStyle { Long, Short });

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecimalFormat {
    pub min_fraction: u8,
    pub max_fraction: u8,
    pub rounding: Rounding,
    pub grouping: Grouping,
}
impl DecimalFormat {
    fn valid(self) -> Result<Self> {
        if self.min_fraction > self.max_fraction
            || self.max_fraction as usize > crate::limits::formatting_fraction()
        {
            return Err(Error::InvalidInput);
        }
        Ok(self)
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum FractionRule {
    CurrencyDefault,
    Digits(u8),
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrencyFormat {
    pub fraction: FractionRule,
    pub rounding: Rounding,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// UTC Unix second at which this offset starts, inclusive.
    pub at: i64,
    pub offset: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneTable {
    /// Offset at the beginning of the table's admitted range.
    pub initial_offset: i32,
    pub transitions: Vec<Transition>,
}
/// Pure caller-supplied table input. `Data` validates and owns a snapshot before
/// use; deserializing a table is not admission or a policy grant.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tables {
    pub version: String,
    pub currencies: BTreeMap<String, Option<u8>>,
    pub zones: BTreeMap<String, ZoneTable>,
    /// Half-open supported interval in UTC Unix seconds, shared by instant functions.
    pub start: i64,
    pub end: i64,
}
#[derive(Clone, Debug, Serialize)]
pub struct Data {
    tables: Tables,
}
impl Data {
    pub fn new(tables: Tables) -> Result<Self> {
        if tables.version.is_empty()
            || tables.version.len() > crate::limits::formatting_name_bytes()
            || tables.currencies.len() > crate::limits::formatting_currencies()
            || tables.zones.len() > crate::limits::formatting_zones()
            || tables.start >= tables.end
            || tables.start < calendar::MIN_SECOND
            || tables.end > calendar::END_SECOND
            || tables.currencies.iter().any(|(code, digits)| {
                code.len() != 3
                    || !code.bytes().all(|b| b.is_ascii_uppercase())
                    || digits.is_some_and(|n| n as usize > crate::limits::formatting_fraction())
            })
        {
            return Err(Error::InvalidInput);
        }
        let mut transitions = 0usize;
        for (name, zone) in &tables.zones {
            if name.is_empty()
                || name.len() > crate::limits::formatting_name_bytes()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/_+-".contains(&c))
                || name == "utc"
                || name.starts_with(['+', '-'])
                || !valid_offset(zone.initial_offset)
            {
                return Err(Error::InvalidInput);
            }
            transitions += zone.transitions.len();
            if transitions > crate::limits::formatting_transitions() {
                return Err(Error::TooLarge);
            }
            let mut previous = tables.start;
            for transition in &zone.transitions {
                if transition.at <= previous
                    || transition.at >= tables.end
                    || !valid_offset(transition.offset)
                {
                    return Err(Error::InvalidInput);
                }
                previous = transition.at;
            }
        }
        Ok(Self { tables })
    }
    pub fn tables(&self) -> &Tables {
        &self.tables
    }
    pub fn currency(&self, value: &str, code: &str, format: CurrencyFormat) -> Result<String> {
        let default = self
            .tables
            .currencies
            .get(code)
            .ok_or(Error::InvalidInput)?;
        let digits = match format.fraction {
            FractionRule::CurrencyDefault => default.ok_or(Error::InvalidInput)?,
            FractionRule::Digits(n) => n,
        };
        let number = decimal(
            value,
            DecimalFormat {
                min_fraction: digits,
                max_fraction: digits,
                rounding: format.rounding,
                grouping: Grouping::Grouped,
            },
        )?;
        let (sign, number) = match number.strip_prefix('-') {
            Some(magnitude) => ("-", magnitude),
            None => ("", number.as_str()),
        };
        Ok(if code == "USD" {
            format!("{sign}${number}")
        } else {
            format!("{sign}{code} {number}")
        })
    }
    fn stamp(&self, value: &str) -> Result<calendar::Stamp> {
        let stamp = calendar::stamp(value)?;
        if stamp.seconds < self.tables.start || stamp.seconds >= self.tables.end {
            return Err(Error::InvalidInput);
        }
        Ok(stamp)
    }
    /// UTC and offsets need no named-zone grant. Named zones must exist in the
    /// selected tables, which the compiler will construct from the policy list.
    pub fn zone_valid(&self, zone: &str) -> bool {
        calendar::fixed_offset(zone).is_some() || self.tables.zones.contains_key(zone)
    }
    fn local(&self, value: &str, zone: &str) -> Result<calendar::Local> {
        let stamp = self.stamp(value)?;
        let offset = if let Some(offset) = calendar::fixed_offset(zone) {
            offset
        } else {
            let zone = self.tables.zones.get(zone).ok_or(Error::InvalidInput)?;
            let index = zone
                .transitions
                .partition_point(|transition| transition.at <= stamp.seconds);
            if index == 0 {
                zone.initial_offset
            } else {
                zone.transitions[index - 1].offset
            }
        };
        calendar::local(stamp.seconds + i64::from(offset))
    }
    pub fn time(&self, value: &str, zone: &str, style: TimeStyle) -> Result<String> {
        Ok(calendar::time(&self.local(value, zone)?, style))
    }
    pub fn instant(
        &self,
        value: &str,
        zone: &str,
        date_style: DateStyle,
        time_style: TimeStyle,
    ) -> Result<String> {
        let local = self.local(value, zone)?;
        Ok(format!(
            "{}, {}",
            calendar::date_parts(local.year, local.month, local.day, date_style),
            calendar::time(&local, time_style)
        ))
    }
    pub fn elapsed(&self, value: &str, now: &str, style: ElapsedStyle) -> Result<String> {
        let delta = self.stamp(value)?.nanos() - self.stamp(now)?.nanos();
        let a = delta.unsigned_abs() / 1_000_000_000;
        if a < 45 {
            return Ok("just now".into());
        }
        let (unit, divisor) = if a < 2700 {
            (0, 60)
        } else if a < 79200 {
            (1, 3600)
        } else if a < 2246400 {
            (2, 86400)
        } else if a < 27648000 {
            (3, 2592000)
        } else {
            (4, 31536000)
        };
        let n = (a + divisor / 2) / divisor;
        let name = match style {
            ElapsedStyle::Long => {
                let stem = ["minute", "hour", "day", "month", "year"][unit];
                format!("{stem}{}", if n == 1 { "" } else { "s" })
            }
            ElapsedStyle::Short => {
                ["min", "hr", if n == 1 { "day" } else { "days" }, "mo", "yr"][unit].to_owned()
            }
        };
        Ok(if delta < 0 {
            format!("{n} {name} ago")
        } else {
            format!("in {n} {name}")
        })
    }
    pub fn relative_day(&self, value: &str, now: &str, zone: &str) -> Result<String> {
        let value = self.local(value, zone)?;
        let now = self.local(now, zone)?;
        Ok(match value.ordinal - now.ordinal {
            0 => "today".into(),
            -1 => "yesterday".into(),
            1 => "tomorrow".into(),
            -6..=-2 | 2..=6 => pinned::WEEKDAYS[(value.ordinal % 7) as usize].into(),
            _ => calendar::date_parts(value.year, value.month, value.day, DateStyle::Medium),
        })
    }
}
fn valid_offset(offset: i32) -> bool {
    (-86400..=86400).contains(&offset)
}
pub fn plural(value: &str, one: &str, other: &str) -> Result<String> {
    let n = super::integer(value).ok_or(Error::InvalidInput)?;
    if one.len() > crate::limits::text_bytes() || other.len() > crate::limits::text_bytes() {
        return Err(Error::TooLarge);
    }
    Ok(if n == 1 { one } else { other }.to_owned())
}

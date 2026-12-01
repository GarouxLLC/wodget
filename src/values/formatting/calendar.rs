use super::super::{before_year, month_days};
use super::{DateStyle, Error, Result, TimeStyle};
const EPOCH_DAYS: i64 = 719162;
pub(super) const MIN_SECOND: i64 = -62135596800;
pub(super) const END_SECOND: i64 = 253402300800;
pub(super) struct Stamp {
    pub seconds: i64,
    pub fraction: u32,
}
impl Stamp {
    pub fn nanos(&self) -> i128 {
        i128::from(self.seconds) * 1_000_000_000 + i128::from(self.fraction)
    }
}
pub(super) struct Local {
    pub ordinal: i64,
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}
pub(super) fn stamp(value: &str) -> Result<Stamp> {
    let normalized = super::super::Scalar::Instant
        .normalize(value)
        .ok_or(Error::InvalidInput)?;
    let (year, month, day) = super::super::date(&normalized[..10]).ok_or(Error::InvalidInput)?;
    let number = |s: &str| s.parse::<i64>().map_err(|_| Error::InvalidInput);
    let ordinal =
        before_year(year) + (1..month).map(|m| month_days(year, m)).sum::<i64>() + day - 1;
    let seconds = (ordinal - EPOCH_DAYS) * 86400
        + number(&normalized[11..13])? * 3600
        + number(&normalized[14..16])? * 60
        + number(&normalized[17..19])?;
    let tail = normalized[19..]
        .strip_suffix('Z')
        .ok_or(Error::InvalidInput)?;
    let fraction = if tail.is_empty() {
        0
    } else {
        let fraction = tail.strip_prefix('.').ok_or(Error::InvalidInput)?;
        fraction.parse::<u32>().map_err(|_| Error::InvalidInput)?
            * 10u32.pow((9 - fraction.len()) as u32)
    };
    Ok(Stamp { seconds, fraction })
}
pub(super) fn fixed_offset(zone: &str) -> Option<i32> {
    if zone == "utc" {
        return Some(0);
    }
    let bytes = zone.as_bytes();
    if bytes.len() != 6
        || !matches!(bytes[0], b'+' | b'-')
        || bytes[3] != b':'
        || ![bytes[1], bytes[2], bytes[4], bytes[5]]
            .iter()
            .all(u8::is_ascii_digit)
    {
        return None;
    }
    let hour = i32::from(bytes[1] - b'0') * 10 + i32::from(bytes[2] - b'0');
    let minute = i32::from(bytes[4] - b'0') * 10 + i32::from(bytes[5] - b'0');
    (hour <= 23 && minute <= 59)
        .then_some((hour * 3600 + minute * 60) * if bytes[0] == b'-' { -1 } else { 1 })
}
pub(super) fn local(seconds: i64) -> Result<Local> {
    if !(MIN_SECOND..END_SECOND).contains(&seconds) {
        return Err(Error::InvalidInput);
    }
    let ordinal = seconds.div_euclid(86400) + EPOCH_DAYS;
    let mut low = 1;
    let mut high = 10000;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if before_year(mid) <= ordinal {
            low = mid;
        } else {
            high = mid;
        }
    }
    let mut day = ordinal - before_year(low);
    let mut month = 1;
    while day >= month_days(low, month) {
        day -= month_days(low, month);
        month += 1;
    }
    let time = seconds.rem_euclid(86400);
    Ok(Local {
        ordinal,
        year: low,
        month,
        day: day + 1,
        hour: time / 3600,
        minute: time / 60 % 60,
        second: time % 60,
    })
}
pub(super) fn date_parts(year: i64, month: i64, day: i64, style: DateStyle) -> String {
    let name = super::pinned::MONTHS[(month - 1) as usize];
    match style {
        DateStyle::Iso => format!("{year:04}-{month:02}-{day:02}"),
        DateStyle::Short => format!("{month}/{day}/{year:04}"),
        DateStyle::Medium => format!("{} {day}, {year:04}", &name[..3]),
        DateStyle::Long => format!("{name} {day}, {year:04}"),
    }
}
pub fn date(value: &str, style: DateStyle) -> Result<String> {
    let (year, month, day) = super::super::date(value).ok_or(Error::InvalidInput)?;
    Ok(date_parts(year, month, day, style))
}
pub(super) fn time(value: &Local, style: TimeStyle) -> String {
    if style == TimeStyle::H24 {
        return format!("{:02}:{:02}", value.hour, value.minute);
    }
    let hour = match value.hour % 12 {
        0 => 12,
        n => n,
    };
    let suffix = if value.hour < 12 { "AM" } else { "PM" };
    let seconds = if style == TimeStyle::Seconds {
        format!(":{:02}", value.second)
    } else {
        String::new()
    };
    format!("{hour}:{:02}{seconds} {suffix}", value.minute)
}

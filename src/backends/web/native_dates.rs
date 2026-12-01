//! Pure lexical admission for native date/time bounds. Matches language dates'
//! four-digit positive-year domain; time precision is one millisecond.
pub(crate) const SOURCE: &str = r#"
function nativeDateValid(kind,s){
 if(typeof s!=='string'||s.length>64)return false;if(s==='')return true;
 const leap=y=>y%4===0&&(y%100!==0||y%400===0);
 const date=s=>{const m=/^([0-9]{4})-([0-9]{2})-([0-9]{2})$/.exec(s);if(!m)return false;const y=Number(m[1]),month=Number(m[2]),day=Number(m[3]);return y>0&&month>0&&month<=12&&day>0&&day<=[31,leap(y)?29:28,31,30,31,30,31,31,30,31,30,31][month-1];};
 const time=s=>{const m=/^([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.[0-9]{1,3})?)?$/.exec(s);return !!m&&Number(m[1])<24&&Number(m[2])<60&&(m[3]===undefined||Number(m[3])<60);};
 if(kind==='date')return date(s);if(kind==='time')return time(s);
 if(kind==='datetime-local'){const parts=s.split('T');return parts.length===2&&date(parts[0])&&time(parts[1]);}
 if(kind==='month'){const m=/^([0-9]{4})-([0-9]{2})$/.exec(s);return !!m&&Number(m[1])>0&&Number(m[2])>0&&Number(m[2])<=12;}
 if(kind==='week'){const m=/^([0-9]{4})-W([0-9]{2})$/.exec(s);if(!m)return false;const year=Number(m[1]),y=year-1,weekday=(365*y+Math.floor(y/4)-Math.floor(y/100)+Math.floor(y/400))%7;return year>0&&Number(m[2])>0&&Number(m[2])<=52+Number(weekday===3||weekday===2&&leap(year));}
 return false;
}
"#;
fn digits(s: &str, count: usize) -> Option<u32> {
    (s.len() == count && s.bytes().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}
fn year(s: &str) -> Option<u32> {
    digits(s, 4).filter(|y| *y > 0)
}
fn leap(y: u32) -> bool {
    y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400))
}
fn before_year(y: u32) -> u32 {
    let y = y - 1;
    365 * y + y / 4 - y / 100 + y / 400
}
fn date(s: &str) -> Option<f64> {
    crate::values::Scalar::Date.normalize(s)?;
    let mut parts = s.split('-');
    let y = year(parts.next()?)?;
    let month = digits(parts.next()?, 2)?;
    let day = digits(parts.next()?, 2)?;
    let months = [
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
    Some(f64::from(
        before_year(y) + months[..month as usize - 1].iter().sum::<u32>() + day - 1,
    ))
}
fn time(s: &str) -> Option<f64> {
    let mut parts = s.split(':');
    let hour = digits(parts.next()?, 2)?;
    let minute = digits(parts.next()?, 2)?;
    if hour > 23 || minute > 59 {
        return None;
    }
    let mut millis = 0;
    if let Some(seconds) = parts.next() {
        let (whole, fraction) = seconds
            .split_once('.')
            .map_or((seconds, None), |(a, b)| (a, Some(b)));
        let seconds = digits(whole, 2)?;
        if seconds > 59 {
            return None;
        }
        millis = seconds * 1000;
        if let Some(f) = fraction {
            if !(1..=3).contains(&f.len()) || !f.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            millis += f.parse::<u32>().ok()? * 10u32.pow(3 - f.len() as u32);
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(f64::from((hour * 60 + minute) * 60 * 1000 + millis))
}
pub(crate) fn value(kind: &str, s: &str) -> Option<f64> {
    if s.len() > 64 {
        return None;
    }
    match kind {
        "number" | "range" => s.parse::<f64>().ok().filter(|v| v.is_finite()),
        "date" => date(s),
        "time" => time(s),
        "datetime-local" => {
            let (d, t) = s.split_once('T')?;
            Some(date(d)? * 86_400_000.0 + time(t)?)
        }
        "month" => {
            let (y, m) = s.split_once('-')?;
            let m = digits(m, 2)?;
            if !(1..=12).contains(&m) {
                return None;
            }
            Some(f64::from(year(y)? * 12 + m - 1))
        }
        "week" => {
            let (y, w) = s.split_once("-W")?;
            let y = year(y)?;
            let w = digits(w, 2)?;
            let weekday = before_year(y) % 7;
            let max = 52 + u32::from(weekday == 3 || weekday == 2 && leap(y));
            if !(1..=max).contains(&w) {
                return None;
            }
            Some(
                f64::from(before_year(y)) + 3.0 - f64::from((weekday + 3) % 7)
                    + f64::from((w - 1) * 7),
            )
        }
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_bounds_are_lexically_checked() {
        for (kind, s) in [
            ("date", "2024-02-29"),
            ("time", "23:59:59.123"),
            ("datetime-local", "2024-02-29T12:00"),
            ("month", "2024-12"),
            ("week", "2020-W53"),
        ] {
            assert!(value(kind, s).is_some(), "{kind}:{s}");
        }
        for (kind, s) in [
            ("date", "2023-02-29"),
            ("time", "24:00"),
            ("time", "1:00"),
            ("month", "2024-13"),
            ("week", "2021-W53"),
            ("week", "0000-W01"),
        ] {
            assert!(value(kind, s).is_none(), "{kind}:{s}");
        }
    }
}

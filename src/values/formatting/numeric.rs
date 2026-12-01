use super::{ByteUnits, DecimalFormat, Error, Grouping, Result, Rounding};

fn grouped(magnitude: &str, grouping: Grouping) -> String {
    let mut out = String::new();
    for (index, c) in magnitude.chars().enumerate() {
        if grouping == Grouping::Grouped && index > 0 && (magnitude.len() - index).is_multiple_of(3)
        {
            out.push(',');
        }
        out.push(c);
    }
    out
}
pub fn integer(value: &str, grouping: Grouping) -> Result<String> {
    let number = super::super::integer(value).ok_or(Error::InvalidInput)?;
    Ok(format!(
        "{}{}",
        if number < 0 { "-" } else { "" },
        grouped(&number.unsigned_abs().to_string(), grouping)
    ))
}
struct Decimal {
    negative: bool,
    whole: String,
    fraction: String,
}
fn parse(value: &str, percent: bool) -> Result<Decimal> {
    if value.len() > 80 {
        return Err(Error::InvalidInput);
    }
    let (negative, value) = value
        .strip_prefix('-')
        .map_or((false, value), |value| (true, value));
    let (whole, fraction) = value.split_once('.').map_or((value, ""), |(a, b)| (a, b));
    if whole.is_empty()
        || (whole.len() > 1 && whole.starts_with('0'))
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || (value.contains('.') && fraction.is_empty())
        || fraction.len() > 38
        || format!("{whole}{fraction}").trim_start_matches('0').len() > 38
    {
        return Err(Error::InvalidInput);
    }
    let mut whole = whole.to_owned();
    let mut fraction = fraction.to_owned();
    if percent {
        while fraction.len() < 2 {
            fraction.push('0');
        }
        whole.push_str(&fraction[..2]);
        fraction = fraction[2..].into();
        whole = whole.trim_start_matches('0').to_owned();
        if whole.is_empty() {
            whole.push('0');
        }
    }
    Ok(Decimal {
        negative,
        whole,
        fraction,
    })
}
fn render(mut value: Decimal, format: DecimalFormat) -> Result<String> {
    let format = format.valid()?;
    let max = usize::from(format.max_fraction);
    if value.fraction.len() > max {
        let discarded = &value.fraction[max..];
        let nonzero = discarded.bytes().any(|b| b != b'0');
        let last = if max == 0 {
            value.whole.as_bytes()[value.whole.len() - 1]
        } else {
            value.fraction.as_bytes()[max - 1]
        };
        let increment = match format.rounding {
            Rounding::Down => false,
            Rounding::Exact => {
                if nonzero {
                    return Err(Error::InvalidInput);
                }
                false
            }
            Rounding::HalfUp => discarded.as_bytes()[0] >= b'5',
            Rounding::HalfEven => {
                discarded.as_bytes()[0] > b'5'
                    || (discarded.as_bytes()[0] == b'5'
                        && (discarded.bytes().skip(1).any(|b| b != b'0') || (last - b'0') % 2 == 1))
            }
        };
        value.fraction.truncate(max);
        if increment {
            let mut digits = format!("{}{}", value.whole, value.fraction).into_bytes();
            let mut carry = true;
            for digit in digits.iter_mut().rev() {
                if *digit == b'9' {
                    *digit = b'0';
                } else {
                    *digit += 1;
                    carry = false;
                    break;
                }
            }
            if carry {
                digits.insert(0, b'1');
            }
            let digits = String::from_utf8(digits).map_err(|_| Error::InvalidInput)?;
            let split = digits.len() - max;
            value.whole = digits[..split].into();
            value.fraction = digits[split..].into();
        }
    }
    let min = usize::from(format.min_fraction);
    while value.fraction.len() > min && value.fraction.ends_with('0') {
        value.fraction.pop();
    }
    while value.fraction.len() < min {
        value.fraction.push('0');
    }
    let negative = value.negative
        && value
            .whole
            .bytes()
            .chain(value.fraction.bytes())
            .any(|b| b != b'0');
    let fraction = if value.fraction.is_empty() {
        String::new()
    } else {
        format!(".{}", value.fraction)
    };
    Ok(format!(
        "{}{}{fraction}",
        if negative { "-" } else { "" },
        grouped(&value.whole, format.grouping)
    ))
}
pub fn decimal(value: &str, format: DecimalFormat) -> Result<String> {
    render(parse(value, false)?, format)
}
pub fn percent(value: &str, format: DecimalFormat) -> Result<String> {
    Ok(format!("{}%", render(parse(value, true)?, format)?))
}

pub fn bytes(value: &str, units: ByteUnits) -> Result<String> {
    let n = super::super::integer(value)
        .filter(|n| *n >= 0 && *n <= u64::MAX.into())
        .ok_or(Error::InvalidInput)? as u128;
    let (step, names) = match units {
        ByteUnits::Binary => (1024u128, ["B", "KiB", "MiB", "GiB", "TiB"]),
        ByteUnits::Decimal => (1000u128, ["B", "kB", "MB", "GB", "TB"]),
    };
    if n < step {
        return Ok(format!("{n} B"));
    }
    let mut power = step;
    let mut unit = 1;
    while unit < 4 && n >= power * step {
        power *= step;
        unit += 1;
    }
    let round = |power: u128| {
        let quotient = n * 10 / power;
        let remainder = n * 10 % power;
        quotient
            + u128::from(remainder * 2 > power || (remainder * 2 == power && quotient % 2 == 1))
    };
    let mut tenths = round(power);
    if unit < 4 && tenths >= step * 10 {
        power *= step;
        unit += 1;
        tenths = round(power);
    }
    Ok(format!("{}.{} {}", tenths / 10, tenths % 10, names[unit]))
}

//! Exact decimal interpolation for the compiler's native_range::Plan.
//! Parse each point once as binary64. Adding binary steps cumulatively
//! would change tie breaking and can even lose a representable interval.
use super::*;
use crate::transport::JsonVal;

struct Plan<'a> {
    min: &'a str,
    step: &'a str,
    scale: u32,
    last: u32,
}

impl<'a> Plan<'a> {
    fn decode(value: &'a JsonVal<'_>) -> Option<Self> {
        let min = value.get("min")?.text()?;
        let step = value.get("step")?.text()?;
        let scale = value.get("scale")?.uint()?;
        let last = value.get("last")?.uint()?;
        let digits =
            |s: &str| !s.is_empty() && s.len() <= 640 && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(min.strip_prefix('-').unwrap_or(min))
            || !digits(step)
            || step.bytes().all(|b| b == b'0')
            || scale > 324
            || last > 100_000
        {
            return None;
        }
        Some(Self {
            min,
            step,
            scale,
            last,
        })
    }

    // Compute min + step * n / divisor. For half steps, multiply the
    // numerator by five and add one decimal place. The largest product
    // of one digit with its multiplier is 9 * 200,000 * 5.
    fn point(&self, n: u32, half: bool) -> Option<f64> {
        let negative = self.min.starts_with('-');
        let min = self.min.trim_start_matches('-').as_bytes();
        let step = self.step.as_bytes();
        let mut digits = Vec::with_capacity(min.len().max(step.len()) + 9);
        let mut carry = 0i32;
        let mut left = min.iter().rev();
        let mut right = step.iter().rev();
        for _ in 0..min.len().max(step.len()) {
            let a = left.next().map_or(0, |b| i32::from(*b - b'0'));
            let b = right.next().map_or(0, |b| i32::from(*b - b'0'));
            let start = if negative { -a } else { a };
            let sum = carry
                + if half {
                    10 * start + 5 * b * n as i32
                } else {
                    start + b * n as i32
                };
            digits.push(sum.rem_euclid(10) as u8);
            carry = sum.div_euclid(10);
        }
        let neg = carry < 0;
        if neg {
            // Convert the finite ten's complement magnitude.
            carry = -carry - 1;
            let mut one = 1;
            for digit in &mut digits {
                let d = 9 - *digit + one;
                *digit = d % 10;
                one = d / 10;
            }
            carry += i32::from(one);
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
        let mut text = String::with_capacity(digits.len() + 8);
        if neg {
            text.push('-');
        }
        text.extend(digits.iter().rev().map(|d| char::from(*d + b'0')));
        text.push_str("e-");
        text.push_str(&(self.scale + u32::from(half)).to_string());
        text.parse::<f64>().ok().filter(|n| n.is_finite())
    }

    fn nearest(&self, value: f64) -> Option<f64> {
        let (mut low, mut high) = (0, self.last);
        while low < high {
            let mid = low + (high - low) / 2;
            if self.point(mid, false)? < value {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let previous = low.saturating_sub(1);
        let i = if value < self.point(low + previous, true)? {
            previous
        } else {
            low
        };
        self.point(i, false)
    }
}

fn fallback(value: f64, min: f64, max: f64, step: f64, any: bool) -> f64 {
    let min = if min.is_finite() { min } else { 0.0 };
    let max = if max.is_finite() { max } else { 100.0 };
    let value = value.max(min).min(max);
    if any {
        return value;
    }
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    (min + ((value - min) / step).round() * step)
        .max(min)
        .min(max)
}

pub(super) fn snap(mut r: Reader<'_>, out: &mut Vec<u8>) -> Result<(), i32> {
    let raw = r.text()?;
    let value = f64::from_le_bytes(r.number()?);
    let min = f64::from_le_bytes(r.number()?);
    let max = f64::from_le_bytes(r.number()?);
    let step = f64::from_le_bytes(r.number()?);
    let any = r.byte()? != 0;
    r.end()?;
    let planned = JsonVal::parse(raw)
        .ok()
        .as_ref()
        .and_then(Plan::decode)
        .and_then(|plan| plan.nearest(value));
    // Browser precision formatting is required only for unplanned stepped controls.
    out.push(u8::from(value.is_finite() && planned.is_none() && !any));
    let result = if value.is_finite() {
        planned.unwrap_or_else(|| fallback(value, min, max, step, any))
    } else {
        f64::NAN
    };
    out.extend(result.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_ties_cross_zero_and_clamp() {
        let p = Plan {
            min: "-3",
            step: "1",
            scale: 1,
            last: 6,
        };
        for (n, want) in [
            (-4.0, -0.3),
            (-0.25, -0.2),
            (-0.051, -0.1),
            (-0.05, 0.0),
            (0.15, 0.2),
            (3.0, 0.3),
        ] {
            assert_eq!(p.nearest(n), Some(want));
        }
        let p = Plan {
            min: "-5000",
            step: "1001",
            scale: 2,
            last: 100000,
        };
        assert_eq!(p.point(0, true), Some(-50.0));
        assert_eq!(p.point(1, true), Some(-44.995));
        assert_eq!(p.point(100000, false), Some(1000950.0));
        assert_eq!(fallback(3.0, 0.0, 7.0, 2.0, false), 4.0);
        assert_eq!(fallback(3.0, 0.0, 7.0, 2.0, true), 3.0);
    }
}

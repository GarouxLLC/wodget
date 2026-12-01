//! Decimal step plans derived from finite language numbers. Decimal arithmetic
//! avoids accumulating binary floating-point error while enumerating step points.
use crate::{Diagnostic, check::err};
use serde::Serialize;
use std::cmp::Ordering;

#[derive(Serialize)]
pub(crate) struct Plan {
    min: String,
    step: String,
    scale: usize,
    last: usize,
}
#[derive(Clone, Eq, PartialEq)]
struct Integer {
    negative: bool,
    digits: Vec<u8>,
}
impl Integer {
    fn parse(s: &str, scale: usize) -> Self {
        let negative = s.starts_with('-');
        let s = s.trim_start_matches('-');
        let fractional = s.split_once('.').map_or(0, |(_, f)| f.len());
        let mut digits: Vec<_> = s.bytes().filter(|c| *c != b'.').map(|c| c - b'0').collect();
        digits.extend(std::iter::repeat_n(0, scale - fractional));
        digits.reverse();
        let mut result = Self { negative, digits };
        result.trim();
        result
    }
    fn trim(&mut self) {
        while self.digits.len() > 1 && self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits == [0] {
            self.negative = false;
        }
    }
    fn magnitude(&self, other: &Self) -> Ordering {
        self.digits
            .len()
            .cmp(&other.digits.len())
            .then_with(|| self.digits.iter().rev().cmp(other.digits.iter().rev()))
    }
    fn compare(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (true, true) => self.magnitude(other).reverse(),
            _ => self.magnitude(other),
        }
    }
    fn add_positive(&mut self, other: &Self) {
        if !self.negative {
            let mut carry = 0;
            self.digits
                .resize(self.digits.len().max(other.digits.len()), 0);
            for (i, d) in self.digits.iter_mut().enumerate() {
                let sum = *d + other.digits.get(i).copied().unwrap_or(0) + carry;
                *d = sum % 10;
                carry = sum / 10;
            }
            if carry > 0 {
                self.digits.push(carry);
            }
        } else {
            let order = self.magnitude(other);
            let (large, small) = if order == Ordering::Less {
                (other.digits.clone(), self.digits.clone())
            } else {
                (self.digits.clone(), other.digits.clone())
            };
            self.digits = large;
            self.negative = order != Ordering::Less;
            let mut borrow = 0i16;
            for (i, d) in self.digits.iter_mut().enumerate() {
                let n = i16::from(*d) - i16::from(small.get(i).copied().unwrap_or(0)) - borrow;
                borrow = i16::from(n < 0);
                *d = (if n < 0 { n + 10 } else { n }) as u8;
            }
            self.trim();
        }
    }
    fn text(&self) -> String {
        let mut s = String::new();
        if self.negative {
            s.push('-');
        }
        s.extend(self.digits.iter().rev().map(|n| char::from(b'0' + n)));
        s
    }
    fn value(&self, scale: usize) -> f64 {
        format!("{}e-{scale}", self.text())
            .parse()
            .expect("bounded decimal")
    }
}
#[cfg(test)]
fn plan(min: &str, max: &str, step: &str) -> Result<Plan, Diagnostic> {
    plan_bounded(min, max, step, &mut 0)
}
pub(crate) fn plan_bounded(
    min: &str,
    max: &str,
    step: &str,
    work: &mut usize,
) -> Result<Plan, Diagnostic> {
    let error = || {
        err(
            "UIX_RANGE",
            "range requires finite min < max, positive step, at most 100000 distinct representable decimal intervals; adjust its bounds or step",
        )
    };
    let parse = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(error)
    };
    let (min, max, step) = (parse(min)?, parse(max)?, parse(step)?);
    if min >= max || step <= 0.0 {
        return Err(error());
    }
    let (min, max, step) = (min.to_string(), max.to_string(), step.to_string());
    let scale = [&min, &max, &step]
        .into_iter()
        .map(|s| s.split_once('.').map_or(0, |(_, f)| f.len()))
        .max()
        .unwrap();
    let (min, max, step) = (
        Integer::parse(&min, scale),
        Integer::parse(&max, scale),
        Integer::parse(&step, scale),
    );
    let mut current = min.clone();
    let mut previous = current.value(scale);
    let mut last = 0;
    loop {
        *work += current
            .digits
            .len()
            .max(step.digits.len())
            .max(max.digits.len());
        if *work > crate::limits::native_range_work() {
            return Err(err(
                "UIX_RANGE_BUDGET",
                "range normalization exceeds five million decimal-digit visits per lexical checking environment; reuse a range plan or reduce distinct ranges/intervals",
            ));
        }
        current.add_positive(&step);
        if current.compare(&max) == Ordering::Greater {
            break;
        }
        last += 1;
        let next = current.value(scale);
        if last > crate::limits::native_range_steps() || !next.is_finite() || next <= previous {
            return Err(error());
        }
        previous = next;
    }
    Ok(Plan {
        min: min.text(),
        step: step.text(),
        scale,
        last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_points_cross_zero_without_binary_drift() {
        let p = plan("-0.3", "0.3", "0.1").unwrap();
        assert_eq!(
            (p.min.as_str(), p.step.as_str(), p.scale, p.last),
            ("-3", "1", 1, 6)
        );
        assert_eq!(plan("0", "1", "0.3").unwrap().last, 3);
        assert!(plan("0", "1", "0.000001").is_err());
        assert!(plan("10000000000000000", "10000000000000002", "0.1").is_err());
        assert!(plan("0", "1", "0").is_err());
    }
    #[test]
    fn finite_extremes_are_bounded() {
        assert_eq!(plan("-1e308", "1e308", "1e308").unwrap().last, 2);
        assert_eq!(plan("0", "1e-323", "5e-324").unwrap().last, 2);
    }
}

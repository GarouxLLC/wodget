//! Pure, deterministic Tier 1–3 type conversion engine shared by compile-time
//! folding and verification tests. No IO, locale, or ambient clock access.
use super::{Scalar, before_year, date as parse_date, format_decimal, integer, month_days, wire};
use crate::ast::{Program, Type, Value};
use crate::values::formatting::{DecimalFormat, Error as FormatError, Grouping, Rounding, Tables};
use num_bigint::{BigInt, BigUint, Sign};

/// Maximum exact consecutive integer in IEEE-754 binary64 (`2^53 - 1`).
pub const MAX_SAFE_INTEGER: i128 = 9_007_199_254_740_991;
pub const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Days from `0001-01-01` to `1970-01-01`.
const EPOCH_DAYS: i64 = 719_162;
/// `0001-01-01T00:00:00.000Z` in Unix epoch seconds.
const MIN_SECOND: i64 = -62_135_596_800;
/// `10000-01-01T00:00:00.000Z` in Unix epoch seconds (exclusive upper bound).
const END_SECOND: i64 = 253_402_300_800;
/// `0001-01-01T00:00:00.000Z` in Unix epoch milliseconds.
pub const MIN_EPOCH_MS: i128 = -62_135_596_800_000;
/// `9999-12-31T23:59:59.999Z` in Unix epoch milliseconds.
pub const MAX_EPOCH_MS: i128 = 253_402_300_799_999;

pub fn parse_rounding(s: &str) -> Option<Rounding> {
    match s {
        "half_even" => Some(Rounding::HalfEven),
        "half_up" => Some(Rounding::HalfUp),
        "down" => Some(Rounding::Down),
        "exact" => Some(Rounding::Exact),
        _ => None,
    }
}

fn normalize_zero(n: f64) -> f64 {
    if n == 0.0 { 0.0 } else { n }
}

fn pow10_biguint(exp: u32) -> BigUint {
    BigUint::from(10u32).pow(exp)
}

fn pow5_biguint(exp: u32) -> BigUint {
    BigUint::from(5u32).pow(exp)
}

/// Decompose a finite non-zero `f64` into `(negative, mantissa, exp2)` such that
/// `n == (-1)^negative * mantissa * 2^exp2` exactly.
fn decompose_f64(n: f64) -> Option<(bool, u64, i32)> {
    if !n.is_finite() {
        return None;
    }
    if n == 0.0 {
        return Some((false, 0, 0));
    }
    let bits = n.to_bits();
    let negative = (bits >> 63) != 0;
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac_bits = bits & ((1u64 << 52) - 1);
    let (mantissa, exp2) = if exp_bits == 0 {
        (frac_bits, -1074)
    } else {
        ((1u64 << 52) | frac_bits, exp_bits - 1075)
    };
    Some((negative, mantissa, exp2))
}

/// Round unsigned `numerator / denominator` (`denominator > 0`) under `rounding`.
/// Magnitude rounding matches `values::formatting::numeric`:
/// - `Down` truncates toward zero (no magnitude increment)
/// - `Exact` rejects any non-zero remainder
/// - `HalfUp` rounds ties away from zero (`2 * rem >= denom`)
/// - `HalfEven` rounds ties to even quotient
fn round_div_biguint(
    numerator: &BigUint,
    denominator: &BigUint,
    rounding: Rounding,
) -> Option<BigUint> {
    let q = numerator / denominator;
    let rem = numerator % denominator;
    if rem == BigUint::ZERO {
        return Some(q);
    }
    let increment = match rounding {
        Rounding::Down => false,
        Rounding::Exact => return None,
        Rounding::HalfUp => (&rem << 1u32) >= *denominator,
        Rounding::HalfEven => {
            let twice = &rem << 1u32;
            twice > *denominator || (twice == *denominator && q.bit(0))
        }
    };
    Some(if increment {
        q + BigUint::from(1u32)
    } else {
        q
    })
}

/// Exact `f64 * 10^scale` rounded to integer `BigInt` under `rounding`.
fn round_f64_scaled(n: f64, scale: u16, rounding: Rounding) -> Option<BigInt> {
    let (negative, mantissa, exp2) = decompose_f64(n)?;
    if mantissa == 0 {
        return Some(BigInt::ZERO);
    }
    let scaled_num = BigUint::from(mantissa) * pow10_biguint(u32::from(scale));
    let rounded_mag = if exp2 >= 0 {
        scaled_num << (exp2 as u32)
    } else {
        let shift = (-exp2) as u32;
        let q = &scaled_num >> shift;
        let mask = (BigUint::from(1u32) << shift) - BigUint::from(1u32);
        let rem = &scaled_num & mask;
        if rem == BigUint::ZERO {
            q
        } else {
            let half = BigUint::from(1u32) << (shift - 1);
            let increment = match rounding {
                Rounding::Down => false,
                Rounding::Exact => return None,
                Rounding::HalfUp => rem >= half,
                Rounding::HalfEven => rem > half || (rem == half && q.bit(0)),
            };
            if increment {
                q + BigUint::from(1u32)
            } else {
                q
            }
        }
    };
    if rounded_mag == BigUint::ZERO {
        Some(BigInt::ZERO)
    } else {
        Some(BigInt::from_biguint(
            if negative { Sign::Minus } else { Sign::Plus },
            rounded_mag,
        ))
    }
}

/// Parse a canonical decimal or integer string into `(negative, magnitude, scale)`.
fn parse_canonical_decimal(s: &str) -> Option<(bool, BigUint, u16)> {
    let (negative, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (whole, fraction) = match rest.split_once('.') {
        Some((w, f)) => {
            if f.is_empty() {
                return None;
            }
            (w, f)
        }
        None => (rest, ""),
    };
    if whole.is_empty()
        || (whole.len() > 1 && whole.starts_with('0'))
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if fraction.len() > crate::limits::decimal_precision() {
        return None;
    }
    let scale = u16::try_from(fraction.len()).ok()?;
    let digits = format!("{whole}{fraction}");
    if digits.trim_start_matches('0').len() > crate::limits::decimal_precision() {
        return None;
    }
    let mag: BigUint = digits.parse().ok()?;
    Some((negative && mag != BigUint::ZERO, mag, scale))
}

fn rescale_biguint(
    negative: bool,
    mag: &BigUint,
    src_scale: u16,
    dst_scale: u16,
    rounding: Rounding,
) -> Option<BigInt> {
    let res_mag = if dst_scale >= src_scale {
        mag * pow10_biguint(u32::from(dst_scale - src_scale))
    } else {
        let denom = pow10_biguint(u32::from(src_scale - dst_scale));
        round_div_biguint(mag, &denom, rounding)?
    };
    if res_mag == BigUint::ZERO {
        Some(BigInt::ZERO)
    } else {
        Some(BigInt::from_biguint(
            if negative { Sign::Minus } else { Sign::Plus },
            res_mag,
        ))
    }
}

/// Maximum decimal digits needed to hold any value of an integer scalar `(bits, signed)`.
pub const fn int_max_digits(bits: u8, signed: bool) -> u16 {
    match (bits, signed) {
        (8, true) => 3,    // -128..127
        (8, false) => 3,   // 0..255
        (16, true) => 5,   // -32768..32767
        (16, false) => 5,  // 0..65535
        (32, true) => 10,  // -2147483648..2147483647
        (32, false) => 10, // 0..4294967295
        (64, true) => 19,  // -9223372036854775808..9223372036854775807
        (64, false) => 20, // 0..18446744073709551615
        _ => 39,
    }
}

/// Inclusive `(min, max)` range of an integer scalar (`bits` in `{8, 16, 32, 64}`).
pub(crate) const fn int_bounds(bits: u8, signed: bool) -> (i128, i128) {
    match (bits, signed) {
        (8, true) => (i8::MIN as i128, i8::MAX as i128),
        (8, false) => (0, u8::MAX as i128),
        (16, true) => (i16::MIN as i128, i16::MAX as i128),
        (16, false) => (0, u16::MAX as i128),
        (32, true) => (i32::MIN as i128, i32::MAX as i128),
        (32, false) => (0, u32::MAX as i128),
        (64, true) => (i64::MIN as i128, i64::MAX as i128),
        (64, false) => (0, u64::MAX as i128),
        _ => (0, 0),
    }
}

// ---------------------------------------------------------------------------
// Tier 1
// ---------------------------------------------------------------------------

/// Strict finite JSON-number parser: `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`.
pub fn parse_number(s: &str) -> Option<f64> {
    if s.is_empty() || s.len() > crate::limits::text_bytes() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i).copied()? {
        b'0' => i += 1,
        b'1'..=b'9' => {
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return None,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let frac_start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == frac_start {
            return None;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == exp_start {
            return None;
        }
    }
    if i != bytes.len() {
        return None;
    }
    let n: f64 = s.parse().ok()?;
    n.is_finite().then(|| normalize_zero(n))
}

/// Strict boolean parser: `"true"` -> `Some(true)`, `"false"` -> `Some(false)`.
pub fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Truncate finite `f64` toward zero, normalizing `-0.0` to `0.0`.
pub fn trunc(n: f64) -> Option<f64> {
    n.is_finite().then(|| normalize_zero(n.trunc()))
}

/// Infallible conversion of a canonical small integer or exact decimal string to `f64`.
pub fn to_number(s: &str) -> Option<f64> {
    let n: f64 = s.parse().ok()?;
    n.is_finite().then(|| normalize_zero(n))
}

/// Exact lossless conversion from integer or decimal string to `f64`.
/// - Integer string (no `.`): exact iff `|n| <= 2^53 - 1`.
/// - Decimal string (contains `.`): exact iff the parsed IEEE-754 `f64` equals
///   the exact decimal rational `dec_int / 10^scale`.
pub fn exact_number(s: &str) -> Option<f64> {
    if !s.contains('.') {
        let n = integer(s)?;
        return (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER)
            .contains(&n)
            .then(|| normalize_zero(n as f64));
    }
    let (d_neg, dec_mag, scale) = parse_canonical_decimal(s)?;
    if dec_mag == BigUint::ZERO {
        return Some(0.0);
    }
    let n: f64 = s.parse().ok()?;
    let (f_neg, mantissa, exp2) = decompose_f64(n)?;
    if mantissa == 0 || f_neg != d_neg {
        return None;
    }
    // Check: mantissa * 2^exp2 == dec_mag / (2^scale * 5^scale)
    // <=> mantissa * 5^scale * 2^(exp2 + scale) == dec_mag
    let lhs_base = BigUint::from(mantissa) * pow5_biguint(u32::from(scale));
    let pow2 = exp2 + i32::from(scale);
    let exact = if pow2 >= 0 {
        (lhs_base << (pow2 as u32)) == dec_mag
    } else {
        lhs_base == (&dec_mag << ((-pow2) as u32))
    };
    if !exact || (n.fract() == 0.0 && n.abs() > MAX_SAFE_INTEGER_F64) {
        return None;
    }
    Some(normalize_zero(n))
}

/// Approximate (IEEE-754 round-to-nearest-even) conversion from integer or decimal string to `f64`.
pub fn approx_number(s: &str) -> Option<f64> {
    let n: f64 = s.parse().ok()?;
    n.is_finite().then(|| normalize_zero(n))
}

/// Convert a finite integral `f64` to an integer scalar (enforcing `|n| <= 2^53 - 1` for 64-bit).
pub fn int_from_number(n: f64, bits: u8, signed: bool) -> Option<String> {
    if !(Scalar::Integer { bits, signed }).valid() {
        return None;
    }
    if !n.is_finite() || n.fract() != 0.0 {
        return None;
    }
    if bits == 64 && n.abs() > MAX_SAFE_INTEGER_F64 {
        return None;
    }
    let v = if n == 0.0 { 0i128 } else { n as i128 };
    let (min, max) = int_bounds(bits, signed);
    (v >= min && v <= max).then(|| v.to_string())
}

/// Convert canonical integer string to target integer scalar (range-checked).
pub fn conv_int(s: &str, bits: u8, signed: bool) -> Option<String> {
    Scalar::Integer { bits, signed }.normalize(s)
}

/// Convert canonical integer string to decimal scalar.
pub fn int_to_dec(s: &str, precision: u16, scale: u16) -> Option<String> {
    let n = integer(s)?;
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let scaled = BigInt::from(n) * BigInt::from(pow10_biguint(u32::from(scale)));
    target.normalize(&format_decimal(scaled, scale))
}

/// Exact zero-pad widening from a canonical decimal string to a wider decimal scalar.
pub fn widen_dec(s: &str, precision: u16, scale: u16) -> Option<String> {
    let (neg, mag, src_scale) = parse_canonical_decimal(s)?;
    if src_scale > scale {
        return None;
    }
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let res = rescale_biguint(neg, &mag, src_scale, scale, Rounding::Exact)?;
    target.normalize(&format_decimal(res, scale))
}

/// Convert finite `f64` to decimal scalar using exact binary64 expansion and explicit `Rounding`.
pub fn dec_from_number(n: f64, precision: u16, scale: u16, rounding: Rounding) -> Option<String> {
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let rounded = round_f64_scaled(n, scale, rounding)?;
    target.normalize(&format_decimal(rounded, scale))
}

/// Rescale canonical decimal string to target decimal scalar using explicit `Rounding`.
pub fn dec_rescale(s: &str, precision: u16, scale: u16, rounding: Rounding) -> Option<String> {
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let (neg, mag, src_scale) = parse_canonical_decimal(s)?;
    let res = rescale_biguint(neg, &mag, src_scale, scale, rounding)?;
    target.normalize(&format_decimal(res, scale))
}

/// Convert canonical decimal string to integer scalar using explicit `Rounding`.
pub fn int_from_dec(s: &str, bits: u8, signed: bool, rounding: Rounding) -> Option<String> {
    let target = Scalar::Integer { bits, signed };
    if !target.valid() {
        return None;
    }
    let (neg, mag, src_scale) = parse_canonical_decimal(s)?;
    let res = rescale_biguint(neg, &mag, src_scale, 0, rounding)?;
    target.normalize(&res.to_string())
}

// ---------------------------------------------------------------------------
// Tier 2
// ---------------------------------------------------------------------------

fn trim_ascii_ws(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// Lenient human-input integer parser: trims ASCII whitespace, accepts optional `+`/`-`
/// and leading zeros, normalizes `-0` to `0`, and checks target bounds.
pub fn parse_int_lenient(s: &str, bits: u8, signed: bool) -> Option<String> {
    if s.len() > crate::limits::text_bytes() {
        return None;
    }
    let target = Scalar::Integer { bits, signed };
    if !target.valid() {
        return None;
    }
    let trimmed = trim_ascii_ws(s);
    let (negative, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (false, r)
    } else {
        (false, trimmed)
    };
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let stripped = rest.trim_start_matches('0');
    let canonical = if stripped.is_empty() {
        "0".to_owned()
    } else if negative {
        format!("-{stripped}")
    } else {
        stripped.to_owned()
    };
    target.normalize(&canonical)
}

/// Lenient human-input decimal parser (no rounding): trims ASCII whitespace, accepts optional
/// `+`/`-`, leading zeros, and shorter/omitted fractional part; rejects excess fractional digits.
pub fn parse_dec_lenient(s: &str, precision: u16, scale: u16) -> Option<String> {
    if s.len() > crate::limits::text_bytes() {
        return None;
    }
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let trimmed = trim_ascii_ws(s);
    let (negative, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (false, r)
    } else {
        (false, trimmed)
    };
    let (whole, frac) = match rest.split_once('.') {
        Some((w, f)) => {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (w, f)
        }
        None => (rest, ""),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.len() > usize::from(scale) {
        return None;
    }
    let whole_stripped = whole.trim_start_matches('0');
    let whole_clean = if whole_stripped.is_empty() {
        "0"
    } else {
        whole_stripped
    };
    let all_zero = whole_clean == "0" && frac.bytes().all(|b| b == b'0');
    let sign = if negative && !all_zero { "-" } else { "" };
    let canonical = if scale == 0 {
        format!("{sign}{whole_clean}")
    } else {
        let pad = usize::from(scale) - frac.len();
        format!("{sign}{whole_clean}.{frac}{}", "0".repeat(pad))
    };
    target.normalize(&canonical)
}

/// Lenient decimal parser that rounds excess fractional digits under `rounding`.
pub fn parse_dec_rounded(
    s: &str,
    precision: u16,
    scale: u16,
    rounding: Rounding,
) -> Option<String> {
    if s.len() > crate::limits::text_bytes() {
        return None;
    }
    let target = Scalar::Decimal { precision, scale };
    if !target.valid() {
        return None;
    }
    let trimmed = trim_ascii_ws(s);
    let (negative, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (false, r)
    } else {
        (false, trimmed)
    };
    let (whole, frac) = match rest.split_once('.') {
        Some((w, f)) => {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (w, f)
        }
        None => (rest, ""),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole_stripped = whole.trim_start_matches('0');
    let whole_clean = if whole_stripped.is_empty() {
        "0"
    } else {
        whole_stripped
    };
    let target_scale = usize::from(scale);
    if whole_clean != "0" && whole_clean.len() + target_scale > usize::from(precision) {
        return None;
    }
    if frac.len() <= target_scale {
        let all_zero = whole_clean == "0" && frac.bytes().all(|b| b == b'0');
        let sign = if negative && !all_zero { "-" } else { "" };
        let canonical = if scale == 0 {
            format!("{sign}{whole_clean}")
        } else {
            let pad = target_scale - frac.len();
            format!("{sign}{whole_clean}.{frac}{}", "0".repeat(pad))
        };
        return target.normalize(&canonical);
    }
    let kept = &frac[..target_scale];
    let discarded = &frac.as_bytes()[target_scale..];
    let first = discarded[0];
    let rest_nonzero = discarded[1..].iter().any(|&b| b != b'0');
    let inc = match rounding {
        Rounding::Exact => {
            if first != b'0' || rest_nonzero {
                return None;
            }
            false
        }
        Rounding::Down => false,
        Rounding::HalfUp => first >= b'5',
        Rounding::HalfEven => {
            let last_digit = kept
                .as_bytes()
                .last()
                .copied()
                .unwrap_or_else(|| whole_clean.as_bytes()[whole_clean.len() - 1]);
            let is_odd = !(last_digit - b'0').is_multiple_of(2);
            first > b'5' || (first == b'5' && (rest_nonzero || is_odd))
        }
    };
    let mut mag: BigUint = format!("{whole_clean}{kept}").parse().ok()?;
    if inc {
        mag += BigUint::from(1u32);
    }
    let res = if mag == BigUint::ZERO {
        BigInt::ZERO
    } else {
        BigInt::from_biguint(if negative { Sign::Minus } else { Sign::Plus }, mag)
    };
    target.normalize(&format_decimal(res, scale))
}

/// Exact fixed-point decimal rendering of finite `f64` rounded `half_even` to `digits` (0..=20).
pub fn to_fixed(n: f64, digits: f64) -> Option<String> {
    if !n.is_finite()
        || !digits.is_finite()
        || digits.fract() != 0.0
        || !(0.0..=20.0).contains(&digits)
    {
        return None;
    }
    let scale = digits as u16;
    let rounded = round_f64_scaled(n, scale, Rounding::HalfEven)?;
    let out = format_decimal(rounded, scale);
    (out.len() <= crate::limits::text_bytes()).then_some(out)
}

/// UIX-13 `format_number(n, DecimalFormat)` using exact `f64` rounding directly to
/// `max_fraction` (avoiding double rounding and 38-digit decimal-parser limits on binary floats).
pub fn format_number(n: f64, format: DecimalFormat) -> crate::values::formatting::Result<String> {
    if !n.is_finite()
        || format.min_fraction > format.max_fraction
        || usize::from(format.max_fraction) > crate::limits::formatting_fraction()
    {
        return Err(FormatError::InvalidInput);
    }
    let max_scale = u16::from(format.max_fraction);
    let rounded =
        round_f64_scaled(n, max_scale, format.rounding).ok_or(FormatError::InvalidInput)?;
    let negative = rounded.sign() == Sign::Minus;
    let digits = format!(
        "{:0width$}",
        rounded.magnitude(),
        width = usize::from(max_scale) + 1
    );
    let split = digits.len() - usize::from(max_scale);
    let whole = &digits[..split];
    let mut fraction = digits[split..].to_owned();
    let min = usize::from(format.min_fraction);
    while fraction.len() > min && fraction.ends_with('0') {
        fraction.pop();
    }
    while fraction.len() < min {
        fraction.push('0');
    }
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (index, c) in whole.chars().enumerate() {
        if format.grouping == Grouping::Grouped
            && index > 0
            && (whole.len() - index).is_multiple_of(3)
        {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let out = if fraction.is_empty() {
        format!("{}{grouped}", if negative { "-" } else { "" })
    } else {
        format!("{}{grouped}.{fraction}", if negative { "-" } else { "" })
    };
    if out.len() > crate::limits::text_bytes() {
        return Err(FormatError::TooLarge);
    }
    Ok(out)
}

/// Fallible bounded text conversion returning `None` when UTF-8 length exceeds `text_bytes()`.
pub fn try_text(s: &str) -> Option<String> {
    (s.len() <= crate::limits::text_bytes()).then(|| s.to_owned())
}

fn date_ordinal(y: i64, m: i64, d: i64) -> i64 {
    before_year(y) + (1..m).map(|mm| month_days(y, mm)).sum::<i64>() + d - 1
}

fn ordinal_to_ymd(ordinal: i64) -> (i64, i64, i64) {
    let mut low = 1i64;
    let mut high = 10000i64;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if before_year(mid) <= ordinal {
            low = mid;
        } else {
            high = mid;
        }
    }
    let mut days = ordinal - before_year(low);
    let mut month = 1i64;
    while days >= month_days(low, month) {
        days -= month_days(low, month);
        month += 1;
    }
    (low, month, days + 1)
}

fn fixed_zone_offset(zone: &str) -> Option<i32> {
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

/// Convert canonical UTC instant `YYYY-MM-DDTHH:MM:SS(.frac)?Z` to Unix epoch milliseconds.
/// Sub-millisecond digits are floored toward negative infinity (same as truncation since
/// fractional seconds are non-negative `0..999_999_999`).
pub fn epoch_ms(ts: &str) -> Option<f64> {
    let norm = Scalar::Instant.normalize(ts)?;
    let (y, m, d) = parse_date(&norm[..10])?;
    let h: i64 = norm[11..13].parse().ok()?;
    let min: i64 = norm[14..16].parse().ok()?;
    let sec: i64 = norm[17..19].parse().ok()?;
    // `Scalar::Instant::normalize` always formats at least 3 millisecond digits after `.`.
    let ms: i64 = norm[20..23].parse().ok()?;
    let days = date_ordinal(y, m, d) - EPOCH_DAYS;
    let total = ((days * 24 + h) * 60 + min) * 60_000 + sec * 1000 + ms;
    Some(normalize_zero(total as f64))
}

/// Convert integer Unix epoch milliseconds (`0001..=9999`) to canonical UTC instant.
pub fn instant_from_epoch_ms(ms: i128) -> Option<String> {
    if !(MIN_EPOCH_MS..=MAX_EPOCH_MS).contains(&ms) {
        return None;
    }
    let ms = ms as i64;
    let days = ms.div_euclid(86_400_000);
    let time = ms.rem_euclid(86_400_000);
    let (year, month, day) = ordinal_to_ymd(days + EPOCH_DAYS);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
        time % 1000
    ))
}

pub fn instant_from_epoch_ms_f64(n: f64) -> Option<String> {
    if !n.is_finite() || n.fract() != 0.0 || n.abs() > MAX_SAFE_INTEGER_F64 {
        return None;
    }
    instant_from_epoch_ms(if n == 0.0 { 0 } else { n as i128 })
}

pub fn instant_from_epoch_ms_int(s: &str) -> Option<String> {
    instant_from_epoch_ms(integer(s)?)
}

/// Extract UTC calendar date `YYYY-MM-DD` from canonical instant.
pub fn date_from_instant_utc(ts: &str) -> Option<String> {
    let norm = Scalar::Instant.normalize(ts)?;
    Some(norm[..10].to_owned())
}

/// Extract local calendar date `YYYY-MM-DD` from canonical instant in `zone`.
pub fn date_from_instant_zone(ts: &str, zone: &str, tables: &Tables) -> Option<String> {
    let norm = Scalar::Instant.normalize(ts)?;
    let (y, m, d) = parse_date(&norm[..10])?;
    let h: i64 = norm[11..13].parse().ok()?;
    let min: i64 = norm[14..16].parse().ok()?;
    let sec: i64 = norm[17..19].parse().ok()?;
    let utc_sec = (date_ordinal(y, m, d) - EPOCH_DAYS) * 86_400 + h * 3600 + min * 60 + sec;
    let offset = if let Some(off) = fixed_zone_offset(zone) {
        off
    } else {
        if utc_sec < tables.start || utc_sec >= tables.end {
            return None;
        }
        let zt = tables.zones.get(zone)?;
        let idx = zt.transitions.partition_point(|t| t.at <= utc_sec);
        if idx == 0 {
            zt.initial_offset
        } else {
            zt.transitions[idx - 1].offset
        }
    };
    let local_sec = utc_sec + i64::from(offset);
    if !(MIN_SECOND..END_SECOND).contains(&local_sec) {
        return None;
    }
    let ordinal = local_sec.div_euclid(86_400) + EPOCH_DAYS;
    let (ly, lm, ld) = ordinal_to_ymd(ordinal);
    Some(format!("{ly:04}-{lm:02}-{ld:02}"))
}

/// Midnight UTC instant `YYYY-MM-DDT00:00:00.000Z` for a valid date.
pub fn instant_from_date_utc(d: &str) -> Option<String> {
    parse_date(d)?;
    Some(format!("{d}T00:00:00.000Z"))
}

/// Resolve local midnight `YYYY-MM-DD 00:00:00` in `zone` to a UTC instant:
/// - Returns `None` on a DST spring-forward gap.
/// - Picks the earlier UTC instant on a DST fall-back overlap.
pub fn instant_from_date_zone(d: &str, zone: &str, tables: &Tables) -> Option<String> {
    let (y, m, day) = parse_date(d)?;
    let wall_sec = (date_ordinal(y, m, day) - EPOCH_DAYS) * 86_400;
    if let Some(off) = fixed_zone_offset(zone) {
        let utc_sec = wall_sec - i64::from(off);
        if !(MIN_SECOND..END_SECOND).contains(&utc_sec) {
            return None;
        }
        return instant_from_epoch_ms(i128::from(utc_sec) * 1000);
    }
    let zt = tables.zones.get(zone)?;
    let lo = wall_sec - 86_400;
    let hi = wall_sec + 86_400;
    // Interval `i` (0..=transitions.len()):
    //   start = if i == 0 { tables.start } else { transitions[i - 1].at }
    //   end   = if i < transitions.len() { transitions[i].at } else { tables.end }
    //   off   = if i == 0 { initial_offset } else { transitions[i - 1].offset }
    let first = zt.transitions.partition_point(|t| t.at <= lo);
    for i in first..=zt.transitions.len() {
        let start = if i == 0 {
            tables.start
        } else {
            zt.transitions[i - 1].at
        };
        if start > hi {
            break;
        }
        let end = if i < zt.transitions.len() {
            zt.transitions[i].at
        } else {
            tables.end
        };
        let off = if i == 0 {
            zt.initial_offset
        } else {
            zt.transitions[i - 1].offset
        };
        let candidate = wall_sec - i64::from(off);
        if candidate >= start && candidate < end && (MIN_SECOND..END_SECOND).contains(&candidate) {
            return instant_from_epoch_ms(i128::from(candidate) * 1000);
        }
    }
    None
}

/// Decompose a canonical date into `(year, month, day, weekday)` where `weekday` is ISO 1=Mon..7=Sun.
pub fn date_parts(d: &str) -> Option<(i64, i64, i64, i64)> {
    let (y, m, day) = parse_date(d)?;
    let ordinal = date_ordinal(y, m, day);
    let weekday = (ordinal % 7) + 1;
    Some((y, m, day, weekday))
}

/// Construct a canonical `YYYY-MM-DD` date from finite integer `(year, month, day)`.
pub fn date_from_parts(y: f64, m: f64, d: f64) -> Option<String> {
    if !y.is_finite()
        || !m.is_finite()
        || !d.is_finite()
        || y.fract() != 0.0
        || m.fract() != 0.0
        || d.fract() != 0.0
        || !(1.0..=9999.0).contains(&y)
        || !(1.0..=12.0).contains(&m)
    {
        return None;
    }
    let yi = y as i64;
    let mi = m as i64;
    if d < 1.0 || d > month_days(yi, mi) as f64 {
        return None;
    }
    let di = d as i64;
    Some(format!("{yi:04}-{mi:02}-{di:02}"))
}

// ---------------------------------------------------------------------------
// Tier 3
// ---------------------------------------------------------------------------

fn valid_radix(radix: f64) -> Option<u32> {
    if !radix.is_finite() || radix.fract() != 0.0 {
        return None;
    }
    match radix as i64 {
        2 => Some(2),
        8 => Some(8),
        10 => Some(10),
        16 => Some(16),
        _ => None,
    }
}

/// Parse an integer in base `radix` (2, 8, 10, 16) with optional leading `-` (no prefix/whitespace).
pub fn parse_radix(s: &str, radix: f64, bits: u8, signed: bool) -> Option<String> {
    if s.len() > crate::limits::text_bytes() {
        return None;
    }
    let r = valid_radix(radix)?;
    let target = Scalar::Integer { bits, signed };
    if !target.valid() {
        return None;
    }
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut acc: i128 = 0;
    let base = i128::from(r);
    let (min, max) = int_bounds(bits, signed);
    for b in digits.bytes() {
        let d = match b {
            b'0'..=b'9' => u32::from(b - b'0'),
            b'a'..=b'f' => u32::from(b - b'a') + 10,
            b'A'..=b'F' => u32::from(b - b'A') + 10,
            _ => return None,
        };
        if d >= r {
            return None;
        }
        let d = i128::from(d);
        acc = if negative {
            acc.checked_mul(base)?.checked_sub(d)?
        } else {
            acc.checked_mul(base)?.checked_add(d)?
        };
        if acc < min || acc > max {
            return None;
        }
    }
    Some(acc.to_string())
}

fn format_i128_radix(val: i128, radix: u32) -> Option<String> {
    if val == 0 {
        return Some("0".to_owned());
    }
    let negative = val < 0;
    let mut n = val.unsigned_abs();
    let base = u128::from(radix);
    let mut buf = Vec::new();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    while n > 0 {
        buf.push(HEX[(n % base) as usize]);
        n /= base;
    }
    if negative {
        buf.push(b'-');
    }
    buf.reverse();
    let out = String::from_utf8(buf).ok()?;
    (out.len() <= crate::limits::text_bytes()).then_some(out)
}

pub fn format_radix_int(s: &str, radix: f64) -> Option<String> {
    let r = valid_radix(radix)?;
    let n = integer(s)?;
    format_i128_radix(n, r)
}

pub fn format_radix_f64(n: f64, radix: f64) -> Option<String> {
    let r = valid_radix(radix)?;
    if !n.is_finite() || n.fract() != 0.0 || n.abs() > MAX_SAFE_INTEGER_F64 {
        return None;
    }
    let v = if n == 0.0 { 0i128 } else { n as i128 };
    format_i128_radix(v, r)
}

/// Return Unicode scalar value at 0-based scalar index `idx`.
pub fn code_point_at(s: &str, idx: f64) -> Option<f64> {
    if !idx.is_finite() || idx.fract() != 0.0 || idx < 0.0 || idx > MAX_SAFE_INTEGER_F64 {
        return None;
    }
    let index = usize::try_from(idx as u64).ok()?;
    s.chars().nth(index).map(|c| c as u32 as f64)
}

/// Convert a Unicode scalar value (`0..=0x10FFFF`, excluding surrogates `0xD800..=0xDFFF`) to 1-char text.
pub fn from_code_point(n: f64) -> Option<String> {
    if !n.is_finite() || n.fract() != 0.0 || !(0.0..=0x10_FFFF as f64).contains(&n) {
        return None;
    }
    char::from_u32(n as u32).map(|c| c.to_string())
}

/// Decode JSON text against schema type `ty` (returns `None` on parse, schema, or limit failure).
pub fn decode_json(program: &Program, ty: &Type, raw: &str) -> Option<Value> {
    wire::decode(program, ty, raw).ok()
}

/// Encode `value` of schema type `ty` to JSON text and validate against `target_scalar`.
pub fn encode_json(
    program: &Program,
    ty: &Type,
    value: &Value,
    target_scalar: &Scalar,
) -> Option<String> {
    let raw = wire::encode(program, ty, value).ok()?;
    target_scalar.normalize(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::formatting::{Transition, ZoneTable};
    use std::collections::BTreeMap;

    #[test]
    fn tier1_parse_number_and_bool_and_trunc() {
        assert_eq!(parse_number("0"), Some(0.0));
        assert_eq!(parse_number("-0").map(f64::to_bits), Some(0.0f64.to_bits()));
        assert_eq!(
            parse_number("-0.0").map(f64::to_bits),
            Some(0.0f64.to_bits())
        );
        assert_eq!(parse_number("42.5"), Some(42.5));
        assert_eq!(parse_number("-1.5e2"), Some(-150.0));
        assert_eq!(parse_number("1E+3"), Some(1000.0));
        assert_eq!(parse_number("1e-2"), Some(0.01));
        assert_eq!(parse_number(" 1"), None);
        assert_eq!(parse_number("1 "), None);
        assert_eq!(parse_number("+1"), None);
        assert_eq!(parse_number("01"), None);
        assert_eq!(parse_number("1."), None);
        assert_eq!(parse_number(".5"), None);
        assert_eq!(parse_number("1e"), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number("Infinity"), None);
        assert_eq!(parse_number("1e309"), None);

        assert_eq!(parse_bool("true"), Some(true));
        assert_eq!(parse_bool("false"), Some(false));
        assert_eq!(parse_bool("True"), None);
        assert_eq!(parse_bool(" true"), None);
        assert_eq!(parse_bool("1"), None);

        assert_eq!(trunc(3.9), Some(3.0));
        assert_eq!(trunc(-3.9), Some(-3.0));
        assert_eq!(trunc(-0.5).map(f64::to_bits), Some(0.0f64.to_bits()));
        assert_eq!(trunc(-0.0).map(f64::to_bits), Some(0.0f64.to_bits()));
        assert_eq!(trunc(f64::NAN), None);
        assert_eq!(trunc(f64::INFINITY), None);
    }

    #[test]
    fn tier1_exact_and_approx_number_boundaries() {
        assert_eq!(
            exact_number("9007199254740991"),
            Some(9_007_199_254_740_991.0)
        );
        assert_eq!(
            exact_number("-9007199254740991"),
            Some(-9_007_199_254_740_991.0)
        );
        assert_eq!(exact_number("9007199254740992"), None);
        assert_eq!(exact_number("-9007199254740992"), None);
        assert_eq!(
            exact_number("9007199254740991.0"),
            Some(9_007_199_254_740_991.0)
        );
        assert_eq!(
            exact_number("-9007199254740991.00"),
            Some(-9_007_199_254_740_991.0)
        );
        assert_eq!(exact_number("9007199254740992.0"), None);
        assert_eq!(exact_number("-9007199254740992.00"), None);
        // Oversized fractional precision is rejected without unbounded power allocation.
        let huge_frac = format!("0.{}1", "0".repeat(crate::limits::decimal_precision()));
        assert_eq!(exact_number(&huge_frac), None);

        // Dyadic rationals are exact in binary64; non-dyadic decimals are rejected.
        assert_eq!(exact_number("0.5"), Some(0.5));
        assert_eq!(exact_number("-0.25"), Some(-0.25));
        assert_eq!(exact_number("12.125"), Some(12.125));
        assert_eq!(
            exact_number("0.00").map(f64::to_bits),
            Some(0.0f64.to_bits())
        );
        assert_eq!(
            exact_number("-0.00").map(f64::to_bits),
            Some(0.0f64.to_bits())
        );
        assert_eq!(exact_number("0.1"), None);
        assert_eq!(exact_number("0.30"), None);
        assert_eq!(exact_number("1.0000000000000001"), None);

        assert_eq!(
            approx_number("9007199254740993"),
            Some(9_007_199_254_740_992.0)
        );
        assert_eq!(approx_number("0.1"), Some(0.1));
        assert_eq!(
            approx_number("-0.00").map(f64::to_bits),
            Some(0.0f64.to_bits())
        );
    }

    #[test]
    fn tier1_int_and_decimal_conversions_and_rounding() {
        // int_from_number
        assert_eq!(int_from_number(-0.0, 32, true), Some("0".into()));
        assert_eq!(int_from_number(127.0, 8, true), Some("127".into()));
        assert_eq!(int_from_number(128.0, 8, true), None);
        assert_eq!(int_from_number(-128.0, 8, true), Some("-128".into()));
        assert_eq!(int_from_number(255.0, 8, false), Some("255".into()));
        assert_eq!(int_from_number(-1.0, 8, false), None);
        assert_eq!(int_from_number(1.5, 32, true), None);
        assert_eq!(
            int_from_number(9_007_199_254_740_991.0, 64, true),
            Some("9007199254740991".into())
        );
        assert_eq!(int_from_number(9_007_199_254_740_992.0, 64, true), None);
        assert_eq!(int_from_number(-9_007_199_254_740_992.0, 64, true), None);
        // Invalid bit widths return None instead of panicking on shift.
        assert_eq!(int_from_number(1.0, 0, true), None);
        assert_eq!(int_from_number(1.0, 12, false), None);
        assert_eq!(int_from_number(1.0, 128, false), None);

        // conv_int
        assert_eq!(conv_int("127", 8, true), Some("127".into()));
        assert_eq!(conv_int("128", 8, true), None);
        assert_eq!(conv_int("-1", 16, false), None);

        // int_to_dec & widen_dec
        assert_eq!(int_to_dec("42", 10, 2), Some("42.00".into()));
        assert_eq!(int_to_dec("-42", 4, 2), Some("-42.00".into()));
        assert_eq!(int_to_dec("100", 4, 2), None); // 100.00 has 5 digits > precision 4
        assert_eq!(widen_dec("12.3", 10, 4), Some("12.3000".into()));
        assert_eq!(widen_dec("12.34", 10, 1), None);

        // dec_from_number across all 4 rounding modes
        // 0.25 is exact binary64: 25/100
        assert_eq!(
            dec_from_number(0.25, 10, 2, Rounding::Exact),
            Some("0.25".into())
        );
        assert_eq!(dec_from_number(0.25, 10, 1, Rounding::Exact), None);
        assert_eq!(
            dec_from_number(0.25, 10, 1, Rounding::Down),
            Some("0.2".into())
        );
        assert_eq!(
            dec_from_number(0.25, 10, 1, Rounding::HalfEven),
            Some("0.2".into())
        );
        assert_eq!(
            dec_from_number(0.25, 10, 1, Rounding::HalfUp),
            Some("0.3".into())
        );
        assert_eq!(
            dec_from_number(0.75, 10, 1, Rounding::HalfEven),
            Some("0.8".into())
        );
        assert_eq!(
            dec_from_number(-0.25, 10, 1, Rounding::HalfUp),
            Some("-0.3".into())
        );
        assert_eq!(
            dec_from_number(-0.25, 10, 1, Rounding::Down),
            Some("-0.2".into())
        );
        assert_eq!(
            dec_from_number(-0.0, 10, 2, Rounding::Exact),
            Some("0.00".into())
        );
        // 0.1 in binary64 is 0.10000000000000000555...
        assert_eq!(dec_from_number(0.1, 10, 1, Rounding::Exact), None);
        assert_eq!(
            dec_from_number(0.1, 10, 2, Rounding::HalfEven),
            Some("0.10".into())
        );

        // dec_rescale & int_from_dec across all 4 rounding modes
        assert_eq!(
            dec_rescale("2.5", 10, 0, Rounding::HalfEven),
            Some("2".into())
        );
        assert_eq!(
            dec_rescale("3.5", 10, 0, Rounding::HalfEven),
            Some("4".into())
        );
        assert_eq!(
            dec_rescale("2.5", 10, 0, Rounding::HalfUp),
            Some("3".into())
        );
        assert_eq!(
            dec_rescale("-2.5", 10, 0, Rounding::HalfUp),
            Some("-3".into())
        );
        assert_eq!(
            dec_rescale("-2.5", 10, 0, Rounding::Down),
            Some("-2".into())
        );
        assert_eq!(dec_rescale("2.5", 10, 0, Rounding::Exact), None);
        assert_eq!(dec_rescale("2.0", 10, 0, Rounding::Exact), Some("2".into()));

        assert_eq!(
            int_from_dec("2.50", 32, true, Rounding::HalfEven),
            Some("2".into())
        );
        assert_eq!(
            int_from_dec("3.50", 32, true, Rounding::HalfEven),
            Some("4".into())
        );
        assert_eq!(
            int_from_dec("2.50", 32, true, Rounding::HalfUp),
            Some("3".into())
        );
        assert_eq!(
            int_from_dec("-2.99", 32, true, Rounding::Down),
            Some("-2".into())
        );
        assert_eq!(int_from_dec("127.60", 8, true, Rounding::HalfUp), None); // overflows i8
        assert_eq!(
            int_from_dec("-0.40", 8, true, Rounding::Down),
            Some("0".into())
        );
    }

    #[test]
    fn tier2_lenient_parse_to_fixed_and_format_number() {
        assert_eq!(
            parse_int_lenient("  +0042 \t\n", 32, true),
            Some("42".into())
        );
        assert_eq!(parse_int_lenient(" -000 ", 32, true), Some("0".into()));
        assert_eq!(parse_int_lenient("-128", 8, true), Some("-128".into()));
        assert_eq!(parse_int_lenient("128", 8, true), None);
        assert_eq!(parse_int_lenient("12.3", 32, true), None);

        assert_eq!(parse_dec_lenient("  +007.5 ", 10, 2), Some("7.50".into()));
        assert_eq!(parse_dec_lenient(" -0.0 ", 10, 2), Some("0.00".into()));
        assert_eq!(parse_dec_lenient("42", 10, 2), Some("42.00".into()));
        assert_eq!(parse_dec_lenient("1.234", 10, 2), None);
        assert_eq!(parse_dec_lenient("1.", 10, 2), None);
        assert_eq!(parse_dec_lenient(".5", 10, 2), None);

        assert_eq!(
            parse_dec_rounded("  +1.255 ", 10, 2, Rounding::HalfEven),
            Some("1.26".into())
        );
        assert_eq!(
            parse_dec_rounded("1.245", 10, 2, Rounding::HalfEven),
            Some("1.24".into())
        );
        assert_eq!(
            parse_dec_rounded("1.245", 10, 2, Rounding::HalfUp),
            Some("1.25".into())
        );
        assert_eq!(
            parse_dec_rounded("1.245", 10, 2, Rounding::Down),
            Some("1.24".into())
        );
        assert_eq!(parse_dec_rounded("1.245", 10, 2, Rounding::Exact), None);
        assert_eq!(
            parse_dec_rounded("1.2400", 10, 2, Rounding::Exact),
            Some("1.24".into())
        );

        assert_eq!(to_fixed(0.1, 2.0), Some("0.10".into()));
        assert_eq!(to_fixed(0.25, 1.0), Some("0.2".into())); // half_even
        assert_eq!(to_fixed(0.75, 1.0), Some("0.8".into()));
        assert_eq!(to_fixed(-0.0, 2.0), Some("0.00".into()));
        assert_eq!(to_fixed(1234.5, 0.0), Some("1234".into()));
        assert_eq!(to_fixed(1.0, 21.0), None);
        assert_eq!(to_fixed(1.0, -1.0), None);
        assert_eq!(to_fixed(1.0, 1.5), None);
        assert_eq!(to_fixed(f64::NAN, 2.0), None);

        let fmt = DecimalFormat {
            min_fraction: 1,
            max_fraction: 2,
            rounding: Rounding::HalfEven,
            grouping: Grouping::Grouped,
        };
        assert_eq!(format_number(1234.1, fmt), Ok("1,234.1".into()));
        assert_eq!(format_number(1234.0, fmt), Ok("1,234.0".into()));
        assert_eq!(format_number(-0.001, fmt), Ok("0.0".into()));
        assert_eq!(
            format_number(
                0.1,
                DecimalFormat {
                    min_fraction: 0,
                    max_fraction: 2,
                    rounding: Rounding::Exact,
                    grouping: Grouping::Plain,
                }
            ),
            Err(FormatError::InvalidInput)
        );
        assert_eq!(
            format_number(
                0.25,
                DecimalFormat {
                    min_fraction: 0,
                    max_fraction: 2,
                    rounding: Rounding::Exact,
                    grouping: Grouping::Plain,
                }
            ),
            Ok("0.25".into())
        );
    }

    #[test]
    fn tier2_dates_instants_boundaries_and_dst() {
        // Year 0001 and 9999 boundaries + leap years
        assert_eq!(epoch_ms("1970-01-01T00:00:00.000Z"), Some(0.0));
        assert_eq!(
            epoch_ms("0001-01-01T00:00:00.000Z"),
            Some(MIN_EPOCH_MS as f64)
        );
        assert_eq!(
            epoch_ms("9999-12-31T23:59:59.999Z"),
            Some(MAX_EPOCH_MS as f64)
        );
        assert_eq!(epoch_ms("1970-01-01T00:00:00.123999Z"), Some(123.0));

        assert_eq!(
            instant_from_epoch_ms(0),
            Some("1970-01-01T00:00:00.000Z".into())
        );
        assert_eq!(
            instant_from_epoch_ms(MIN_EPOCH_MS),
            Some("0001-01-01T00:00:00.000Z".into())
        );
        assert_eq!(
            instant_from_epoch_ms(MAX_EPOCH_MS),
            Some("9999-12-31T23:59:59.999Z".into())
        );
        assert_eq!(instant_from_epoch_ms(MIN_EPOCH_MS - 1), None);
        assert_eq!(instant_from_epoch_ms(MAX_EPOCH_MS + 1), None);
        assert_eq!(
            instant_from_epoch_ms_f64(-0.0),
            Some("1970-01-01T00:00:00.000Z".into())
        );
        assert_eq!(instant_from_epoch_ms_f64(1.5), None);

        // Leap years & date_parts ISO weekday
        assert_eq!(
            date_from_parts(2000.0, 2.0, 29.0),
            Some("2000-02-29".into())
        );
        assert_eq!(date_from_parts(1900.0, 2.0, 29.0), None);
        assert_eq!(
            date_from_parts(2024.0, 2.0, 29.0),
            Some("2024-02-29".into())
        );
        assert_eq!(date_from_parts(0.0, 1.0, 1.0), None);
        assert_eq!(date_from_parts(10000.0, 1.0, 1.0), None);
        assert_eq!(date_from_parts(1.0, 1.0, 1.0), Some("0001-01-01".into()));
        assert_eq!(
            date_from_parts(9999.0, 12.0, 31.0),
            Some("9999-12-31".into())
        );

        assert_eq!(date_parts("0001-01-01"), Some((1, 1, 1, 1))); // Monday
        assert_eq!(date_parts("1970-01-01"), Some((1970, 1, 1, 4))); // Thursday
        assert_eq!(date_parts("2024-01-01"), Some((2024, 1, 1, 1))); // Monday
        assert_eq!(date_parts("2024-01-07"), Some((2024, 1, 7, 7))); // Sunday

        assert_eq!(
            date_from_instant_utc("2024-03-10T05:00:00.000Z"),
            Some("2024-03-10".into())
        );
        assert_eq!(
            instant_from_date_utc("2024-03-10"),
            Some("2024-03-10T00:00:00.000Z".into())
        );

        // Synthetic DST table where midnight itself springs forward (gap) and falls back (overlap)
        // 2024-03-10 00:00 local in offset -03:00 would be 2024-03-10T03:00:00Z (1710039600).
        // Spring forward at 1710039600 from -10800 (-03:00) to -7200 (-02:00): local 00:00..00:59 does not exist!
        // 2024-11-03 00:00 local in offset -02:00 is 2024-11-03T02:00:00Z (1730599200);
        // in offset -03:00 is 2024-11-03T03:00:00Z (1730602800).
        // Fall back at 1730602800 from -7200 (-02:00) to -10800 (-03:00): local 00:00 occurs twice!
        let tables = Tables {
            version: "test".into(),
            currencies: BTreeMap::new(),
            zones: BTreeMap::from([(
                "Test/MidnightDST".into(),
                ZoneTable {
                    initial_offset: -10_800,
                    transitions: vec![
                        Transition {
                            at: 1_710_039_600,
                            offset: -7_200,
                        },
                        Transition {
                            at: 1_730_602_800,
                            offset: -10_800,
                        },
                    ],
                },
            )]),
            start: 1_704_067_200, // 2024-01-01T00:00:00Z
            end: 1_735_689_600,   // 2025-01-01T00:00:00Z
        };
        // Normal day before spring forward (-03:00): 2024-03-09 00:00 -> 03:00Z
        assert_eq!(
            instant_from_date_zone("2024-03-09", "Test/MidnightDST", &tables),
            Some("2024-03-09T03:00:00.000Z".into())
        );
        // Gap at midnight: 2024-03-10 00:00 does not exist -> None!
        assert_eq!(
            instant_from_date_zone("2024-03-10", "Test/MidnightDST", &tables),
            None
        );
        // Overlap at midnight: 2024-11-03 00:00 occurs at 02:00Z (-02:00) and 03:00Z (-03:00) -> earlier 02:00Z!
        assert_eq!(
            instant_from_date_zone("2024-11-03", "Test/MidnightDST", &tables),
            Some("2024-11-03T02:00:00.000Z".into())
        );
        // date_from_instant_zone across midnight boundary
        assert_eq!(
            date_from_instant_zone("2024-03-09T02:59:59.000Z", "Test/MidnightDST", &tables),
            Some("2024-03-08".into())
        );
        assert_eq!(
            date_from_instant_zone("2024-03-09T03:00:00.000Z", "Test/MidnightDST", &tables),
            Some("2024-03-09".into())
        );
        assert_eq!(
            date_from_instant_zone("2024-03-10T01:00:00.000Z", "+02:00", &tables),
            Some("2024-03-10".into())
        );
        assert_eq!(
            date_from_instant_zone("2024-03-10T01:00:00.000Z", "-02:00", &tables),
            Some("2024-03-09".into())
        );
        // Fixed zones accept only "utc" and "[+-]HH:MM" (matching calendar.rs),
        // and work across full 0001..=9999 even outside IANA table bounds.
        assert_eq!(
            date_from_instant_zone("0001-01-01T00:00:00.000Z", "utc", &tables),
            Some("0001-01-01".into())
        );
        assert_eq!(
            date_from_instant_zone("0001-01-01T00:00:00.000Z", "-01:00", &tables),
            None
        );
        assert_eq!(
            date_from_instant_zone("9999-12-31T23:00:00.000Z", "+02:00", &tables),
            None
        );
        assert_eq!(
            date_from_instant_zone("2024-03-10T01:00:00.000Z", "UTC", &tables),
            None
        );
        assert_eq!(
            date_from_instant_zone("2024-03-10T01:00:00.000Z", "Etc/UTC", &tables),
            None
        );
        assert_eq!(instant_from_date_zone("2024-03-10", "UTC", &tables), None);
        assert_eq!(
            instant_from_date_zone("0001-01-01", "utc", &tables),
            Some("0001-01-01T00:00:00.000Z".into())
        );
    }

    #[test]
    fn tier3_radix_and_code_points() {
        assert_eq!(parse_radix("ff", 16.0, 8, false), Some("255".into()));
        assert_eq!(parse_radix("FF", 16.0, 8, false), Some("255".into()));
        assert_eq!(parse_radix("-80", 16.0, 8, true), Some("-128".into()));
        assert_eq!(parse_radix("80", 16.0, 8, true), None);
        assert_eq!(parse_radix("101010", 2.0, 8, true), Some("42".into()));
        assert_eq!(parse_radix("377", 8.0, 8, false), Some("255".into()));
        assert_eq!(parse_radix("0xff", 16.0, 16, true), None);
        assert_eq!(parse_radix("ff", 3.0, 16, true), None);
        assert_eq!(parse_radix("-0", 16.0, 8, true), Some("0".into()));

        assert_eq!(format_radix_int("255", 16.0), Some("ff".into()));
        assert_eq!(format_radix_int("-255", 16.0), Some("-ff".into()));
        assert_eq!(format_radix_int("0", 2.0), Some("0".into()));
        assert_eq!(format_radix_int("42", 2.0), Some("101010".into()));
        assert_eq!(format_radix_f64(-0.0, 10.0), Some("0".into()));
        assert_eq!(format_radix_f64(255.0, 8.0), Some("377".into()));
        assert_eq!(format_radix_f64(1.5, 10.0), None);
        assert_eq!(format_radix_f64(9_007_199_254_740_992.0, 10.0), None);
        assert_eq!(format_radix_f64(10.0, 36.0), None);

        // Code points including non-BMP emoji and surrogates
        assert_eq!(code_point_at("A😀B", 0.0), Some(65.0));
        assert_eq!(code_point_at("A😀B", 1.0), Some(0x1F600 as f64));
        assert_eq!(code_point_at("A😀B", 2.0), Some(66.0));
        assert_eq!(code_point_at("A😀B", 3.0), None);
        assert_eq!(code_point_at("A", -1.0), None);
        assert_eq!(code_point_at("A", 0.5), None);

        assert_eq!(from_code_point(65.0), Some("A".into()));
        assert_eq!(from_code_point(0x1F600 as f64), Some("😀".into()));
        assert_eq!(from_code_point(0.0), Some("\0".into()));
        assert_eq!(from_code_point(0x10_FFFF as f64), Some("\u{10FFFF}".into()));
        assert_eq!(from_code_point(0xD800 as f64), None); // high surrogate
        assert_eq!(from_code_point(0xDFFF as f64), None); // low surrogate
        assert_eq!(from_code_point(0x11_0000 as f64), None);
        assert_eq!(from_code_point(-1.0), None);
        assert_eq!(from_code_point(65.5), None);
    }
}

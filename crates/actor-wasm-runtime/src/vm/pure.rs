//! Deterministic, host-independent operations. All collection and text
//! expansion is charged before materializing the corresponding output.
use super::{Program, ScalarSpec, TypeSpec, Value, ValueProfile, result_budget};
use crate::value::{self, MAX_SAFE_INT_F64};
use std::collections::BTreeMap;

const REJECT: &str = "VALUE_REJECTED";

fn concrete<'a>(ty: &'a TypeSpec, table: &'a [TypeSpec]) -> Result<&'a TypeSpec, &'static str> {
    if let TypeSpec::Ref(i) = ty {
        table.get(*i as usize).ok_or(REJECT)
    } else {
        Ok(ty)
    }
}

pub(super) fn collect(
    spec: &str,
    program: &Program,
    input: &Value,
    mut apply: impl FnMut(&Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let (mut budget, ty, rest) = result_budget(spec, program)?;
    let (max, op) = rest.split_once(':').ok_or(REJECT)?;
    let max = max.parse::<u32>().map_err(|_| REJECT)? as usize;
    // Earlier $collect descriptors omitted the plain-text limit.
    let (text_bytes, op) = match op.split_once(':') {
        Some((limit, name)) => (limit.parse::<u32>().map_err(|_| REJECT)? as usize, name),
        None => (4096, op),
    };
    // Only the outer operation has an unconditional list bound. Nested
    // payloads use the same profile as Web's recursive typed check.
    budget.text_bytes = program.value_profile.limit(text_bytes);
    budget.list_items = program.value_profile.limit(max);
    let table = &program.type_table;
    if matches!(op, "map_option" | "and_then") {
        let output = if matches!(input, Value::Null) {
            Value::Null
        } else {
            apply(input)?
        };
        budget.visit(&output, ty, table, 0)?;
        return Ok(output);
    }
    let TypeSpec::List(entry) = concrete(ty, table)? else {
        return Err(REJECT.into());
    };
    let items = input.as_list().ok_or(REJECT)?;
    if items.len() > max {
        return Err(REJECT.into());
    }
    budget.visit(&Value::list(Vec::new()), ty, table, 0)?;
    let mut out = Vec::new();
    if op == "group_by" {
        let TypeSpec::Record(fields) = concrete(entry, table)? else {
            return Err(REJECT.into());
        };
        let list_ty = &fields.iter().find(|(k, _)| k == "items").ok_or(REJECT)?.1;
        let TypeSpec::List(member) = concrete(list_ty, table)? else {
            return Err(REJECT.into());
        };
        let mut indices = BTreeMap::<String, usize>::new();
        let mut groups = Vec::<(Value, Vec<Value>)>::new();
        for item in items {
            let key = apply(item)?;
            let id = match &key {
                // Keys have one static type. Preserve exact numeric identity
                // (except signed zero) and avoid JSON escaping text keys.
                Value::Num(n) if n.is_finite() => {
                    if *n == 0.0 {
                        "0".to_owned()
                    } else {
                        n.to_bits().to_string()
                    }
                }
                Value::Bool(b) => b.to_string(),
                Value::Text(s) => s.clone(),
                _ => return Err(REJECT.into()),
            };
            let idx = if let Some(i) = indices.get(&id) {
                *i
            } else {
                let i = groups.len();
                budget.visit(&group(key.clone(), Vec::new()), entry, table, 1)?;
                indices.insert(id, i);
                groups.push((key, Vec::new()));
                i
            };
            budget.visit(item, member, table, 3)?;
            groups[idx].1.push(item.clone());
        }
        out.extend(groups.into_iter().map(|(key, items)| group(key, items)));
    } else {
        for item in items {
            let mapped = apply(item)?;
            let batch = match op {
                "filter_map" if matches!(mapped, Value::Null) => continue,
                "filter_map" => std::slice::from_ref(&mapped),
                "flat_map" => mapped.as_list().ok_or(REJECT)?,
                _ => return Err(REJECT.into()),
            };
            if batch.len() > max - out.len() {
                return Err(REJECT.into());
            }
            for v in batch {
                budget.visit(v, entry, table, 1)?;
                out.push(v.clone());
            }
        }
    }
    Ok(Value::list(out))
}
fn group(key: Value, items: Vec<Value>) -> Value {
    Value::record(vec![
        ("key".into(), key),
        ("items".into(), Value::list(items)),
    ])
}

fn integral(n: &Value) -> Option<i64> {
    n.as_num()
        .filter(|x| x.fract() == 0.0 && x.abs() <= MAX_SAFE_INT_F64)
        .map(|x| x as i64)
}

// The language allows decimal precision beyond i128. Keep coefficients
// as decimal digits, using i128 only for one digit and an integral factor.
pub(super) fn exact(op: &str, spec: &ScalarSpec, args: &[Value]) -> Option<String> {
    let [Value::Text(a), b] = args else {
        return None;
    };
    let scale = match spec {
        ScalarSpec::Integer { .. } => 0,
        ScalarSpec::Decimal { scale, .. } => *scale as usize,
        _ => return None,
    };
    let left = spec.normalize(a)?;
    let (right, mut factor) = match op {
        "checked_scale" => {
            let quantity = match b {
                Value::Text(s) => value::parse_exact_integer(s)
                    .filter(|k| i128::from(i64::MIN) <= *k && *k <= i128::from(u64::MAX))?,
                _ => i128::from(integral(b)?),
            };
            ("0".to_owned(), quantity)
        }
        "checked_add" | "checked_sub" => (spec.normalize(b.as_str()?)?, 1),
        _ => return None,
    };
    if left.starts_with('-') {
        factor = -factor;
    }
    let sign = if right.starts_with('-') ^ (op == "checked_sub") {
        -1
    } else {
        1
    };
    let digits = |s: &str| {
        s.bytes()
            .rev()
            .filter(u8::is_ascii_digit)
            .map(|d| i128::from(d - b'0'))
            .collect::<Vec<_>>()
    };
    let a = digits(&left);
    let b = digits(&right);
    let len = a.len().max(b.len());
    // Compute the signed coefficient with Euclidean carries. A final
    // negative carry means a second pass with inverted signs is needed.
    let mut result = String::new();
    for polarity in [1, -1] {
        let mut carry = 0i128;
        let mut chars = Vec::new();
        for i in 0..len {
            carry += polarity
                * (a.get(i).copied().unwrap_or(0) * factor + b.get(i).copied().unwrap_or(0) * sign);
            chars.push(b'0' + carry.rem_euclid(10) as u8);
            carry = carry.div_euclid(10);
        }
        if carry < 0 {
            continue;
        }
        while carry > 0 {
            chars.push(b'0' + (carry % 10) as u8);
            carry /= 10;
        }
        while chars.len() > scale + 1 && chars.last() == Some(&b'0') {
            chars.pop();
        }
        if polarity < 0 {
            chars.push(b'-');
        }
        chars.reverse();
        result = String::from_utf8(chars).ok()?;
        if scale > 0 {
            result.insert(result.len() - scale, '.');
        }
        break;
    }
    spec.normalize(&result)
}

pub(super) fn text(
    op: &str,
    args: &[Value],
    limit: usize,
    spec: Option<&ScalarSpec>,
    profile: ValueProfile,
) -> Result<Value, String> {
    let max = match spec {
        Some(ScalarSpec::Text { max_utf8_bytes, .. }) => limit.min(*max_utf8_bytes as usize),
        Some(ScalarSpec::CurrencyCode) => limit.min(3),
        Some(ScalarSpec::Zone { .. }) => limit.min(128),
        None => limit,
        _ => return Err(REJECT.into()),
    };
    let result = match (op, args) {
        ("trim", [Value::Text(s)]) => s.trim().to_owned(),
        ("lower_ascii", [Value::Text(s)]) => s.to_ascii_lowercase(),
        ("upper_ascii", [Value::Text(s)]) => s.to_ascii_uppercase(),
        ("trim_start", [Value::Text(s)]) => s.trim_start().to_owned(),
        ("trim_end", [Value::Text(s)]) => s.trim_end().to_owned(),
        ("replace", [Value::Text(s), Value::Text(from), Value::Text(to)]) if !from.is_empty() => {
            let count = s.matches(from).count();
            let len = (s.len() - count * from.len())
                .checked_add(count.checked_mul(to.len()).ok_or(REJECT)?)
                .ok_or(REJECT)?;
            if len > max || len > isize::MAX as usize {
                return Err(REJECT.into());
            }
            if let Some(ScalarSpec::Text {
                max_utf16_units: Some(units),
                ..
            }) = spec
            {
                let remaining = s.encode_utf16().count() - count * from.encode_utf16().count();
                let added = count.checked_mul(to.encode_utf16().count()).ok_or(REJECT)?;
                if remaining.checked_add(added).ok_or(REJECT)? > *units as usize {
                    return Err(REJECT.into());
                }
            }
            let mut result = String::new();
            result.try_reserve_exact(len).map_err(|_| REJECT)?;
            let mut end = 0;
            for (i, _) in s.match_indices(from) {
                result.push_str(&s[end..i]);
                result.push_str(to);
                end = i + from.len();
            }
            result.push_str(&s[end..]);
            result
        }
        _ => return Err(REJECT.into()),
    };
    if result.len() > max || spec.is_some_and(|s| s.normalize_for(&result, profile).is_none()) {
        return Err(REJECT.into());
    }
    Ok(Value::Text(result))
}

fn instant(s: &str) -> Option<(i64, i64, String)> {
    let norm = value::normalize_instant(s)?;
    let (seconds, _) = value::parse_instant_parts(&norm)?;
    let fraction = norm[19..].strip_suffix('Z')?.trim_start_matches('.');
    let nanos = format!("{fraction:0<9}").parse().ok()?;
    Some((seconds, nanos, norm))
}

pub(super) fn calendar(op: &str, args: &[Value]) -> Option<Value> {
    let a = args.first()?;
    let b = || args.get(1);
    if op == "days_in_month" {
        let (y, m) = (integral(a)?, integral(b()?)?);
        return ((1..=9999).contains(&y) && (1..=12).contains(&m))
            .then(|| Value::Num(value::month_days(y, m) as f64));
    }
    let s = a.as_str()?;
    if matches!(op, "add_seconds" | "diff_seconds") {
        let (seconds, nanos, norm) = instant(s)?;
        if op == "diff_seconds" {
            let (other, fraction, _) = instant(b()?.as_str()?)?;
            let delta = i128::from(seconds - other) * 1_000_000_000 + i128::from(nanos - fraction);
            return Some(Value::Num(delta as f64 / 1e9));
        }
        let shifted =
            value::epoch_ms_to_instant(i128::from(seconds.checked_add(integral(b()?)?)?) * 1000)?;
        return Some(Value::Text(format!("{}{}", &shifted[..19], &norm[19..])));
    }
    let (y, m, d) = value::date_to_ymd(s)?;
    let day = value::ymd_to_ordinal(y, m, d);
    let (y, m, d) = match op {
        "diff_days" => {
            let (y2, m2, d2) = value::date_to_ymd(b()?.as_str()?)?;
            return Some(Value::Num((day - value::ymd_to_ordinal(y2, m2, d2)) as f64));
        }
        "add_days" => {
            let secs = (day - 719162)
                .checked_add(integral(b()?)?)?
                .checked_mul(86400)?;
            let v = value::civil_from_unix_seconds(secs)?;
            (v.year, v.month, v.day)
        }
        "add_months" => {
            let months = (y - 1) * 12 + m - 1 + integral(b()?)?;
            if !(0..9999 * 12).contains(&months) {
                return None;
            }
            let (year, month) = (months / 12 + 1, months % 12 + 1);
            (year, month, d.min(value::month_days(year, month)))
        }
        "start_of_month" => (y, m, 1),
        "end_of_month" => (y, m, value::month_days(y, m)),
        _ => return None,
    };
    Some(Value::Text(value::date_from_ymd_f64(
        y as f64, m as f64, d as f64,
    )?))
}

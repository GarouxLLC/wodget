//! Bounded runtime value representation, scalar validation/normalization,
//! structural comparison, and panic-free RFC 8259 JSON codec.

use crate::ir_bin::{TypeSpec, ZoneTable};
use std::{borrow::Borrow, cmp::Ordering, collections::BTreeMap, sync::Arc};

/// Compact sorted-vector map replacing `BTreeMap` to eliminate per-type B-tree
/// monomorphization bloat in WASM while preserving `O(log n)` lookups and
/// deterministic key order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatMap<K, V>(Vec<(K, V)>);

impl<K, V> Default for FlatMap<K, V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Ord, V> FlatMap<K, V> {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn from_unsorted(mut entries: Vec<(K, V)>) -> Self {
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        entries.dedup_by(|a, b| a.0 == b.0);
        Self(entries)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.0
            .binary_search_by(|(k, _)| k.borrow().cmp(key))
            .ok()
            .map(|i| &self.0[i].1)
    }

    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.0
            .binary_search_by(|(k, _)| k.borrow().cmp(key))
            .ok()
            .map(|i| &mut self.0[i].1)
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.0
            .binary_search_by(|(k, _)| k.borrow().cmp(key))
            .is_ok()
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some((last_k, _)) = self.0.last()
            && *last_k < key
        {
            self.0.push((key, value));
            return None;
        }
        match self.0.binary_search_by(|(k, _)| k.cmp(&key)) {
            Ok(i) => Some(std::mem::replace(&mut self.0[i].1, value)),
            Err(i) => {
                self.0.insert(i, (key, value));
                None
            }
        }
    }

    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        self.0
            .binary_search_by(|(k, _)| k.borrow().cmp(key))
            .ok()
            .map(|i| self.0.remove(i).1)
    }

    pub fn get_or_insert_default(&mut self, key: K) -> &mut V
    where
        V: Default,
    {
        match self.0.binary_search_by(|(k, _)| k.cmp(&key)) {
            Ok(i) => &mut self.0[i].1,
            Err(i) => {
                self.0.insert(i, (key, V::default()));
                &mut self.0[i].1
            }
        }
    }

    pub fn insert_if_absent(&mut self, key: K, value: impl FnOnce() -> V) {
        if let Err(i) = self.0.binary_search_by(|(k, _)| k.cmp(&key)) {
            self.0.insert(i, (key, value()));
        }
    }

    pub fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        self.0.retain_mut(|(k, v)| f(k, v));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.0.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.0.iter().map(|(_, v)| v)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.0.iter_mut().map(|(_, v)| v)
    }
}

impl<K, V> IntoIterator for FlatMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, K, V> IntoIterator for &'a FlatMap<K, V> {
    type Item = &'a (K, V);
    type IntoIter = std::slice::Iter<'a, (K, V)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Compact sorted-vector set replacing `BTreeSet` for minimal WASM footprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatSet<K>(Vec<K>);

impl<K> Default for FlatSet<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Ord> FlatSet<K> {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn from_unsorted(mut entries: Vec<K>) -> Self {
        entries.sort_unstable();
        entries.dedup();
        Self(entries)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.0.binary_search_by(|k| k.borrow().cmp(key)).is_ok()
    }

    pub fn insert(&mut self, key: K) -> bool {
        if let Some(last) = self.0.last()
            && *last < key
        {
            self.0.push(key);
            return true;
        }
        match self.0.binary_search(&key) {
            Ok(_) => false,
            Err(i) => {
                self.0.insert(i, key);
                true
            }
        }
    }
}

/// `O(log n)` deterministic ordered map backed by `BTreeMap<K, usize>` + a slot slab.
///
/// Shares a single `BTreeMap<K, usize>` monomorphization across all value types `V`
/// for a given key type `K`, avoiding per-type B-tree code bloat in WASM while
/// guaranteeing `O(log n)` insert/lookup/remove with zero `O(n²)` scaling cliffs.
#[derive(Clone, Debug)]
pub struct IndexedMap<K, V> {
    index: BTreeMap<K, usize>,
    slots: Vec<Option<V>>,
    free: Vec<usize>,
}

impl<K, V> Default for IndexedMap<K, V> {
    fn default() -> Self {
        Self {
            index: BTreeMap::new(),
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<K: Ord, V> IndexedMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.slots.clear();
        self.free.clear();
    }

    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let &slot = self.index.get(key)?;
        self.slots.get(slot).and_then(Option::as_ref)
    }

    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let &slot = self.index.get(key)?;
        self.slots.get_mut(slot).and_then(Option::as_mut)
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.index.contains_key(key)
    }

    fn alloc_slot(&mut self, value: V) -> usize {
        if let Some(slot) = self.free.pop() {
            self.slots[slot] = Some(value);
            slot
        } else {
            let slot = self.slots.len();
            self.slots.push(Some(value));
            slot
        }
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(&slot) = self.index.get(&key) {
            return self.slots[slot].replace(value);
        }
        let slot = self.alloc_slot(value);
        self.index.insert(key, slot);
        None
    }

    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let slot = self.index.remove(key)?;
        self.free.push(slot);
        self.slots[slot].take()
    }

    pub fn get_or_insert_default(&mut self, key: K) -> &mut V
    where
        V: Default,
    {
        let slot = if let Some(&s) = self.index.get(&key) {
            s
        } else {
            let s = self.alloc_slot(V::default());
            self.index.insert(key, s);
            s
        };
        self.slots[slot].as_mut().expect("occupied slot")
    }

    pub fn retain(&mut self, mut f: impl FnMut(&K, &mut V) -> bool) {
        let slots = &mut self.slots;
        let free = &mut self.free;
        self.index.retain(|k, &mut slot| {
            let keep = slots[slot].as_mut().is_some_and(|v| f(k, v));
            if !keep {
                slots[slot] = None;
                free.push(slot);
            }
            keep
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.index
            .iter()
            .filter_map(|(k, &slot)| self.slots[slot].as_ref().map(|v| (k, v)))
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.index.keys()
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.index
            .values()
            .filter_map(|&slot| self.slots[slot].as_ref())
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.slots.iter_mut().filter_map(Option::as_mut)
    }
}

/// `O(log n)` deterministic ordered set reusing `BTreeMap<K, usize>` monomorphization.
#[derive(Clone, Debug)]
pub struct IndexedSet<K>(BTreeMap<K, usize>);

impl<K> Default for IndexedSet<K> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Ord> IndexedSet<K> {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.0.contains_key(key)
    }

    pub fn insert(&mut self, key: K) -> bool {
        self.0.insert(key, 0).is_none()
    }
}

/// Fast decimal formatting without `core::fmt` overhead.
pub fn push_u64(out: &mut String, mut n: u64) {
    if n == 0 {
        out.push('0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    if let Ok(s) = std::str::from_utf8(&buf[i..]) {
        out.push_str(s);
    }
}

pub fn push_i64(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    push_u64(out, n.unsigned_abs());
}

/// Application-wide value size policy carried by the compiled WIR program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueProfile {
    #[default]
    Bounded,
    Complete,
}

impl ValueProfile {
    pub(crate) fn limit(self, bounded: usize) -> usize {
        match self {
            Self::Bounded => bounded,
            Self::Complete => usize::MAX,
        }
    }
}

pub const MAX_JSON_DEPTH: usize = 64;
pub const MAX_JSON_NODES: usize = 100_000;
pub const MAX_STR_BYTES: usize = 1_048_576;
pub const MAX_LIST_ITEMS: usize = 8192;
pub const MAX_RECORD_FIELDS: usize = 512;

pub const MAX_WIRE_JSON_DEPTH: usize = 32;
pub const MAX_WIRE_JSON_NODES: usize = 20_000;
pub const MAX_WIRE_JSON_BYTES: usize = 2_000_000;
pub const MAX_WIRE_LIST_ITEMS: usize = 1_000;
pub const MAX_SCALAR_JSON_DEPTH: usize = 256;

#[derive(Clone, Copy, Debug)]
struct JsonBudget {
    max_depth: usize,
    max_nodes: usize,
    max_bytes: usize,
    max_text_bytes: usize,
    max_list_items: usize,
    max_record_fields: usize,
    strict_wire_integers: bool,
}

impl JsonBudget {
    fn for_profile(profile: ValueProfile) -> Self {
        Self {
            max_depth: MAX_JSON_DEPTH,
            max_nodes: profile.limit(MAX_JSON_NODES),
            max_bytes: profile.limit(MAX_STR_BYTES),
            max_text_bytes: profile.limit(MAX_STR_BYTES),
            max_list_items: profile.limit(MAX_LIST_ITEMS),
            max_record_fields: profile.limit(MAX_RECORD_FIELDS),
            strict_wire_integers: false,
        }
    }

    const fn wire_conversion() -> Self {
        Self {
            max_depth: MAX_WIRE_JSON_DEPTH,
            max_nodes: MAX_WIRE_JSON_NODES,
            max_bytes: MAX_WIRE_JSON_BYTES,
            max_text_bytes: MAX_TEXT_BYTES,
            max_list_items: MAX_WIRE_LIST_ITEMS,
            max_record_fields: MAX_WIRE_JSON_NODES,
            strict_wire_integers: true,
        }
    }

    fn scalar_json(profile: ValueProfile) -> Self {
        let max_bytes = profile.limit(MAX_WIRE_JSON_BYTES);
        Self {
            max_depth: MAX_SCALAR_JSON_DEPTH,
            max_nodes: usize::MAX,
            max_bytes,
            max_text_bytes: max_bytes,
            max_list_items: usize::MAX,
            max_record_fields: usize::MAX,
            strict_wire_integers: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Text(String),
    List(Arc<Vec<Value>>),
    Record(Arc<Vec<(String, Value)>>),
}

impl Value {
    pub fn list(items: Vec<Value>) -> Self {
        Self::List(Arc::new(items))
    }

    pub fn record(fields: Vec<(String, Value)>) -> Self {
        Self::Record(Arc::new(fields))
    }

    pub fn variant(tag: impl Into<String>, value: Value) -> Self {
        Self::record(vec![
            ("tag".to_owned(), Self::Text(tag.into())),
            ("value".to_owned(), value),
        ])
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_num(&self) -> Option<f64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Self::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn get_field(&self, name: &str) -> Option<&Value> {
        match self {
            Self::Record(fields) => fields.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn set_field(&mut self, name: &str, value: Value) -> bool {
        match self {
            Self::Record(fields) => {
                let fields = Arc::make_mut(fields);
                if let Some((_, slot)) = fields.iter_mut().find(|(k, _)| k == name) {
                    *slot = value;
                } else {
                    fields.push((name.to_owned(), value));
                }
                true
            }
            _ => false,
        }
    }

    pub fn record_mut(&mut self) -> Option<&mut Vec<(String, Value)>> {
        match self {
            Self::Record(fields) => Some(Arc::make_mut(fields)),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Returns `true` when this value is an opaque host-managed document or
    /// `doc_text` handle (`{"$doc_handle": ...}`).
    pub fn is_doc_handle(&self) -> bool {
        self.get_field("$doc_handle").is_some()
    }

    /// Formats a value identically to JS `String(v)` for text interpolation and `text(v)`.
    pub fn to_display_string(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(true) => "true".to_owned(),
            Self::Bool(false) => "false".to_owned(),
            Self::Num(n) => format_js_number(*n),
            Self::Text(s) => s.clone(),
            Self::List(items) => items
                .iter()
                .map(Self::to_display_string)
                .collect::<Vec<_>>()
                .join(","),
            Self::Record(_) => "[object Object]".to_owned(),
        }
    }

    /// Deep structural equality (order-independent for Record keys, IEEE numeric match).
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.structural_eq_depth(other, 0)
    }

    fn structural_eq_depth(&self, other: &Self, depth: usize) -> bool {
        if depth > MAX_JSON_DEPTH {
            return false;
        }
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Num(a), Self::Num(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::List(a), Self::List(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.len() == b.len()
                        && a.iter()
                            .zip(b.iter())
                            .all(|(x, y)| x.structural_eq_depth(y, depth + 1)))
            }
            (Self::Record(a), Self::Record(b)) => {
                if Arc::ptr_eq(a, b) {
                    return true;
                }
                // Opaque host-managed document / doc_text handles compare by kind + digest (or handle id)
                // in O(1) without copying large text payloads into WASM linear memory.
                if let (Some(ha), Some(hb)) = (
                    a.iter().find(|(k, _)| k == "$doc_handle").map(|(_, v)| v),
                    b.iter().find(|(k, _)| k == "$doc_handle").map(|(_, v)| v),
                ) {
                    let ka = a
                        .iter()
                        .find(|(k, _)| k == "$doc_kind")
                        .and_then(|(_, v)| v.as_str());
                    let kb = b
                        .iter()
                        .find(|(k, _)| k == "$doc_kind")
                        .and_then(|(_, v)| v.as_str());
                    if let (Some(ka), Some(kb)) = (ka, kb)
                        && ka != kb
                    {
                        return false;
                    }
                    let da = a
                        .iter()
                        .find(|(k, _)| k == "digest")
                        .and_then(|(_, v)| v.as_str());
                    let db = b
                        .iter()
                        .find(|(k, _)| k == "digest")
                        .and_then(|(_, v)| v.as_str());
                    if let (Some(da), Some(db)) = (da, db)
                        && !da.is_empty()
                        && !db.is_empty()
                    {
                        return da == db;
                    }
                    return ha.structural_eq_depth(hb, depth + 1);
                }
                if a.len() != b.len() {
                    return false;
                }
                a.iter().all(|(k, v)| {
                    b.iter()
                        .find(|(bk, _)| bk == k)
                        .is_some_and(|(_, bv)| v.structural_eq_depth(bv, depth + 1))
                })
            }
            _ => false,
        }
    }

    /// Deterministic ordering for `sort_by`, `sort_desc_by`, and `compare`.
    pub fn cmp_order(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Less,
            (_, Self::Null) => Ordering::Greater,
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Num(a), Self::Num(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => self.to_json_string().cmp(&other.to_json_string()),
        }
    }

    /// Canonical deterministic JSON string (record keys sorted for stable cache/identity keys).
    pub fn to_canonical_json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, true, 0);
        out
    }

    /// Standard JSON string preserving field order.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, false, 0);
        out
    }

    fn write_json(&self, out: &mut String, sort_keys: bool, depth: usize) {
        if depth > MAX_JSON_DEPTH {
            out.push_str("null");
            return;
        }
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Num(n) => {
                if n.is_finite() {
                    out.push_str(&format_js_number(*n));
                } else {
                    out.push_str("null");
                }
            }
            Self::Text(s) => write_json_str(out, s),
            Self::List(items) => {
                out.push('[');
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    item.write_json(out, sort_keys, depth + 1);
                }
                out.push(']');
            }
            Self::Record(fields) => {
                out.push('{');
                if sort_keys {
                    let mut indices: Vec<usize> = (0..fields.len()).collect();
                    indices.sort_by(|&a, &b| fields[a].0.cmp(&fields[b].0));
                    for (pos, idx) in indices.into_iter().enumerate() {
                        if pos > 0 {
                            out.push(',');
                        }
                        let (k, v) = &fields[idx];
                        write_json_str(out, k);
                        out.push(':');
                        v.write_json(out, sort_keys, depth + 1);
                    }
                } else {
                    for (idx, (k, v)) in fields.iter().enumerate() {
                        if idx > 0 {
                            out.push(',');
                        }
                        write_json_str(out, k);
                        out.push(':');
                        v.write_json(out, sort_keys, depth + 1);
                    }
                }
                out.push('}');
            }
        }
    }
}

/// Applies ECMA-262 §6.1.6.1.20 round-half-to-even tie-breaking on the shortest
/// decimal significand when `abs` lies at an exact decimal midpoint between two
/// equally close shortest representations (e.g., `1000000000000000.25` -> `...0.2`).
fn ecma_shortest_even_digits(abs: f64, digits: u64, pow10: i32) -> (u64, i32) {
    if digits.is_multiple_of(2) {
        return (digits, pow10);
    }
    let bits = abs.to_bits();
    let exp_bits = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mut m, mut e) = if exp_bits == 0 {
        (frac, -1074)
    } else {
        ((1u64 << 52) | frac, exp_bits - 1075)
    };
    let tz = m.trailing_zeros();
    m >>= tz;
    e += tz as i32;
    if e != pow10 - 1 {
        return (digits, pow10);
    }
    let d = u128::from(digits);
    let m = u128::from(m);
    let tie_cand = if pow10 >= 0 {
        let p = pow10 as u32;
        5u128.checked_pow(p).and_then(|p5| {
            if (2 * d - 1).checked_mul(p5) == Some(m) {
                Some(digits - 1)
            } else if (2 * d + 1).checked_mul(p5) == Some(m) {
                Some(digits + 1)
            } else {
                None
            }
        })
    } else {
        let q = (-pow10) as u32;
        5u128
            .checked_pow(q)
            .and_then(|p5| m.checked_mul(p5))
            .and_then(|lhs| {
                if lhs == 2 * d - 1 {
                    Some(digits - 1)
                } else if lhs == 2 * d + 1 {
                    Some(digits + 1)
                } else {
                    None
                }
            })
    };
    if let Some(mut cand) = tie_cand
        && format!("{cand}e{pow10}").parse::<f64>() == Ok(abs)
    {
        let mut p = pow10;
        while cand > 0 && cand.is_multiple_of(10) {
            cand /= 10;
            p += 1;
        }
        return (cand, p);
    }
    (digits, pow10)
}

pub fn format_js_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_owned();
    }
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n.is_infinite() {
        return if n.is_sign_positive() {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        let mut s = String::new();
        push_i64(&mut s, n as i64);
        return s;
    }
    // ECMA-262 §6.1.6.1.20 Number::toString (base 10): shortest round-trip
    // decimal significand with round-half-to-even tie-breaking.
    let neg = n.is_sign_negative();
    let abs = n.abs();
    let sci = format!("{abs:e}");
    let Some((mantissa, exp_str)) = sci.split_once('e') else {
        return format!("{n}");
    };
    let Ok(raw_exp) = exp_str.parse::<i32>() else {
        return format!("{n}");
    };
    let mut raw_digits = String::with_capacity(mantissa.len());
    for ch in mantissa.chars() {
        if ch != '.' {
            raw_digits.push(ch);
        }
    }
    let (digits, exp) = if let Ok(d_val) = raw_digits.parse::<u64>() {
        let pow10 = raw_exp - (raw_digits.len() as i32 - 1);
        let (even_d, even_p) = ecma_shortest_even_digits(abs, d_val, pow10);
        let s = even_d.to_string();
        let e = even_p + (s.len() as i32 - 1);
        (s, e)
    } else {
        (raw_digits, raw_exp)
    };
    let k = digits.len() as i32;
    let dec_pos = exp + 1;
    let mut out = String::with_capacity(digits.len() + 8);
    if neg {
        out.push('-');
    }
    if k <= dec_pos && dec_pos <= 21 {
        out.push_str(&digits);
        for _ in 0..(dec_pos - k) {
            out.push('0');
        }
    } else if 0 < dec_pos && dec_pos <= 21 {
        let split = dec_pos as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if -6 < dec_pos && dec_pos <= 0 {
        out.push_str("0.");
        for _ in 0..(-dec_pos) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        if exp > 0 {
            out.push('+');
        }
        out.push_str(&exp.to_string());
    }
    out
}

fn write_json_str(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let code = c as usize;
                out.push_str("\\u00");
                out.push(HEX[(code >> 4) & 0xF] as char);
                out.push(HEX[code & 0xF] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Scalar specifications mirroring `wodget::values::Scalar`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScalarSpec {
    Json,
    Text {
        max_utf8_bytes: u32,
        max_utf16_units: Option<u32>,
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

impl ScalarSpec {
    pub fn normalize(&self, s: &str) -> Option<String> {
        self.normalize_for(s, ValueProfile::Bounded)
    }

    pub(crate) fn normalize_for(&self, s: &str, profile: ValueProfile) -> Option<String> {
        match self {
            Self::Json => parse_raw_json_budget(s, true, JsonBudget::scalar_json(profile))
                .ok()
                .map(|_| s.to_owned()),
            Self::Text {
                max_utf8_bytes,
                max_utf16_units,
            } => {
                let bytes_ok = s.len() <= (*max_utf8_bytes as usize);
                let utf16_ok = max_utf16_units
                    .is_none_or(|limit| s.encode_utf16().count() <= (limit as usize));
                (bytes_ok && utf16_ok).then(|| s.to_owned())
            }
            Self::Integer { bits, signed } => {
                let n = parse_exact_integer(s)?;
                let (min, max) = match (*bits, *signed) {
                    (8, true) => (i8::MIN as i128, i8::MAX as i128),
                    (8, false) => (0, u8::MAX as i128),
                    (16, true) => (i16::MIN as i128, i16::MAX as i128),
                    (16, false) => (0, u16::MAX as i128),
                    (32, true) => (i32::MIN as i128, i32::MAX as i128),
                    (32, false) => (0, u32::MAX as i128),
                    (64, true) => (i64::MIN as i128, i64::MAX as i128),
                    (64, false) => (0, u64::MAX as i128),
                    _ => return None,
                };
                (n >= min && n <= max).then(|| n.to_string())
            }
            Self::Decimal { precision, scale } => normalize_decimal(s, *precision, *scale),
            Self::Date => validate_date(s).then(|| s.to_owned()),
            Self::Instant => normalize_instant(s),
            Self::Uuid => {
                let valid = s.len() == 36
                    && s.bytes().enumerate().all(|(i, c)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            c == b'-'
                        } else {
                            c.is_ascii_hexdigit()
                        }
                    });
                valid.then(|| s.to_ascii_lowercase())
            }
            Self::Enum { values } => values.iter().find(|v| v.as_str() == s).cloned(),
        }
    }

    pub fn checked_add(&self, a: &str, b: &str) -> Option<String> {
        let a = self.normalize(a)?;
        let b = self.normalize(b)?;
        match self {
            Self::Integer { .. } => {
                let sum = parse_exact_integer(&a)?.checked_add(parse_exact_integer(&b)?)?;
                self.normalize(&sum.to_string())
            }
            Self::Decimal { precision, scale } => {
                let va = parse_decimal_i128(&a, *precision, *scale)?;
                let vb = parse_decimal_i128(&b, *precision, *scale)?;
                let sum = va.checked_add(vb)?;
                let formatted = format_decimal_i128(sum, *scale);
                self.normalize(&formatted)
            }
            _ => None,
        }
    }
}

pub(crate) fn parse_exact_integer(s: &str) -> Option<i128> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty()
        || digits.len() > 38
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    s.parse::<i128>().ok()
}

fn parse_decimal_i128(s: &str, precision: u16, scale: u16) -> Option<i128> {
    let (whole, frac) = if scale == 0 {
        (s, "")
    } else {
        s.split_once('.')?
    };
    let digits = whole.strip_prefix('-').unwrap_or(whole);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
        || frac.len() != usize::from(scale)
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut mag = String::with_capacity(digits.len() + frac.len());
    mag.push_str(digits);
    mag.push_str(frac);
    let trimmed = mag.trim_start_matches('0');
    if trimmed.len() > usize::from(precision) {
        return None;
    }
    let mut combined = String::with_capacity(whole.len() + frac.len());
    combined.push_str(whole);
    combined.push_str(frac);
    combined.parse::<i128>().ok()
}

fn format_decimal_i128(n: i128, scale: u16) -> String {
    if scale == 0 {
        return n.to_string();
    }
    let neg = n < 0;
    let mag = n.unsigned_abs().to_string();
    let scale_usize = usize::from(scale);
    let padded = if mag.len() <= scale_usize {
        format!("{}{mag}", "0".repeat(scale_usize + 1 - mag.len()))
    } else {
        mag
    };
    let split = padded.len() - scale_usize;
    format!(
        "{}{}.{}",
        if neg { "-" } else { "" },
        &padded[..split],
        &padded[split..]
    )
}

fn normalize_decimal(s: &str, precision: u16, scale: u16) -> Option<String> {
    if precision == 0 || scale > precision {
        return None;
    }
    if precision <= 38 {
        let val = parse_decimal_i128(s, precision, scale)?;
        return Some(format_decimal_i128(val, scale));
    }
    let (whole, frac) = if scale == 0 {
        (s, "")
    } else {
        s.split_once('.')?
    };
    let digits = whole.strip_prefix('-').unwrap_or(whole);
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
        || frac.len() != usize::from(scale)
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let total_sig = format!("{digits}{frac}");
    let trimmed = total_sig.trim_start_matches('0');
    if trimmed.len() > usize::from(precision) {
        return None;
    }
    if trimmed.is_empty() {
        return Some(s.strip_prefix('-').unwrap_or(s).to_owned());
    }
    Some(s.to_owned())
}

fn leap_year(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 => {
            if leap_year(y) {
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

pub(crate) fn validate_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        s[..4].parse::<i64>(),
        s[5..7].parse::<i64>(),
        s[8..10].parse::<i64>(),
    ) else {
        return false;
    };
    y >= 1 && (1..=12).contains(&m) && d >= 1 && d <= month_days(y, m)
}

pub(crate) fn normalize_instant(s: &str) -> Option<String> {
    if !(20..=35).contains(&s.len()) || !s.is_ascii() {
        return None;
    }
    let (y, m, d) = date_to_ymd(&s[..10])?;
    let bytes = s.as_bytes();
    if bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let parse_digits = |seg: &str| {
        if seg.bytes().all(|b| b.is_ascii_digit()) {
            seg.parse::<i64>().ok()
        } else {
            None
        }
    };
    let h = parse_digits(&s[11..13])?;
    let min = parse_digits(&s[14..16])?;
    let sec = parse_digits(&s[17..19])?;
    if h > 23 || min > 59 || sec > 59 {
        return None;
    }
    let mut tail = &s[19..];
    let mut ms = 0i64;
    let mut extra = "";
    if let Some(f) = tail.strip_prefix('.') {
        let n = f.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&n) {
            return None;
        }
        let digits = n.min(3);
        ms = parse_digits(&f[..digits])? * 10i64.pow((3 - digits) as u32);
        if n > 3 {
            extra = f[3..n].trim_end_matches('0');
        }
        tail = &f[n..];
    }
    let offset = if tail == "Z" {
        0i64
    } else {
        let tb = tail.as_bytes();
        if tb.len() != 6 || !matches!(tb[0], b'+' | b'-') || tb[3] != b':' {
            return None;
        }
        let oh = parse_digits(&tail[1..3])?;
        let om = parse_digits(&tail[4..])?;
        if oh > 23 || om > 59 {
            return None;
        }
        (oh * 60 + om) * if tb[0] == b'-' { -1 } else { 1 }
    };
    let days = ymd_to_ordinal(y, m, d);
    let timestamp = ((days * 24 + h) * 60 + min - offset) * 60_000 + sec * 1000 + ms;
    if timestamp < 0 || timestamp >= before_year(10_000) * 86_400_000 {
        return None;
    }
    let mut days = timestamp / 86_400_000;
    let mut low = 1i64;
    let mut high = 10_000i64;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if before_year(mid) <= days {
            low = mid;
        } else {
            high = mid;
        }
    }
    days -= before_year(low);
    let mut month = 1i64;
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

/// Lightweight parsed JSON AST retaining exact raw numeric lexemes (`&str`)
/// so schema-directed decoding can validate 64-bit integer scalars without
/// ever rounding through IEEE 754 `f64`.
enum RawJson<'a> {
    Null,
    Bool(bool),
    Number(&'a str),
    Text(String),
    List(Vec<RawJson<'a>>),
    Object(Vec<(String, RawJson<'a>)>),
}

impl RawJson<'_> {
    fn get_field(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn to_value(&self, depth: usize, max_depth: usize) -> Result<Value, &'static str> {
        if depth > max_depth {
            return Err("json depth exceeded");
        }
        match self {
            Self::Null => Ok(Value::Null),
            Self::Bool(b) => Ok(Value::Bool(*b)),
            Self::Number(tok) => {
                let n: f64 = tok.parse().map_err(|_| "bad float")?;
                if !n.is_finite() {
                    return Err("non-finite json number");
                }
                Ok(Value::Num(n))
            }
            Self::Text(s) => Ok(Value::Text(s.clone())),
            Self::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(item.to_value(depth + 1, max_depth)?);
                }
                Ok(Value::list(out))
            }
            Self::Object(fields) => {
                let mut out = Vec::with_capacity(fields.len());
                for (k, v) in fields {
                    out.push((k.clone(), v.to_value(depth + 1, max_depth)?));
                }
                Ok(Value::record(out))
            }
        }
    }
}

/// Panic-free, bounded RFC 8259 JSON parser into `Value`.
pub fn parse_json(input: &str) -> Result<Value, &'static str> {
    parse_json_with_profile(ValueProfile::Bounded, input)
}

pub(crate) fn parse_json_with_profile(
    profile: ValueProfile,
    input: &str,
) -> Result<Value, &'static str> {
    let budget = JsonBudget::for_profile(profile);
    let raw = parse_raw_json_budget(input, false, budget)?;
    raw.to_value(0, budget.max_depth)
}

/// Panic-free, bounded schema-directed RFC 8259 JSON decoder that preserves
/// exact raw numeric lexemes until `TypeSpec` validation so `ScalarSpec::Integer`
/// validates 64-bit integers verbatim without ever passing through `f64`.
/// Rejects duplicate JSON object keys, fractional/exponent numbers for integer
/// scalars, wrong shapes, and excessive depth/size without panicking.
pub(crate) const MAX_TYPE_REF_HOPS: usize = 32;

fn resolve_type_ref<'a>(
    mut ty: &'a TypeSpec,
    type_table: &'a [TypeSpec],
) -> Result<&'a TypeSpec, &'static str> {
    let mut hops = 0usize;
    while let TypeSpec::Ref(idx) = ty {
        hops += 1;
        if hops > MAX_TYPE_REF_HOPS {
            return Err("cyclic type reference");
        }
        ty = type_table
            .get(*idx as usize)
            .ok_or("invalid type reference")?;
    }
    Ok(ty)
}

pub fn parse_and_validate_json(
    input: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
) -> Result<Value, &'static str> {
    parse_and_validate_json_with_types(input, ty, scalars, &[])
}

/// Table-aware variant of [`parse_and_validate_json`] that resolves `WIR1` v9
/// [`TypeSpec::Ref`] entries against `type_table`.
pub fn parse_and_validate_json_with_types(
    input: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    parse_and_validate_json_with_profile(ValueProfile::Bounded, input, ty, scalars, type_table)
}

pub(crate) fn parse_and_validate_json_with_profile(
    profile: ValueProfile,
    input: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    let budget = JsonBudget::for_profile(profile);
    let raw = parse_raw_json_budget(input, true, budget)?;
    let mut nodes = 0usize;
    validate_raw_json_depth(
        profile, budget, &raw, ty, scalars, type_table, 0, &mut nodes,
    )
}

pub(crate) fn parse_and_validate_wire_json(
    input: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    let budget = JsonBudget::wire_conversion();
    let raw = parse_raw_json_budget(input, true, budget)?;
    let mut nodes = 0usize;
    validate_raw_json_depth(
        ValueProfile::Bounded,
        budget,
        &raw,
        ty,
        scalars,
        type_table,
        0,
        &mut nodes,
    )
}

/// Panic-free, bounded schema-directed decoder for a host-tagged Wire v2
/// response (`variant` + isolated standalone `raw_json`).
///
/// Parses `raw_json` strictly as a standalone RFC 8259 JSON document (rejecting
/// trailing tokens, duplicate object keys, and excessive depth/size — with zero
/// string concatenation so untrusted response text can never break out of the
/// variant wrapper), looks up `variant` in `ty` (`TypeSpec::Union`), validates
/// the standalone `RawJson` directly against the variant's payload `TypeSpec`
/// (preserving exact 64-bit integer lexemes verbatim), and wraps the result as
/// `Value::variant(variant, validated_payload)`.
pub fn parse_and_validate_tagged_json(
    variant: &str,
    raw_json: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
) -> Result<Value, &'static str> {
    parse_and_validate_tagged_json_with_types(variant, raw_json, ty, scalars, &[])
}

/// Table-aware variant of [`parse_and_validate_tagged_json`] that resolves `WIR1` v9
/// [`TypeSpec::Ref`] entries against `type_table`.
pub fn parse_and_validate_tagged_json_with_types(
    variant: &str,
    raw_json: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    parse_and_validate_tagged_json_with_profile(
        ValueProfile::Bounded,
        variant,
        raw_json,
        ty,
        scalars,
        type_table,
    )
}

pub(crate) fn parse_and_validate_tagged_json_with_profile(
    profile: ValueProfile,
    variant: &str,
    raw_json: &str,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    let budget = JsonBudget::for_profile(profile);
    let raw = parse_raw_json_budget(raw_json, true, budget)?;
    let ty = resolve_type_ref(ty, type_table)?;
    let TypeSpec::Union(variants) = ty else {
        return Err("expected tagged union output schema");
    };
    let Some((_, payload_ty)) = variants.iter().find(|(vname, _)| vname == variant) else {
        return Err("unknown union variant");
    };
    let mut nodes = 0usize;
    let validated_payload = validate_raw_json_depth(
        profile, budget, &raw, payload_ty, scalars, type_table, 0, &mut nodes,
    )?;
    Ok(Value::variant(variant.to_owned(), validated_payload))
}

fn parse_raw_json_budget(
    input: &str,
    reject_duplicate_keys: bool,
    budget: JsonBudget,
) -> Result<RawJson<'_>, &'static str> {
    if input.len() > budget.max_bytes {
        return Err("json exceeds size limit");
    }
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
        nodes: 0,
        budget,
        reject_duplicate_keys,
    };
    parser.skip_ws();
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err("trailing characters after json");
    }
    Ok(val)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
    budget: JsonBudget,
    reject_duplicate_keys: bool,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn bump_node(&mut self) -> Result<(), &'static str> {
        self.nodes += 1;
        if self.nodes > self.budget.max_nodes {
            return Err("json node limit exceeded");
        }
        Ok(())
    }

    fn parse_value(&mut self, depth: usize) -> Result<RawJson<'a>, &'static str> {
        if depth > self.budget.max_depth {
            return Err("json depth exceeded");
        }
        self.bump_node()?;
        self.skip_ws();
        match self.peek().ok_or("unexpected eof")? {
            b'n' => self.parse_literal(b"null").map(|()| RawJson::Null),
            b't' => self.parse_literal(b"true").map(|()| RawJson::Bool(true)),
            b'f' => self.parse_literal(b"false").map(|()| RawJson::Bool(false)),
            b'"' => self.parse_string().map(RawJson::Text),
            b'[' => self.parse_array(depth + 1),
            b'{' => self.parse_object(depth + 1),
            b'-' | b'0'..=b'9' => self.parse_number().map(RawJson::Number),
            _ => Err("invalid json token"),
        }
    }

    fn parse_literal(&mut self, lit: &[u8]) -> Result<(), &'static str> {
        let end = self.pos.checked_add(lit.len()).ok_or("unexpected eof")?;
        if self.bytes.get(self.pos..end) == Some(lit) {
            self.pos = end;
            Ok(())
        } else {
            Err("invalid json literal")
        }
    }

    fn parse_number(&mut self) -> Result<&'a str, &'static str> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err("invalid json number"),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid json fraction");
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid json exponent");
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "bad utf8")
    }

    fn parse_hex4(&mut self) -> Result<u16, &'static str> {
        let mut acc: u16 = 0;
        for _ in 0..4 {
            let b = self.next().ok_or("truncated unicode escape")?;
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err("invalid hex escape"),
            };
            acc = (acc << 4) | digit;
        }
        Ok(acc)
    }

    fn parse_string(&mut self) -> Result<String, &'static str> {
        if self.next() != Some(b'"') {
            return Err("expected quote");
        }
        let mut out = String::new();
        while let Some(b) = self.peek() {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self.next().ok_or("truncated escape")?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.next() != Some(b'\\') || self.next() != Some(b'u') {
                                return Err("unpaired high surrogate");
                            }
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate");
                            }
                            let cp = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            let ch = char::from_u32(cp).ok_or("invalid surrogate pair")?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err("unexpected low surrogate");
                        } else {
                            let ch = char::from_u32(u32::from(code)).ok_or("invalid scalar")?;
                            out.push(ch);
                        }
                    }
                    _ => return Err("unknown escape"),
                }
            } else if b < 0x20 {
                return Err("unescaped control char");
            } else {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if c == b'"' || c == b'\\' || c < 0x20 {
                        break;
                    }
                    self.pos += 1;
                }
                let seg = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| "invalid utf8 in json string")?;
                out.push_str(seg);
            }
            if out.len() > self.budget.max_bytes {
                return Err("json string too large");
            }
        }
        Err("unterminated json string")
    }

    fn parse_array(&mut self, depth: usize) -> Result<RawJson<'a>, &'static str> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(RawJson::List(items));
        }
        loop {
            if items.len() >= self.budget.max_list_items {
                return Err("json array limit exceeded");
            }
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b']') => return Ok(RawJson::List(items)),
                _ => return Err("expected ',' or ']' in json array"),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<RawJson<'a>, &'static str> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut fields: Vec<(String, RawJson<'a>)> = Vec::new();
        let mut positions = std::collections::BTreeMap::<String, usize>::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(RawJson::Object(fields));
        }
        loop {
            if fields.len() >= self.budget.max_record_fields {
                return Err("json object limit exceeded");
            }
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next() != Some(b':') {
                return Err("expected ':' in json object");
            }
            let val = self.parse_value(depth)?;
            if let Some(&index) = positions.get(&key) {
                if self.reject_duplicate_keys {
                    return Err("duplicate json object key");
                }
                fields[index].1 = val;
            } else {
                positions.insert(key.clone(), fields.len());
                fields.push((key, val));
            }
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b'}') => return Ok(RawJson::Object(fields)),
                _ => return Err("expected ',' or '}' in json object"),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_raw_json_depth(
    profile: ValueProfile,
    budget: JsonBudget,
    raw: &RawJson<'_>,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
    depth: usize,
    nodes: &mut usize,
) -> Result<Value, &'static str> {
    if depth > budget.max_depth {
        return Err("schema validation depth exceeded");
    }
    *nodes += 1;
    if *nodes > budget.max_nodes {
        return Err("json node limit exceeded");
    }
    let ty = resolve_type_ref(ty, type_table)?;
    match ty {
        TypeSpec::Ref(_) => unreachable!("resolve_type_ref resolves all Ref hops"),
        TypeSpec::Any => raw.to_value(depth, budget.max_depth),
        TypeSpec::Never => Err("value rejected by uninhabited type"),
        TypeSpec::Null => match raw {
            RawJson::Null => Ok(Value::Null),
            _ => Err("expected null"),
        },
        TypeSpec::Bool => match raw {
            RawJson::Bool(b) => Ok(Value::Bool(*b)),
            _ => Err("expected boolean"),
        },
        TypeSpec::Number => match raw {
            RawJson::Number(tok) => {
                let n: f64 = tok.parse().map_err(|_| "expected finite number")?;
                if n.is_finite() {
                    Ok(Value::Num(n))
                } else {
                    Err("expected finite number")
                }
            }
            _ => Err("expected finite number"),
        },
        TypeSpec::Int => match raw {
            RawJson::Number(tok) => {
                let n: f64 = tok.parse().map_err(|_| "expected integer")?;
                if n.is_finite() && n.fract() == 0.0 {
                    Ok(Value::Num(n))
                } else {
                    Err("expected integer")
                }
            }
            _ => Err("expected integer"),
        },
        TypeSpec::Text => match raw {
            RawJson::Text(s) if s.len() <= budget.max_text_bytes => Ok(Value::Text(s.clone())),
            _ => Err("expected text"),
        },
        TypeSpec::Scalar(name) => {
            let Some((_, spec)) = scalars.iter().find(|(k, _)| k == name) else {
                return Err("unknown scalar schema");
            };
            match (spec, raw) {
                (ScalarSpec::Integer { .. }, RawJson::Number(tok)) => spec
                    .normalize_for(tok, profile)
                    .map(Value::Text)
                    .ok_or("scalar validation failed"),
                (ScalarSpec::Integer { .. }, RawJson::Text(s)) if !budget.strict_wire_integers => {
                    spec.normalize_for(s, profile)
                        .map(Value::Text)
                        .ok_or("scalar validation failed")
                }
                (ScalarSpec::Integer { .. }, _) => Err("expected integer scalar"),
                (_, RawJson::Text(s)) => spec
                    .normalize_for(s, profile)
                    .map(Value::Text)
                    .ok_or("scalar validation failed"),
                _ => Err("expected scalar string"),
            }
        }
        TypeSpec::Option(inner) => match raw {
            RawJson::Null => Ok(Value::Null),
            other => validate_raw_json_depth(
                profile,
                budget,
                other,
                inner,
                scalars,
                type_table,
                depth + 1,
                nodes,
            ),
        },
        TypeSpec::List(elem) => {
            let RawJson::List(items) = raw else {
                return Err("expected list");
            };
            if items.len() > budget.max_list_items {
                return Err("list exceeds item limit");
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(validate_raw_json_depth(
                    profile,
                    budget,
                    item,
                    elem,
                    scalars,
                    type_table,
                    depth + 1,
                    nodes,
                )?);
            }
            Ok(Value::list(out))
        }
        TypeSpec::Record(schema_fields) => {
            let RawJson::Object(actual) = raw else {
                return Err("expected record");
            };
            if actual.len() != schema_fields.len() {
                return Err("record field count mismatch");
            }
            let mut out = Vec::with_capacity(schema_fields.len());
            for (fname, fty) in schema_fields {
                let Some((_, fval)) = actual.iter().find(|(k, _)| k == fname) else {
                    return Err("missing required record field");
                };
                out.push((
                    fname.clone(),
                    validate_raw_json_depth(
                        profile,
                        budget,
                        fval,
                        fty,
                        scalars,
                        type_table,
                        depth + 1,
                        nodes,
                    )?,
                ));
            }
            Ok(Value::record(out))
        }
        TypeSpec::Patch(schema_fields) => {
            let RawJson::Object(actual) = raw else {
                return Err("expected patch record");
            };
            if actual.len() > schema_fields.len() {
                return Err("patch contains unknown fields");
            }
            let mut out = Vec::with_capacity(actual.len());
            for (k, v) in actual {
                let Some((_, fty)) = schema_fields.iter().find(|(fname, _)| fname == k) else {
                    return Err("unknown patch field");
                };
                out.push((
                    k.clone(),
                    validate_raw_json_depth(
                        profile,
                        budget,
                        v,
                        fty,
                        scalars,
                        type_table,
                        depth + 1,
                        nodes,
                    )?,
                ));
            }
            Ok(Value::record(out))
        }
        TypeSpec::Union(variants) => {
            let RawJson::Object(actual) = raw else {
                return Err("expected tagged union");
            };
            if actual.len() != 2 {
                return Err("union must have exactly tag and value fields");
            }
            let Some(RawJson::Text(tag)) = raw.get_field("tag") else {
                return Err("union missing string tag");
            };
            let Some(payload) = raw.get_field("value") else {
                return Err("union missing value field");
            };
            let Some((_, payload_ty)) = variants.iter().find(|(vname, _)| vname == tag) else {
                return Err("unknown union variant");
            };
            let checked = validate_raw_json_depth(
                profile,
                budget,
                payload,
                payload_ty,
                scalars,
                type_table,
                depth + 1,
                nodes,
            )?;
            Ok(Value::variant(tag.clone(), checked))
        }
        TypeSpec::Document(kind) => match kind {
            0 | 1 => {
                if raw.get_field("$doc_handle").is_some() {
                    let dk = raw.get_field("$doc_kind").and_then(RawJson::as_str);
                    if matches!(dk, Some("doc_text")) {
                        return Err("expected document handle, got doc_text");
                    }
                    raw.to_value(depth, budget.max_depth)
                } else if matches!(raw, RawJson::Object(_))
                    && (raw.get_field("blocks").is_some() || raw.get_field("version").is_some())
                {
                    raw.to_value(depth, budget.max_depth)
                } else {
                    Err("expected document")
                }
            }
            2 => {
                if raw.get_field("$doc_handle").is_some() {
                    let dk = raw.get_field("$doc_kind").and_then(RawJson::as_str);
                    if matches!(dk, None | Some("doc_text")) {
                        raw.to_value(depth, budget.max_depth)
                    } else {
                        Err("expected doc_text handle")
                    }
                } else if matches!(raw, RawJson::Text(_)) {
                    raw.to_value(depth, budget.max_depth)
                } else {
                    Err("expected doc_text")
                }
            }
            _ => Err("invalid document kind"),
        },
    }
}

/// Validates and normalizes a decoded runtime [`Value`] against a checked `WIR1` v5 [`TypeSpec`].
/// Rejects wrong types, extra/missing record fields, invalid scalars, unknown union variants,
/// non-finite numbers, and excessive nesting depth without panicking.
pub fn validate_value(
    val: &Value,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
) -> Result<Value, &'static str> {
    validate_value_with_types(val, ty, scalars, &[])
}

/// Table-aware variant of [`validate_value`] that resolves `WIR1` v9
/// [`TypeSpec::Ref`] entries against `type_table`.
pub fn validate_value_with_types(
    val: &Value,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<Value, &'static str> {
    validate_value_depth(val, ty, scalars, type_table, 0)
}

fn validate_value_depth(
    val: &Value,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
    depth: usize,
) -> Result<Value, &'static str> {
    if depth > MAX_JSON_DEPTH {
        return Err("schema validation depth exceeded");
    }
    let ty = resolve_type_ref(ty, type_table)?;
    match ty {
        TypeSpec::Ref(_) => unreachable!("resolve_type_ref resolves all Ref hops"),
        TypeSpec::Any => Ok(val.clone()),
        TypeSpec::Never => Err("value rejected by uninhabited type"),
        TypeSpec::Null => {
            if val.is_null() {
                Ok(Value::Null)
            } else {
                Err("expected null")
            }
        }
        TypeSpec::Bool => match val {
            Value::Bool(b) => Ok(Value::Bool(*b)),
            _ => Err("expected boolean"),
        },
        TypeSpec::Number => match val {
            Value::Num(n) if n.is_finite() => Ok(Value::Num(*n)),
            _ => Err("expected finite number"),
        },
        TypeSpec::Int => match val {
            Value::Num(n) if n.is_finite() && n.fract() == 0.0 => Ok(Value::Num(*n)),
            _ => Err("expected integer"),
        },
        TypeSpec::Text => match val {
            Value::Text(s) if s.len() <= MAX_STR_BYTES => Ok(Value::Text(s.clone())),
            _ => Err("expected text"),
        },
        TypeSpec::Scalar(name) => {
            let Some((_, spec)) = scalars.iter().find(|(k, _)| k == name) else {
                return Err("unknown scalar schema");
            };
            match (spec, val) {
                (ScalarSpec::Integer { .. }, Value::Num(n))
                    if n.is_finite()
                        && n.fract() == 0.0
                        && *n >= (i64::MIN as f64)
                        && *n <= (u64::MAX as f64) =>
                {
                    let formatted = format!("{}", *n as i128);
                    spec.normalize(&formatted)
                        .map(Value::Text)
                        .ok_or("scalar validation failed")
                }
                (_, Value::Text(s)) => spec
                    .normalize(s)
                    .map(Value::Text)
                    .ok_or("scalar validation failed"),
                (ScalarSpec::Integer { .. }, _) => Err("expected integer scalar"),
                _ => Err("expected scalar string"),
            }
        }
        TypeSpec::Option(inner) => {
            if val.is_null() {
                Ok(Value::Null)
            } else {
                validate_value_depth(val, inner, scalars, type_table, depth + 1)
            }
        }
        TypeSpec::List(elem) => {
            let Value::List(items) = val else {
                return Err("expected list");
            };
            if items.len() > MAX_LIST_ITEMS {
                return Err("list exceeds item limit");
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items.iter() {
                out.push(validate_value_depth(
                    item,
                    elem,
                    scalars,
                    type_table,
                    depth + 1,
                )?);
            }
            Ok(Value::list(out))
        }
        TypeSpec::Record(schema_fields) => {
            let Value::Record(actual) = val else {
                return Err("expected record");
            };
            if actual.len() != schema_fields.len() {
                return Err("record field count mismatch");
            }
            let mut out = Vec::with_capacity(schema_fields.len());
            for (fname, fty) in schema_fields {
                let Some((_, fval)) = actual.iter().find(|(k, _)| k == fname) else {
                    return Err("missing required record field");
                };
                out.push((
                    fname.clone(),
                    validate_value_depth(fval, fty, scalars, type_table, depth + 1)?,
                ));
            }
            Ok(Value::record(out))
        }
        TypeSpec::Patch(schema_fields) => {
            let Value::Record(actual) = val else {
                return Err("expected patch record");
            };
            if actual.len() > schema_fields.len() {
                return Err("patch contains unknown fields");
            }
            let mut out = Vec::with_capacity(actual.len());
            for (k, v) in actual.iter() {
                let Some((_, fty)) = schema_fields.iter().find(|(fname, _)| fname == k) else {
                    return Err("unknown patch field");
                };
                out.push((
                    k.clone(),
                    validate_value_depth(v, fty, scalars, type_table, depth + 1)?,
                ));
            }
            Ok(Value::record(out))
        }
        TypeSpec::Union(variants) => {
            let Value::Record(actual) = val else {
                return Err("expected tagged union");
            };
            if actual.len() != 2 {
                return Err("union must have exactly tag and value fields");
            }
            let Some(Value::Text(tag)) = val.get_field("tag") else {
                return Err("union missing string tag");
            };
            let Some(payload) = val.get_field("value") else {
                return Err("union missing value field");
            };
            let Some((_, payload_ty)) = variants.iter().find(|(vname, _)| vname == tag) else {
                return Err("unknown union variant");
            };
            let checked =
                validate_value_depth(payload, payload_ty, scalars, type_table, depth + 1)?;
            Ok(Value::variant(tag.clone(), checked))
        }
        TypeSpec::Document(kind) => match kind {
            0 | 1 => {
                if val.is_doc_handle() {
                    let dk = val.get_field("$doc_kind").and_then(Value::as_str);
                    if matches!(dk, Some("doc_text")) {
                        return Err("expected document handle, got doc_text");
                    }
                    Ok(val.clone())
                } else if matches!(val, Value::Record(_))
                    && (val.get_field("blocks").is_some() || val.get_field("version").is_some())
                {
                    Ok(val.clone())
                } else {
                    Err("expected document")
                }
            }
            2 => {
                if val.is_doc_handle() {
                    let dk = val.get_field("$doc_kind").and_then(Value::as_str);
                    if matches!(dk, None | Some("doc_text")) {
                        Ok(val.clone())
                    } else {
                        Err("expected doc_text handle")
                    }
                } else if matches!(val, Value::Text(_)) {
                    Ok(val.clone())
                } else {
                    Err("expected doc_text")
                }
            }
            _ => Err("invalid document kind"),
        },
    }
}

// ---------------------------------------------------------------------------
// Type Conversions (Tiers 1-3): exact zero-dependency decimal, IEEE-754 f64,
// calendar/timezone, radix, Unicode scalar, and schema-directed JSON helpers.
// ---------------------------------------------------------------------------

pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_SAFE_INT_I128: i128 = 9_007_199_254_740_991; // 2^53 - 1
pub const MAX_SAFE_INT_F64: f64 = 9_007_199_254_740_991.0;

const EPOCH_DAYS: i64 = 719_162;
const MIN_SECOND: i64 = -62_135_596_800; // 0001-01-01T00:00:00Z inclusive
const END_SECOND: i64 = 253_402_300_800; // 10000-01-01T00:00:00Z exclusive
const MIN_MS: i128 = -62_135_596_800_000;
const MAX_MS: i128 = 253_402_300_799_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundingMode {
    HalfEven,
    HalfUp,
    Down,
    Exact,
}

impl RoundingMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "half_even" => Some(Self::HalfEven),
            "half_up" => Some(Self::HalfUp),
            "down" => Some(Self::Down),
            "exact" => Some(Self::Exact),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemCmp {
    Zero,
    LessHalf,
    ExactHalf,
    GreaterHalf,
}

fn should_increment(q_is_odd: bool, rem: RemCmp, rounding: RoundingMode) -> Option<bool> {
    match rounding {
        RoundingMode::Exact => (rem == RemCmp::Zero).then_some(false),
        RoundingMode::Down => Some(false),
        RoundingMode::HalfUp => Some(matches!(rem, RemCmp::ExactHalf | RemCmp::GreaterHalf)),
        RoundingMode::HalfEven => {
            Some(rem == RemCmp::GreaterHalf || (rem == RemCmp::ExactHalf && q_is_odd))
        }
    }
}

/// Zero-dependency base-10^9 arbitrary-precision unsigned integer for exact
/// IEEE-754 `f64` <-> decimal rational arithmetic.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u32>, // little-endian base 1_000_000_000
}

impl BigUint {
    const BASE: u64 = 1_000_000_000;

    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn is_odd(&self) -> bool {
        self.limbs.first().copied().unwrap_or(0) & 1 == 1
    }

    fn from_u64(mut v: u64) -> Self {
        let mut limbs = Vec::new();
        while v > 0 {
            limbs.push((v % Self::BASE) as u32);
            v /= Self::BASE;
        }
        Self { limbs }
    }

    fn from_dec_digits(s: &str) -> Option<Self> {
        let trimmed = s.trim_start_matches('0');
        if trimmed.is_empty() {
            return Some(Self::zero());
        }
        let mut limbs = Vec::with_capacity(trimmed.len().div_ceil(9));
        let bytes = trimmed.as_bytes();
        let mut end = bytes.len();
        while end > 0 {
            let start = end.saturating_sub(9);
            let mut val = 0u32;
            for &b in &bytes[start..end] {
                if !b.is_ascii_digit() {
                    return None;
                }
                val = val * 10 + u32::from(b - b'0');
            }
            limbs.push(val);
            end = start;
        }
        let mut out = Self { limbs };
        out.trim();
        Some(out)
    }

    fn to_dec_string(&self) -> String {
        if self.limbs.is_empty() {
            return "0".to_owned();
        }
        let mut out = String::with_capacity(self.limbs.len() * 9);
        let top = *self.limbs.last().unwrap();
        push_u64(&mut out, u64::from(top));
        for &limb in self.limbs[..self.limbs.len() - 1].iter().rev() {
            let mut buf = [b'0'; 9];
            let mut x = limb;
            for i in (0..9).rev() {
                buf[i] = b'0' + (x % 10) as u8;
                x /= 10;
            }
            if let Ok(seg) = std::str::from_utf8(&buf) {
                out.push_str(seg);
            }
        }
        out
    }

    fn add_u32(&mut self, v: u32) {
        if v == 0 {
            return;
        }
        let mut carry = u64::from(v);
        for limb in &mut self.limbs {
            let sum = u64::from(*limb) + carry;
            if sum >= Self::BASE {
                *limb = (sum - Self::BASE) as u32;
                carry = 1;
            } else {
                *limb = sum as u32;
                carry = 0;
                break;
            }
        }
        if carry > 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn mul_small(&mut self, m: u64) {
        if self.is_zero() || m == 1 {
            return;
        }
        if m == 0 {
            self.limbs.clear();
            return;
        }
        let mut carry = 0u64;
        for limb in &mut self.limbs {
            let prod = u64::from(*limb) * m + carry;
            *limb = (prod % Self::BASE) as u32;
            carry = prod / Self::BASE;
        }
        while carry > 0 {
            self.limbs.push((carry % Self::BASE) as u32);
            carry /= Self::BASE;
        }
    }

    fn mul_pow2(&mut self, mut k: u32) {
        if self.is_zero() || k == 0 {
            return;
        }
        while k >= 30 {
            self.mul_small(1u64 << 30);
            k -= 30;
        }
        if k > 0 {
            self.mul_small(1u64 << k);
        }
    }

    fn mul_pow10(&mut self, k: u32) {
        if self.is_zero() || k == 0 {
            return;
        }
        let whole_limbs = (k / 9) as usize;
        let rem = k % 9;
        if rem > 0 {
            self.mul_small(10u64.pow(rem));
        }
        if whole_limbs > 0 {
            let mut shifted = vec![0u32; whole_limbs];
            shifted.extend_from_slice(&self.limbs);
            self.limbs = shifted;
        }
    }

    /// Divides `self` in place by `d` (requiring `1 <= d <= 1 << 30`) and returns the remainder.
    fn div_small(&mut self, d: u64) -> u64 {
        let mut rem = 0u64;
        for limb in self.limbs.iter_mut().rev() {
            let cur = rem * Self::BASE + u64::from(*limb);
            *limb = (cur / d) as u32;
            rem = cur % d;
        }
        self.trim();
        rem
    }

    /// Exact division by `2^k` returning `(floor(self / 2^k), remainder_vs_half)`.
    fn div_rem_pow2(&self, k: u32) -> (Self, RemCmp) {
        if k == 0 || self.is_zero() {
            return (self.clone(), RemCmp::Zero);
        }
        let mut q = self.clone();
        let mut lower_nonzero = false;
        let mut rem_bits = k - 1;
        while rem_bits >= 30 {
            if q.div_small(1u64 << 30) != 0 {
                lower_nonzero = true;
            }
            rem_bits -= 30;
        }
        if rem_bits > 0 && q.div_small(1u64 << rem_bits) != 0 {
            lower_nonzero = true;
        }
        let half_bit = q.div_small(2) != 0;
        let cmp = match (half_bit, lower_nonzero) {
            (false, false) => RemCmp::Zero,
            (false, true) => RemCmp::LessHalf,
            (true, false) => RemCmp::ExactHalf,
            (true, true) => RemCmp::GreaterHalf,
        };
        (q, cmp)
    }
}

/// Decomposes a finite `f64` into `(negative, mantissa, exp2)` with
/// `value = (-1)^negative * mantissa * 2^exp2`. Normalizes `±0.0` to `(false, 0, 0)`.
fn decompose_f64(n: f64) -> Option<(bool, u64, i32)> {
    if !n.is_finite() {
        return None;
    }
    if n == 0.0 {
        return Some((false, 0, 0));
    }
    let bits = n.to_bits();
    let negative = (bits >> 63) != 0;
    let raw_exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mantissa, exp2) = if raw_exp == 0 {
        (frac, -1074)
    } else {
        ((1u64 << 52) | frac, raw_exp - 1075)
    };
    Some((negative, mantissa, exp2))
}

/// Rounds a finite `f64` to exact `scale` fractional decimal digits under `rounding`.
/// Returns `(negative, unscaled_integer_digits)` with `negative == false` for zero.
pub fn round_f64_to_decimal_digits(
    n: f64,
    scale: usize,
    rounding: RoundingMode,
) -> Option<(bool, String)> {
    let (negative, mantissa, exp2) = decompose_f64(n)?;
    if mantissa == 0 {
        return Some((false, "0".to_owned()));
    }
    let scale_u32 = u32::try_from(scale).ok()?;
    let mut num = BigUint::from_u64(mantissa);
    let (mut q, rem) = if exp2 >= 0 {
        num.mul_pow2(exp2 as u32);
        num.mul_pow10(scale_u32);
        (num, RemCmp::Zero)
    } else {
        num.mul_pow10(scale_u32);
        num.div_rem_pow2((-exp2) as u32)
    };
    let inc = should_increment(q.is_odd(), rem, rounding)?;
    if inc {
        q.add_u32(1);
    }
    let is_zero = q.is_zero();
    Some((negative && !is_zero, q.to_dec_string()))
}

pub fn format_scaled_digits(neg: bool, mag_digits: &str, scale: usize) -> String {
    let trimmed = mag_digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return if scale == 0 {
            "0".to_owned()
        } else {
            format!("0.{}", "0".repeat(scale))
        };
    }
    let sign = if neg { "-" } else { "" };
    if scale == 0 {
        format!("{sign}{trimmed}")
    } else if trimmed.len() <= scale {
        format!("{sign}0.{}{trimmed}", "0".repeat(scale - trimmed.len()))
    } else {
        let split = trimmed.len() - scale;
        format!("{sign}{}.{}", &trimmed[..split], &trimmed[split..])
    }
}

fn classify_decimal_discarded(discarded: &str) -> RemCmp {
    let bytes = discarded.as_bytes();
    if bytes.is_empty() || bytes.iter().all(|&b| b == b'0') {
        return RemCmp::Zero;
    }
    let first = bytes[0];
    if first < b'5' {
        RemCmp::LessHalf
    } else if first > b'5' || bytes[1..].iter().any(|&b| b != b'0') {
        RemCmp::GreaterHalf
    } else {
        RemCmp::ExactHalf
    }
}

fn increment_decimal_digits(digits: &str) -> String {
    let mut buf = digits.as_bytes().to_vec();
    let mut carry = true;
    for b in buf.iter_mut().rev() {
        if *b == b'9' {
            *b = b'0';
        } else {
            *b += 1;
            carry = false;
            break;
        }
    }
    if carry {
        buf.insert(0, b'1');
    }
    String::from_utf8(buf).unwrap_or_else(|_| "0".to_owned())
}

/// Rescales exact decimal `(neg, whole, frac)` to `target_scale` under `rounding`.
/// Returns `(neg, unscaled_integer_digits)` with `neg == false` for zero.
fn rescale_decimal_digits(
    neg: bool,
    whole: &str,
    frac: &str,
    target_scale: usize,
    rounding: RoundingMode,
) -> Option<(bool, String)> {
    let src_scale = frac.len();
    let mut combined = String::with_capacity(whole.len() + frac.len());
    combined.push_str(whole);
    combined.push_str(frac);
    let trimmed = combined.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some((false, "0".to_owned()));
    }
    if target_scale >= src_scale {
        let mut mag = String::with_capacity(trimmed.len() + (target_scale - src_scale));
        mag.push_str(trimmed);
        for _ in 0..(target_scale - src_scale) {
            mag.push('0');
        }
        return Some((neg, mag));
    }
    let drop = src_scale - target_scale;
    let (kept, rem) = if drop > trimmed.len() {
        ("0", RemCmp::LessHalf)
    } else if drop == trimmed.len() {
        ("0", classify_decimal_discarded(trimmed))
    } else {
        let split = trimmed.len() - drop;
        (
            &trimmed[..split],
            classify_decimal_discarded(&trimmed[split..]),
        )
    };
    let q_is_odd = kept.as_bytes().last().copied().unwrap_or(b'0') & 1 == 1;
    let inc = should_increment(q_is_odd, rem, rounding)?;
    let out = if inc {
        increment_decimal_digits(kept)
    } else {
        kept.to_owned()
    };
    let is_zero = out.bytes().all(|b| b == b'0');
    Some((neg && !is_zero, if is_zero { "0".to_owned() } else { out }))
}

/// Parses a canonical decimal or integer string into `(neg, whole, frac)`.
fn split_canonical_decimal(s: &str) -> Option<(bool, &str, &str)> {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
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
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || (whole.len() > 1 && whole.starts_with('0'))
    {
        return None;
    }
    Some((neg, whole, frac))
}

fn int_bounds(bits: u8, signed: bool) -> Option<(i128, i128)> {
    match (bits, signed) {
        (8, true) => Some((i128::from(i8::MIN), i128::from(i8::MAX))),
        (8, false) => Some((0, i128::from(u8::MAX))),
        (16, true) => Some((i128::from(i16::MIN), i128::from(i16::MAX))),
        (16, false) => Some((0, i128::from(u16::MAX))),
        (32, true) => Some((i128::from(i32::MIN), i128::from(i32::MAX))),
        (32, false) => Some((0, i128::from(u32::MAX))),
        (64, true) => Some((i128::from(i64::MIN), i128::from(i64::MAX))),
        (64, false) => Some((0, i128::from(u64::MAX))),
        _ => None,
    }
}

/// Strict finite JSON number syntax: `-?(0|[1-9][0-9]*)(.[0-9]+)?([eE][+-]?[0-9]+)?`.
pub fn parse_json_number(s: &str) -> Option<f64> {
    if s.is_empty() || s.len() > MAX_TEXT_BYTES {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            i += 1;
            while matches!(bytes.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
        }
        _ => return None,
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return None;
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if !matches!(bytes.get(i), Some(b'0'..=b'9')) {
            return None;
        }
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            i += 1;
        }
    }
    if i != bytes.len() {
        return None;
    }
    let n: f64 = s.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    Some(if n == 0.0 { 0.0 } else { n })
}

/// Exact integer/decimal string to `f64` check (`$exact_number`).
pub fn exact_number_from_str(s: &str) -> Option<f64> {
    if !s.contains('.') {
        let n = parse_exact_integer(s)?;
        if (-MAX_SAFE_INT_I128..=MAX_SAFE_INT_I128).contains(&n) {
            return Some(if n == 0 { 0.0 } else { n as f64 });
        }
        return None;
    }
    let (neg, whole, frac) = split_canonical_decimal(s)?;
    let trimmed_frac = frac.trim_end_matches('0');
    if trimmed_frac.is_empty() {
        let whole_signed = if neg {
            format!("-{whole}")
        } else {
            whole.to_owned()
        };
        let int_val = parse_exact_integer(&whole_signed)?;
        return (-MAX_SAFE_INT_I128..=MAX_SAFE_INT_I128)
            .contains(&int_val)
            .then_some(if int_val == 0 { 0.0 } else { int_val as f64 });
    }
    let n: f64 = s.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    let n = if n == 0.0 { 0.0 } else { n };
    let mut combined = String::with_capacity(whole.len() + trimmed_frac.len());
    combined.push_str(whole);
    combined.push_str(trimmed_frac);
    let dec_int = BigUint::from_dec_digits(&combined)?;
    if dec_int.is_zero() {
        return (n == 0.0).then_some(0.0);
    }
    // Smallest positive f64 is 2^-1074 which has 1074 fractional decimal digits.
    if trimmed_frac.len() > 1074 {
        return None;
    }
    let (f_neg, mantissa, exp2) = decompose_f64(n)?;
    if mantissa == 0 || f_neg != neg {
        return None;
    }
    let scale = trimmed_frac.len() as u32;
    let mut lhs = BigUint::from_u64(mantissa);
    let mut rhs = dec_int;
    if exp2 >= 0 {
        lhs.mul_pow2(exp2 as u32);
        lhs.mul_pow10(scale);
    } else {
        lhs.mul_pow10(scale);
        rhs.mul_pow2((-exp2) as u32);
    }
    (lhs == rhs).then_some(n)
}

pub fn int_from_number(n: f64, bits: u8, signed: bool) -> Option<String> {
    if !n.is_finite() || n.fract() != 0.0 {
        return None;
    }
    if n.abs() > MAX_SAFE_INT_F64 {
        return None;
    }
    let (min, max) = int_bounds(bits, signed)?;
    let i = if n == 0.0 { 0i128 } else { n as i128 };
    (i >= min && i <= max).then(|| i.to_string())
}

pub fn int_to_decimal(s: &str, precision: u16, scale: u16) -> Option<String> {
    let (neg, whole, frac) = split_canonical_decimal(s)?;
    if !frac.is_empty() {
        return None;
    }
    let is_zero = whole == "0";
    let scale_usize = usize::from(scale);
    if !is_zero && whole.len() + scale_usize > usize::from(precision) {
        return None;
    }
    let sign = if neg && !is_zero { "-" } else { "" };
    if scale_usize == 0 {
        Some(format!("{sign}{whole}"))
    } else {
        Some(format!("{sign}{whole}.{}", "0".repeat(scale_usize)))
    }
}

pub fn widen_decimal(s: &str, precision: u16, scale: u16) -> Option<String> {
    let (neg, whole, frac) = split_canonical_decimal(s)?;
    let target_scale = usize::from(scale);
    if frac.len() > target_scale {
        return None;
    }
    let mut padded_frac = String::with_capacity(target_scale);
    padded_frac.push_str(frac);
    for _ in 0..(target_scale - frac.len()) {
        padded_frac.push('0');
    }
    let sig_digits = format!("{whole}{padded_frac}");
    let trimmed = sig_digits.trim_start_matches('0');
    if trimmed.len() > usize::from(precision) {
        return None;
    }
    let is_zero = trimmed.is_empty();
    let sign = if neg && !is_zero { "-" } else { "" };
    if target_scale == 0 {
        Some(format!("{sign}{whole}"))
    } else {
        Some(format!("{sign}{whole}.{padded_frac}"))
    }
}

pub fn dec_from_number(
    n: f64,
    rounding: RoundingMode,
    precision: u16,
    scale: u16,
) -> Option<String> {
    let scale_usize = usize::from(scale);
    let (neg, mag) = round_f64_to_decimal_digits(n, scale_usize, rounding)?;
    if mag.trim_start_matches('0').len() > usize::from(precision) {
        return None;
    }
    Some(format_scaled_digits(neg, &mag, scale_usize))
}

pub fn dec_rescale(d: &str, rounding: RoundingMode, precision: u16, scale: u16) -> Option<String> {
    let (neg, whole, frac) = split_canonical_decimal(d)?;
    let scale_usize = usize::from(scale);
    let (out_neg, mag) = rescale_decimal_digits(neg, whole, frac, scale_usize, rounding)?;
    if mag.trim_start_matches('0').len() > usize::from(precision) {
        return None;
    }
    Some(format_scaled_digits(out_neg, &mag, scale_usize))
}

pub fn int_from_dec(d: &str, rounding: RoundingMode, bits: u8, signed: bool) -> Option<String> {
    let (neg, whole, frac) = split_canonical_decimal(d)?;
    let (out_neg, mag) = rescale_decimal_digits(neg, whole, frac, 0, rounding)?;
    let s = if out_neg { format!("-{mag}") } else { mag };
    let n = parse_exact_integer(&s)?;
    let (min, max) = int_bounds(bits, signed)?;
    (n >= min && n <= max).then(|| n.to_string())
}

fn trim_ascii_ws(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

pub fn parse_int_lenient(s: &str, bits: u8, signed: bool) -> Option<String> {
    if s.len() > MAX_TEXT_BYTES {
        return None;
    }
    let t = trim_ascii_ws(s);
    let (neg, digits) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let trimmed = digits.trim_start_matches('0');
    let canonical = if trimmed.is_empty() {
        "0".to_owned()
    } else if neg {
        format!("-{trimmed}")
    } else {
        trimmed.to_owned()
    };
    let n = parse_exact_integer(&canonical)?;
    let (min, max) = int_bounds(bits, signed)?;
    (n >= min && n <= max).then(|| n.to_string())
}

fn split_lenient_decimal(s: &str) -> Option<(bool, &str, &str)> {
    if s.len() > MAX_TEXT_BYTES {
        return None;
    }
    let t = trim_ascii_ws(s);
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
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
    let whole_trimmed = whole.trim_start_matches('0');
    let whole_norm = if whole_trimmed.is_empty() {
        "0"
    } else {
        whole_trimmed
    };
    Some((neg, whole_norm, frac))
}

pub fn parse_dec_lenient(s: &str, precision: u16, scale: u16) -> Option<String> {
    let (neg, whole, frac) = split_lenient_decimal(s)?;
    let target_scale = usize::from(scale);
    if frac.len() > target_scale {
        return None;
    }
    let mut padded_frac = String::with_capacity(target_scale);
    padded_frac.push_str(frac);
    for _ in 0..(target_scale - frac.len()) {
        padded_frac.push('0');
    }
    let sig = format!("{whole}{padded_frac}");
    let trimmed = sig.trim_start_matches('0');
    if trimmed.len() > usize::from(precision) {
        return None;
    }
    let is_zero = trimmed.is_empty();
    let sign = if neg && !is_zero { "-" } else { "" };
    if target_scale == 0 {
        Some(format!("{sign}{whole}"))
    } else {
        Some(format!("{sign}{whole}.{padded_frac}"))
    }
}

pub fn parse_dec_rounded(
    s: &str,
    rounding: RoundingMode,
    precision: u16,
    scale: u16,
) -> Option<String> {
    let (neg, whole, frac) = split_lenient_decimal(s)?;
    let target_scale = usize::from(scale);
    let (out_neg, mag) = rescale_decimal_digits(neg, whole, frac, target_scale, rounding)?;
    if mag.trim_start_matches('0').len() > usize::from(precision) {
        return None;
    }
    Some(format_scaled_digits(out_neg, &mag, target_scale))
}

pub fn number_to_fixed(n: f64, digits: f64) -> Option<String> {
    if !n.is_finite()
        || !digits.is_finite()
        || digits.fract() != 0.0
        || !(0.0..=20.0).contains(&digits)
    {
        return None;
    }
    let scale = digits as usize;
    let (neg, mag) = round_f64_to_decimal_digits(n, scale, RoundingMode::HalfEven)?;
    let out = format_scaled_digits(neg, &mag, scale);
    (out.len() <= MAX_TEXT_BYTES).then_some(out)
}

pub fn before_year(y: i64) -> i64 {
    let n = y - 1;
    365 * n + n / 4 - n / 100 + n / 400
}

pub fn date_to_ymd(s: &str) -> Option<(i64, i64, i64)> {
    if !validate_date(s) {
        return None;
    }
    let y = s[..4].parse::<i64>().ok()?;
    let m = s[5..7].parse::<i64>().ok()?;
    let d = s[8..10].parse::<i64>().ok()?;
    Some((y, m, d))
}

pub fn ymd_to_ordinal(y: i64, m: i64, d: i64) -> i64 {
    before_year(y) + (1..m).map(|mo| month_days(y, mo)).sum::<i64>() + d - 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilDateTime {
    pub ordinal: i64,
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

pub fn civil_from_unix_seconds(seconds: i64) -> Option<CivilDateTime> {
    if !(MIN_SECOND..END_SECOND).contains(&seconds) {
        return None;
    }
    let ordinal = seconds.div_euclid(86_400) + EPOCH_DAYS;
    let mut low = 1i64;
    let mut high = 10_000i64;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if before_year(mid) <= ordinal {
            low = mid;
        } else {
            high = mid;
        }
    }
    let mut day = ordinal - before_year(low);
    let mut month = 1i64;
    while day >= month_days(low, month) {
        day -= month_days(low, month);
        month += 1;
    }
    let time = seconds.rem_euclid(86_400);
    Some(CivilDateTime {
        ordinal,
        year: low,
        month,
        day: day + 1,
        hour: time / 3600,
        minute: (time / 60) % 60,
        second: time % 60,
    })
}

/// Parses a canonical UTC instant `YYYY-MM-DDTHH:MM:SS(.frac)?Z` into `(unix_seconds, millis_0_to_999)`.
pub fn parse_instant_parts(s: &str) -> Option<(i64, i64)> {
    let norm = normalize_instant(s)?;
    let (y, m, d) = date_to_ymd(&norm[..10])?;
    let h: i64 = norm[11..13].parse().ok()?;
    let min: i64 = norm[14..16].parse().ok()?;
    let sec: i64 = norm[17..19].parse().ok()?;
    let ordinal = ymd_to_ordinal(y, m, d);
    let seconds = (ordinal - EPOCH_DAYS) * 86_400 + h * 3600 + min * 60 + sec;
    let tail = norm[19..].strip_suffix('Z')?;
    let ms = if tail.is_empty() {
        0
    } else {
        let frac = tail.strip_prefix('.')?;
        let take = frac.len().min(3);
        let raw: i64 = frac[..take].parse().ok()?;
        raw * 10i64.pow((3 - take) as u32)
    };
    Some((seconds, ms))
}

pub fn instant_to_epoch_ms(s: &str) -> Option<f64> {
    let (seconds, ms) = parse_instant_parts(s)?;
    let total = i128::from(seconds) * 1000 + i128::from(ms);
    Some(if total == 0 { 0.0 } else { total as f64 })
}

pub fn epoch_ms_to_instant(ms: i128) -> Option<String> {
    if !(MIN_MS..=MAX_MS).contains(&ms) {
        return None;
    }
    let seconds = ms.div_euclid(1000) as i64;
    let millis = ms.rem_euclid(1000) as i64;
    let dt = civil_from_unix_seconds(seconds)?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second, millis
    ))
}

pub fn date_parts_from_str(d: &str) -> Option<(i64, i64, i64, i64)> {
    let (y, m, day) = date_to_ymd(d)?;
    let ordinal = ymd_to_ordinal(y, m, day);
    let weekday = ordinal.rem_euclid(7) + 1; // 1 = Monday .. 7 = Sunday
    Some((y, m, day, weekday))
}

pub fn date_from_ymd_f64(y: f64, m: f64, d: f64) -> Option<String> {
    if !y.is_finite()
        || !m.is_finite()
        || !d.is_finite()
        || y.fract() != 0.0
        || m.fract() != 0.0
        || d.fract() != 0.0
    {
        return None;
    }
    if !(1.0..=9999.0).contains(&y) || !(1.0..=12.0).contains(&m) {
        return None;
    }
    let yi = y as i64;
    let mi = m as i64;
    let max_d = month_days(yi, mi);
    if d < 1.0 || d > max_d as f64 {
        return None;
    }
    Some(format!("{yi:04}-{mi:02}-{:02}", d as i64))
}

/// Fixed offset lookup matching `src/values/formatting/calendar.rs` (`"utc"` and `[+-]HH:MM` only).
pub fn fixed_zone_offset(zone: &str) -> Option<i32> {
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

pub fn zone_offset_at_utc(zone: &str, utc_sec: i64, tables: &[ZoneTable]) -> Option<i32> {
    if let Some(off) = fixed_zone_offset(zone) {
        return Some(off);
    }
    let zt = tables.iter().find(|t| t.name == zone)?;
    if utc_sec < zt.start_utc || utc_sec >= zt.end_utc {
        return None;
    }
    let idx = zt.transitions.partition_point(|t| t.at <= utc_sec);
    Some(if idx == 0 {
        zt.initial_offset
    } else {
        zt.transitions[idx - 1].offset
    })
}

pub fn date_in_zone(ts: &str, zone: &str, tables: &[ZoneTable]) -> Option<String> {
    let (utc_sec, _) = parse_instant_parts(ts)?;
    let offset = zone_offset_at_utc(zone, utc_sec, tables)?;
    let dt = civil_from_unix_seconds(utc_sec.checked_add(i64::from(offset))?)?;
    Some(format!("{:04}-{:02}-{:02}", dt.year, dt.month, dt.day))
}

/// Resolves local midnight `YYYY-MM-DD 00:00:00` in `zone` to canonical UTC instant.
/// Returns `None` on DST spring-forward gap or out-of-range IANA table window;
/// chooses earlier UTC instant on fall-back overlap.
pub fn instant_in_zone(d: &str, zone: &str, tables: &[ZoneTable]) -> Option<String> {
    let (y, m, day) = date_to_ymd(d)?;
    let local_sec = (ymd_to_ordinal(y, m, day) - EPOCH_DAYS) * 86_400;
    let utc_sec = if let Some(off) = fixed_zone_offset(zone) {
        local_sec.checked_sub(i64::from(off))?
    } else {
        let zt = tables.iter().find(|t| t.name == zone)?;
        let u_min = local_sec.saturating_sub(86_400);
        let u_max = local_sec.saturating_add(86_400);
        let start_idx = zt.transitions.partition_point(|t| t.at <= u_min);
        let mut found = None;
        for j in start_idx..=zt.transitions.len() {
            let start = if j == 0 {
                zt.start_utc
            } else {
                zt.transitions[j - 1].at
            };
            if start > u_max {
                break;
            }
            let end = if j < zt.transitions.len() {
                zt.transitions[j].at
            } else {
                zt.end_utc
            };
            let off = if j == 0 {
                zt.initial_offset
            } else {
                zt.transitions[j - 1].offset
            };
            let candidate = local_sec.checked_sub(i64::from(off))?;
            if candidate >= start
                && candidate < end
                && candidate >= zt.start_utc
                && candidate < zt.end_utc
            {
                found = Some(candidate);
                break;
            }
        }
        found?
    };
    let dt = civil_from_unix_seconds(utc_sec)?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
    ))
}

pub fn parse_radix_int(s: &str, radix_num: f64, bits: u8, signed: bool) -> Option<String> {
    if s.is_empty() || s.len() > MAX_TEXT_BYTES {
        return None;
    }
    if !radix_num.is_finite() || radix_num.fract() != 0.0 {
        return None;
    }
    let radix = match radix_num as i64 {
        2 => 2u128,
        8 => 8u128,
        10 => 10u128,
        16 => 16u128,
        _ => return None,
    };
    let (neg, digits) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut mag: u128 = 0;
    for b in digits.bytes() {
        let d: u128 = match b {
            b'0'..=b'9' => u128::from(b - b'0'),
            b'a'..=b'f' => u128::from(b - b'a' + 10),
            b'A'..=b'F' => u128::from(b - b'A' + 10),
            _ => return None,
        };
        if d >= radix {
            return None;
        }
        mag = mag.checked_mul(radix)?.checked_add(d)?;
    }
    let val: i128 = if neg {
        if mag == 0 {
            0
        } else if mag <= (i128::MAX as u128) + 1 {
            (mag.wrapping_neg()) as i128
        } else {
            return None;
        }
    } else if mag <= i128::MAX as u128 {
        mag as i128
    } else {
        return None;
    };
    let (min, max) = int_bounds(bits, signed)?;
    (val >= min && val <= max).then(|| val.to_string())
}

pub fn format_radix_int(val: i128, radix_num: f64) -> Option<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    if !radix_num.is_finite() || radix_num.fract() != 0.0 {
        return None;
    }
    let radix = match radix_num as i64 {
        2 => 2u128,
        8 => 8u128,
        10 => 10u128,
        16 => 16u128,
        _ => return None,
    };
    if val == 0 {
        return Some("0".to_owned());
    }
    let neg = val < 0;
    let mut mag = val.unsigned_abs();
    let mut rev = Vec::with_capacity(65);
    while mag > 0 {
        rev.push(DIGITS[(mag % radix) as usize]);
        mag /= radix;
    }
    if neg {
        rev.push(b'-');
    }
    rev.reverse();
    let out = String::from_utf8(rev).ok()?;
    (out.len() <= MAX_TEXT_BYTES).then_some(out)
}

/// Schema-directed wire-JSON serialization matching `src/values/wire.rs`
/// (including raw unquoted integer JSON tokens for `ScalarSpec::Integer`),
/// always enforcing wire conversion depth (32), node (20,000), list (1,000),
/// plain text (4,096B), and byte (2,000,000B) budgets without ever panicking.
pub fn encode_typed_json_wire(
    val: &Value,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
) -> Result<String, &'static str> {
    let budget = JsonBudget::wire_conversion();
    let mut out = String::new();
    let mut typed_nodes = 0usize;
    let mut json_nodes = 0usize;
    encode_typed_json_depth(
        ValueProfile::Bounded,
        budget,
        val,
        ty,
        scalars,
        type_table,
        0,
        0,
        &mut typed_nodes,
        &mut json_nodes,
        &mut out,
    )?;
    if out.len() > budget.max_bytes {
        return Err("json exceeds size limit");
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn encode_typed_json_depth(
    profile: ValueProfile,
    budget: JsonBudget,
    val: &Value,
    ty: &TypeSpec,
    scalars: &[(String, ScalarSpec)],
    type_table: &[TypeSpec],
    typed_depth: usize,
    json_depth: usize,
    typed_nodes: &mut usize,
    json_nodes: &mut usize,
    out: &mut String,
) -> Result<(), &'static str> {
    if typed_depth > budget.max_depth {
        return Err("json depth exceeded");
    }
    *typed_nodes += 1;
    if *typed_nodes > budget.max_nodes {
        return Err("json node limit exceeded");
    }
    if out.len() > budget.max_bytes {
        return Err("json exceeds size limit");
    }
    let ty = resolve_type_ref(ty, type_table)?;
    // Option wrappers consume typed-value depth/nodes on Some(v), while serialized JSON
    // only emits a node when null (matching parse_raw_json_budget + validate_raw_json_depth
    // and Classic JS convTyped + convWireEncode).
    if let TypeSpec::Option(inner) = ty {
        if val.is_null() {
            if json_depth > budget.max_depth {
                return Err("json depth exceeded");
            }
            *json_nodes += 1;
            if *json_nodes > budget.max_nodes {
                return Err("json node limit exceeded");
            }
            out.push_str("null");
            return Ok(());
        }
        return encode_typed_json_depth(
            profile,
            budget,
            val,
            inner,
            scalars,
            type_table,
            typed_depth + 1,
            json_depth,
            typed_nodes,
            json_nodes,
            out,
        );
    }
    if matches!(ty, TypeSpec::Any) {
        return encode_any_json_depth(budget, val, json_depth, json_nodes, out);
    }
    if json_depth > budget.max_depth {
        return Err("json depth exceeded");
    }
    *json_nodes += 1;
    if *json_nodes > budget.max_nodes {
        return Err("json node limit exceeded");
    }
    match ty {
        TypeSpec::Ref(_) | TypeSpec::Option(_) | TypeSpec::Any => {
            unreachable!("handled before serialized JSON node dispatch")
        }
        TypeSpec::Never => Err("value rejected by uninhabited type"),
        TypeSpec::Null => {
            if val.is_null() {
                out.push_str("null");
                Ok(())
            } else {
                Err("expected null")
            }
        }
        TypeSpec::Bool => match val {
            Value::Bool(true) => {
                out.push_str("true");
                Ok(())
            }
            Value::Bool(false) => {
                out.push_str("false");
                Ok(())
            }
            _ => Err("expected boolean"),
        },
        TypeSpec::Number => match val {
            Value::Num(n) if n.is_finite() => {
                out.push_str(&format_js_number(if *n == 0.0 { 0.0 } else { *n }));
                Ok(())
            }
            _ => Err("expected finite number"),
        },
        TypeSpec::Int => match val {
            Value::Num(n) if n.is_finite() && n.fract() == 0.0 => {
                out.push_str(&format_js_number(if *n == 0.0 { 0.0 } else { *n }));
                Ok(())
            }
            _ => Err("expected integer"),
        },
        TypeSpec::Text => match val {
            Value::Text(s) if s.len() <= budget.max_text_bytes => {
                write_json_str(out, s);
                Ok(())
            }
            _ => Err("expected text"),
        },
        TypeSpec::Scalar(name) => {
            let Some((_, spec)) = scalars.iter().find(|(k, _)| k == name) else {
                return Err("unknown scalar schema");
            };
            match (spec, val) {
                (ScalarSpec::Integer { .. }, Value::Text(s)) => {
                    let norm = spec
                        .normalize_for(s, profile)
                        .ok_or("scalar validation failed")?;
                    out.push_str(&norm);
                    Ok(())
                }
                (ScalarSpec::Integer { .. }, Value::Num(n))
                    if n.is_finite() && n.fract() == 0.0 && n.abs() <= MAX_SAFE_INT_F64 =>
                {
                    let formatted = if *n == 0.0 {
                        "0".to_owned()
                    } else {
                        (*n as i128).to_string()
                    };
                    let norm = spec
                        .normalize_for(&formatted, profile)
                        .ok_or("scalar validation failed")?;
                    out.push_str(&norm);
                    Ok(())
                }
                (_, Value::Text(s)) => {
                    let norm = spec
                        .normalize_for(s, profile)
                        .ok_or("scalar validation failed")?;
                    write_json_str(out, &norm);
                    Ok(())
                }
                _ => Err("scalar representation mismatch"),
            }
        }
        TypeSpec::List(elem) => {
            let Value::List(items) = val else {
                return Err("expected list");
            };
            if items.len() > budget.max_list_items {
                return Err("list exceeds item limit");
            }
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                encode_typed_json_depth(
                    profile,
                    budget,
                    item,
                    elem,
                    scalars,
                    type_table,
                    typed_depth + 1,
                    json_depth + 1,
                    typed_nodes,
                    json_nodes,
                    out,
                )?;
            }
            out.push(']');
            Ok(())
        }
        TypeSpec::Record(schema_fields) => {
            let Value::Record(actual) = val else {
                return Err("expected record");
            };
            if actual.len() != schema_fields.len() {
                return Err("record field count mismatch");
            }
            out.push('{');
            for (idx, (fname, fty)) in schema_fields.iter().enumerate() {
                let Some((_, fval)) = actual.iter().find(|(k, _)| k == fname) else {
                    return Err("missing required record field");
                };
                if idx > 0 {
                    out.push(',');
                }
                write_json_str(out, fname);
                out.push(':');
                encode_typed_json_depth(
                    profile,
                    budget,
                    fval,
                    fty,
                    scalars,
                    type_table,
                    typed_depth + 1,
                    json_depth + 1,
                    typed_nodes,
                    json_nodes,
                    out,
                )?;
            }
            out.push('}');
            Ok(())
        }
        TypeSpec::Patch(schema_fields) => {
            let Value::Record(actual) = val else {
                return Err("expected patch record");
            };
            if actual.len() > schema_fields.len() {
                return Err("patch contains unknown fields");
            }
            for (k, _) in actual.iter() {
                if !schema_fields.iter().any(|(fname, _)| fname == k) {
                    return Err("unknown patch field");
                }
            }
            out.push('{');
            let mut emitted = 0usize;
            for (fname, fty) in schema_fields {
                if let Some((_, v)) = actual.iter().find(|(k, _)| k == fname) {
                    if emitted > 0 {
                        out.push(',');
                    }
                    emitted += 1;
                    write_json_str(out, fname);
                    out.push(':');
                    encode_typed_json_depth(
                        profile,
                        budget,
                        v,
                        fty,
                        scalars,
                        type_table,
                        typed_depth + 1,
                        json_depth + 1,
                        typed_nodes,
                        json_nodes,
                        out,
                    )?;
                }
            }
            if emitted != actual.len() {
                return Err("duplicate patch field");
            }
            out.push('}');
            Ok(())
        }
        TypeSpec::Union(variants) => {
            let Value::Record(actual) = val else {
                return Err("expected tagged union");
            };
            if actual.len() != 2 {
                return Err("union must have exactly tag and value fields");
            }
            let Some(Value::Text(tag)) = val.get_field("tag") else {
                return Err("union missing string tag");
            };
            let Some(payload) = val.get_field("value") else {
                return Err("union missing value field");
            };
            let Some((_, payload_ty)) = variants.iter().find(|(vname, _)| vname == tag) else {
                return Err("unknown union variant");
            };
            // Charge the serialized JSON `"tag"` string node on the JSON budget only so
            // typed-value wrappers (e.g. Option) and JSON tags are accounted separately,
            // matching decode and Classic JS.
            if json_depth + 1 > budget.max_depth {
                return Err("json depth exceeded");
            }
            *json_nodes += 1;
            if *json_nodes > budget.max_nodes {
                return Err("json node limit exceeded");
            }
            out.push_str("{\"tag\":");
            write_json_str(out, tag);
            out.push_str(",\"value\":");
            encode_typed_json_depth(
                profile,
                budget,
                payload,
                payload_ty,
                scalars,
                type_table,
                typed_depth + 1,
                json_depth + 1,
                typed_nodes,
                json_nodes,
                out,
            )?;
            out.push('}');
            Ok(())
        }
        TypeSpec::Document(_) => Err("document is not json-encodable"),
    }
}

fn encode_any_json_depth(
    budget: JsonBudget,
    val: &Value,
    depth: usize,
    nodes: &mut usize,
    out: &mut String,
) -> Result<(), &'static str> {
    if depth > budget.max_depth {
        return Err("json depth exceeded");
    }
    if out.len() > budget.max_bytes {
        return Err("json exceeds size limit");
    }
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            if !n.is_finite() {
                return Err("non-finite number");
            }
            out.push_str(&format_js_number(if *n == 0.0 { 0.0 } else { *n }));
        }
        Value::Text(s) => {
            if s.len() > budget.max_text_bytes {
                return Err("json string too large");
            }
            write_json_str(out, s);
        }
        Value::List(items) => {
            if items.len() > budget.max_list_items {
                return Err("list exceeds item limit");
            }
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                *nodes += 1;
                if *nodes > budget.max_nodes {
                    return Err("json node limit exceeded");
                }
                if idx > 0 {
                    out.push(',');
                }
                encode_any_json_depth(budget, item, depth + 1, nodes, out)?;
            }
            out.push(']');
        }
        Value::Record(fields) => {
            if fields.len() > budget.max_record_fields {
                return Err("record exceeds field limit");
            }
            out.push('{');
            for (idx, (k, v)) in fields.iter().enumerate() {
                *nodes += 1;
                if *nodes > budget.max_nodes {
                    return Err("json node limit exceeded");
                }
                if idx > 0 {
                    out.push(',');
                }
                write_json_str(out, k);
                out.push(':');
                encode_any_json_depth(budget, v, depth + 1, nodes, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::ir_bin::TypeSpec;

    #[test]
    fn complete_values_keep_the_last_item_and_validate_it() {
        let count = MAX_JSON_NODES + 1;
        let values = vec!["1"; count].join(",");
        let json = format!("[{values}]");
        let ty = TypeSpec::List(Box::new(TypeSpec::Int));
        assert!(parse_and_validate_json(&json, &ty, &[]).is_err());
        let complete = ValueProfile::Complete;
        let decoded = parse_and_validate_json_with_profile(complete, &json, &ty, &[], &[]).unwrap();
        assert_eq!(decoded.as_list().unwrap().len(), count);
        let tagged = TypeSpec::Union(vec![("Rows".into(), ty.clone())]);
        assert!(
            parse_and_validate_tagged_json_with_profile(complete, "Rows", &json, &tagged, &[], &[])
                .is_ok()
        );
        let invalid = format!("[{values},false]");
        assert!(
            parse_and_validate_tagged_json_with_profile(
                complete,
                "Rows",
                &invalid,
                &tagged,
                &[],
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn complete_values_preserve_scalar_schema_depth_and_duplicate_key_checks() {
        let text = "x".repeat(MAX_STR_BYTES + 1);
        let json = format!(r#""{text}""#);
        assert!(parse_and_validate_json(&json, &TypeSpec::Text, &[]).is_err());
        let profile = ValueProfile::Complete;
        let value = parse_and_validate_json_with_profile(profile, &json, &TypeSpec::Text, &[], &[])
            .unwrap();
        assert_eq!(value.as_str(), Some(text.as_str()));
        let ty = TypeSpec::Scalar("Code".into());
        let scalars = [(
            "Code".into(),
            ScalarSpec::Text {
                max_utf8_bytes: 3,
                max_utf16_units: None,
            },
        )];
        assert!(parse_and_validate_json_with_profile(profile, &json, &ty, &scalars, &[]).is_err());
        assert!(
            parse_and_validate_json_with_profile(
                profile,
                r#"{"a":1,"a":2}"#,
                &TypeSpec::Any,
                &[],
                &[]
            )
            .is_err()
        );
        let depth = MAX_JSON_DEPTH + 1;
        assert!(
            parse_json_with_profile(
                profile,
                &format!("{}0{}", "[".repeat(depth), "]".repeat(depth))
            )
            .is_err()
        );
    }
}

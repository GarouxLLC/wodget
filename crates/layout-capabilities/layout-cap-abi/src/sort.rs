//! Tiny deterministic merge sort (stable, O(N log N)) and sorted string-ID
//! lookup table (`StrIndex`) designed to avoid `std`'s ~15 KB driftsort and
//! ~30 KB `BTreeMap` bloat in `wasm32-unknown-unknown` builds.

use std::cmp::Ordering;

pub fn stable_sort_by<T: Clone, F>(slice: &mut [T], mut cmp: F)
where
    F: FnMut(&T, &T) -> Ordering,
{
    stable_sort_dyn(slice, &mut cmp);
}

#[inline(never)]
fn stable_sort_dyn<T: Clone>(slice: &mut [T], cmp: &mut dyn FnMut(&T, &T) -> Ordering) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    if n <= 16 {
        insertion_sort_dyn(slice, cmp);
        return;
    }
    let mut buf = slice.to_vec();
    let mut width = 16usize;
    let mut start = 0usize;
    while start < n {
        let end = (start + width).min(n);
        if let Some(chunk) = slice.get_mut(start..end) {
            insertion_sort_dyn(chunk, cmp);
        }
        start = end;
    }
    while width < n {
        let mut left = 0usize;
        while left < n {
            let mid = (left + width).min(n);
            let right = (mid + width).min(n);
            if mid < right {
                let mut i = left;
                let mut j = mid;
                let mut k = left;
                while i < mid && j < right {
                    if let (Some(a), Some(b), Some(dst)) =
                        (slice.get(i), slice.get(j), buf.get_mut(k))
                    {
                        if cmp(a, b) != Ordering::Greater {
                            *dst = a.clone();
                            i += 1;
                        } else {
                            *dst = b.clone();
                            j += 1;
                        }
                    } else {
                        break;
                    }
                    k += 1;
                }
                while i < mid {
                    if let (Some(a), Some(dst)) = (slice.get(i), buf.get_mut(k)) {
                        *dst = a.clone();
                    }
                    i += 1;
                    k += 1;
                }
                while j < right {
                    if let (Some(b), Some(dst)) = (slice.get(j), buf.get_mut(k)) {
                        *dst = b.clone();
                    }
                    j += 1;
                    k += 1;
                }
                for idx in left..right {
                    if let (Some(src), Some(dst)) = (buf.get(idx), slice.get_mut(idx)) {
                        *dst = src.clone();
                    }
                }
            }
            left = right;
        }
        width <<= 1;
    }
}

fn insertion_sort_dyn<T>(slice: &mut [T], cmp: &mut dyn FnMut(&T, &T) -> Ordering) {
    for i in 1..slice.len() {
        let mut j = i;
        while j > 0 {
            let gt = match (slice.get(j - 1), slice.get(j)) {
                (Some(a), Some(b)) => cmp(a, b) == Ordering::Greater,
                _ => false,
            };
            if gt {
                slice.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }
}

/// Deterministic sorted `&str -> usize` index with duplicate-key detection.
/// Uses `usize`-only sorting so downstream crates share one sort monomorphization.
pub struct StrIndex<'a> {
    keys: Vec<&'a str>,
    order: Vec<usize>,
}

impl<'a> StrIndex<'a> {
    /// Builds a sorted index from keys indexed `0..keys.len()`, returning
    /// `Err(dup_key)` if any duplicate key is present.
    #[inline(never)]
    pub fn build(keys: Vec<&'a str>) -> Result<Self, &'a str> {
        let mut order: Vec<usize> = (0..keys.len()).collect();
        stable_sort_by(&mut order, |&a, &b| {
            let ka = keys.get(a).copied().unwrap_or("");
            let kb = keys.get(b).copied().unwrap_or("");
            ka.cmp(kb).then_with(|| a.cmp(&b))
        });
        for pair in order.windows(2) {
            if let [a, b] = pair
                && let (Some(&ka), Some(&kb)) = (keys.get(*a), keys.get(*b))
                && ka == kb
            {
                return Err(kb);
            }
        }
        Ok(Self { keys, order })
    }

    #[inline(never)]
    pub fn get(&self, key: &str) -> Option<usize> {
        let mut lo = 0usize;
        let mut hi = self.order.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let idx = *self.order.get(mid)?;
            let k = *self.keys.get(idx)?;
            match k.cmp(key) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Some(idx),
            }
        }
        None
    }
}

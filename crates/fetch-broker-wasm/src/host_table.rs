//! Mount registrations have stable indices and no individual deletion.
//! Keep large payloads out of tree nodes. All tables with the same key
//! share a single tree implementation in the WASM image.
use std::{borrow::Borrow, collections::BTreeMap};

pub(crate) struct Table<K, V> {
    keys: BTreeMap<K, usize>,
    values: Vec<V>,
}

impl<K: Ord, V> Default for Table<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K: Ord, V> Table<K, V> {
    pub const fn new() -> Self {
        Self {
            keys: BTreeMap::new(),
            values: Vec::new(),
        }
    }
    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.values.get(*self.keys.get(key)?)
    }
    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.values.get_mut(*self.keys.get(key)?)
    }
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let idx = *self.keys.entry(key).or_insert(self.values.len());
        if let Some(row) = self.values.get_mut(idx) {
            return Some(std::mem::replace(row, value));
        }
        self.values.push(value);
        None
    }
    pub fn values(&self) -> std::slice::Iter<'_, V> {
        self.values.iter()
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    pub fn clear(&mut self) {
        self.keys.clear();
        self.values.clear();
    }
}

/// Dynamic rows share one ordered index per key type in the broker image.
/// Values stay densely packed. Deletion repairs the moved row's index and
/// never reuses a public handle. Iterate through the index when key order matters.
#[derive(Clone, Debug)]
pub(crate) struct Rows<K, V> {
    index: BTreeMap<K, usize>,
    rows: Vec<(K, V)>,
}

impl<K, V> Default for Rows<K, V> {
    fn default() -> Self {
        Self {
            index: BTreeMap::new(),
            rows: Vec::new(),
        }
    }
}

impl<K: Ord + Copy, V> Rows<K, V> {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn contains_key(&self, key: &K) -> bool {
        self.index.contains_key(key)
    }
    pub fn get(&self, key: &K) -> Option<&V> {
        Some(&self.rows[*self.index.get(key)?].1)
    }
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        Some(&mut self.rows[*self.index.get(key)?].1)
    }
    pub fn insert(&mut self, key: K, value: V) {
        let i = *self.index.entry(key).or_insert(self.rows.len());
        if i == self.rows.len() {
            self.rows.push((key, value));
        } else {
            self.rows[i].1 = value;
        }
    }
    pub fn or_default(&mut self, key: K) -> &mut V
    where
        V: Default,
    {
        self.or_insert_with(key, V::default)
    }
    pub fn or_insert_with(&mut self, key: K, init: impl FnOnce() -> V) -> &mut V {
        let i = *self.index.entry(key).or_insert(self.rows.len());
        if i == self.rows.len() {
            self.rows.push((key, init()));
        }
        &mut self.rows[i].1
    }
    pub fn ordered_values(&self) -> impl Iterator<Item = &V> {
        self.index.values().map(|&i| &self.rows[i].1)
    }
    pub fn range(&self, bounds: std::ops::RangeInclusive<K>) -> impl Iterator<Item = (&K, &V)> {
        self.index.range(bounds).map(|(k, i)| (k, &self.rows[*i].1))
    }
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.index.remove(key)?;
        let (_, value) = self.rows.swap_remove(i);
        if let Some((moved, _)) = self.rows.get(i) {
            *self.index.get_mut(moved).expect("indexed row") = i;
        }
        Some(value)
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let mut i = 0;
        while let Some((key, value)) = self.rows.get(i) {
            if keep(key, value) {
                i += 1;
            } else {
                let old = *key;
                self.remove(&old);
            }
        }
    }
    pub fn clear(&mut self) {
        self.rows.clear();
        self.index.clear();
    }
    pub fn into_ordered(mut self) -> impl Iterator<Item = (K, V)>
    where
        V: Default,
    {
        self.index
            .into_iter()
            .map(move |(key, i)| (key, std::mem::take(&mut self.rows[i].1)))
    }
    pub fn into_rows(self) -> Vec<(K, V)> {
        self.rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consume_in_key_order_after_compaction() {
        let mut t = Rows::default();
        for i in [4, 2, 8, 3, 1] {
            t.or_insert_with(i, || vec![i]).push(10 * i);
        }
        t.remove(&2);
        assert_eq!(
            t.into_ordered().collect::<Vec<_>>(),
            [
                (1, vec![1, 10]),
                (3, vec![3, 30]),
                (4, vec![4, 40]),
                (8, vec![8, 80])
            ]
        );
    }

    #[test]
    fn replacement_and_compaction_preserve_ordered_lookup() {
        let mut t = Rows::default();
        for i in (0..128u32).rev() {
            t.insert(i, i * 2);
        }
        t.retain(|k, _| k % 3 == 0);
        t.insert(6, 17);
        assert_eq!(t.remove(&9), Some(18));
        assert_eq!(t.remove(&9), None);
        assert_eq!(t.len(), 42);
        assert_eq!(
            t.range(2..=12).map(|(&k, &v)| (k, v)).collect::<Vec<_>>(),
            [(3, 6), (6, 17), (12, 24)]
        );
        for i in 0..128 {
            assert_eq!(
                t.remove(&i),
                (i % 3 == 0 && i != 9).then_some(if i == 6 { 17 } else { 2 * i })
            );
        }
        assert_eq!(t.len(), 0);
    }
}

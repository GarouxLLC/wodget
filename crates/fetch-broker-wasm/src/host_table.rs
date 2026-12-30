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

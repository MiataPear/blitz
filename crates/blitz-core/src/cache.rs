//! Deterministic bounded LRU memory cache enforcing both entry-count and byte budgets.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// Reports the approximate heap + stack memory footprint of a cached value in bytes.
pub trait MemoryFootprint {
    fn memory_bytes(&self) -> usize;
}

impl MemoryFootprint for Vec<u8> {
    fn memory_bytes(&self) -> usize {
        self.capacity()
    }
}

impl MemoryFootprint for String {
    fn memory_bytes(&self) -> usize {
        self.capacity()
    }
}

#[derive(Debug)]
struct CacheEntry<V> {
    value: V,
    bytes: usize,
    seq: u64,
}

/// An LRU cache with strict upper bounds on both entry count and total memory footprint.
#[derive(Debug)]
pub struct BoundedCache<K, V> {
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    next_seq: u64,
    entries: HashMap<K, CacheEntry<V>>,
    lru_index: BTreeMap<u64, K>,
}

impl<K, V> BoundedCache<K, V>
where
    K: Eq + Hash + Clone,
    V: MemoryFootprint,
{
    /// Create a new bounded cache with strict entry and byte caps.
    #[must_use]
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            next_seq: 0,
            entries: HashMap::new(),
            lru_index: BTreeMap::new(),
        }
    }

    /// Number of entries currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the cache contains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total tracked bytes currently retained.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Maximum allowed bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Maximum allowed entries.
    #[must_use]
    pub const fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Look up a key and mark it as most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let new_seq = self.alloc_seq();
        let old_seq = {
            let entry = self.entries.get_mut(key)?;
            let prev = entry.seq;
            entry.seq = new_seq;
            prev
        };
        if let Some(owned_key) = self.lru_index.remove(&old_seq) {
            self.lru_index.insert(new_seq, owned_key);
        }
        self.entries.get(key).map(|entry| &entry.value)
    }

    /// Insert a value if it fits within `max_bytes`, evicting least-recently-used entries first.
    ///
    /// Returns `false` if the single value exceeds `max_bytes` and was rejected.
    pub fn insert(&mut self, key: K, value: V) -> bool {
        let bytes = value.memory_bytes();
        if bytes > self.max_bytes {
            return false;
        }

        let _ = self.remove(&key);

        while self.entries.len() >= self.max_entries || self.total_bytes + bytes > self.max_bytes {
            if !self.evict_lru() {
                break;
            }
        }

        let seq = self.alloc_seq();
        self.total_bytes += bytes;
        self.lru_index.insert(seq, key.clone());
        self.entries.insert(key, CacheEntry { value, bytes, seq });
        true
    }

    /// Remove a key from the cache and release its tracked byte budget.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.lru_index.remove(&entry.seq);
        self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        Some(entry.value)
    }

    /// Clear all cached entries.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_index.clear();
        self.total_bytes = 0;
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        seq
    }

    fn evict_lru(&mut self) -> bool {
        let Some((&oldest_seq, _)) = self.lru_index.iter().next() else {
            return false;
        };
        if let Some(key) = self.lru_index.remove(&oldest_seq)
            && let Some(entry) = self.entries.remove(&key)
        {
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Blob(usize);

    impl MemoryFootprint for Blob {
        fn memory_bytes(&self) -> usize {
            self.0
        }
    }

    #[test]
    fn enforces_byte_budget_with_lru_eviction() {
        let mut cache = BoundedCache::new(10, 100);
        assert!(cache.insert("a", Blob(40)));
        assert!(cache.insert("b", Blob(40)));
        // Touch "a" so "b" becomes LRU.
        assert_eq!(cache.get(&"a"), Some(&Blob(40)));

        // Adding 40 bytes requires evicting "b".
        assert!(cache.insert("c", Blob(40)));
        assert_eq!(cache.total_bytes(), 80);
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"a"), Some(&Blob(40)));
        assert_eq!(cache.get(&"c"), Some(&Blob(40)));
    }

    #[test]
    fn enforces_entry_limit_and_rejects_oversized_item() {
        let mut cache = BoundedCache::new(2, 1024);
        assert!(!cache.insert("too_big", Blob(2048)));
        assert!(cache.is_empty());

        assert!(cache.insert("k1", Blob(10)));
        assert!(cache.insert("k2", Blob(10)));
        assert!(cache.insert("k3", Blob(10)));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&"k1"), None);
    }
}

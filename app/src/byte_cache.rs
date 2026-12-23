//! A tiny LRU cache bounded by *bytes*, not entry count.
//!
//! Wave 16 memory audit: several paint-time caches were capped by
//! entry count (32 PDF page rasters, 32 drawing previews, 64
//! transcluded documents). Entry size varies by orders of magnitude
//! — a 720px-wide PDF page raster is ~3 MiB, so "32 entries" was a
//! ~94 MiB worst case hiding behind an innocent-looking constant.
//! This cache takes each entry's byte cost at insert and evicts
//! least-recently-used entries until the total fits the budget; an
//! entry larger than the whole budget is simply not retained (the
//! caller still has the value it computed).
//!
//! Eviction scans for the oldest tick: entry counts here are tens,
//! so a scan beats maintaining a linked list.

use std::collections::HashMap;
use std::hash::Hash;

pub(crate) struct ByteCache<K, V> {
    entries: HashMap<K, Entry<V>>,
    bytes: usize,
    budget: usize,
    tick: u64,
}

struct Entry<V> {
    value: V,
    bytes: usize,
    tick: u64,
}

impl<K: Eq + Hash + Clone, V: Clone> ByteCache<K, V> {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            budget,
            tick: 0,
        }
    }

    /// Cached value, marking it most-recently-used.
    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        entry.tick = tick;
        Some(entry.value.clone())
    }

    /// Retain `value` at `bytes` cost, evicting LRU entries until
    /// the budget fits. Oversized values are not retained.
    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) {
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.bytes;
        }
        if bytes > self.budget {
            return;
        }
        while self.bytes + bytes > self.budget {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.tick)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let removed = self.entries.remove(&oldest).expect("oldest entry exists");
            self.bytes -= removed.bytes;
        }
        self.tick += 1;
        self.bytes += bytes;
        self.entries.insert(
            key,
            Entry {
                value,
                bytes,
                tick: self.tick,
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Retained bytes of a GPUI raster: width × height × RGBA.
pub(crate) fn render_image_bytes(image: &gpui::RenderImage) -> usize {
    let size = image.size(0);
    (size.width.0.max(0) as usize)
        .saturating_mul(size.height.0.max(0) as usize)
        .saturating_mul(4)
}

#[cfg(test)]
mod tests {
    use super::ByteCache;

    #[test]
    fn evicts_lru_until_byte_budget_fits() {
        let mut cache = ByteCache::new(100);
        cache.insert("a", 1, 40);
        cache.insert("b", 2, 40);
        cache.insert("c", 3, 40); // evicts a (oldest)
        assert_eq!(cache.bytes(), 80);
        assert_eq!(cache.get(&"a"), None);
        assert_eq!(cache.get(&"b"), Some(2)); // b now most-recent
        cache.insert("d", 4, 40); // evicts c, not b
        assert_eq!(cache.get(&"c"), None);
        assert_eq!(cache.get(&"b"), Some(2));
        assert_eq!(cache.get(&"d"), Some(4));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn oversized_entry_is_not_retained_and_replacement_recounts() {
        let mut cache = ByteCache::new(100);
        cache.insert("big", 1, 101);
        assert_eq!(cache.get(&"big"), None);
        assert_eq!(cache.bytes(), 0);
        cache.insert("a", 1, 60);
        cache.insert("a", 2, 30); // replacement frees the old cost
        assert_eq!(cache.bytes(), 30);
        cache.insert("b", 3, 70);
        assert_eq!(cache.bytes(), 100);
        assert_eq!(cache.get(&"a"), Some(2));
    }
}

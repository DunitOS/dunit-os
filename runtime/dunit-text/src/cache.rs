//! Bounded coverage-mask reuse owned by a renderer, never by global state.
use crate::{Font, GlyphBitmap, GlyphId};
use alloc::{
    collections::{btree_map, BTreeMap, BinaryHeap},
    sync::{Arc, Weak},
};
use core::cmp::Reverse;

// Technical memory ceilings for this optional derived-data cache. Coverage and
// entry budgets are separate so empty glyphs cannot grow metadata without bound.
pub const DEFAULT_GLYPH_CACHE_ENTRIES: usize = 512;
pub const DEFAULT_GLYPH_CACHE_BYTES: usize = 1024 * 1024;
type Key = (GlyphId, u32);

struct Entry {
    bitmap: Option<Arc<GlyphBitmap>>,
    touched: u64,
}
impl Entry {
    fn bytes(&self) -> usize {
        self.bitmap.as_ref().map_or(0, |b| b.coverage.len())
    }
}
/// Reuses immutable glyph masks for one font source. Font clones share identity;
/// parsing another font replaces the source and discards the old cache. A Weak
/// source identity keeps the allocation identity reserved without pinning bytes.
pub struct GlyphCache {
    source: Option<Weak<alloc::vec::Vec<u8>>>,
    entries: BTreeMap<Key, Entry>,
    // A snapshot of timestamps from the last eviction batch. Hits update only
    // the map; stale snapshot items are dropped the next time we need space.
    eviction: BinaryHeap<Reverse<(u64, Key)>>,
    bytes: usize,
    tick: u64,
    max_entries: usize,
    max_bytes: usize,
}
impl Default for GlyphCache {
    fn default() -> Self {
        Self::new(DEFAULT_GLYPH_CACHE_ENTRIES, DEFAULT_GLYPH_CACHE_BYTES)
    }
}
impl GlyphCache {
    pub fn new(max_entries: usize, max_coverage_bytes: usize) -> Self {
        Self {
            source: None,
            entries: BTreeMap::new(),
            eviction: BinaryHeap::new(),
            bytes: 0,
            tick: 0,
            max_entries,
            max_bytes: max_coverage_bytes,
        }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn coverage_bytes(&self) -> usize {
        self.bytes
    }
    pub fn clear(&mut self) {
        self.clear_entries();
        self.source = None;
    }

    fn clear_entries(&mut self) {
        self.entries.clear();
        self.eviction = BinaryHeap::new();
        self.bytes = 0;
        self.tick = 0;
    }

    fn evict_oldest(&mut self) -> bool {
        loop {
            if let Some(Reverse((touched, key))) = self.eviction.pop() {
                if let btree_map::Entry::Occupied(entry) = self.entries.entry(key) {
                    if entry.get().touched == touched {
                        self.bytes -= entry.remove().bytes();
                        return true;
                    }
                }
                continue;
            }

            if self.entries.is_empty() {
                return false;
            }
            // New or touched entries are newer than all untouched snapshot
            // entries. Rebuild only once those candidates are exhausted.
            // Heapify is linear, and reuses the bounded snapshot allocation.
            let mut candidates = core::mem::take(&mut self.eviction).into_vec();
            candidates.extend(
                self.entries
                    .iter()
                    .map(|(&key, entry)| Reverse((entry.touched, key))),
            );
            self.eviction = BinaryHeap::from(candidates);
        }
    }

    pub fn rasterize(&mut self, font: &Font, glyph: GlyphId, px: f32) -> Option<Arc<GlyphBitmap>> {
        if !self
            .source
            .as_ref()
            .is_some_and(|source| font.source_matches(source))
        {
            self.clear();
            self.source = Some(font.source_weak());
        }
        // Invalid sizes retain the original rasterizer's behavior without
        // becoming cache keys; no unbounded NaN payload variants are retained.
        if !px.is_finite() || px <= 0. {
            return font.rasterize(glyph, px).map(Arc::new);
        }
        if self.tick == u64::MAX {
            // A wrap must not reverse recency ordering. Flushing derived data is
            // sufficient and leaves the source identity valid.
            self.clear_entries();
        }
        self.tick += 1;
        let key = (glyph, px.to_bits());
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.touched = self.tick;
            return entry.bitmap.clone();
        }
        let bitmap = font.rasterize(glyph, px).map(Arc::new);
        let bytes = bitmap.as_ref().map_or(0, |b| b.coverage.len());
        if self.max_entries == 0 || bytes > self.max_bytes {
            return bitmap;
        }
        while self.entries.len() >= self.max_entries || self.bytes > self.max_bytes - bytes {
            if !self.evict_oldest() {
                break;
            }
        }
        self.bytes += bytes;
        self.entries.insert(
            key,
            Entry {
                bitmap: bitmap.clone(),
                touched: self.tick,
            },
        );
        bitmap
    }
}

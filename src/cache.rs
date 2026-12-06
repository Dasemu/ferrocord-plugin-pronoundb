//! Pure logic: the per-user pronoun cache (with TTL and a size cap) and the
//! queue that batches unknown users into lookups.

use std::collections::BTreeMap;

use crate::pronouns::MAX_IDS_PER_REQUEST;

/// A user with pronouns is looked up again after this long.
pub const TTL_FOUND_MS: u64 = 24 * 60 * 60 * 1000;
/// A user without pronouns is asked again sooner: people add them later.
pub const TTL_NONE_MS: u64 = 6 * 60 * 60 * 1000;
/// Cache cap. A row is about 30 bytes in MessagePack, so this stays well
/// under the host's 64 KiB value limit.
pub const MAX_ENTRIES: usize = 600;
/// Key in the plugin's private store.
pub const KV_KEY: &str = "cache.v1";

/// One cached answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// When it was fetched (ms since the epoch).
    pub at: u64,
    /// Canonical pronoun ids (`"he,they"`); `None` = PronounDB has none.
    pub sets: Option<String>,
}

impl Entry {
    fn ttl(&self) -> u64 {
        if self.sets.is_some() {
            TTL_FOUND_MS
        } else {
            TTL_NONE_MS
        }
    }

    /// Fresh while younger than its TTL. An entry dated in the future
    /// (clock moved back) is only trusted up to one TTL ahead.
    pub fn is_fresh(&self, now: u64) -> bool {
        if self.at > now {
            return self.at - now <= self.ttl();
        }
        now - self.at < self.ttl()
    }
}

/// What the cache knows about a user.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup<'a> {
    Fresh(Option<&'a str>),
    /// Expired: show it, but ask again.
    Stale(Option<&'a str>),
    Missing,
}

#[derive(Debug, Default)]
pub struct Cache {
    map: BTreeMap<u64, Entry>,
}

impl Cache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn lookup(&self, id: u64, now: u64) -> Lookup<'_> {
        match self.map.get(&id) {
            None => Lookup::Missing,
            Some(e) if e.is_fresh(now) => Lookup::Fresh(e.sets.as_deref()),
            Some(e) => Lookup::Stale(e.sets.as_deref()),
        }
    }

    pub fn is_fresh(&self, id: u64, now: u64) -> bool {
        self.map.get(&id).is_some_and(|e| e.is_fresh(now))
    }

    /// Stores an answer, then drops the oldest entries above the cap.
    pub fn insert(&mut self, id: u64, entry: Entry) {
        self.map.insert(id, entry);
        self.trim();
    }

    fn trim(&mut self) {
        while self.map.len() > MAX_ENTRIES {
            let oldest = self.map.iter().min_by_key(|(_, e)| e.at).map(|(id, _)| *id);
            match oldest {
                Some(id) => self.map.remove(&id),
                None => break,
            };
        }
    }

    /// `(user id, fetched at, pronouns or "")` rows for the private store.
    pub fn to_rows(&self) -> Vec<(u64, u64, String)> {
        self.map
            .iter()
            .map(|(id, e)| (*id, e.at, e.sets.clone().unwrap_or_default()))
            .collect()
    }

    pub fn from_rows(rows: Vec<(u64, u64, String)>) -> Self {
        let mut c = Self::default();
        for (id, at, sets) in rows {
            let sets = (!sets.is_empty()).then_some(sets);
            c.map.insert(id, Entry { at, sets });
        }
        c.trim();
        c
    }
}

/// Users waiting for a lookup: unique, in arrival order.
#[derive(Debug, Default)]
pub struct Queue {
    ids: Vec<u64>,
}

impl Queue {
    pub fn push(&mut self, id: u64) {
        if !self.ids.contains(&id) {
            self.ids.push(id);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn retain(&mut self, keep: impl FnMut(&u64) -> bool) {
        self.ids.retain(keep);
    }

    /// Removes and returns the next batch (at most the API's per-request
    /// limit). The rest waits for the next request.
    pub fn take_batch(&mut self) -> Vec<u64> {
        let n = self.ids.len().min(MAX_IDS_PER_REQUEST);
        self.ids.drain(..n).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 60 * 60 * 1000;

    fn e(at: u64, sets: Option<&str>) -> Entry {
        Entry {
            at,
            sets: sets.map(str::to_owned),
        }
    }

    #[test]
    fn ttl_found_and_none() {
        let mut c = Cache::default();
        c.insert(1, e(0, Some("he")));
        c.insert(2, e(0, None));
        assert_eq!(c.lookup(1, 23 * H), Lookup::Fresh(Some("he")));
        assert_eq!(c.lookup(1, 24 * H), Lookup::Stale(Some("he")));
        assert_eq!(c.lookup(2, 5 * H), Lookup::Fresh(None));
        assert_eq!(c.lookup(2, 6 * H), Lookup::Stale(None));
        assert_eq!(c.lookup(3, 0), Lookup::Missing);
        assert!(c.is_fresh(1, 0));
        assert!(!c.is_fresh(1, 30 * H));
        assert!(!c.is_fresh(9, 0));
    }

    #[test]
    fn future_entries_are_not_trusted_forever() {
        assert!(e(10 * H, Some("he")).is_fresh(5 * H));
        assert!(!e(100 * H, Some("he")).is_fresh(5 * H));
        assert!(!e(100 * H, None).is_fresh(0));
    }

    #[test]
    fn cap_evicts_the_oldest() {
        let mut c = Cache::default();
        for i in 0..(MAX_ENTRIES as u64 + 10) {
            c.insert(i, e(1000 + i, Some("he")));
        }
        assert_eq!(c.len(), MAX_ENTRIES);
        assert_eq!(c.lookup(0, 1000), Lookup::Missing);
        assert_eq!(c.lookup(9, 1009), Lookup::Missing);
        assert!(matches!(c.lookup(10, 1010), Lookup::Fresh(_)));
        assert!(matches!(
            c.lookup(MAX_ENTRIES as u64 + 9, 1010),
            Lookup::Fresh(_)
        ));
    }

    #[test]
    fn rows_roundtrip_and_cap_on_load() {
        let mut c = Cache::default();
        c.insert(1, e(5, Some("he,they")));
        c.insert(2, e(6, None));
        let back = Cache::from_rows(c.to_rows());
        assert_eq!(back.lookup(1, 5), Lookup::Fresh(Some("he,they")));
        assert_eq!(back.lookup(2, 6), Lookup::Fresh(None));

        let big: Vec<_> = (0..(MAX_ENTRIES as u64 * 2))
            .map(|i| (i, i, "he".to_owned()))
            .collect();
        assert_eq!(Cache::from_rows(big).len(), MAX_ENTRIES);
    }

    #[test]
    fn worst_case_cache_fits_the_value_limit() {
        let mut c = Cache::default();
        for i in 0..MAX_ENTRIES as u64 {
            c.insert(u64::MAX - i, e(u64::MAX - i, Some("he,it,she,they")));
        }
        let bytes = ferrocord_plugin_sdk::abi::encode(&c.to_rows()).unwrap();
        assert!(bytes.len() < 64 * 1024, "{} bytes", bytes.len());
    }

    #[test]
    fn queue_dedups_and_batches() {
        let mut q = Queue::default();
        for i in 0..120u64 {
            q.push(i % 110);
        }
        let a = q.take_batch();
        let b = q.take_batch();
        let c = q.take_batch();
        assert_eq!((a.len(), b.len(), c.len()), (50, 50, 10));
        assert_eq!(a[0], 0);
        assert_eq!(c[9], 109);
        assert!(q.is_empty());
        assert!(q.take_batch().is_empty());
    }

    #[test]
    fn queue_retain_filters() {
        let mut q = Queue::default();
        q.push(1);
        q.push(2);
        q.retain(|id| *id != 1);
        assert_eq!(q.take_batch(), vec![2]);
    }
}

//! Positional non-blank flags and one bounded result bitmap or row order in the
//! unlocked library's pool. No paths, headers or cell values are retained.
use super::Fallible;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const MAX_SHEETS: usize = 128;
const MAX_COLUMNS: usize = 16_384;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    pub revision: i64,
    pub sheet: i64,
    pub first: i64,
    pub count: usize,
    pub width: usize,
}

type Entry = (Key, Arc<[bool]>);

#[derive(Default)]
pub(crate) struct Cache {
    entries: Mutex<VecDeque<Entry>>,
    pub(super) split_page: Mutex<Option<Arc<super::result::split_page::Matches>>>,
    #[cfg(test)]
    pub(super) hits: std::sync::atomic::AtomicUsize,
}

impl Cache {
    pub(super) fn resolve(
        &self,
        key: Key,
        scan: impl FnOnce() -> Fallible<Arc<[bool]>>,
    ) -> Fallible<Arc<[bool]>> {
        if let Ok(mut entries) = self.entries.lock() {
            if let Some(i) = entries.iter().position(|x| x.0 == key) {
                let item = entries.remove(i).expect("matched index under lock");
                let result = Arc::clone(&item.1);
                entries.push_back(item);
                #[cfg(test)]
                self.hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Ok(result);
            }
        }
        // Never hold the lock during SQLite reads. An interrupted or failed
        // pass must not publish a partially filled mask.
        let result = scan()?;
        if key.width <= MAX_COLUMNS && key.width == result.len() {
            if let Ok(mut entries) = self.entries.lock() {
                entries.retain(|x| x.0 != key);
                while entries.len() >= MAX_SHEETS {
                    entries.pop_front();
                }
                entries.push_back((key, Arc::clone(&result)));
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_not_cached_and_capacity_is_bounded() -> Fallible<()> {
        let cache = Cache::default();
        let key = Key {
            revision: 1,
            sheet: 0,
            first: 1,
            count: 2,
            width: 1,
        };
        assert!(cache.resolve(key, || Err("取消".into())).is_err());
        assert!(cache.entries.lock().unwrap().is_empty());
        for sheet in 0..=MAX_SHEETS as i64 {
            cache.resolve(Key { sheet, ..key }, || Ok(Arc::from([true])))?;
        }
        assert_eq!(cache.entries.lock().unwrap().len(), MAX_SHEETS);
        assert!(!cache.resolve(key, || Ok(Arc::from([false])))?[0]);
        let new = Key { revision: 2, ..key };
        assert!(cache.resolve(new, || Ok(Arc::from([true])))?[0]);
        assert!(!cache.resolve(key, || panic!("missed cached mask"))?[0]);
        Ok(())
    }
}

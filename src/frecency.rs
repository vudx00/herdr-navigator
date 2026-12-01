use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

const SCHEMA_VERSION: u32 = 1;
const MAX_ENTRIES: usize = 500;
const FILE_NAME: &str = "frecency.json";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct FrecencyDocument {
    version: u32, // 1
    entries: HashMap<String, FrecencyEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FrecencyEntry {
    count: u32,
    last_secs: u64,
}

pub(crate) struct FrecencyStore {
    path: PathBuf,
    doc: FrecencyDocument,
}

impl FrecencyStore {
    pub(crate) fn load_from(path: PathBuf) -> Self {
        let doc = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<FrecencyDocument>(&bytes).ok())
            .filter(|doc| doc.version == SCHEMA_VERSION)
            .unwrap_or_else(empty_document);

        Self { path, doc }
    }

    pub(crate) fn record(&mut self, key: &str) {
        self.record_at(key, current_unix_secs());
    }

    pub(crate) fn record_at(&mut self, key: &str, now_secs: u64) {
        let entry = self
            .doc
            .entries
            .entry(key.to_string())
            .or_insert(FrecencyEntry {
                count: 0,
                last_secs: now_secs,
            });
        entry.count = entry.count.saturating_add(1);
        entry.last_secs = now_secs;

        if self.doc.entries.len() > MAX_ENTRIES {
            let excess = self.doc.entries.len() - MAX_ENTRIES;
            let mut ranked: Vec<(u32, u64, String)> = self
                .doc
                .entries
                .iter()
                .filter(|(k, _)| k.as_str() != key)
                .map(|(k, e)| (score_entry(e, now_secs), e.last_secs, k.clone()))
                .collect();
            ranked.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.cmp(&b.2))
            });
            for (_, _, evicted_key) in ranked.into_iter().take(excess) {
                self.doc.entries.remove(&evicted_key);
            }
        }

        self.persist();
    }

    pub(crate) fn score(&self, key: &str) -> u32 {
        self.score_at(key, current_unix_secs())
    }

    pub(crate) fn score_at(&self, key: &str, now_secs: u64) -> u32 {
        self.doc
            .entries
            .get(key)
            .map(|entry| score_entry(entry, now_secs))
            .unwrap_or(0)
    }

    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.doc.entries.len()
    }

    fn persist(&self) {
        let Some(parent) = self.path.parent() else {
            return;
        };
        if !parent.as_os_str().is_empty() && fs::create_dir_all(parent).is_err() {
            return;
        }

        let Ok(payload) = serde_json::to_vec(&self.doc) else {
            return;
        };

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FILE_NAME);
        let temp_name = format!("{file_name}.tmp.{}.{seq}", std::process::id());
        let temp_path = if parent.as_os_str().is_empty() {
            PathBuf::from(temp_name)
        } else {
            parent.join(temp_name)
        };

        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let Ok(mut file) = options.open(&temp_path) else {
            return;
        };

        if file.write_all(&payload).is_err() || file.flush().is_err() {
            let _ = fs::remove_file(&temp_path);
            return;
        }
        drop(file);

        if fs::rename(&temp_path, &self.path).is_err() {
            let _ = fs::remove_file(&temp_path);
        }
    }
}

fn empty_document() -> FrecencyDocument {
    FrecencyDocument {
        version: SCHEMA_VERSION,
        entries: HashMap::new(),
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn score_entry(entry: &FrecencyEntry, now_secs: u64) -> u32 {
    let age_secs = now_secs.saturating_sub(entry.last_secs);
    let recency_multiplier = if age_secs < 3_600 {
        100
    } else if age_secs < 86_400 {
        70
    } else if age_secs < 7 * 86_400 {
        40
    } else if age_secs < 30 * 86_400 {
        20
    } else {
        10
    };
    entry.count.saturating_mul(recency_multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!(
                "herdr-navigator-frecency-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn evicts_beyond_cap() {
        let dir = TempDir::new("evicts");
        let path = dir.0.join("frecency.json");
        let mut store = FrecencyStore::load_from(path.clone());

        let base_secs = 1_700_000_000;
        // Record 500 keys with higher recency / frequency, and 20 older low-count keys.
        for i in 0..20 {
            store.record_at(&format!("low-{i:03}"), base_secs);
        }
        for i in 0..500 {
            let key = format!("high-{i:03}");
            store.record_at(&key, base_secs + 1_000 + i as u64);
            store.record_at(&key, base_secs + 1_000 + i as u64);
        }

        assert_eq!(store.len(), MAX_ENTRIES);

        let check_secs = base_secs + 1_600;
        for i in 0..20 {
            assert_eq!(store.score_at(&format!("low-{i:03}"), check_secs), 0);
        }
        for i in 0..500 {
            assert!(store.score_at(&format!("high-{i:03}"), check_secs) > 0);
        }

        let reloaded = FrecencyStore::load_from(path);
        assert_eq!(reloaded.len(), MAX_ENTRIES);
    }

    #[test]
    fn corrupt_file_resets() {
        let dir = TempDir::new("corrupt");
        let path = dir.0.join("frecency.json");
        fs::write(&path, b"{not valid json!!!").unwrap();

        let mut store = FrecencyStore::load_from(path.clone());
        assert_eq!(store.len(), 0);
        assert_eq!(store.score_at("alpha", 1_700_000_000), 0);

        store.record_at("alpha", 1_700_000_000);
        assert_eq!(store.len(), 1);
        assert!(store.score_at("alpha", 1_700_000_000) > 0);

        let reloaded = FrecencyStore::load_from(path);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.score_at("alpha", 1_700_000_000), 100);
    }

    #[test]
    fn recency_decay_orders_recent_above_stale() {
        let dir = TempDir::new("decay");
        let mut store = FrecencyStore::load_from(dir.0.join("frecency.json"));
        let t0 = 1_700_000_000;
        store.record_at("item", t0);

        let under_1h = store.score_at("item", t0 + 100);
        let under_24h = store.score_at("item", t0 + 3_600);
        let under_7d = store.score_at("item", t0 + 86_400);
        let under_30d = store.score_at("item", t0 + 7 * 86_400);
        let older = store.score_at("item", t0 + 30 * 86_400);

        assert!(under_1h > under_24h);
        assert!(under_24h > under_7d);
        assert!(under_7d > under_30d);
        assert!(under_30d > older);
        assert!(older > 0);
    }

    #[test]
    fn does_not_touch_history_file() {
        let dir = TempDir::new("no-history");
        let history_path = dir.0.join("navigation-history.json");
        let sentinel = b"{\"sentinel\":\"do-not-modify\"}\n";
        fs::write(&history_path, sentinel).unwrap();

        let mut store = FrecencyStore::load_from(dir.0.join("frecency.json"));
        store.record_at("workspace:foo", 1_700_000_000);
        store.record_at("workspace:bar", 1_700_000_010);

        assert_eq!(fs::read(&history_path).unwrap(), sentinel);
    }

    #[test]
    fn newly_inserted_entry_survives_full_store_eviction() {
        let dir = TempDir::new("new-survives");
        let path = dir.0.join("frecency.json");
        let mut store = FrecencyStore::load_from(path.clone());

        let base_secs = 1_700_000_000;
        for i in 0..MAX_ENTRIES {
            let key = format!("old-{i:03}");
            store.record_at(&key, base_secs + i as u64);
            store.record_at(&key, base_secs + i as u64);
        }
        assert_eq!(store.len(), MAX_ENTRIES);

        let insert_secs = base_secs + 1_000;
        store.record_at("fresh-entry", insert_secs);
        assert_eq!(store.len(), MAX_ENTRIES);
        assert_eq!(store.score_at("fresh-entry", insert_secs), 100);
        assert_eq!(store.score_at("old-000", insert_secs), 0);

        let reloaded = FrecencyStore::load_from(path);
        assert_eq!(reloaded.len(), MAX_ENTRIES);
        assert_eq!(reloaded.score_at("fresh-entry", insert_secs), 100);
    }
}

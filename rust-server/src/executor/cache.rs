//! Build cache shared by the Go and Zig compilations, and its size ceiling.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::in_use::{self, InUse};
use super::sandbox::absolute_path;
use crate::file::disk_usage;

const DEFAULT_CACHE_DIR: &str = "files/.build-cache";

pub const GO_BUILD: &str = "go-build";
pub const GO_MOD: &str = "go-mod";
pub const ZIG: &str = "zig";

/// The only names trimming touches: `ZEILE_BUILD_CACHE` may point to a
/// directory that holds other things.
const ENTRIES: [&str; 3] = [GO_BUILD, GO_MOD, ZIG];

const DRAIN_POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct SharedCache {
    pub path: String,
    _in_use: Arc<InUse>,
}

fn configured_dir() -> String {
    std::env::var("ZEILE_BUILD_CACHE").unwrap_or_else(|_| DEFAULT_CACHE_DIR.to_string())
}

/// Absolute path of the cache, if it already exists.
pub fn existing_dir() -> Option<PathBuf> {
    std::fs::canonicalize(configured_dir()).ok()
}

impl SharedCache {
    /// `None` when the directory is unavailable or about to be trimmed. The
    /// compilation then uses a private cache in its own workspace.
    pub fn open() -> Option<Self> {
        Self::open_at(&configured_dir())
    }

    fn open_at(dir: &str) -> Option<Self> {
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::warn!("shared build cache unavailable at {dir}: {e}");
            return None;
        }

        let path = absolute_path(dir).ok()?;
        let in_use = in_use::hold_if_open(Path::new(&path))?;

        Some(Self {
            path,
            _in_use: Arc::new(in_use),
        })
    }
}

fn entry_sizes(dir: &Path) -> Vec<(PathBuf, u64)> {
    ENTRIES
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| path.exists())
        .map(|path| {
            let size = disk_usage(&path);
            (path, size)
        })
        .collect()
}

fn total(entries: &[(PathBuf, u64)]) -> u64 {
    entries.iter().map(|(_, size)| size).sum()
}

/// Whole entries only: Zig fails when part of its cache is missing.
fn remove_largest_until(dir: &Path, max_bytes: u64) {
    let mut entries = entry_sizes(dir);
    entries.sort_by_key(|(_, size)| *size);

    while total(&entries) > max_bytes {
        let Some((path, size)) = entries.pop() else {
            return;
        };
        match std::fs::remove_dir_all(&path) {
            Ok(()) => tracing::info!("build cache: removed {} ({size} bytes)", path.display()),
            Err(e) => tracing::warn!("build cache: {} not removed: {e}", path.display()),
        }
    }
}

/// Brings the cache back under `max_bytes`. Compilations already using it get
/// up to `drain` to finish; if they do not, nothing is removed this time.
/// Returns whether the cache is within the ceiling.
pub async fn trim(dir: PathBuf, max_bytes: u64, drain: Duration) -> bool {
    let measured = dir.clone();
    let size = tokio::task::spawn_blocking(move || total(&entry_sizes(&measured))).await;
    if size.is_ok_and(|size| size <= max_bytes) {
        return true;
    }

    let closed = in_use::close(&dir);
    let deadline = Instant::now() + drain;
    while !closed.is_idle() {
        if Instant::now() >= deadline {
            tracing::warn!("build cache still in use; trimming postponed");
            return false;
        }
        tokio::time::sleep(DRAIN_POLL).await;
    }

    tokio::task::spawn_blocking(move || {
        let _closed = closed;
        remove_largest_until(&dir, max_bytes);
        total(&entry_sizes(&dir)) <= max_bytes
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct CacheDir(PathBuf);

    impl CacheDir {
        fn with_entries(entries: &[(&str, usize)]) -> Self {
            let dir = std::env::temp_dir().join(format!("zeile_cache_{}", Uuid::new_v4()));
            for (name, kilobytes) in entries {
                let entry = dir.join(name).join("nested");
                std::fs::create_dir_all(&entry).expect("entry");
                std::fs::write(entry.join("data"), vec![1u8; kilobytes * 1024]).expect("data");
            }
            Self(std::fs::canonicalize(dir).expect("cache dir"))
        }

        fn has(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }

        fn open(&self) -> Option<SharedCache> {
            SharedCache::open_at(&self.0.to_string_lossy())
        }
    }

    impl Drop for CacheDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    const LIMIT: u64 = 256 * 1024;

    #[tokio::test]
    async fn a_cache_within_the_ceiling_is_kept() {
        let cache = CacheDir::with_entries(&[(GO_BUILD, 32), (ZIG, 32)]);

        assert!(trim(cache.0.clone(), LIMIT, Duration::ZERO).await);

        assert!(cache.has(GO_BUILD) && cache.has(ZIG));
    }

    #[tokio::test]
    async fn trimming_removes_the_largest_entry_and_nothing_else() {
        let cache = CacheDir::with_entries(&[(GO_BUILD, 32), (ZIG, 512), ("unrelated", 1024)]);

        assert!(trim(cache.0.clone(), LIMIT, Duration::ZERO).await);

        assert!(!cache.has(ZIG));
        assert!(cache.has(GO_BUILD) && cache.has("unrelated"));
        assert!(cache.open().is_some(), "the cache must be usable again");
    }

    #[tokio::test]
    async fn a_cache_in_use_is_only_trimmed_after_the_compilation() {
        let cache = CacheDir::with_entries(&[(ZIG, 512)]);
        let compilation = cache.open().expect("cache");

        assert!(!trim(cache.0.clone(), LIMIT, Duration::ZERO).await);
        assert!(cache.has(ZIG), "removed while a compilation was using it");

        let trimming = tokio::spawn(trim(cache.0.clone(), LIMIT, Duration::from_secs(600)));
        while cache.open().is_some() {
            tokio::task::yield_now().await;
        }
        assert!(cache.has(ZIG), "removed while a compilation was using it");

        drop(compilation);
        assert!(trimming.await.expect("trim"));
        assert!(!cache.has(ZIG));
    }
}

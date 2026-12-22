//! Which directories a compilation or a run is using right now. Cleanup asks
//! here before removing anything, because modification times say nothing about a
//! long compilation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

#[derive(Default)]
struct Usage {
    holders: usize,
    closed: bool,
}

static DIRECTORIES: LazyLock<Mutex<HashMap<PathBuf, Usage>>> = LazyLock::new(Mutex::default);

fn directories() -> MutexGuard<'static, HashMap<PathBuf, Usage>> {
    DIRECTORIES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Protects the directory from cleanup until dropped.
#[derive(Debug)]
pub struct InUse(PathBuf);

pub fn hold(dir: &Path) -> InUse {
    directories().entry(dir.to_path_buf()).or_default().holders += 1;
    InUse(dir.to_path_buf())
}

/// `None` while someone is waiting for the directory to become idle.
pub fn hold_if_open(dir: &Path) -> Option<InUse> {
    let mut all = directories();
    let usage = all.entry(dir.to_path_buf()).or_default();
    if usage.closed {
        return None;
    }
    usage.holders += 1;
    Some(InUse(dir.to_path_buf()))
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut all = directories();
        if let Some(usage) = all.get_mut(&self.0) {
            usage.holders = usage.holders.saturating_sub(1);
            if usage.holders == 0 && !usage.closed {
                all.remove(&self.0);
            }
        }
    }
}

/// Runs `action` only if nobody uses the directory. Nobody can start using it
/// meanwhile, so `action` must be quick.
pub fn if_idle<T>(dir: &Path, action: impl FnOnce() -> T) -> Option<T> {
    let all = directories();
    if all.get(dir).is_some_and(|usage| usage.holders > 0) {
        return None;
    }
    Some(action())
}

/// Refuses new `hold_if_open` callers until dropped. Current ones finish normally.
pub struct Closed(PathBuf);

pub fn close(dir: &Path) -> Closed {
    directories().entry(dir.to_path_buf()).or_default().closed = true;
    Closed(dir.to_path_buf())
}

impl Closed {
    pub fn is_idle(&self) -> bool {
        directories()
            .get(&self.0)
            .is_none_or(|usage| usage.holders == 0)
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        let mut all = directories();
        if let Some(usage) = all.get_mut(&self.0) {
            usage.closed = false;
            if usage.holders == 0 {
                all.remove(&self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_is_idle_only_after_every_holder_is_gone() {
        let dir = Path::new("in_use/holders");
        let first = hold(dir);
        let second = hold(dir);

        drop(first);
        assert_eq!(if_idle(dir, || ()), None);

        drop(second);
        assert_eq!(if_idle(dir, || ()), Some(()));
    }

    #[test]
    fn a_closed_directory_lets_current_holders_finish() {
        let dir = Path::new("in_use/closed");
        let current = hold_if_open(dir).expect("open");
        let closed = close(dir);

        assert!(hold_if_open(dir).is_none());
        assert!(!closed.is_idle());

        drop(current);
        assert!(closed.is_idle());

        drop(closed);
        assert!(hold_if_open(dir).is_some());
    }
}

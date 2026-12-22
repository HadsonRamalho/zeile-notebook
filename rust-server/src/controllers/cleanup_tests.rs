use super::*;
use crate::executor::in_use;
use std::fs::File;

const HOUR: Duration = Duration::from_secs(3600);

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!("zeile_cleanup_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("root");
        Self(dir)
    }

    fn folder(&self, name: &str, age: Duration) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(&path).expect("folder");
        std::fs::write(path.join("main"), "content").expect("file");
        set_age(&path, age);
        path
    }

    fn record(&self, name: &str, kilobytes: usize, age: Duration) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("session")).expect("session");
        std::fs::write(&path, vec![1u8; kilobytes * 1024]).expect("record");
        set_age(&path, age);
        path
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn set_age(path: &Path, age: Duration) {
    File::open(path)
        .and_then(|file| file.set_modified(SystemTime::now() - age))
        .expect("modification time");
}

#[test]
fn old_sessions_are_removed_and_recent_ones_kept() {
    let root = Root::new();
    let old = root.folder("u_1_n_1", HOUR * 2);
    let recent = root.folder("u_2_n_2", Duration::ZERO);

    assert_eq!(clean_old_files(&root.0, None, HOUR), 1);

    assert!(!old.exists());
    assert!(recent.exists());
    assert_eq!(subfolders(&root.0), vec![recent], "nothing left behind");
}

#[test]
fn a_session_in_use_is_only_removed_afterwards() {
    let root = Root::new();
    let session = root.folder("u_1_n_1", HOUR * 2);
    let compilation = root.folder("cpp/u_1_n_1_a", HOUR * 2);
    let holders = [in_use::hold(&session), in_use::hold(&compilation)];

    assert_eq!(clean_old_files(&root.0, None, HOUR), 0);
    assert!(session.join("main").exists() && compilation.join("main").exists());

    drop(holders);
    assert_eq!(clean_old_files(&root.0, None, HOUR), 2);
    assert!(!session.exists() && !compilation.exists());
}

#[test]
fn compilations_are_judged_one_by_one() {
    let root = Root::new();
    let abandoned = root.folder("go/u_1_n_1_a", HOUR * 2);
    let recent = root.folder("go/u_1_n_1_b", Duration::ZERO);
    set_age(&root.0.join("go"), HOUR * 2);

    assert_eq!(clean_old_files(&root.0, None, HOUR), 1);

    assert!(!abandoned.exists());
    assert!(recent.exists());
}

#[test]
fn the_build_cache_is_not_a_session() {
    let root = Root::new();
    let session = root.folder("u_1_n_1", HOUR * 2);

    for (parent, name) in [(".build-cache", ""), ("shared", "nested")] {
        let cache = root.folder(parent, HOUR * 2).join(name);
        std::fs::create_dir_all(&cache).expect("cache");
        set_age(&root.0.join(parent), HOUR * 2);

        let absolute = std::fs::canonicalize(&cache).expect("cache");
        clean_old_files(&root.0, Some(&absolute), HOUR);

        assert!(cache.exists(), "{parent} was removed");
    }
    assert!(!session.exists());
}

#[test]
fn logs_within_the_ceiling_are_kept() {
    let root = Root::new();
    let record = root.record("session/a.log", 16, HOUR);

    assert_eq!(trim_logs(&root.0, 1024 * 1024), 0);
    assert!(record.exists());
}

#[test]
fn the_oldest_logs_go_first_when_they_exceed_the_ceiling() {
    let root = Root::new();
    let oldest = root.record("session_a/1.log", 64, HOUR * 3);
    let middle = root.record("session_b/2.log", 64, HOUR * 2);
    let newest = root.record("session_a/3.log", 64, HOUR);

    assert_eq!(trim_logs(&root.0, 150 * 1024), 1);

    assert!(!oldest.exists());
    assert!(middle.exists() && newest.exists());
}

//! Single-use secrets with a short life, kept in memory: they are only worth
//! something to the process that issued them, like the open notebooks.

use std::time::{Duration, Instant};

use dashmap::DashMap;

use crate::domain::user::{generate_token, token_hash};

const PURGE_THRESHOLD: usize = 1_000;

pub struct OneTimeStore<T> {
    entries: DashMap<String, (T, Instant)>,
    ttl: Duration,
}

impl<T> OneTimeStore<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            entries: DashMap::new(),
            ttl,
        }
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl.as_secs()
    }

    pub fn issue(&self, value: T) -> String {
        self.issue_at(value, Instant::now())
    }

    /// Removes the entry whatever the outcome: a secret presented once is spent.
    pub fn take(&self, secret: &str) -> Option<T> {
        self.take_at(secret, Instant::now())
    }

    fn issue_at(&self, value: T, now: Instant) -> String {
        if self.entries.len() >= PURGE_THRESHOLD {
            self.entries.retain(|_, (_, expires_at)| *expires_at > now);
        }

        let secret = generate_token();
        self.entries
            .insert(token_hash(&secret), (value, now + self.ttl));

        secret
    }

    fn take_at(&self, secret: &str, now: Instant) -> Option<T> {
        let (_, (value, expires_at)) = self.entries.remove(&token_hash(secret))?;

        (expires_at > now).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(30);

    #[test]
    fn a_secret_works_once() {
        let store = OneTimeStore::new(TTL);
        let secret = store.issue("value");

        assert_eq!(store.take(&secret), Some("value"));
        assert_eq!(store.take(&secret), None);
    }

    #[test]
    fn a_secret_expires() {
        let store = OneTimeStore::new(TTL);
        let now = Instant::now();

        let in_time = store.issue_at("in time", now);
        let late = store.issue_at("late", now);

        assert_eq!(
            store.take_at(&in_time, now + TTL - Duration::from_millis(1)),
            Some("in time")
        );
        assert_eq!(store.take_at(&late, now + TTL), None);
    }

    #[test]
    fn an_unknown_secret_yields_nothing() {
        let store = OneTimeStore::new(TTL);
        store.issue("value");

        assert_eq!(store.take("unknown"), None);
    }

    #[test]
    fn expired_entries_do_not_pile_up() {
        let store = OneTimeStore::new(TTL);
        let now = Instant::now();

        for _ in 0..PURGE_THRESHOLD {
            store.issue_at((), now);
        }
        store.issue_at((), now + TTL);

        assert_eq!(store.entries.len(), 1);
    }
}

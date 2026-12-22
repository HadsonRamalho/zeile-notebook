//! Execution slots. The server runs a fixed number of executions at a time, and
//! a single account can only take part of them.

use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use dashmap::DashMap;
use dashmap::mapref::entry::Entry;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::middleware::rate_limit::limited_response;

/// Executions one account may have running or waiting. Past this, requests are
/// refused instead of piling up.
pub const MAX_ADMITTED_PER_USER: usize = 20;

const RETRY_AFTER_SECS: u64 = 10;

struct UserQueue {
    running: Arc<Semaphore>,
    admitted: usize,
}

pub struct ExecutionSlots {
    total: Arc<Semaphore>,
    per_user: usize,
    users: Arc<DashMap<Uuid, UserQueue>>,
}

/// Place in the user's queue. Held until the execution ends or is given up.
pub struct Ticket {
    user: Uuid,
    users: Arc<DashMap<Uuid, UserQueue>>,
    running: Arc<Semaphore>,
    total: Arc<Semaphore>,
}

pub struct ExecutionPermit {
    _total: OwnedSemaphorePermit,
    _user: OwnedSemaphorePermit,
    _ticket: Ticket,
}

#[derive(Debug, PartialEq, Eq)]
pub struct QueueFull {
    user: Uuid,
}

impl IntoResponse for QueueFull {
    fn into_response(self) -> Response {
        limited_response("execution-queue", &self.user.to_string(), RETRY_AFTER_SECS)
    }
}

impl ExecutionSlots {
    /// An account gets half of the slots, and at least one.
    pub fn new(total: usize) -> Self {
        Self {
            total: Arc::new(Semaphore::new(total)),
            per_user: (total / 2).max(1),
            users: Arc::new(DashMap::new()),
        }
    }

    pub fn admit(&self, user: Uuid) -> Result<Ticket, QueueFull> {
        let mut queue = self.users.entry(user).or_insert_with(|| UserQueue {
            running: Arc::new(Semaphore::new(self.per_user)),
            admitted: 0,
        });

        if queue.admitted >= MAX_ADMITTED_PER_USER {
            return Err(QueueFull { user });
        }
        queue.admitted += 1;

        Ok(Ticket {
            user,
            users: self.users.clone(),
            running: queue.running.clone(),
            total: self.total.clone(),
        })
    }
}

impl Ticket {
    /// Waits for the account's turn first, so an account that is over its share
    /// does not take places in the queue everyone shares.
    pub async fn start(self) -> Option<ExecutionPermit> {
        let user = self.running.clone().acquire_owned().await.ok()?;
        let total = self.total.clone().acquire_owned().await.ok()?;

        Some(ExecutionPermit {
            _total: total,
            _user: user,
            _ticket: self,
        })
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Entry::Occupied(mut queue) = self.users.entry(self.user) {
            queue.get_mut().admitted -= 1;
            if queue.get().admitted == 0 {
                queue.remove();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;

    fn admit(slots: &ExecutionSlots, user: Uuid) -> Ticket {
        slots.admit(user).expect("admitted")
    }

    #[tokio::test]
    async fn one_account_cannot_take_every_slot() {
        let slots = ExecutionSlots::new(4);
        let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());

        let first = admit(&slots, busy).start().now_or_never().flatten();
        let second = admit(&slots, busy).start().now_or_never().flatten();
        assert!(first.is_some() && second.is_some());

        let mut third = Box::pin(admit(&slots, busy).start());
        assert!((&mut third).now_or_never().is_none(), "above its share");

        let neighbour = admit(&slots, other).start().now_or_never().flatten();
        assert!(neighbour.is_some(), "the other account was blocked");

        drop(first);
        assert!(third.now_or_never().flatten().is_some(), "slot not reused");
    }

    #[tokio::test]
    async fn waiting_executions_do_not_hold_back_other_accounts() {
        let slots = ExecutionSlots::new(2);
        let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());

        let _running = admit(&slots, busy).start().await;
        let mut waiting: Vec<_> = (0..5)
            .map(|_| Box::pin(admit(&slots, busy).start()))
            .collect();
        for start in &mut waiting {
            assert!(start.now_or_never().is_none());
        }

        assert!(
            admit(&slots, other)
                .start()
                .now_or_never()
                .flatten()
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_single_slot_server_still_runs() {
        let slots = ExecutionSlots::new(1);
        assert!(admit(&slots, Uuid::new_v4()).start().await.is_some());
    }

    #[test]
    fn a_full_queue_refuses_until_something_ends() {
        let slots = ExecutionSlots::new(2);
        let user = Uuid::new_v4();
        let mut tickets: Vec<_> = (0..MAX_ADMITTED_PER_USER)
            .map(|_| admit(&slots, user))
            .collect();

        assert_eq!(slots.admit(user).err(), Some(QueueFull { user }));
        assert!(slots.admit(Uuid::new_v4()).is_ok());

        tickets.pop();
        assert!(slots.admit(user).is_ok());

        tickets.clear();
        assert!(slots.users.is_empty(), "idle accounts must not be kept");
    }
}

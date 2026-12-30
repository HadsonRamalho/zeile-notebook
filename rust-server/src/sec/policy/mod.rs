//! The permission rules, decided by Strig (<https://docs.rs/strig/1.2.0>). The catalog in
//! `sec::catalog` and the rows of `permission_grants` stay the source of truth; this module
//! only translates them.

pub mod catalog;
pub mod engine;
#[cfg(test)]
mod legacy;

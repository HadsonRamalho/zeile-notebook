//! The engine Strig replaced, kept only to compare the two in tests.

use std::collections::HashSet;

use uuid::Uuid;

use crate::controllers::permissions::{NotebookCtx, TargetCtx};
use crate::domain::grants::{GrantEffect, GrantTargetKind, PermissionGrant};
use crate::sec::catalog::catalog;

pub struct LegacyEngine {
    pub grants: Vec<PermissionGrant>,
    pub ctx: NotebookCtx,
    pub user: Option<Uuid>,
}

fn effective_keys(key: &str) -> HashSet<String> {
    let cat = catalog();
    let mut out = HashSet::new();
    let mut stack = vec![key.to_string()];
    while let Some(k) = stack.pop() {
        if out.insert(k.clone()) {
            for parent in cat.implied_by(&k) {
                stack.push(parent.clone());
            }
        }
    }
    out
}

impl LegacyEngine {
    pub fn can(&self, key: &str, target: &TargetCtx) -> bool {
        (self.user.is_some() && self.ctx.owner_user_id == self.user)
            || self.evaluate("team.manage", &TargetCtx::default())
            || self.evaluate(key, target)
    }

    fn evaluate(&self, key: &str, target: &TargetCtx) -> bool {
        let keys = effective_keys(key);

        let mut best_level: i32 = -1;
        let mut deny_at_best = false;
        let mut allow_at_best = false;

        for grant in &self.grants {
            if !keys.contains(grant.permission_key.as_str()) {
                continue;
            }
            let level = match self.target_level(grant, target) {
                Some(level) => level as i32,
                None => continue,
            };
            if level > best_level {
                best_level = level;
                deny_at_best = grant.effect == GrantEffect::Deny;
                allow_at_best = grant.effect == GrantEffect::Allow;
            } else if level == best_level {
                match grant.effect {
                    GrantEffect::Deny => deny_at_best = true,
                    GrantEffect::Allow => allow_at_best = true,
                }
            }
        }

        if best_level < 0 {
            return false;
        }
        if deny_at_best {
            return false;
        }
        allow_at_best
    }

    fn target_level(&self, grant: &PermissionGrant, target: &TargetCtx) -> Option<u8> {
        match grant.target_kind {
            GrantTargetKind::Global => Some(0),
            GrantTargetKind::Team => Some(1),
            GrantTargetKind::Notebook => {
                if grant.target_id == Some(self.ctx.notebook_id) {
                    Some(2)
                } else {
                    None
                }
            }
            GrantTargetKind::BlockType => match (&grant.target_value, &target.block_type) {
                (Some(value), Some(kind)) if value == kind => Some(3),
                _ => None,
            },
            GrantTargetKind::Block => match (grant.target_id, target.block_id) {
                (Some(a), Some(b)) if a == b => Some(4),
                _ => None,
            },
            GrantTargetKind::Chat => None,
        }
    }
}

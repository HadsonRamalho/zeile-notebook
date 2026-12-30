use diesel::prelude::*;
use diesel_async::scoped_futures::{ScopedBoxFuture, ScopedFutureExt};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use uuid::Uuid;

use crate::controllers::permissions::{CapabilitySet, NotebookCtx, TargetCtx};
use crate::domain::grants::{GrantSubjectKind, PermissionGrant, list_team_grants};
use crate::models::error::ApiError;
use crate::schema::{team_members, teams};

const CRITICAL_TEAM_KEYS: &[&str] = &[
    "notebook.manage_privacy",
    "notebook.pages.delete",
    "team.invite_users",
    "team.remove_users",
];

/// Runs a change to the members, roles or grants of a team. When it would leave nobody able
/// to manage the team, the change is undone and refused. Changes to the same team run one at
/// a time: two admins demoting each other would not see each other's change otherwise.
pub async fn change_team_access<'a, T, F>(
    conn: &mut AsyncPgConnection,
    team_id: Uuid,
    change: F,
) -> Result<T, ApiError>
where
    T: Send + 'a,
    F: for<'r> FnOnce(&'r mut AsyncPgConnection) -> ScopedBoxFuture<'a, 'r, Result<T, ApiError>>
        + Send
        + 'a,
{
    conn.transaction::<_, ApiError, _>(|conn| {
        async move {
            teams::table
                .filter(teams::id.eq(team_id))
                .select(teams::id)
                .for_no_key_update()
                .first::<Uuid>(conn)
                .await?;

            let changed = change(conn).await?;
            ensure_team_not_locked(conn, team_id).await?;
            Ok(changed)
        }
        .scope_boxed()
    })
    .await
}

async fn ensure_team_not_locked(
    conn: &mut AsyncPgConnection,
    team_id: Uuid,
) -> Result<(), ApiError> {
    let members: Vec<(Uuid, Uuid)> = team_members::table
        .filter(team_members::team_id.eq(team_id))
        .select((team_members::user_id, team_members::role_id))
        .load(conn)
        .await?;
    let grants = list_team_grants(conn, team_id).await?;

    match first_uncovered(team_id, &members, &grants) {
        None => Ok(()),
        Some(key) => Err(ApiError::Request(format!(
            "A operação deixaria o time sem nenhum membro com a permissão '{key}'",
        ))),
    }
}

/// The first critical permission that no member, given as `(user, role)`, can exercise.
fn first_uncovered(
    team_id: Uuid,
    members: &[(Uuid, Uuid)],
    grants: &[PermissionGrant],
) -> Option<&'static str> {
    let members: Vec<CapabilitySet> = members
        .iter()
        .map(|&(user, role)| {
            let own = grants
                .iter()
                .filter(|grant| match grant.subject_kind {
                    GrantSubjectKind::Role => grant.subject_id == Some(role),
                    GrantSubjectKind::User => grant.subject_id == Some(user),
                    GrantSubjectKind::Principal => false,
                })
                .cloned()
                .collect();
            CapabilitySet::new(Some(user), Some(role), own, NotebookCtx::team(team_id))
        })
        .collect();

    CRITICAL_TEAM_KEYS.iter().copied().find(|key| {
        !members
            .iter()
            .any(|member| member.can(key, &TargetCtx::default()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::grants::{GrantEffect, GrantTargetKind};

    const TEAM: Uuid = Uuid::from_u128(1);
    const ANA: Uuid = Uuid::from_u128(2);
    const BIA: Uuid = Uuid::from_u128(3);
    const ADMIN: Uuid = Uuid::from_u128(4);
    const READER: Uuid = Uuid::from_u128(5);

    fn grant(
        subject_kind: GrantSubjectKind,
        subject: Uuid,
        key: &str,
        effect: GrantEffect,
    ) -> PermissionGrant {
        PermissionGrant {
            id: Uuid::new_v4(),
            subject_kind,
            subject_id: Some(subject),
            subject_principal: None,
            scope_team_id: Some(TEAM),
            permission_key: key.to_string(),
            target_kind: GrantTargetKind::Team,
            target_id: None,
            target_value: None,
            effect,
            created_at: chrono::NaiveDateTime::default(),
        }
    }

    fn admin_role() -> PermissionGrant {
        grant(
            GrantSubjectKind::Role,
            ADMIN,
            "team.manage",
            GrantEffect::Allow,
        )
    }

    #[test]
    fn one_admin_covers_everything() {
        let members = [(ANA, READER), (BIA, ADMIN)];
        assert_eq!(first_uncovered(TEAM, &members, &[admin_role()]), None);
    }

    #[test]
    fn a_team_without_members_or_admins_is_locked() {
        let first = Some(CRITICAL_TEAM_KEYS[0]);
        assert_eq!(first_uncovered(TEAM, &[], &[admin_role()]), first);
        assert_eq!(
            first_uncovered(TEAM, &[(ANA, READER)], &[admin_role()]),
            first
        );
    }

    #[test]
    fn a_deny_on_the_only_admin_locks_the_team() {
        let deny = grant(
            GrantSubjectKind::User,
            ANA,
            "team.manage",
            GrantEffect::Deny,
        );
        let grants = [admin_role(), deny];

        assert!(first_uncovered(TEAM, &[(ANA, ADMIN)], &grants).is_some());
        assert_eq!(
            first_uncovered(TEAM, &[(ANA, ADMIN), (BIA, ADMIN)], &grants),
            None
        );
    }

    #[test]
    fn members_may_cover_the_keys_together() {
        let grants: Vec<PermissionGrant> = CRITICAL_TEAM_KEYS
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let user = if i % 2 == 0 { ANA } else { BIA };
                grant(GrantSubjectKind::User, user, key, GrantEffect::Allow)
            })
            .collect();

        let both = [(ANA, READER), (BIA, READER)];
        assert_eq!(first_uncovered(TEAM, &both, &grants), None);
        assert!(first_uncovered(TEAM, &both[..1], &grants).is_some());
    }
}

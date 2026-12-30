use std::sync::LazyLock;

use strig::{
    Anchor, Context, Effect, Engine, Grant, MostSpecific, PermissionHolder, Request, Resource,
    ResourceOwner, Subject, SubjectMatcher, TargetSelector,
};
use uuid::Uuid;

use super::catalog::{BLOCK, BLOCK_TYPE, NOTEBOOK, TEAM, to_strig_catalog};
use crate::controllers::permissions::{NotebookCtx, TargetCtx};
use crate::domain::grants::{GrantEffect, GrantSubjectKind, GrantTargetKind, PermissionGrant};
use crate::sec::catalog::catalog;

/// Principal of the grant every public notebook gives to whoever opens it.
pub const PUBLIC_BASELINE: &str = "public_baseline";

const OWNER: &str = "owner";

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let catalog = to_strig_catalog(catalog().all()).expect("catalog is validated on boot");

    Engine::builder(catalog)
        .strategy(MostSpecific)
        .override_with(ResourceOwner::new(OWNER))
        .override_with(PermissionHolder::new("team.manage"))
        .build()
        .expect("no override has exceptions")
});

pub fn engine() -> &'static Engine {
    &ENGINE
}

pub fn subject(user_id: Option<Uuid>, role_id: Option<Uuid>) -> Subject {
    let subject = match user_id {
        Some(id) => Subject::user(id.to_string()),
        None => Subject::anonymous(),
    };
    match role_id {
        Some(role) => subject.with_role(role.to_string()),
        None => subject,
    }
}

/// `None` when the row can never match anything. A target without an id has to be dropped
/// here: in Strig it matches every instance of its kind.
pub fn to_grant(grant: &PermissionGrant) -> Option<Grant> {
    let uuid = |id: Option<Uuid>| id.map(|id| id.to_string());

    let subject = match grant.subject_kind {
        GrantSubjectKind::Role => SubjectMatcher::role(uuid(grant.subject_id)?),
        GrantSubjectKind::User => SubjectMatcher::user(uuid(grant.subject_id)?),
        GrantSubjectKind::Principal => match grant.subject_principal.as_deref()? {
            PUBLIC_BASELINE => SubjectMatcher::Any,
            principal => SubjectMatcher::principal(principal),
        },
    };
    let target = match grant.target_kind {
        GrantTargetKind::Global => TargetSelector::global(),
        GrantTargetKind::Team => TargetSelector::kind(TEAM),
        GrantTargetKind::Notebook => TargetSelector::exact(NOTEBOOK, uuid(grant.target_id)?),
        GrantTargetKind::Block => TargetSelector::exact(BLOCK, uuid(grant.target_id)?),
        GrantTargetKind::BlockType => {
            TargetSelector::exact(BLOCK_TYPE, grant.target_value.as_deref()?)
        }
        GrantTargetKind::Chat => return None,
    };
    let effect = match grant.effect {
        GrantEffect::Allow => Effect::Allow,
        GrantEffect::Deny => Effect::Deny,
    };

    Some(Grant::new(
        grant.id.to_string(),
        effect,
        subject,
        &grant.permission_key,
        target,
    ))
}

/// From the most specific step to the broadest, which is the order `MostSpecific` ranks.
pub fn resource(ctx: &NotebookCtx, target: &TargetCtx) -> Resource {
    let mut path = Vec::with_capacity(4);
    if let Some(id) = target.block_id {
        path.push(Anchor::new(BLOCK, id.to_string()));
    }
    if let Some(block_type) = &target.block_type {
        path.push(Anchor::new(BLOCK_TYPE, block_type));
    }
    path.push(Anchor::new(NOTEBOOK, ctx.notebook_id.to_string()));
    path.push(Anchor::new(
        TEAM,
        ctx.team_id.unwrap_or_default().to_string(),
    ));

    let resource = Resource::from_path(path);
    match ctx.owner_user_id {
        Some(owner) => resource.with_attr(OWNER, owner.to_string()),
        None => resource,
    }
}

pub fn decide(
    subject: &Subject,
    grants: &[Grant],
    ctx: &NotebookCtx,
    key: &str,
    target: &TargetCtx,
) -> bool {
    let grants = &grants;
    engine().check(
        &Context::new(grants),
        &Request::new(subject, key, &resource(ctx, target)),
    )
}

#[cfg(test)]
mod tests {
    use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};

    use super::*;
    use crate::sec::catalog::TargetKind;
    use crate::sec::policy::legacy::LegacyEngine;

    const USER: Uuid = Uuid::from_u128(1);
    const ROLE: Uuid = Uuid::from_u128(2);
    const TEAM_ID: Uuid = Uuid::from_u128(3);
    const NOTEBOOK_ID: Uuid = Uuid::from_u128(4);
    const BLOCK_ID: Uuid = Uuid::from_u128(5);
    const OTHER: Uuid = Uuid::from_u128(6);

    fn ctx(owner: Option<Uuid>) -> NotebookCtx {
        NotebookCtx {
            notebook_id: NOTEBOOK_ID,
            team_id: Some(TEAM_ID),
            owner_user_id: owner,
            is_public: true,
        }
    }

    fn row(
        key: &str,
        effect: GrantEffect,
        target_kind: GrantTargetKind,
        target_id: Option<Uuid>,
        target_value: Option<&str>,
    ) -> PermissionGrant {
        PermissionGrant {
            id: Uuid::new_v4(),
            subject_kind: GrantSubjectKind::Role,
            subject_id: Some(ROLE),
            subject_principal: None,
            scope_team_id: Some(TEAM_ID),
            permission_key: key.to_string(),
            target_kind,
            target_id,
            target_value: target_value.map(str::to_string),
            effect,
            created_at: chrono::NaiveDateTime::default(),
        }
    }

    fn ask(
        user: Option<Uuid>,
        ctx: &NotebookCtx,
        rows: &[PermissionGrant],
        key: &str,
        target: &TargetCtx,
    ) -> bool {
        let grants: Vec<Grant> = rows.iter().filter_map(to_grant).collect();
        decide(&subject(user, Some(ROLE)), &grants, ctx, key, target)
    }

    fn rust_block() -> TargetCtx {
        TargetCtx {
            block_id: Some(BLOCK_ID),
            block_type: Some("rust".to_string()),
        }
    }

    #[test]
    fn specific_allow_beats_broad_deny() {
        let key = "notebook.blocks.rust.execute";
        let rows = [
            row(key, GrantEffect::Deny, GrantTargetKind::Team, None, None),
            row(
                key,
                GrantEffect::Allow,
                GrantTargetKind::BlockType,
                None,
                Some("rust"),
            ),
        ];
        assert!(ask(Some(USER), &ctx(None), &rows, key, &rust_block()));
    }

    #[test]
    fn a_target_without_id_matches_nothing() {
        let key = "notebook.blocks.rust.execute";
        for kind in [
            GrantTargetKind::Notebook,
            GrantTargetKind::Block,
            GrantTargetKind::BlockType,
        ] {
            let rows = [row(key, GrantEffect::Allow, kind, None, None)];
            assert!(
                !ask(Some(USER), &ctx(None), &rows, key, &rust_block()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn unknown_key_is_denied_even_for_the_owner() {
        let ctx = ctx(Some(USER));
        let target = TargetCtx::default();
        assert!(ask(Some(USER), &ctx, &[], "notebook.delete", &target));
        assert!(!ask(Some(USER), &ctx, &[], "notebook.telepathy", &target));
    }

    #[test]
    fn a_guest_never_owns_a_notebook_without_owner() {
        let target = TargetCtx::default();
        assert!(!ask(None, &ctx(None), &[], "notebook.view", &target));
    }

    #[test]
    fn public_baseline_opens_for_anonymous_and_signed_in() {
        let baseline = PermissionGrant {
            subject_kind: GrantSubjectKind::Principal,
            subject_id: None,
            subject_principal: Some(PUBLIC_BASELINE.to_string()),
            ..row(
                "notebook.view",
                GrantEffect::Allow,
                GrantTargetKind::Notebook,
                Some(NOTEBOOK_ID),
                None,
            )
        };
        for user in [None, Some(USER)] {
            let rows = std::slice::from_ref(&baseline);
            let target = TargetCtx::default();
            assert!(ask(user, &ctx(None), rows, "notebook.view", &target));
            assert!(!ask(user, &ctx(None), rows, "notebook.edit", &target));
        }
    }

    #[test]
    fn chat_target_has_no_effect() {
        let key = "chat.messages.send";
        let chat = |effect| row(key, effect, GrantTargetKind::Chat, Some(OTHER), None);
        let team = row(key, GrantEffect::Allow, GrantTargetKind::Team, None, None);
        let target = TargetCtx::default();

        let allowed = [chat(GrantEffect::Allow)];
        assert!(!ask(Some(USER), &ctx(None), &allowed, key, &target));
        let denied = [team, chat(GrantEffect::Deny)];
        assert!(ask(Some(USER), &ctx(None), &denied, key, &target));
    }

    #[test]
    fn grants_of_someone_else_do_not_apply() {
        let allow = row(
            "notebook.view",
            GrantEffect::Allow,
            GrantTargetKind::Team,
            None,
            None,
        );
        let of = |subject_kind, subject_id| PermissionGrant {
            subject_kind,
            subject_id,
            ..allow.clone()
        };
        for (grant, expected) in [
            (of(GrantSubjectKind::Role, Some(ROLE)), true),
            (of(GrantSubjectKind::Role, Some(OTHER)), false),
            (of(GrantSubjectKind::User, Some(USER)), true),
            (of(GrantSubjectKind::User, Some(OTHER)), false),
            (of(GrantSubjectKind::User, None), false),
        ] {
            let target = TargetCtx::default();
            assert_eq!(
                ask(
                    Some(USER),
                    &ctx(None),
                    std::slice::from_ref(&grant),
                    "notebook.view",
                    &target
                ),
                expected,
                "{grant:?}"
            );
        }
    }

    /// A grant of the asking user: mostly of a key that decides `key`, on any target.
    fn random_row(rng: &mut StdRng, key: &str, user: Option<Uuid>) -> PermissionGrant {
        let related: Vec<&String> = engine().catalog().effective(key).unwrap().iter().collect();
        let key = if rng.gen_bool(0.8) {
            related.choose(rng).unwrap().to_string()
        } else {
            catalog().all().choose(rng).unwrap().key.clone()
        };

        let targets = &catalog().get(&key).unwrap().targets;
        let mut kinds = vec![GrantTargetKind::Global, GrantTargetKind::Team];
        for (catalog_kind, kind) in [
            (TargetKind::Notebook, GrantTargetKind::Notebook),
            (TargetKind::Block, GrantTargetKind::Block),
            (TargetKind::BlockType, GrantTargetKind::BlockType),
            (TargetKind::Chat, GrantTargetKind::Chat),
        ] {
            if targets.contains(&catalog_kind) {
                kinds.extend([kind, kind]);
            }
        }
        let kind = *kinds.choose(rng).unwrap();
        let with_target = rng.gen_bool(0.85);
        let id = match kind {
            GrantTargetKind::Notebook => *[NOTEBOOK_ID, OTHER].choose(rng).unwrap(),
            GrantTargetKind::Block => *[BLOCK_ID, OTHER].choose(rng).unwrap(),
            _ => OTHER,
        };
        let has_id = !matches!(
            kind,
            GrantTargetKind::Global | GrantTargetKind::Team | GrantTargetKind::BlockType
        );
        let value = (kind == GrantTargetKind::BlockType)
            .then(|| *["rust", "go"].choose(rng).unwrap())
            .filter(|_| with_target);
        let effect = *[GrantEffect::Allow, GrantEffect::Deny].choose(rng).unwrap();

        let mut grant = row(
            &key,
            effect,
            kind,
            (has_id && with_target).then_some(id),
            value,
        );
        let principal = match user {
            Some(_) => "authenticated",
            None => "anonymous",
        };
        match (rng.gen_range(0..4), user) {
            (0, _) | (_, None) => {
                grant.subject_kind = GrantSubjectKind::Principal;
                grant.subject_id = None;
                grant.subject_principal = Some(
                    [principal, PUBLIC_BASELINE]
                        .choose(rng)
                        .unwrap()
                        .to_string(),
                );
            }
            (1, Some(user)) => {
                grant.subject_kind = GrantSubjectKind::User;
                grant.subject_id = Some(user);
            }
            _ => {}
        }
        grant
    }

    #[test]
    fn strig_agrees_with_the_legacy_engine() {
        let mut rng = StdRng::seed_from_u64(42);
        let block_type = |kind: &str| Some(kind.to_string());
        let targets = [
            TargetCtx::default(),
            rust_block(),
            TargetCtx {
                block_id: None,
                block_type: block_type("rust"),
            },
            TargetCtx {
                block_id: Some(OTHER),
                block_type: block_type("go"),
            },
        ];
        let (mut decisions, mut allowed) = (0, 0);

        for _ in 0..60 {
            for permission in catalog().all() {
                for target in &targets {
                    let user = rng.gen_bool(0.85).then_some(USER);
                    let owner = rng.gen_bool(0.05).then_some(USER);
                    let ctx = ctx(owner);
                    let rows: Vec<PermissionGrant> = (0..rng.gen_range(0..6))
                        .map(|_| random_row(&mut rng, &permission.key, user))
                        .collect();

                    let legacy = LegacyEngine {
                        grants: rows.clone(),
                        ctx: ctx.clone(),
                        user,
                    }
                    .can(&permission.key, target);
                    let strig = ask(user, &ctx, &rows, &permission.key, target);

                    assert_eq!(
                        strig, legacy,
                        "{} on {target:?} for {user:?} with {rows:#?}",
                        permission.key
                    );
                    decisions += 1;
                    allowed += usize::from(legacy);
                }
            }
        }

        // Guards the generator: random grants that never allow would prove nothing.
        assert!(
            allowed * 5 > decisions,
            "only {allowed} of {decisions} allowed"
        );
    }
}

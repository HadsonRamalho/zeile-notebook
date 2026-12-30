use strig::{Catalog, CatalogErrors, PermissionDef};

use crate::sec::catalog::{Permission, TargetKind};

pub const TEAM: &str = "team";
pub const NOTEBOOK: &str = "notebook";
pub const BLOCK: &str = "block";
pub const BLOCK_TYPE: &str = "block_type";
pub const CHAT: &str = "chat";

pub fn kind_name(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Team => TEAM,
        TargetKind::Notebook => NOTEBOOK,
        TargetKind::Block => BLOCK,
        TargetKind::BlockType => BLOCK_TYPE,
        TargetKind::Chat => CHAT,
        TargetKind::Global => strig::GLOBAL,
    }
}

pub fn to_strig_catalog(permissions: &[Permission]) -> Result<Catalog, CatalogErrors> {
    permissions
        .iter()
        .fold(
            Catalog::builder()
                .target_kinds([NOTEBOOK, BLOCK, BLOCK_TYPE, CHAT])
                .broad_target(TEAM),
            |builder, permission| {
                builder.permission(
                    PermissionDef::new(&permission.key)
                        .targets(permission.targets.iter().copied().map(kind_name))
                        .implied_by(&permission.implied_by),
                )
            },
        )
        .build()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::sec::catalog::{Tier, catalog};

    fn translated() -> Catalog {
        to_strig_catalog(catalog().all()).expect("Strig accepts the catalog")
    }

    /// The key and everything that implies it, however far.
    fn implied_by(key: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut stack = vec![key.to_string()];
        while let Some(key) = stack.pop() {
            if out.insert(key.clone()) {
                stack.extend(catalog().implied_by(&key).iter().cloned());
            }
        }
        out
    }

    #[test]
    fn same_keys_and_same_implications() {
        let strig = translated();
        assert_eq!(strig.export().permissions.len(), catalog().all().len());

        for permission in catalog().all() {
            assert_eq!(
                strig.effective(&permission.key),
                Some(&implied_by(&permission.key)),
                "{}",
                permission.key
            );
        }
    }

    #[test]
    fn same_targets() {
        let strig = translated();
        for permission in catalog().all() {
            for kind in [
                TargetKind::Team,
                TargetKind::Notebook,
                TargetKind::Block,
                TargetKind::BlockType,
                TargetKind::Chat,
                TargetKind::Global,
            ] {
                let broad = matches!(kind, TargetKind::Team | TargetKind::Global);
                assert_eq!(
                    strig.allows_target(&permission.key, kind_name(kind)),
                    broad || permission.targets.contains(&kind),
                    "{} on {kind:?}",
                    permission.key
                );
            }
        }
    }

    #[test]
    fn an_implication_cycle_is_refused() {
        let permission = |key: &str, parent: &str| Permission {
            key: key.to_string(),
            tier: Tier::General,
            targets: vec![TargetKind::Notebook],
            label: String::new(),
            implied_by: vec![parent.to_string()],
            view: None,
        };

        assert!(to_strig_catalog(&[permission("a", "b"), permission("b", "a")]).is_err());
    }
}

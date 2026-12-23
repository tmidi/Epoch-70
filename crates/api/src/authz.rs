//! Which role may do what: the only place that says so.

use patchfleet_db::Role;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    ReadAuditLog,
    ManageEnrollmentTokens,
    RevokeHost,
}

/// Adds the question to the `db` crate's [`Role`].
pub trait RolePermissions {
    fn allows(self, permission: Permission) -> bool;
}

impl RolePermissions for Role {
    fn allows(self, permission: Permission) -> bool {
        match permission {
            Permission::ReadAuditLog => true,
            Permission::ManageEnrollmentTokens | Permission::RevokeHost => self == Role::Admin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admin_manages_tokens_and_hosts() {
        for role in [Role::Viewer, Role::Operator, Role::Approver, Role::Admin] {
            let admin = role == Role::Admin;
            assert!(role.allows(Permission::ReadAuditLog), "{role:?}");
            assert_eq!(role.allows(Permission::ManageEnrollmentTokens), admin);
            assert_eq!(role.allows(Permission::RevokeHost), admin);
        }
    }
}

//! Which role may do what: the only place that says so.

use patchfleet_db::Role;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// What every member may do, whatever the role.
    Member,
    ReadAuditLog,
    ManageEnrollmentTokens,
    RevokeHost,
}

/// A type that stands for a [`Permission`], for the argument of a handler: see
/// [`Authorized`](crate::session::Authorized).
pub(crate) trait Requirement {
    const PERMISSION: Permission;
}

pub(crate) struct Member;

impl Requirement for Member {
    const PERMISSION: Permission = Permission::Member;
}

pub(crate) struct ReadAuditLog;

impl Requirement for ReadAuditLog {
    const PERMISSION: Permission = Permission::ReadAuditLog;
}

pub(crate) struct ManageEnrollmentTokens;

impl Requirement for ManageEnrollmentTokens {
    const PERMISSION: Permission = Permission::ManageEnrollmentTokens;
}

pub(crate) struct RevokeHost;

impl Requirement for RevokeHost {
    const PERMISSION: Permission = Permission::RevokeHost;
}

/// Adds the question to the `db` crate's [`Role`].
pub trait RolePermissions {
    fn allows(self, permission: Permission) -> bool;
}

impl RolePermissions for Role {
    fn allows(self, permission: Permission) -> bool {
        match permission {
            Permission::Member | Permission::ReadAuditLog => true,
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
            assert!(role.allows(Permission::Member), "{role:?}");
            assert!(role.allows(Permission::ReadAuditLog), "{role:?}");
            assert_eq!(role.allows(Permission::ManageEnrollmentTokens), admin);
            assert_eq!(role.allows(Permission::RevokeHost), admin);
        }
    }
}

use uuid::Uuid;

use crate::errors::AppError;
use crate::repositories::user_repository;

/// Requires the user's role to exactly match the required role; `Forbidden` otherwise.
pub fn require_role(user_role: &str, required_role: &str) -> Result<(), AppError> {
    if user_role == required_role {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Requires the resource to belong to the authenticated user; returns `NotFound`
/// (not `Forbidden`) so other users' resources stay hidden.
pub fn require_owner(owner_id: Uuid, authenticated_user_id: Uuid) -> Result<(), AppError> {
    if owner_id == authenticated_user_id {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// Checks the role's permission against the database; `Forbidden` when it is not
/// granted.
pub async fn require_permission(
    pool: &sqlx::PgPool,
    role: &str,
    permission: &str,
) -> Result<(), AppError> {
    if user_repository::role_has_permission(pool, role, permission).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// Verifies ownership checks return `NotFound` for other users' resources.
    fn ownership_check_hides_other_users_resources() {
        assert!(require_owner(Uuid::nil(), Uuid::nil()).is_ok());
        assert!(matches!(
            require_owner(Uuid::new_v4(), Uuid::new_v4()),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    /// Verifies only the exact required role passes `require_role`.
    fn role_check_denies_non_admin_users() {
        assert!(require_role("admin", "admin").is_ok());
        assert!(matches!(
            require_role("member", "admin"),
            Err(AppError::Forbidden)
        ));
    }
}

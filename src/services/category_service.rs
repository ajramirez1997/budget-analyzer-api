use std::collections::BTreeMap;

use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    dto::budget::{
        CategoryCreateRequest, CategoryDeleteData, CategoryResponse, CategoryUpdateRequest,
    },
    errors::AppError,
    models::budget::BudgetCategory,
    repositories::{category_repository, recurring_repository},
    services::presenters,
};

/// Lists all categories belonging to the user.
pub async fn list(pool: &PgPool, user_id: Uuid) -> Result<Vec<CategoryResponse>, AppError> {
    Ok(category_repository::list_for_user(pool, user_id)
        .await?
        .iter()
        .map(presenters::category_response)
        .collect())
}

/// Creates a category for the user, rejecting names already taken by that user.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    payload: &CategoryCreateRequest,
) -> Result<CategoryResponse, AppError> {
    let name = payload.name.trim();
    if category_repository::name_exists(pool, user_id, name, None).await? {
        return Err(duplicate_name());
    }
    let category = category_repository::create(
        pool,
        user_id,
        name,
        payload.color.trim(),
        payload.icon.trim(),
    )
    .await?;
    Ok(presenters::category_response(&category))
}

/// Updates an owned category, rejecting duplicate names (its own name is allowed).
pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    category_id: Uuid,
    payload: &CategoryUpdateRequest,
) -> Result<CategoryResponse, AppError> {
    ensure_owned(pool, user_id, category_id).await?;
    let name = payload.name.trim();
    if category_repository::name_exists(pool, user_id, name, Some(category_id)).await? {
        return Err(duplicate_name());
    }
    let category = category_repository::update(
        pool,
        user_id,
        category_id,
        name,
        payload.color.trim(),
        payload.icon.trim(),
    )
    .await?
    .ok_or(AppError::NotFound)?;
    Ok(presenters::category_response(&category))
}

/// Deletes an owned category, archiving it instead when transactions or an
/// active recurring rule reference it; the response reports whether it was
/// archived.
pub async fn delete(
    pool: &PgPool,
    user_id: Uuid,
    category_id: Uuid,
) -> Result<CategoryDeleteData, AppError> {
    ensure_owned(pool, user_id, category_id).await?;
    if recurring_repository::count_for_category(pool, category_id).await? > 0 {
        return Err(AppError::Validation(BTreeMap::from([(
            "category".to_owned(),
            vec![
                "A recurring rule uses this category. Pause the rule or switch it to \
                 another category first."
                    .to_owned(),
            ],
        )])));
    }
    if category_repository::has_transactions(pool, category_id).await? {
        category_repository::archive_owned(pool, user_id, category_id).await?;
        return Ok(CategoryDeleteData { archived: true });
    }
    category_repository::delete_owned(pool, user_id, category_id).await?;
    Ok(CategoryDeleteData { archived: false })
}

/// Loads the category or `NotFound`, and returns `Forbidden` unless it belongs to
/// the user.
async fn ensure_owned(
    pool: &PgPool,
    user_id: Uuid,
    category_id: Uuid,
) -> Result<BudgetCategory, AppError> {
    let category = category_repository::find_by_id(pool, category_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if category.user_id != Some(user_id) {
        return Err(AppError::Forbidden);
    }
    Ok(category)
}

/// Builds the validation error for an already-taken category name.
fn duplicate_name() -> AppError {
    AppError::Validation(BTreeMap::from([(
        "name".to_owned(),
        vec!["The name has already been taken.".to_owned()],
    )]))
}

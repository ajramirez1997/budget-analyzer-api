//! Admin-editable runtime configuration, backed by the `app_settings` table.
//! Every knob has a built-in default, so a missing row can never break the
//! app. Values are read per call (tiny queries, low traffic).

use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The editable knobs with their built-in defaults.
#[derive(Debug, Clone)]
pub struct AppSettings {
    pub receipt_monthly_quota: i64,
    pub price_deal_threshold_pct: f64,
    pub reminder_lead_days: i64,
    pub max_ocr_attempts: i32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            receipt_monthly_quota: 50,
            price_deal_threshold_pct: 10.0,
            reminder_lead_days: 5,
            max_ocr_attempts: 3,
        }
    }
}

/// Extractor for one knob's formatted value off the settings struct.
type ValueGetter = fn(&AppSettings) -> String;

const KEYS: [(&str, ValueGetter); 4] = [
    ("receipt_monthly_quota", |s| {
        s.receipt_monthly_quota.to_string()
    }),
    ("price_deal_threshold_pct", |s| {
        s.price_deal_threshold_pct.to_string()
    }),
    ("reminder_lead_days", |s| s.reminder_lead_days.to_string()),
    ("max_ocr_attempts", |s| s.max_ocr_attempts.to_string()),
];

fn apply(key: &str, value: &str, settings: &mut AppSettings) -> bool {
    match key {
        "receipt_monthly_quota" => {
            if let Ok(parsed) = value.parse::<i64>() {
                settings.receipt_monthly_quota = parsed.clamp(1, 1_000);
                true
            } else {
                false
            }
        }
        "price_deal_threshold_pct" => {
            if let Ok(parsed) = value.parse::<f64>() {
                settings.price_deal_threshold_pct = parsed.clamp(1.0, 100.0);
                true
            } else {
                false
            }
        }
        "reminder_lead_days" => {
            if let Ok(parsed) = value.parse::<i64>() {
                settings.reminder_lead_days = parsed.clamp(0, 30);
                true
            } else {
                false
            }
        }
        "max_ocr_attempts" => {
            if let Ok(parsed) = value.parse::<i32>() {
                settings.max_ocr_attempts = parsed.clamp(1, 10);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Loads all settings, falling back to defaults for absent rows.
pub async fn get_all(pool: &PgPool) -> Result<AppSettings, AppError> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value FROM app_settings")
        .fetch_all(pool)
        .await?;

    let mut settings = AppSettings::default();
    for (key, value) in rows {
        apply(&key, &value, &mut settings);
    }
    Ok(settings)
}

/// Reads one knob as i64, falling back to its default.
pub async fn get_i64(pool: &PgPool, key: &str) -> Result<i64, AppError> {
    let settings = get_all(pool).await?;
    match key {
        "receipt_monthly_quota" => Ok(settings.receipt_monthly_quota),
        "price_deal_threshold_pct" => Ok(settings.price_deal_threshold_pct as i64),
        "reminder_lead_days" => Ok(settings.reminder_lead_days),
        "max_ocr_attempts" => Ok(settings.max_ocr_attempts as i64),
        _ => Err(AppError::Internal),
    }
}

/// Persists admin-supplied values. Unknown keys and unparseable values are
/// rejected with a validation error naming the offending key.
pub async fn update_many(
    pool: &PgPool,
    updates: &[(String, String)],
    admin_id: Uuid,
) -> Result<AppSettings, AppError> {
    for (key, value) in updates {
        if !KEYS.iter().any(|(known, _)| known == key) {
            return Err(AppError::Validation(std::collections::BTreeMap::from([(
                key.clone(),
                vec!["Unknown setting".to_owned()],
            )])));
        }
        let mut probe = AppSettings::default();
        if !apply(key, value, &mut probe) {
            return Err(AppError::Validation(std::collections::BTreeMap::from([(
                key.clone(),
                vec!["Must be a valid number".to_owned()],
            )])));
        }
    }

    for (key, value) in updates {
        sqlx::query(
            "INSERT INTO app_settings (key, value, updated_by) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by, updated_at = NOW()",
        )
        .bind(key)
        .bind(value)
        .bind(admin_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    }

    get_all(pool).await
}

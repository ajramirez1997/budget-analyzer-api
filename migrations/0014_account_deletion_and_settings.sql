-- Self-service account deletion with a 60-day grace period: deletion locks
-- the account and frees the email for fresh registration, while all data is
-- retained for recovery (admin restore) until the purge window passes.

ALTER TABLE users ADD COLUMN deleted_at TIMESTAMPTZ;
ALTER TABLE users ADD COLUMN deleted_email TEXT;

-- Pending-deletion accounts are excluded from every lookup by deleting the
-- original email, so the address is immediately free for re-registration.
CREATE UNIQUE INDEX users_deleted_email_idx ON users (deleted_email)
    WHERE deleted_email IS NOT NULL;

-- Admin-editable runtime configuration (edited from the admin console, no
-- redeploy needed). Absent keys fall back to built-in defaults.
CREATE TABLE app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO app_settings (key, value) VALUES
    ('receipt_monthly_quota', '50'),
    ('price_deal_threshold_pct', '10'),
    ('reminder_lead_days', '5'),
    ('max_ocr_attempts', '3');
